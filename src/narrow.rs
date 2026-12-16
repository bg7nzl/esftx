// Copyright (c) 2026 bg7nzl <bg7nzl@163.com>
//! Slot receiver. Only the channelizer runs during capture; no station
//! or drift hypothesis owns any storage until the caller starts the search.
use crate::{
    audio::{fft, normalize, windowed},
    search::{demap, nibble, pair, tone, unpack},
    tables::{BASE4, BASE8, ROT, WIN4, WIN8},
    Candidate, Config, Decoder, Drift, Mode, Payload, SampleRate,
};

const CAPACITY: usize = 186 * 64;
const PEAKS: usize = 32;
// Same quantizer as search::unpack, but approximately linear amplitude
// around the noise floor and compressed above it to limit strong outliers.
static AMP: [i8; 16] = [0, 1, 3, 5, 8, 12, 17, 24, 33, 40, 57, 72, 86, 102, 115, 127];
type Iq = [i16; 2];

fn noop_row(_: f32, _: f32, _: &[i8]) {}

// Ten score bits (at most 21 × 30), eight bits for time and two
// seven-bit endpoint bins. Interior coarse bins are determined by the line.
#[derive(Clone, Copy, Default)]
struct Peak(u32);

impl Peak {
    const EMPTY: Self = Self(0);
    fn new(score: i16, start: i16, first: usize, last: usize) -> Self {
        debug_assert!((1..1024).contains(&score) && (-32..224).contains(&start));
        debug_assert!(first < 128 && last < 128);
        Self(
            ((score as u32) << 22)
                | (((start + 32) as u32) << 14)
                | ((first as u32) << 7)
                | last as u32,
        )
    }
    fn score(self) -> u32 {
        self.0 >> 22
    }
    fn start(self) -> i16 {
        ((self.0 >> 14) & 255) as i16 - 32
    }
    fn first(self) -> usize {
        ((self.0 >> 7) & 127) as usize
    }
    fn last(self) -> usize {
        (self.0 & 127) as usize
    }
    fn bin(self, block: usize, groups: usize) -> usize {
        (self.first() * (groups - block) + self.last() * block + groups / 2) / groups
    }
    fn insert(self, peaks: &mut [Peak; PEAKS]) {
        let mut slot = 0;
        for (i, &other) in peaks.iter().enumerate() {
            if other.start().abs_diff(self.start()) <= 2
                && other.first().abs_diff(self.first()) <= 2
                && other.last().abs_diff(self.last()) <= 2
            {
                slot = i;
                break;
            }
            if other.score() < peaks[slot].score() {
                slot = i;
            }
        }
        if self.score() > peaks[slot].score() {
            peaks[slot] = self;
        }
    }
}

// Only verified stations can contribute a mask. Keep the eight strongest
// syncs; payload deduplication still spans all 32 results across both passes.
const MASKS: usize = 8;
#[derive(Clone, Copy, Default)]
struct Line {
    start: i16,
    // Lowest physical tone at each sync centre, in half bins.
    bins: [u8; 4],
}

struct Mask {
    // Half-bin positions of the actual on-air tones, not a channel notch.
    paths: [[u8; 105]; MASKS],
}

impl Mask {
    const EMPTY: Self = Self {
        paths: [[255; 105]; MASKS],
    };

    fn expand(&mut self, cfg: Config, lines: &[Line], seen: &[[u8; 10]; PEAKS]) {
        let m = cfg.mode;

        let gap = m.sync(0).len() + 29;
        let origin = m.sync_start(0) as f32 + (m.sync(0).len() - 1) as f32 * 0.5;
        for (i, line) in lines.iter().enumerate() {
            let p = Payload::from_bytes(seen[i]).unwrap();
            let mut tones = [0; 105];
            let data = match m {
                Mode::Ft4 => {
                    tones = p.ft4_tones();
                    1..104
                }
                Mode::Ft8 => {
                    tones[..79].copy_from_slice(&p.ft8_tones());
                    0..79
                }
            };
            for j in data {
                let x = (j as f32 - origin) / gap as f32;
                let b = (x as usize).min(m.groups() - 1);
                let lo = f32::from(line.bins[b]);
                let base = lo + (x - b as f32) * (f32::from(line.bins[b + 1]) - lo);
                let k = base + (2 * m.grid() * tone(cfg, tones[j] as usize)) as f32;
                if k >= 0. && k <= 2. * (m.narrow_bins() - 1) as f32 {
                    self.paths[i][j] = (k + 0.5) as u8;
                }
            }
        }
    }
}

