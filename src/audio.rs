// Copyright (c) 2026 bg7nzl <bg7nzl@163.com>
use crate::{tables::*, Config, Mode, SampleRate};

pub(crate) const BINS: usize = 432;

impl Mode {
    // Analysis grid, compensating the FIR group delay to the nearest ms.
    pub(crate) fn window_start_ms(self, hop: i64) -> i64 {
        let delay = match self {
            Self::Ft4 => 1,
            Self::Ft8 => 3,
        };
        hop * i64::from(self.symbol_ms() / self.hops() as u32) - delay
    }

    pub(crate) const fn bins(self) -> usize {
        match self {
            Self::Ft4 => 288,
            Self::Ft8 => BINS,
        }
    }

    pub(crate) fn first_bin(self) -> usize {
        match self {
            Self::Ft4 => 12,
            Self::Ft8 => 32,
        }
    }

    // Number of FFT bins per tone spacing. FT4 uses 2x zero padding.
    pub(crate) fn grid(self) -> usize {
        match self {
            Self::Ft4 => 2,
            Self::Ft8 => 1,
        }
    }

    // Both reciprocals are exact powers of two.
    pub(crate) fn bin_step(self) -> f32 {
        match self {
            Self::Ft4 => 0.5,
            Self::Ft8 => 1.0,
        }
    }
}

// The real FFT packs pairs into one complex sample. A common exponent
// is shared by the entire window, so normalization cancels in log ratios.
type Complex = [i16; 2];

#[inline(always)]
fn rotate(r: i32, i: i32, index: usize) -> (i32, i32) {
    let [c, s] = ROT[index];
    let (c, s) = (i32::from(c), i32::from(s));
    ((r * c - i * s + 16384) >> 15, (r * s + i * c + 16384) >> 15)
}

pub(crate) fn fft(z: &mut [Complex], mut headroom: u32, mut step: usize) {
    let mut stride = 512 / step;
    while step < z.len() {
        let shift = u32::from(headroom == 0);
        headroom = headroom.saturating_sub(1);
        for group in z.chunks_exact_mut(2 * step) {
            let (left, right) = group.split_at_mut(step);
            for (j, (a, b)) in left.iter_mut().zip(right).enumerate() {
                let (r, i) = rotate(i32::from(b[0]), i32::from(b[1]), j * stride);
                let (ar, ai) = (i32::from(a[0]), i32::from(a[1]));
                *a = [((ar + r) >> shift) as i16, ((ai + i) >> shift) as i16];
                *b = [((ar - r) >> shift) as i16, ((ai - i) >> shift) as i16];
            }
        }
        step *= 2;
        stride >>= 1;
    }
}

fn power(z: &[Complex], k: usize) -> u32 {
    let [ar, ai] = z[k];
    let [br, bi] = z[z.len() - k];
    let (ar, ai) = (i32::from(ar), i32::from(ai));
    let (br, bi) = (i32::from(br), i32::from(bi));
    let (tr, ti) = rotate((ai + bi) >> 1, (br - ar) >> 1, k);
    let r = ((ar + br) >> 1) + tr;
    let i = ((ai - bi) >> 1) + ti;
    let (r, i) = (r.unsigned_abs(), i.unsigned_abs());
    r * r + i * i
}

#[inline(always)]
pub(crate) fn windowed(s: i16, window: &[i16], n: usize, p: usize) -> i16 {
    ((i32::from(s) * i32::from(window[p.min(n - p)]) + 32768) >> 16) as i16
}

// Extract the exponent and two top fraction bits (0.75 dB per unit).
fn log_power(power: u32) -> u8 {
    let v = power | 1;
    let zeros = v.leading_zeros();
    ((31 - zeros) * 4 + ((v << zeros) >> 29 & 3)) as u8
}

pub(crate) struct Audio {
    delay: [i16; 256],
    cursor: u8,
    lag: i32,
    isolate: bool,
    ring: [i16; 1024],
    filled: usize,
    work: [Complex; 512],
}

impl Audio {
    pub const fn new() -> Self {
        Self {
            delay: [0; 256],
            cursor: 0,
            lag: 0,
            isolate: false,
            ring: [0; 1024],
            filled: 0,
            work: [[0; 2]; 512],
        }
    }

    pub fn reset(&mut self) {
        self.delay.fill(0);
        self.cursor = 0;
        self.lag = 0;
        self.isolate = false;
        self.filled = 0;
    }

