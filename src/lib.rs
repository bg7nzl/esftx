// Copyright (c) 2026 bg7nzl <bg7nzl@163.com>
//! Streaming and narrowband FT4/FT8 reception, message packing and channel coding.
#![doc = include_str!("../README.md")]
#![no_std]
#![forbid(unsafe_code)]

mod audio;
mod callsign;
mod encode;
mod fec;
mod message;
mod narrow;
mod search;
mod tables {
    include!(concat!(env!("OUT_DIR"), "/tables.rs"));
}

pub use callsign::{CallsignHash, CallsignTable};
pub use encode::EncodeError;
pub use fec::Decoder;
pub use message::{Message, Payload};
pub use narrow::NarrowReceiver;
pub use search::Receiver;

const _: () = assert!(core::mem::size_of::<Receiver>() <= 13 * 1024);
const _: () = assert!(core::mem::size_of::<NarrowReceiver>() <= 13 * 1024);

// Named so the DSP interrupt reads them from zero-wait flash, not an anonymous slow constant.
static FT8_SYNC: [u8; 7] = [3, 1, 4, 0, 6, 5, 2];
static FT4_SYNC: [[u8; 4]; 4] = [[0, 1, 3, 2], [1, 0, 2, 3], [2, 3, 1, 0], [3, 2, 0, 1]];
static FT8_LABELS: [u8; 8] = [0, 1, 3, 2, 6, 4, 5, 7];
static FT4_LABELS: [u8; 4] = [0, 1, 3, 2];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Ft4,
    Ft8,
}

impl Mode {
    pub const fn symbol_ms(self) -> u32 {
        match self {
            Self::Ft8 => 160,
            Self::Ft4 => 48,
        }
    }

    pub fn spacing_hz(self) -> f32 {
        1000.0 / self.symbol_ms() as f32
    }

    fn bits_per_symbol(self) -> usize {
        match self {
            Self::Ft4 => 2,
            Self::Ft8 => 3,
        }
    }

    fn hops(self) -> usize {
        match self {
            Self::Ft4 => 4,
            Self::Ft8 => 2,
        }
    }

    fn sync(self, block: usize) -> &'static [u8] {
        match self {
            Self::Ft8 => &FT8_SYNC,
            Self::Ft4 => &FT4_SYNC[block],
        }
    }

    // Indexed by ascending physical tone, not by message bits (QEX Table 3).
    fn labels(self) -> &'static [u8] {
        match self {
            Self::Ft8 => &FT8_LABELS,
            Self::Ft4 => &FT4_LABELS,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SampleRate {
    Hz12000,
    Hz24000,
}

/// Settings apply to one uninterrupted audio stream.
#[derive(Clone, Copy, Debug)]
pub struct Config {
    pub mode: Mode,
    pub rate: SampleRate,
    /// Initial estimate, positive for a rising audio frequency. Clamped to
    /// ±100 Hz/s. Non-finite values mean zero.
    pub drift_hz_s: f32,
    /// Reverse the tone order within a channel.
    pub inverted: bool,
    /// Opaque identifier copied into every candidate, including deferred work.
    pub capture: u32,
}

impl Config {
    pub const fn new(mode: Mode, rate: SampleRate) -> Self {
        Self {
            mode,
            rate,
            drift_hz_s: 0.0,
            inverted: false,
            capture: 0,
        }
    }

    fn prior(self) -> f32 {
        if self.drift_hz_s.is_finite() {
            self.drift_hz_s.clamp(-100.0, 100.0)
        } else {
            0.0
        }
    }
}

/// One analysis window, borrowed only during the spectrum callback.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spectrum<'a> {
    pub mode: Mode,
    pub capture: u32,
    /// Approximate window centre relative to the first PCM sample.
    pub center_ms: i64,
    /// Audio frequency of the first bin. Inversion does not reorder bins.
    pub first_hz: f32,
    pub step_hz: f32,
    /// Ascending audio frequencies, relative to the receiver's per-row
    /// floor in approximately 0.75 dB steps, clipped to -12..=64.
    pub levels: &'a [i8],
}

/// Evidence behind the tracking rate, retained across deferred decoding.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Drift {
    Predicted,
    /// Unblended sync-to-sync rate and baseline midpoint from frame start.
    Measured {
        hz_s: f32,
        ref_ms: u16,
    },
    /// FT4 restored the prediction. Signed offsets at the endpoints of
    /// group 2 in 1/64 tone units, saturated outside ±2 tones.
    Reverted {
        offsets: [i8; 2],
    },
}

/// A hypothesis, not a successful decode. May be moved to a worker queue.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Candidate {
    pub mode: Mode,
    pub capture: u32,
    /// Start of frame relative to the first sample, including the FT4 ramp.
    pub start_ms: i64,
    /// Estimated audio frequency of logical tone zero at frame start.
    pub hz: f32,
    /// Effective prediction at capture, in received audio Hz/s.
    pub initial_drift_hz_s: f32,
    /// Selected tracking slope in Hz/s. May blend prediction and observations.
    pub drift_hz_s: f32,
    pub drift: Drift,
    /// Approximate signal-to-noise ratio referenced to 2500 Hz, not calibrated.
    pub snr_db: i8,
    /// Signed reliability in codeword order: positive favors zero, zero erases.
    pub soft: [i8; 174],
}

impl Candidate {
    /// Refined tracking rate, for compatibility. For residuals use
    /// [`Self::measured_drift`] instead: a tracking filter has no fixed epoch.
    pub fn measured_drift_hz_s(&self) -> Option<f32> {
        (self.drift_hz_s != self.initial_drift_hz_s).then_some(self.drift_hz_s)
    }

    /// Observed (audio Hz/s, ms from frame start) after a refinement.
    /// Compare the prediction at this time, not at candidate delivery.
    pub fn measured_drift(&self) -> Option<(f32, u16)> {
        self.measured_drift_hz_s()?;
        match self.drift {
            Drift::Measured { hz_s, ref_ms } => Some((hz_s, ref_ms)),
            _ => None,
        }
    }

    /// Midpoint of the measurement interval in ms relative to `start_ms`.
    pub fn drift_ref_ms(&self) -> Option<u16> {
        self.measured_drift().map(|(_, ms)| ms)
    }
}