struct View<'a> {
    slot: &'a Slot,
    lines: &'a [Line],
    mask: &'a Mask,
}

// One safe, tagged workspace. Expanded paths live only during search or
// demapping. LDPC takes their place between those two operations.
enum Stage {
    Search {
        start: i16,
        mask: Mask,
    },
    Read {
        mask: Mask,
        verified: Option<[u8; 10]>,
    },
    Check {
        decoder: Decoder,
        left: u8,
    },
    Done,
}
struct Worker {
    stage: Stage,
    peaks: [Peak; PEAKS],
    seen: [[u8; 10]; PEAKS],
    lines: [Line; MASKS],
    count: u8,
    masked: u8,
    iterations: u8,
    index: u8,
    retry: bool,
}

enum Phase {
    Capture(Channel),
    Decode(Worker),
}

struct Fit {
    anchors: [f32; 4],
    start: i16,
    dt: f32,
    snr_db: i8,
    observation: Drift,
}

// Parabolic log-power peak. Return (curvature, curvature × bin offset)
// so several peaks can be combined before dividing.
fn peak_terms(row: &[u8], k: usize) -> (f32, f32) {
    if k == 0 || k + 1 >= row.len() * 2 {
        return (0., 0.);
    }
    let y = i32::from(unpack(row, k));
    let left = y - i32::from(unpack(row, k - 1));
    let right = y - i32::from(unpack(row, k + 1));
    if left < 0 || right < 0 {
        return (0., 0.);
    }
    ((left + right) as f32, (left - right) as f32 * 0.5)
}

impl Mode {
    // Start offsets in half-symbols. Keep the inner syncs and allow
    // at most six FT8 or eleven FT4 data symbols off one end.
    fn margin(self) -> i16 {
        match self {
            Self::Ft8 => 26,
            Self::Ft4 => 32,
        }
    }

    fn narrow_bins(self) -> usize {
        match self {
            Self::Ft8 => 128, // 186 rows × 64 bytes
            Self::Ft4 => 76,  // 311 rows × 38 bytes
        }
    }

    fn groups(self) -> usize {
        174 / (29 * self.bits_per_symbol())
    }

    fn sync_start(self, block: usize) -> usize {
        usize::from(self == Self::Ft4) + block * (29 + self.sync(0).len())
    }

    fn bin_hz(self) -> f32 {
        self.spacing_hz() * self.bin_step()
    }
}

/// One narrowband capture, up to 15 s (FT8) or 7.5 s (FT4).
/// Use in place of [`crate::Receiver`], not alongside it, on small targets.
pub struct NarrowReceiver {
    slot: Slot,
    phase: Phase,
}

struct Slot {
    cfg: Config,
    center: u16,
    rows: u16,
    packed: [u8; CAPACITY],
}

impl NarrowReceiver {
    const fn tune(rate: SampleRate, center_hz: u16) -> u16 {
        let max = match rate {
            SampleRate::Hz12000 => 5500,
            SampleRate::Hz24000 => 11500,
        };
        if center_hz < 500 {
            500
        } else if center_hz > max {
            max
        } else {
            center_hz
        }
    }

    /// Tune to an audio centre in Hz, kept at least 500 Hz from DC and Nyquist.
    pub const fn new(cfg: Config, center_hz: u16) -> Self {
        let center = Self::tune(cfg.rate, center_hz);
        Self {
            slot: Slot {
                cfg,
                center,
                rows: 0,
                packed: [0; CAPACITY],
            },
            phase: Phase::Capture(Channel::new(cfg, center)),
        }
    }

    /// Discard the previous slot without clearing or copying its waterfall.
    pub fn reset(&mut self, cfg: Config, center_hz: u16) {
        self.slot.cfg = cfg;
        self.slot.center = Self::tune(cfg.rate, center_hz);
        self.slot.rows = 0;
        self.phase = Phase::Capture(Channel::new(cfg, self.slot.center));
    }