    /// Every output window spans exactly one symbol; no fractional clock drift.
    /// FT8: 6400 Hz, N=1024. FT4: 32000/3 Hz, N=512.
    pub fn feed(&mut self, cfg: Config, sample: i16, row: &mut [i8; BINS]) -> bool {
        self.cursor = self.cursor.wrapping_sub(1) & 127;
        let cursor = usize::from(self.cursor);
        // Mirror the delay line so the inner product has no wrap or branch.
        self.delay[cursor] = sample;
        self.delay[cursor + 128] = sample;
        let phases = if cfg.rate == SampleRate::Hz24000 {
            4
        } else {
            8
        };
        let lag = self.lag;
        self.lag += phases;
        if lag < 0 {
            return false;
        }
        let (bank, period, n, taps): (&[i16], _, _, usize) = match (cfg.mode, cfg.rate) {
            (Mode::Ft8, SampleRate::Hz24000) => (&FIR8_24, 15, 1024, 128),
            (Mode::Ft8, SampleRate::Hz12000) => (&FIR8_12, 15, 1024, 64),
            (Mode::Ft4, SampleRate::Hz24000) => (&FIR4_24, 9, 512, 48),
            (Mode::Ft4, SampleRate::Hz12000) => (&FIR4_12, 9, 512, 24),
        };
        self.lag -= period;
        let from = lag as usize * taps;
        let samples = &self.delay[cursor..cursor + taps];
        // Every phase has a multiple of four taps. Group the MACs so even
        // size-optimized Thumb builds pay one loop branch per four products.
        let coeff = &bank[from..from + taps];
        debug_assert!(taps.is_multiple_of(4));
        let mut acc = 0i32;
        for (c, s) in coeff
            .as_chunks::<4>()
            .0
            .iter()
            .zip(samples.as_chunks::<4>().0)
        {
            acc += i32::from(c[0]) * i32::from(s[0]);
            acc += i32::from(c[1]) * i32::from(s[1]);
            acc += i32::from(c[2]) * i32::from(s[2]);
            acc += i32::from(c[3]) * i32::from(s[3]);
        }
        self.ring[self.filled] = ((acc + 8192) >> 14).clamp(-32768, 32767) as i16;
        self.filled += 1;
        if self.filled < n {
            return false;
        }
        self.spectrum(cfg.mode, row);
        let hop = n / cfg.mode.hops();
        self.ring.copy_within(hop..n, 0);
        self.filled = n - hop;
        true
    }

    // The transform is dead once its magnitudes have been extracted.
    pub fn scratch(&mut self) -> &mut [i16] {
        self.work.as_flattened_mut()
    }

    // Keep the FFT and histogram frame off the per-input-sample path.
    #[inline(never)]
    fn spectrum(&mut self, mode: Mode, row: &mut [i8; BINS]) {
        let z = &mut self.work;
        let shift = usize::BITS - z.len().ilog2();
        let first = mode.first_bin();
        let count = mode.bins();
        let n = 1024 / mode.grid();
        let window: &[i16] = match mode {
            Mode::Ft8 => &WIN8,
            Mode::Ft4 if self.isolate => &HANN4,
            Mode::Ft4 => &WIN4,
        };
        // Reserve one guard bit for the complex magnitude, a second for
        // full-scale PCM. Every butterfly beyond the headroom halves both outputs.
        let mut peak = 0u16;
        for (j, pair) in self.ring[..n].as_chunks::<2>().0.iter().enumerate() {
            let k = j * 2;
            let r = windowed(pair[0], window, n, k);
            let i = windowed(pair[1], window, n, k + 1);
            peak |= r.unsigned_abs() | i.unsigned_abs();
            let at = j.reverse_bits() >> shift;
            z[at] = [r, i];
            // With zero padding, the first bit-reversed butterfly has a
            // zero right input. Write its two equal outputs and skip that pass.
            if n == 512 {
                z[at + 1] = [r, i];
            }
        }
        fft(z, peak.leading_zeros().saturating_sub(2), 1024 / n);
        let bins = &mut row[..count];
        // A carrier >25 dB above the floor calls for lower sidelobes
        // on the next overlapping FT4 window. Otherwise favor sensitivity.
        self.isolate = normalize(bins, |i| power(z, i + first)) > 34;
    }
}

pub(crate) fn normalize(bins: &mut [i8], mut power_at: impl FnMut(usize) -> u32) -> usize {
    // Four steps per octave of power. Find the median in a histogram so
    // a loud carrier does not set the gain for the entire passband.
    let mut hist = [0u16; 32];
    let mut peak = 0;
    for (i, level) in bins.iter_mut().enumerate() {
        let log = log_power(power_at(i)) as usize;
        hist[log / 4] += 1;
        peak = peak.max(log);
        *level = log as i8;
    }
    let mut total = 0;
    let mut floor = peak.saturating_sub(64);
    for (i, &num) in hist.iter().enumerate() {
        total += num;
        if total as usize >= bins.len() / 2 {
            floor = floor.max(i * 4 + 2);
            break;
        }
    }
    for v in bins {
        *v = (i16::from(*v) - floor as i16).clamp(-12, 64) as i8;
    }
    peak.saturating_sub(floor)
}