    /// Accept arbitrary chunks up to the slot boundary. Returns the number
    /// of PCM samples consumed. Once decoding starts, returns zero until
    /// reset. No search or decoding takes place here.
    pub fn push(&mut self, pcm: &[i16]) -> usize {
        self.push_with_spectrum(pcm, noop_row)
    }

    /// [`Self::push`], and one callback per completed spectrum row.
    ///
    /// `first_hz` is the audio frequency of `levels[0]`, `step_hz` the bin
    /// spacing. `levels` is relative to that row's floor, about 0.75 dB per
    /// step, clipped to −12..=64, and is valid only for the call. The row
    /// covers the capture window (about ±400 Hz around the tuned centre).
    pub fn push_with_spectrum(&mut self, pcm: &[i16], on_row: fn(f32, f32, &[i8])) -> usize {
        let Phase::Capture(front) = &mut self.phase else {
            return 0;
        };
        let mode = self.slot.cfg.mode;
        let center = self.slot.center;
        let ms = if mode == Mode::Ft4 { 7500 } else { 15000 };
        let limit = ms * 4 * front.decimation as usize;
        let count = pcm.len().min(limit - front.samples);
        let width = mode.narrow_bins() / 2;
        for &sample in &pcm[..count] {
            if front.feed(mode, sample) {
                let at = usize::from(self.slot.rows) * width;
                front.spectrum(mode, &mut self.slot.packed[at..at + width], center, on_row);
                self.slot.rows += 1;
            }
        }
        front.samples += count;
        count
    }

    /// Finish capture and start (or restart) a bounded two-pass search.
    /// Captured spectra remain available for replay until reset. A capture
    /// without a complete analysis window stays open.
    pub fn start_decode(&mut self, iterations: u8) {
        if self.slot.rows == 0 {
            return;
        }
        self.phase = Phase::Decode(Worker {
            index: 0,
            retry: false,
            peaks: [Peak::EMPTY; PEAKS],
            seen: [[0; 10]; PEAKS],
            lines: [Line::default(); MASKS],
            stage: Stage::Search {
                start: -self.slot.cfg.mode.margin(),
                mask: Mask::EMPTY,
            },
            count: 0,
            masked: 0,
            iterations,
        });
    }

    /// Search one start time, demap one hypothesis, run up to four LDPC
    /// sweeps, or advance the job to its next stage. Emits at most one
    /// result and returns true if more work remains. A completed or
    /// unstarted job stays idle. Call from a worker, not the audio interrupt.
    pub fn decode_step(&mut self, mut emit: impl FnMut(Candidate, Payload)) -> bool {
        let Phase::Decode(worker) = &mut self.phase else {
            return false;
        };
        if let Some((candidate, payload)) = worker.step(&self.slot) {
            emit(candidate, payload);
        }
        !matches!(worker.stage, Stage::Done)
    }

    /// Run the same steps synchronously. Each attempt has its own iteration
    /// limit. Emit up to 32 distinct LDPC- and CRC-verified payloads per call.
    pub fn decode(&mut self, iterations: u8, mut emit: impl FnMut(Candidate, Payload)) {
        self.start_decode(iterations);
        while self.decode_step(&mut emit) {}
    }
}

impl Worker {
    fn next(&mut self) {
        self.index += 1;
        self.retry = false;
        self.read(None);
    }

    fn read(&mut self, verified: Option<[u8; 10]>) {
        self.stage = Stage::Read {
            mask: Mask::EMPTY,
            verified,
        };
    }

    fn step(&mut self, slot: &Slot) -> Option<(Candidate, Payload)> {
        let m = slot.cfg.mode;
        let lines = &self.lines[..self.masked as usize];
        match &mut self.stage {
            Stage::Done => {}
            Stage::Search { start, mask } => {
                let end = slot.rows as i16
                    - 2 * (m.sync_start(m.groups()) + m.sync(0).len() + m.sync_start(0)) as i16
                    + 1
                    + m.margin();
                if *start <= end {
                    if *start == -m.margin() {
                        mask.expand(slot.cfg, lines, &self.seen);
                    }
                    View { slot, lines, mask }.search(*start, &mut self.peaks);
                    *start += 1;
                } else {
                    // Only 32 entries. Stable insertion keeps tied peaks in
                    // discovery order without a general-purpose sort frame.
                    for i in 1..PEAKS {
                        let mut j = i;
                        while j > 0 && self.peaks[j].score() > self.peaks[j - 1].score() {
                            self.peaks.swap(j, j - 1);
                            j -= 1;
                        }
                    }
                    self.index = 0;
                    self.read(None);
                }
            }
            Stage::Read { mask, verified } => {
                let Some(&peak) = self
                    .peaks
                    .get(self.index as usize)
                    .filter(|p| p.score() != 0)
                else {
                    if self.masked == 0 && self.count != 0 {
                        self.masked = self.count.min(MASKS as u8);
                        self.peaks.fill(Peak::EMPTY);
                        self.stage = Stage::Search {
                            start: -m.margin(),
                            mask: Mask::EMPTY,
                        };
                    } else {
                        self.stage = Stage::Done;
                    }
                    return None;
                };
                mask.expand(slot.cfg, lines, &self.seen);
                let view = View { slot, lines, mask };
                let fit = view.refine(peak);
                if self.retry {
                    // Replay on the prediction only if the fitted line
                    // disagrees by no more than three bins end-to-end.
                    let span = (m.sync_start(m.groups()) - m.sync_start(0)) as f32;
                    let prior = slot.cfg.prior() * span / (m.spacing_hz() * m.bin_hz());
                    if (fit.anchors[m.groups()] - fit.anchors[0] - prior).abs() > 3. {
                        self.next();
                        return None;
                    }
                }
                let mut candidate = view.candidate(&fit, self.retry);
                if let Some(bytes) = *verified {
                    let payload = Payload::from_bytes(bytes).unwrap();
                    match m {
                        Mode::Ft4 => {
                            view.refine_hz(fit.start, &mut candidate, &payload.ft4_tones())
                        }
                        Mode::Ft8 => {
                            view.refine_hz(fit.start, &mut candidate, &payload.ft8_tones())
                        }
                    }
                    let count = self.count as usize;
                    if self.masked == 0 && count < MASKS {
                        let mut anchors = fit.anchors;
                        if self.retry {
                            fit.on_prior(slot.cfg, &mut anchors);
                        }
                        self.lines[count] = Line {
                            start: fit.start,
                            bins: anchors.map(|b| (b * 2. + 0.5) as u8),
                        };
                    }
                    self.seen[count] = bytes;
                    self.count += 1;
                    if self.count as usize == PEAKS {
                        self.stage = Stage::Done;
                    } else {
                        self.next();
                    }
                    return Some((candidate, payload));
                }
                self.stage = Stage::Check {
                    decoder: Decoder::new(),
                    left: self.iterations,
                };
                if let Stage::Check { decoder, .. } = &mut self.stage {
                    decoder.load(&candidate);
                }
            }
            Stage::Check { decoder, left } => {
                use core::ops::ControlFlow::{Break, Continue};
                let n = (*left).min(4);
                match decoder.advance(m, n) {
                    Continue(()) if *left > n => *left -= n,
                    Break(Some(p)) => {
                        let bytes = p.to_bytes();
                        if self.seen[..self.count as usize].contains(&bytes) {
                            self.next();
                        } else {
                            // Recreate the candidate on the same frozen view
                            // rather than keeping 208 bytes over every yield.
                            self.read(Some(bytes));
                        }
                    }
                    _ if !self.retry && self.iterations > 0 => {
                        self.retry = true;
                        self.read(None);
                    }
                    _ => self.next(),
                }
            }
        }
        None
    }
}

impl Fit {
    fn on_prior(&self, cfg: Config, anchors: &mut [f32; 4]) -> f32 {
        let m = cfg.mode;
        let groups = m.groups();
        let gap = (m.sync(0).len() + 29) as f32;
        let slope = cfg.prior() / (m.spacing_hz() * m.bin_hz());
        let mean = self.anchors[..=groups].iter().sum::<f32>() / (groups + 1) as f32;
        for (b, a) in anchors[..=groups].iter_mut().enumerate() {
            *a = mean + (b as f32 - groups as f32 * 0.5) * gap * slope;
        }
        slope
    }
}

impl View<'_> {
    // The second pass only modifies a short-lived copy of this row.
    fn row(&self, index: usize) -> [u8; 64] {
        let m = self.slot.cfg.mode;
        let width = m.narrow_bins() / 2;
        let mut row = [0; 64];
        row[..width].copy_from_slice(&self.slot.packed[index * width..][..width]);
        for (line, path) in self.lines.iter().zip(&self.mask.paths) {
            let age = index as i16 - line.start;
            if age < 0 {
                continue;
            }
            for sym in age / 2..=(age + 1) / 2 {
                let Some(&pos) = path.get(sym as usize) else {
                    continue;
                };
                if pos == 255 {
                    continue;
                }
                // A half-symbol row contains parts of two consecutive
                // tones. Cover both, including the main lobe shoulders.
                // Do not set them to zero power: a weaker overlapping
                // signal could still be here. Code 5 is a modest +4.5 dB.
                let radius = if m == Mode::Ft8 { 3 } else { 4 };
                for k in pos.saturating_sub(radius).div_ceil(2) as usize
                    ..=((usize::from(pos) + radius as usize) / 2).min(m.narrow_bins() - 1)
                {
                    let shift = 4 * (k % 2);
                    let b = &mut row[k / 2];
                    if (*b >> shift) & 15 > 5 {
                        *b = (*b & !(15 << shift)) | (5 << shift);
                    }
                }
            }
        }
        row
    }

    // Once the word is verified, the data tones are known too. Fit their
    // frequency residuals against frame time by weighted least squares.
    // Correct only the intercept: retain the original sync-to-sync drift
    // observation and its reference time for the caller.
    fn refine_hz(&self, start: i16, c: &mut Candidate, tones: &[u8]) {
        let m = c.mode;
        let step = m.bin_hz();
        let origin = f32::from(self.slot.center) - (m.narrow_bins() / 2) as f32 * step;
        let tone_step = if self.slot.cfg.inverted {
            -m.spacing_hz()
        } else {
            m.spacing_hz()
        };
        let (mut w, mut x, mut xx, mut y, mut xy) = (0., 0., 0., 0., 0.);
        let ramp = m.sync_start(0);
        for (i, &tone) in tones.iter().enumerate().take(tones.len() - ramp).skip(ramp) {
            let at = (start + 2 * i as i16) as usize;
            if at >= usize::from(self.slot.rows) {
                continue;
            }
            let t = (i as f32 + 0.5) / m.spacing_hz();
            let expected = (c.hz - origin + t * c.drift_hz_s + f32::from(tone) * tone_step) / step;
            if expected < 0. || expected >= (m.narrow_bins() - 1) as f32 {
                continue;
            }
            let row = self.row(at);
            let lo = expected as usize;
            let k = lo + usize::from(unpack(&row, lo + 1) > unpack(&row, lo));
            if unpack(&row, k) < 3 {
                continue;
            }
            let (weight, offset) = peak_terms(&row[..m.narrow_bins() / 2], k);
            let residual = (k as f32 - expected) * weight + offset;
            w += weight;
            x += weight * t;
            xx += weight * t * t;
            y += residual;
            xy += residual * t;
        }
        let det = w * xx - x * x;
        if det > 0. {
            c.hz += step * ((xx * y - x * xy) / det).clamp(-0.75, 0.75);
        }
    }

    // Cross-correlate a whole Costas array at every possible intercept.
    // These four short rows are reused for all slopes at this start time.
    fn sync_scores(&self, start: i16, block: usize, scores: &mut [i16]) {
        let mode = self.slot.cfg.mode;
        let grid = mode.grid();
        scores.fill(0);
        for (i, &symbol) in mode.sync(block).iter().enumerate() {
            let at = (start + 2 * (mode.sync_start(block) + i) as i16) as usize;
            if at >= usize::from(self.slot.rows) {
                continue;
            }
            let row = self.row(at);
            let offset = tone(self.slot.cfg, symbol as usize) * grid;
            for (j, score) in scores.iter_mut().enumerate() {
                let k = j + offset;
                let y = i16::from(unpack(&row, k));
                let left = i16::from(unpack(&row, k.saturating_sub(grid)));
                let right = i16::from(unpack(&row, (k + grid).min(mode.narrow_bins() - 1)));
                *score += y.min(12) + (y - (left + right) / 2).clamp(-15, 18);
            }
        }
    }

    fn search(&self, start: i16, peaks: &mut [Peak; PEAKS]) {
        let m = self.slot.cfg.mode;
        let groups = m.groups();
        let span = m.sync_start(groups) - m.sync_start(0);
        let bins = m.narrow_bins() - (m.labels().len() - 1) * m.grid();
        let bin_hz = m.bin_hz();
        let prior = self.slot.cfg.prior() * span as f32 / (m.spacing_hz() * bin_hz);
        // Endpoint displacement relative to the prediction: about
        // ±3.26 Hz/s in FT8 and ±70.15 Hz/s in FT4, before band limits.
        let radius = if m == Mode::Ft8 { 6 } else { 32 };
        let center = (prior + if prior < 0. { -0.5 } else { 0.5 }) as i32;
        let mut scores = [[0i16; 128]; 4];
        // Do not trade both outer syncs for a tiny interior match. At
        // least two FT8 or three FT4 sync arrays' worth of symbols must
        // remain, even on a short capture clipped at both ends.
        let len = m.sync(0).len() as i16;
        let before = (1 - start - 2 * m.sync_start(0) as i16).max(0) / 2;
        let after =
            (start + 2 * (m.sync_start(groups) as i16 + len) - self.slot.rows as i16).max(0) / 2;
        let missing = before.min(len) + after.min(len);
        if missing > len {
            return;
        }
        let threshold = (len * (groups as i16 + 1) - missing) * 7;

        for (block, scores) in scores[..=groups].iter_mut().enumerate() {
            self.sync_scores(start, block, &mut scores[..bins]);
        }
        for delta in center - radius..=center + radius {
            // Index from the lower endpoint so both slope signs use
            // unsigned additions in the inner loop.
            let span = delta.unsigned_abs() as usize;
            let mut offsets = [0; 4];
            for (block, k) in offsets[..=groups].iter_mut().enumerate() {
                let b = if delta < 0 { groups - block } else { block };
                *k = (span * b + groups / 2) / groups;
            }
            let [a, b, c, d] = offsets;
            let penalty = ((delta as f32 - prior).abs() * bin_hz * 2.5).min(52.) as i16;
            for k in 0..bins.saturating_sub(span) {
                // The fourth row stays zero in FT8.
                let score =
                    scores[0][k + a] + scores[1][k + b] + scores[2][k + c] + scores[3][k + d]
                        - penalty;
                if score >= threshold {
                    Peak::new(score, start, k + a, k + offsets[groups]).insert(peaks);
                }
            }
        }
    }

    // Refine each sync independently, then re-read every data group
    // between its bounding syncs. No data has to be committed on the prior.
    fn refine(&self, p: Peak) -> Fit {
        let cfg = self.slot.cfg;
        let m = cfg.mode;
        let groups = m.groups();
        let grid = m.grid();
        let start = p.start();
        let mut anchors = [0.; 4];
        let mut timing = [0i32; 3];
        let mut count = 0;
        let mut first = None;
        let mut last = 0;
        for (block, anchor) in anchors[..=groups].iter_mut().enumerate() {
            let base = p.bin(block, groups);
            let mut sum = 0.;
            let mut weight = 0.;
            let before = count;
            for (i, &symbol) in m.sync(block).iter().enumerate() {
                let at = (start + 2 * (m.sync_start(block) + i) as i16) as usize;
                if at >= usize::from(self.slot.rows) {
                    continue;
                }
                count += 1;
                let row = self.row(at);
                let k = base + tone(cfg, symbol as usize) * grid;
                for (j, t) in timing.iter_mut().enumerate() {
                    let r = (at + j)
                        .saturating_sub(1)
                        .min(usize::from(self.slot.rows) - 1);
                    *t += i32::from(unpack(&self.row(r), k));
                }
                let (w, offset) = peak_terms(&row[..m.narrow_bins() / 2], k);
                sum += offset;
                weight += w;
            }
            *anchor = base as f32 + sum / weight.max(1.);
            if weight > 0. && count - before == m.sync(block).len() {
                first.get_or_insert(block);
                last = block;
            }
        }
        // A clipped outer sync can still guide demapping, but cannot be
        // used as a full-baseline observation for Doppler feedback.
        let observation = if let Some(first) = first.filter(|&first| first < last) {
            let a = m.sync_start(first);
            let b = m.sync_start(last);
            Drift::Measured {
                hz_s: (anchors[last] - anchors[first]) * m.bin_hz() * m.spacing_hz()
                    / (b - a) as f32,
                ref_ms: ((a + b + m.sync(0).len()) as u32 * m.symbol_ms() / 2) as u16,
            }
        } else {
            Drift::Predicted
        };
        let [early, on, late] = timing;
        let dt =
            (0.5 * (late - early) as f32 / (2 * on - early - late).max(1) as f32).clamp(-0.5, 0.5);
        let correction = if m == Mode::Ft4 { 21.9 } else { 26.75 };
        let snr_db = (on as f32 * 0.752575 / count as f32 - correction) as i8;
        Fit {
            anchors,
            start,
            dt,
            snr_db,
            observation,
        }
    }

    fn candidate(&self, fit: &Fit, predicted: bool) -> Candidate {
        let cfg = self.slot.cfg;
        let m = cfg.mode;
        let groups = m.groups();
        let grid = m.grid();
        let bin_hz = m.bin_hz();
        let len = m.sync(0).len();
        let gap = (len + 29) as f32;
        let span = gap * groups as f32;
        let mut anchors = fit.anchors;
        let slope = if predicted {
            fit.on_prior(cfg, &mut anchors)
        } else {
            (anchors[groups] - anchors[0]) / span
        };
        let mut soft = [0; 174];
        let blend = (fit.dt.abs() * 32.) as i32;
        let offset = if fit.dt > 0. { 1 } else { -1 };
        // FT8's retry uses log power, less sensitive to a loud neighbour.
        let log = predicted && m == Mode::Ft8;
        let shift = if log { 5 } else { 6 };
        for group in 0..groups {
            for j in 0..29 {
                let symbol = m.sync_start(group) + len + j;
                let frac = (0.5 * (len + 1) as f32 + j as f32) / gap;
                let base = anchors[group] + frac * (anchors[group + 1] - anchors[group]);
                let at = fit.start + 2 * symbol as i16;
                // Leave missing data at zero reliability. Never fold a
                // clipped window onto an unrelated row of the capture.
                if at < 0 || at >= self.slot.rows as i16 {
                    continue;
                }
                let row = self.row(at as usize);
                let other = self.row((at + offset).clamp(0, self.slot.rows as i16 - 1) as usize);
                let level = |k: usize| {
                    // Replicate the last bin for demap's interpolation tap.
                    let k = k.min(m.narrow_bins() - 1);
                    let value = |r: &[u8]| {
                        if log {
                            i32::from(unpack(r, k))
                        } else {
                            i32::from(AMP[nibble(r, k)])
                        }
                    };
                    (((32 - blend) * value(&row) + blend * value(&other)) >> shift) as i8
                };
                demap(
                    cfg,
                    base,
                    grid,
                    group * 29 + j,
                    &mut soft,
                    level,
                    m.narrow_bins() + 1,
                );
            }
        }
        let first_center = m.sync_start(0) as f32 + len as f32 * 0.5;
        let drift = if predicted {
            cfg.prior()
        } else {
            slope * bin_hz * m.spacing_hz()
        };
        let zero = anchors[0] - first_center * slope + (tone(cfg, 0) * grid) as f32;
        Candidate {
            mode: m,
            capture: cfg.capture,
            start_ms: ((f32::from(fit.start) + fit.dt) * m.symbol_ms() as f32 * 0.5) as i64 - 4,
            hz: f32::from(self.slot.center) + (zero - (m.narrow_bins() / 2) as f32) * bin_hz,
            initial_drift_hz_s: cfg.prior(),
            drift_hz_s: drift,
            drift: if predicted {
                Drift::Predicted
            } else {
                fit.observation
            },
            snr_db: fit.snr_db,
            soft,
        }
    }
}

// Mix to complex DC, decimate to 4 kHz, then resample to 1600 (FT8)
// or 4000/3 Hz (FT4). Both symbol lengths are now powers of two.
struct Channel {
    samples: usize,
    phase: u32,
    step: u32,
    integrator: [[i32; 2]; 4],
    comb: [[i32; 2]; 4],
    decimation: u8,
    pending: u8,
    lag: i8,
    delay: [Iq; 32],
    ring: [Iq; 256],
    filled: usize,
}

impl Channel {
    const fn new(cfg: Config, center: u16) -> Self {
        let decimation = match cfg.rate {
            SampleRate::Hz12000 => 3,
            SampleRate::Hz24000 => 6,
        };
        // Q32 cycles per input sample in two native-width divisions.
        let rate = 4000 * decimation as u32;
        let scaled = (center as u32) << 16;
        let step = ((scaled / rate) << 16) | (((scaled % rate) << 16) / rate);
        Self {
            samples: 0,
            phase: 0,
            step,
            integrator: [[0; 2]; 4],
            comb: [[0; 2]; 4],
            decimation,
            pending: decimation,
            lag: 0,
            delay: [[0; 2]; 32],
            ring: [[0; 2]; 256],
            filled: 0,
        }
    }

    fn feed(&mut self, mode: Mode, sample: i16) -> bool {
        let index = (self.phase >> 22) as usize;
        self.phase = self.phase.wrapping_add(self.step);
        let x = if index < 512 {
            i32::from(sample)
        } else {
            -i32::from(sample)
        };
        let mut v = ROT[index & 511].map(|c| (x * i32::from(c)) >> 15);
        // A CIC's integrators and their cancelling differences must wrap
        // in the same ring. The final gain is at most 6^4.
        for stage in &mut self.integrator {
            for k in 0..2 {
                stage[k] = stage[k].wrapping_add(v[k]);
            }
            v = *stage;
        }
        self.pending -= 1;
        if self.pending != 0 {
            return false;
        }
        self.pending = self.decimation;
        for stage in &mut self.comb {
            for k in 0..2 {
                let prev = core::mem::replace(&mut stage[k], v[k]);
                v[k] = v[k].wrapping_sub(prev);
            }
        }
        let shift = if self.decimation == 6 { 11 } else { 7 };
        self.delay.copy_within(..31, 1);
        self.delay[0] = v.map(|s| (s >> shift) as i16);
        let lag = self.lag;
        self.lag += if mode == Mode::Ft8 { 2 } else { 1 };
        if lag < 0 {
            return false;
        }
        let coeff = match mode {
            Mode::Ft8 => {
                self.lag -= 5;
                &BASE8[lag as usize * 32..]
            }
            Mode::Ft4 => {
                self.lag -= 3;
                &BASE4[..]
            }
        };
        let mut sum = [0i32; 2];
        for (iq, &tap) in self.delay.iter().zip(coeff) {
            for k in 0..2 {
                sum[k] += i32::from(iq[k]) * i32::from(tap);
            }
        }
        self.ring[self.filled] = sum.map(|s| ((s + 8192) >> 14).clamp(-32768, 32767) as i16);
        self.filled += 1;
        self.filled == if mode == Mode::Ft8 { 256 } else { 64 }
    }

    fn spectrum(&mut self, mode: Mode, out: &mut [u8], center: u16, on_row: fn(f32, f32, &[i8])) {
        let n = self.filled;
        let mut work = [[0; 2]; 256];
        let z = &mut work[..n * mode.grid()];
        let shift = usize::BITS - z.len().ilog2();
        let (window, stride): (&[i16], _) = match mode {
            Mode::Ft8 => (&WIN8, 4),
            Mode::Ft4 => (&WIN4, 8),
        };
        let mut peak = 0u16;
        for (i, sample) in self.ring[..n].iter().enumerate() {
            let w = sample.map(|x| windowed(x, window, n * stride, i * stride));
            peak |= w[0].unsigned_abs() | w[1].unsigned_abs();
            z[i.reverse_bits() >> shift] = w;
        }
        fft(z, peak.leading_zeros().saturating_sub(2), 1);
        let mut levels = [0; 128];
        normalize(&mut levels[..2 * out.len()], |i| {
            let [r, j] = z[(z.len() + i - out.len()) & (z.len() - 1)].map(i32::from);
            (r * r) as u32 + (j * j) as u32
        });
        let shown = 2 * out.len();
        let step = mode.bin_hz();
        let first = f32::from(center) - shown as f32 * step * 0.5;
        on_row(first, step, &levels[..shown]);
        for (b, &[lo, hi]) in out.iter_mut().zip(levels.as_chunks::<2>().0) {
            *b = pair(lo, hi);
        }
        self.ring.copy_within(n / 2..n, 0);
        self.filled = n / 2;
    }
}
