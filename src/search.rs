// Copyright (c) 2026 bg7nzl <bg7nzl@163.com>
use crate::{
    audio::{Audio, BINS},
    Candidate, Config, Drift, Mode, Spectrum,
};

const HISTORY: usize = 13; // 7 at half-symbol or 4 at quarter-symbol hops
const TRACKS: usize = 25;
const _: () = assert!(TRACKS <= u32::BITS as usize); // overlap mask

// Above any attainable sync score. Keep the frequency reserved through
// the trailing FT8 sync, without delaying candidate delivery.
const FT8_TAIL: i16 = i16::MAX;
const FT8_CHECK_SYMBOLS: usize = 10;
const BUSY_HOLD: u8 = 1 + 2 * FT8_CHECK_SYMBOLS as u8;

const fn quantize(x: i8) -> u8 {
    match x {
        ..=-8 => 0,
        -7..=14 => ((x + 10) / 3) as u8,
        15..=19 => 9,
        20..=25 => 10,
        26..=31 => 11,
        32..=39 => 12,
        40..=47 => 13,
        48..=58 => 14,
        _ => 15,
    }
}

// Index by the byte representation so the per-bin lookup has no range check.
static QUANTIZED: [u8; 256] = {
    let mut values = [0; 256];
    let mut i = 0;
    while i < values.len() {
        values[i] = quantize(i as i8);
        i += 1;
    }
    values
};

pub(crate) fn pair(a: i8, b: i8) -> u8 {
    QUANTIZED[a as u8 as usize] | (QUANTIZED[b as u8 as usize] << 4)
}

static LEVELS: [i8; 16] = [-9, -6, -3, 0, 3, 6, 9, 12, 15, 17, 22, 28, 35, 43, 53, 62];

#[inline(always)]
pub(crate) fn nibble(packed: &[u8], bin: usize) -> usize {
    usize::from((packed[bin / 2] >> (4 * (bin % 2))) & 15)
}

#[inline(always)]
pub(crate) fn unpack(packed: &[u8], bin: usize) -> i8 {
    LEVELS[nibble(packed, bin)]
}

// Handle unpaired endpoints once. The inner loop reads one packed byte
// for two adjacent bins with constant shifts and no per-bin index check.
fn accumulate(packed: &[u8], first: usize, mut dst: &mut [i16]) {
    let mut start = first;
    if start & 1 != 0 && !dst.is_empty() {
        dst[0] += i16::from(unpack(packed, start));
        dst = &mut dst[1..];
        start += 1;
    }
    let (pairs, tail) = dst.as_chunks_mut::<2>();
    for (out, &byte) in pairs.iter_mut().zip(&packed[start / 2..]) {
        out[0] += i16::from(LEVELS[(byte & 15) as usize]);
        out[1] += i16::from(LEVELS[(byte >> 4) as usize]);
    }
    if let [last] = tail {
        *last += i16::from(unpack(packed, start + 2 * pairs.len()));
    }
}

const HISTORY_BYTES: usize = BINS / 2 * HISTORY;

struct History {
    packed: [u8; HISTORY_BYTES],
    head: u8,
    busy_rows: u8,
    busy_hops: u8,
}

#[derive(Clone, Copy)]
struct Peak {
    score: i32,
    base: f32,
    level: i32,
}

impl History {
    const fn new() -> Self {
        Self {
            packed: [0; HISTORY_BYTES],
            head: 0,
            busy_rows: 0,
            busy_hops: 0,
        }
    }

    fn crowded(&self) -> bool {
        self.busy_hops == BUSY_HOLD
    }

    fn recently_crowded(&self) -> bool {
        self.busy_hops != 0
    }

    // Ring positions are independent of the 64-bit capture clock. FT4 needs
    // up to 14 hops of lookback for the early timing, FT8 only 12.
    fn depth(mode: Mode) -> usize {
        match mode {
            Mode::Ft4 => HISTORY_BYTES / (Mode::Ft4.bins() / 2),
            Mode::Ft8 => HISTORY_BYTES / (Mode::Ft8.bins() / 2),
        }
    }

    #[inline(always)]
    fn row(&self, mode: Mode, back: usize) -> &[u8] {
        let head = usize::from(self.head);
        let index = if head < back {
            head + Self::depth(mode) - back
        } else {
            head - back
        };
        let width = mode.bins() / 2;
        let start = index * width;
        &self.packed[start..start + width]
    }

    fn insert(&mut self, mode: Mode, spectrum: &[i8]) {
        let width = spectrum.len() / 2;
        self.head += 1;
        if usize::from(self.head) == Self::depth(mode) {
            self.head = 0;
        }
        let start = usize::from(self.head) * width;
        // Count occupied 75 Hz bands rather than bins: a single loud
        // station can light up several adjacent bins. Require six bands
        // ~12 dB above the floor in at least four of the last eight hops.
        if mode == Mode::Ft8 {
            let busy = spectrum
                .as_chunks::<12>()
                .0
                .iter()
                .filter(|band| band.iter().any(|&v| v >= 16))
                .nth(5)
                .is_some();
            self.busy_rows = (self.busy_rows << 1) | u8::from(busy);
            // Remember occupancy for the data check even if all stations
            // stop together. New syncs use only current occupancy.
            self.busy_hops = if self.busy_rows.count_ones() >= 4 {
                BUSY_HOLD
            } else {
                self.busy_hops.saturating_sub(1)
            };
        }
        for (packed, bins) in self.packed[start..start + width]
            .iter_mut()
            .zip(spectrum.as_chunks::<2>().0)
        {
            *packed = pair(bins[0], bins[1]);
        }
    }

    // Sum just the expected sync tones across all intercepts. Only survivors
    // pay for competing tones, peak interpolation and adjacent timings.
    fn prefilter(&self, delay: usize, cfg: Config, slope: f32, sums: &mut [i16]) {
        sums.fill(0);
        let mode = cfg.mode;
        let pattern = mode.sync(0);
        let line = mode.bins() / 2;
        for (i, &symbol) in pattern.iter().enumerate() {
            let age = mode.hops() * (pattern.len() - 1 - i);
            let row = self.row(mode, delay + age);
            let drift = i as f32 * slope * mode.grid() as f32;
            // Round signed drift to nearest bin, ties toward higher frequency.
            // The middle of the passband stays positive at all allowed slopes.
            let center = line as i32;
            let shift = (tone(cfg, symbol as usize) * mode.grid()) as i32
                + (center as f32 + drift + 0.5) as i32
                - center;
            let src = shift.max(0) as usize;
            let dst = (-shift).max(0) as usize;
            let end = sums.len() - src;
            accumulate(row, src, &mut sums[dst..end]);
        }
    }

    /// Intercept at the first sync symbol in tone spacings, not FFT bins.
    fn measure(&self, delay: usize, cfg: Config, block: usize, base: f32, slope: f32) -> Peak {
        let pattern = cfg.mode.sync(block);
        let scale = cfg.mode.grid();
        let width = cfg.mode.labels().len() * scale;
        // On retune, prevent a louder neighbor from outweighing the pattern.
        let cap = if cfg.mode == Mode::Ft4 && block > 0 {
            16
        } else {
            30
        };
        let mut score = 0;
        let mut level = 0;
        let mut correction = 0.0;
        let mut weight = 0.0;
        for (i, &symbol) in pattern.iter().enumerate() {
            let age = cfg.mode.hops() * (pattern.len() - 1 - i);
            let row = self.row(cfg.mode, delay + age);
            let f = (base + slope * i as f32) * scale as f32;
            let start = (f + 0.5) as usize;
            if start < scale || start >= cfg.mode.bins() - width {
                return Peak {
                    score: -1000,
                    level: 0,
                    base,
                };
            }
            let k = start + tone(cfg, symbol as usize) * scale;
            let y = i32::from(unpack(row, k));
            level += y;
            score += if self.crowded() {
                // A loud station raises the whole channel. Score the Costas
                // peak against competitors, not the absolute power. A tone
                // between bins can also light up its immediate neighbour.
                let mut adjacent = -9;
                let mut distant = -9;
                for j in start..start + width {
                    match j.abs_diff(k) {
                        0 => {}
                        1 => adjacent = adjacent.max(i32::from(unpack(row, j))),
                        _ => distant = distant.max(i32::from(unpack(row, j))),
                    }
                }
                let rival = adjacent.max(distant);
                (y - rival).clamp(-8, 12) + (y - distant).clamp(-6, 14) + 4
            } else {
                let mut rival = -9;
                for j in (start..start + width).step_by(scale) {
                    if j != k {
                        rival = rival.max(i32::from(unpack(row, j)));
                    }
                }
                y.min(cap) + (y - rival).clamp(-20, 14)
            };
            // Fit a parabola to the log peak, excluding non-maximal samples.
            let a = y - i32::from(unpack(row, k - scale));
            let b = y - i32::from(unpack(row, k + scale));
            if a >= 0 && b >= 0 && a + b > 0 {
                let w = (a + b).min(16) as f32;
                let delta = 0.5 * scale as f32 * (a - b) as f32 / (a + b) as f32;
                correction += w * (start as f32 - f + delta);
                weight += w;
            }
        }
        Peak {
            score,
            level: level / pattern.len() as i32,
            base: base + correction / (scale as f32 * weight.max(1.0)),
        }
    }
}

pub(crate) fn tone(cfg: Config, j: usize) -> usize {
    if cfg.inverted {
        cfg.mode.labels().len() - 1 - j
    } else {
        j
    }
}

#[derive(Clone, Copy)]
struct Track {
    // End of first sync block, in analysis hops.
    epoch: u64,
    contrast: i32,
    rank: i16,  // zero is free; FT8_TAIL reserves a completed track
    level: i8,  // mean log power at first sync, relative to the noise floor
    base: f32,  // tone spacings from the low edge at first sync
    slope: f32, // tone spacings per symbol
    lock_base: f32,
    initial: f32,
    sync_slope: f32, // secant through the first and last accepted sync centres
    sync_span: u8,   // baseline in symbols; zero means no observation
    retry: [i8; 2],
    restore_contrast: i32,
    bits: [i8; 174],
}

// At 60 Hz/s prior error the offset grows from 0.55 to 4.42 tones
// across the first FT4 data group. Spend more of the fixed 174-byte
// workspace on late symbols, where the drift uncertainty is largest.
fn strip(i: usize) -> (usize, usize) {
    match i {
        0..=7 => (i * 4, 4),
        8..=14 => (32 + (i - 8) * 5, 5),
        15..=21 => (67 + (i - 15) * 7, 7),
        _ => (116 + (i - 22) * 8, 8),
    }
}

// Pick the nearest half-tone grid, then retain one value per tone.
fn strip_left(f: f32, bytes: usize) -> i32 {
    (f * 2.0 + 0.5) as i32 - 2 * (bytes as i32 - 2)
}

impl Track {
    const EMPTY: Self = Self {
        epoch: 0,
        contrast: 0,
        rank: 0,
        level: 0,
        base: 0.0,
        slope: 0.0,
        lock_base: 0.0,
        initial: 0.0,
        sync_slope: 0.0,
        sync_span: 0,
        retry: [0; 2],
        restore_contrast: 0,
        bits: [0; 174],
    };

    // Only data and the end of each internal sync block need track work.
    fn advance(&mut self, tick: u64, cfg: Config, history: &History, row: &[i8]) -> bool {
        let elapsed = tick - self.epoch;
        if !(elapsed as usize).is_multiple_of(cfg.mode.hops()) {
            return false;
        }
        let age = elapsed as usize / cfg.mode.hops();
        let sync = cfg.mode.sync(0).len();
        let span = sync + 29;
        let block = age / span;
        let pos = age % span;
        if pos == 0 {
            self.refine(cfg, history, block, age as f32);
            if cfg.mode == Mode::Ft4 && block == 1 {
                self.replay(cfg);
            }
        } else if pos <= 29 {
            let index = block * 29 + pos - 1;
            let f = self.base + (age + sync - 1) as f32 * self.slope;
            if cfg.mode == Mode::Ft4 && block == 0 {
                let (start, bytes) = strip(index);
                let left = strip_left(f, bytes);
                for j in 0..bytes {
                    let k = left + 4 * j as i32;
                    let get = |i: i32| row.get(i as usize).copied().unwrap_or(-9);
                    self.bits[start + j] = pair(get(k), get(k + 2)) as i8;
                }
            } else {
                self.contrast += demap(
                    cfg,
                    f * cfg.mode.grid() as f32,
                    cfg.mode.grid(),
                    index,
                    &mut self.bits,
                    |k| row[k],
                    row.len(),
                );
            }
            if cfg.mode == Mode::Ft8 && index + 1 == FT8_CHECK_SYMBOLS && history.recently_crowded()
            {
                self.check_ft8_data();
            }
            return (index + 1) * cfg.mode.bits_per_symbol() == self.bits.len();
        }
        false
    }

    // The trailing Costas sequence looks just like a new frame. Before the
    // next slot can arrive, demote tracks with little evidence of data.
    // The least certain bit measures the gap between the top two tones.
    fn check_ft8_data(&mut self) {
        let mut margin = 0;
        for &[a, b, c] in self.bits[..3 * FT8_CHECK_SYMBOLS].as_chunks::<3>().0 {
            margin += i16::from(a.abs().min(b.abs()).min(c.abs()));
        }
        let excess = margin / FT8_CHECK_SYMBOLS as i16 - 16;
        if excess < 0 {
            self.rank /= 4;
        } else {
            self.rank += 2 * excess.min(12);
        }
    }

    fn refine(&mut self, cfg: Config, history: &History, block: usize, distance: f32) {
        let ft4 = cfg.mode == Mode::Ft4;
        let sync = cfg.mode.sync(block).len();
        let threshold = 3 * sync as i32;
        let evaluate = |at, slope| {
            let mut peak = history.measure(0, cfg, block, at, slope);
            if ft4 {
                // Discount jumps to a different station. Allow ~4 dB of fading.
                peak.score -= 2 * ((peak.level - i32::from(self.level)).abs() - 5).max(0);
            }
            peak
        };
        let sampled = (self.base, self.slope);
        let predicted = self.base + distance * self.slope;
        let mut best = evaluate(predicted, self.slope);
        let mut best_slope = self.slope;
        let changed = self.slope != self.initial;
        if ft4 && block == 2 && changed {
            // The original line may now be far outside the local search.
            let prior = evaluate(self.lock_base + distance * self.initial, self.initial);
            if prior.score > best.score {
                self.restore(sampled);
                if prior.score > threshold {
                    self.rank += 2 * prior.score as i16;
                }
                return;
            }
        }
        // At 60 Hz/s error the second FT4 sync is displaced by 4.56 tones.
        let scale = cfg.mode.grid() as i32;
        let bin_step = cfg.mode.bin_step();
        let radius = if ft4 && block == 1 { 5 * scale } else { scale };
        let mut shifted = false;
        for offset in -radius..=radius {
            if offset == 0 {
                continue;
            }
            let test = predicted + offset as f32 * bin_step;
            let trial = (test - self.base) / distance;
            let mut peak = evaluate(test, trial);
            // Require a strict win over the unpenalized prediction.
            peak.score -= 6 + 3 * offset.abs() / scale;
            if peak.score > best.score {
                best = peak;
                best_slope = trial;
                shifted = true;
            }
        }
        if best.score <= threshold {
            return;
        }
        self.rank += best.score as i16 * 2;
        let residual = best.base - predicted;
        if ft4 && block == 2 && shifted {
            // A resolved displacement at sync 3 measures the more recent
            // segment. Pivot about the centre of sync 2, keeping the
            // original frequency lock for reporting the frame start.
            let interval = distance * 0.5;
            let delta = residual / interval;
            self.slope += delta;
            self.base -= (interval + 1.5) * delta;
        } else if ft4 && !changed && !shifted {
            // Keep the predicted slope. Apply the sub-bin correction at the
            // next data group's midpoint (18 symbols after sync start) as
            // a frequency offset, not as a new drift observation.
            self.base += residual * (0.4 + 0.25 * (distance + 18.0) / distance);
        } else if residual.abs() < 0.45 {
            self.base += residual * 0.4;
            self.slope += residual * 0.25 / distance;
        } else {
            self.slope += residual / distance;
            self.base -= (sync - 1) as f32 * 0.5 * residual / distance;
        }
        if ft4 && changed && self.slope == self.initial {
            self.restore(sampled);
        } else if self.slope != self.initial {
            // measure() returns an intercept at the first sync symbol.
            // Compare the centres using the slopes used to sample each
            // peak, before any gain, offset or pivot in the tracking loop.
            let half = (sync - 1) as f32 * 0.5;
            self.sync_slope =
                (best.base - self.lock_base + half * (best_slope - self.initial)) / distance;
            self.sync_span = distance as u8;
        }
    }

    fn restore(&mut self, (base, slope): (f32, f32)) {
        // Group 2 cannot be replayed. Compare the line actually sampled
        // with the recovered line at each symbol, in tone spacings.
        let offset = base - self.lock_base;
        let rate = slope - self.initial;
        // Symbols 38..66 relative to sync 1's first symbol (1). Keep the
        // original soft bits: a real drift reversal can follow both lines.
        self.retry = [37., 65.].map(|t| ((offset + t * rate) * 64.) as i8);
        self.base = self.lock_base;
        self.slope = self.initial;
        self.sync_span = 0;
        self.sync_slope = 0.0;
        self.bits.copy_within(116..174, 0);
        self.contrast += self.restore_contrast;
    }

    // The later timing has only 57 complete data symbols. Combine those
    // when normalized correlation 2<a,b>/(|a|²+|b|²) exceeds 0.4, leaving
    // the last symbol from the completed track and adding no latency.
    fn combine_ft8(&mut self, soft: &mut [i8; 174]) {
        let common = 57 * 3;
        let mut energy = 0;
        let mut dot = 0;
        for (&a, &b) in soft[..common].iter().zip(&self.bits) {
            let (a, b) = (i32::from(a), i32::from(b));
            energy += a * a + b * b;
            dot += a * b;
        }
        if dot * 5 > energy {
            for (a, &b) in soft[..common].iter_mut().zip(&self.bits) {
                *a = ((i16::from(*a) + i16::from(b)) / 2) as i8;
            }
            self.rank = 0;
        }
    }

    fn replay(&mut self, cfg: Config) {
        let mut backup = [0; 58];
        let mut prior_contrast = 0;
        // Each strip begins beyond the soft bits already written. Copy it
        // before demapping so even the first in-place write is safe.
        for i in 0..29 {
            let (start, bytes) = strip(i);
            let mut strip = [0; 8];
            for (dst, &src) in strip.iter_mut().zip(&self.bits[start..start + bytes]) {
                *dst = src as u8;
            }
            let t = (4 + i) as f32;
            let prior = self.lock_base + t * self.initial;
            let left = strip_left(prior, bytes) as f32 * 0.5;
            let read = |at: f32, dst: &mut [i8]| {
                demap(cfg, at - left, 1, i, dst, |k| unpack(&strip, k), bytes * 2)
            };
            self.contrast += read(self.base + t * self.slope, &mut self.bits);
            if self.slope != self.initial {
                prior_contrast += read(prior, &mut backup);
            }
        }
        if self.slope != self.initial {
            // Only now is the last strip consumed. Group 3 is free until sync 3.
            self.bits[116..].copy_from_slice(&backup);
            self.restore_contrast = prior_contrast - self.contrast;
        }
    }
}

fn tones_per_symbol(cfg: Config) -> f32 {
    cfg.prior() / (cfg.mode.spacing_hz() * cfg.mode.spacing_hz())
}

#[inline(always)]
fn reliability(diff: i32) -> i8 {
    // Bias negative differences before shifting to truncate toward zero.
    ((diff + ((diff >> 31) & 3)) >> 2).clamp(-100, 100) as i8
}

pub(crate) fn demap(
    cfg: Config,
    at: f32,
    scale: usize,
    symbol: usize,
    output: &mut [i8],
    sample: impl Fn(usize) -> i8,
    len: usize,
) -> i32 {
    let labels = cfg.mode.labels();
    let n = cfg.mode.bits_per_symbol();
    let dst = &mut output[symbol * n..][..n];
    if at < 0.0 || at as usize + (labels.len() - 1) * scale + 1 >= len {
        dst.fill(0);
        return 0;
    }
    let frac = ((at - at as usize as f32) * 16.0) as i32;
    let mut metrics = [[i32::MIN; 2]; 3];
    for (j, &label) in labels.iter().enumerate() {
        let k = at as usize + scale * tone(cfg, j);
        let value = (16 - frac) * i32::from(sample(k)) + frac * i32::from(sample(k + 1));
        for (bit, m) in metrics[..n].iter_mut().enumerate() {
            let b = (label as usize >> (n - 1 - bit)) & 1;
            m[b] = m[b].max(value);
        }
    }
    for (d, [zero, one]) in dst.iter_mut().zip(metrics) {
        *d = reliability(zero - one);
    }
    metrics[0][0].max(metrics[0][1])
}

// Log power in 1/64 octaves. Use nominal Tukey noise bandwidths
// (11/9 tones for FT8, ~1.12 for FT4) and the 1.6 dB median correction.
// FT4's optional Hann window makes this estimate about 1 dB conservative.
fn estimate_snr(mode: Mode, contrast: i32) -> i8 {
    let (count, correction) = match mode {
        Mode::Ft8 => (58, 26.75),
        Mode::Ft4 => (87, 21.9),
    };
    (contrast as f32 * 3.0103 / (64 * count) as f32 - correction) as i8
}

/// Fixed-capacity, continuous stream. Construct statically on small targets.
pub struct Receiver {
    config: Config,
    audio: Audio,
    history: History,
    tracks: [Track; TRACKS],
    row: [i8; BINS],
    hops: u64,
}

impl Receiver {
    pub const fn new(config: Config) -> Self {
        Self {
            config,
            audio: Audio::new(),
            history: History::new(),
            tracks: [Track::EMPTY; TRACKS],
            row: [0; BINS],
            hops: 0,
        }
    }

    /// Discard partial frames without constructing another receiver.
    pub fn reset(&mut self, config: Config) {
        self.config = config;
        self.hops = 0;
        self.history.head = 0;
        self.history.busy_rows = 0;
        self.history.busy_hops = 0;
        self.audio.reset();
        for t in &mut self.tracks {
            t.rank = 0;
        }
    }

    /// Feed a complete, arbitrarily sized chunk. The callback is synchronous;
    /// copy candidates to a queue before returning if decoding elsewhere.
    pub fn push(&mut self, pcm: &[i16], emit: impl FnMut(Candidate)) {
        self.push_with_spectrum(pcm, emit, |_| {});
    }

    /// Like [`Self::push`], also reporting each newly completed FFT row
    /// before its candidates. A chunk may yield zero, one or many rows.
    pub fn push_with_spectrum(
        &mut self,
        pcm: &[i16],
        mut emit: impl FnMut(Candidate),
        mut spectrum: impl FnMut(Spectrum<'_>),
    ) {
        let mode = self.config.mode;
        for &sample in pcm {
            if self.audio.feed(self.config, sample, &mut self.row) {
                let step_hz = mode.spacing_hz() * mode.bin_step();
                spectrum(Spectrum {
                    mode,
                    capture: self.config.capture,
                    center_ms: mode.window_start_ms(self.hops as i64)
                        + i64::from(mode.symbol_ms() / 2),
                    first_hz: mode.first_bin() as f32 * step_hz,
                    step_hz,
                    levels: &self.row[..mode.bins()],
                });
                self.scan(&mut emit);
                self.hops += 1;
            }
        }
    }

    fn scan(&mut self, emit: &mut impl FnMut(Candidate)) {
        let cfg = self.config;
        let mode = cfg.mode;
        let tick = self.hops;
        let sync = mode.sync(0).len();
        let row = &self.row[..mode.bins()];
        self.history.insert(mode, row);
        let crowded = self.history.crowded();
        // Both patterns cover 12 hops. FT4 waits one more hop to score
        // the adjacent timings; its narrower rows leave 19 slots in history.
        let delay = usize::from(mode == Mode::Ft4);
        let span = (mode.hops() * (sync - 1)) as u64;
        if tick < span + delay as u64 {
            return;
        }
        for i in 0..TRACKS {
            let t = &mut self.tracks[i];
            if t.rank == FT8_TAIL {
                // The final Costas block ends 72 symbols after the first.
                // Cover the adjacent half-symbol timing as well.
                if tick - t.epoch >= 2 * (72 + 1) {
                    t.rank = 0;
                }
                continue;
            }
            if t.rank == 0 || !t.advance(tick, cfg, &self.history, row) {
                continue;
            }
            let rank = core::mem::take(&mut t.rank);
            // A busy FT8 passband biases the row floor upward. Require a
            // higher track score in place of the two-octave power cut.
            let min_rank = if mode == Mode::Ft4 || crowded {
                150
            } else {
                100
            };
            let symbols = t.bits.len() / mode.bits_per_symbol();
            if rank < min_rank || (!crowded && t.contrast < symbols as i32 * 16 * 8) {
                continue;
            }
            let ramp = usize::from(mode == Mode::Ft4);
            let start = t.epoch as i64 - (mode.hops() * (sync - 1 + ramp)) as i64;
            let spacing = mode.spacing_hz();
            let origin = mode.first_bin() as f32 * mode.bin_step();
            // Correct the first sync's measured midpoint for the ramp and
            // half the sync span, rather than extrapolating across the frame.
            let start_tone = if mode == Mode::Ft4 {
                t.lock_base + 1.5 * t.initial - 2.5 * t.slope
            } else {
                t.base
            };
            let mut candidate = Candidate {
                mode,
                capture: cfg.capture,
                start_ms: mode.window_start_ms(start),
                hz: (origin + start_tone + tone(cfg, 0) as f32) * spacing,
                initial_drift_hz_s: cfg.prior(),
                drift_hz_s: if t.slope == t.initial {
                    cfg.prior()
                } else {
                    t.slope * spacing * spacing
                },
                drift: if t.retry != [0; 2] {
                    Drift::Reverted { offsets: t.retry }
                } else if t.sync_span != 0 {
                    // Secant of a quadratic = instantaneous rate at midpoint.
                    let twice = 2 * ramp + sync + usize::from(t.sync_span);
                    Drift::Measured {
                        hz_s: t.sync_slope * spacing * spacing,
                        ref_ms: twice as u16 * (mode.symbol_ms() / 2) as u16,
                    }
                } else {
                    Drift::Predicted
                },
                snr_db: estimate_snr(mode, t.contrast),
                soft: t.bits,
            };
            if mode == Mode::Ft8 {
                if self.history.recently_crowded() {
                    t.rank = FT8_TAIL;
                }
                let (epoch, base) = (t.epoch, t.base);
                if let Some(other) = self
                    .tracks
                    .iter_mut()
                    .find(|s| s.rank > 0 && s.epoch == epoch + 1 && (s.base - base).abs() < 0.55)
                {
                    other.combine_ft8(&mut candidate.soft);
                }
            }
            emit(candidate);
        }

        let slope = tones_per_symbol(cfg);
        let (min_power, threshold) = match mode {
            Mode::Ft4 => (6, 37),
            Mode::Ft8 => (4, 43),
        };
        let epoch = tick - delay as u64;
        let strengths = &mut self.audio.scratch()[..row.len()];
        self.history.prefilter(delay, cfg, slope, strengths);
        let end = row.len() - mode.labels().len() * mode.grid();
        for (bin, &power) in strengths[..end].iter().enumerate().skip(mode.grid()) {
            if power < min_power * sync as i16 {
                continue;
            }
            let base = bin as f32 * mode.bin_step();
            let mut p = self.history.measure(delay, cfg, 0, base, slope);
            if p.score < threshold {
                continue;
            }
            if mode == Mode::Ft4 && epoch > span {
                let left = self.history.measure(2, cfg, 0, base, slope);
                let right = self.history.measure(0, cfg, 0, base, slope);
                p.score = (left.score + 2 * p.score + right.score) / 4;
                if p.score < threshold {
                    continue;
                }
            }
            admit(&mut self.tracks, mode, epoch, p, slope, crowded);
        }
    }
}

fn admit(tracks: &mut [Track; TRACKS], mode: Mode, epoch: u64, p: Peak, slope: f32, crowded: bool) {
    let mut victim = 0;
    let mut overlaps = 0u32;
    for (i, t) in tracks.iter().enumerate() {
        if t.rank < tracks[victim].rank {
            victim = i;
        }
        if t.rank == 0 {
            continue;
        }
        let age = epoch - t.epoch;
        let separation = (p.base - t.base).abs();
        if crowded || t.rank == FT8_TAIL {
            // Suppress repeated locks on the same station, including its
            // middle sync. Compare at the incoming peak's epoch.
            // Even with the tail guard, the age is below 146 hops.
            let predicted = t.base + age as u32 as f32 * 0.5 * t.slope;
            if (p.base - predicted).abs() >= 3.0 {
                continue;
            }
        } else if age > mode.hops() as u64 || separation >= 1.6 {
            continue;
        }
        // A weak FT8 sync can straddle two half-symbol windows. Keep the
        // second timing for diversity, but not at the expense of strong peaks.
        let diversity_limit = if crowded { 100 } else { 140 };
        if mode == Mode::Ft8
            && age == 1
            && (!crowded || separation < 0.6)
            && p.score.max(i32::from(t.rank)) < diversity_limit
        {
            continue;
        }
        let margin = if crowded && age > 2 { 32 } else { 0 };
        if i32::from(t.rank) + margin >= p.score {
            return;
        }
        overlaps |= 1 << i;
    }
    // Only evict overlaps once the new peak has beaten *all* of them.
    while overlaps != 0 {
        victim = overlaps.trailing_zeros() as usize;
        tracks[victim].rank = 0;
        overlaps &= overlaps - 1;
    }
    let slot = &mut tracks[victim];
    if p.score > i32::from(slot.rank) {
        slot.epoch = epoch;
        slot.contrast = 0;
        slot.rank = p.score as i16;
        slot.level = p.level as i8;
        slot.base = p.base;
        slot.slope = slope;
        slot.lock_base = p.base;
        slot.initial = slope;
        slot.sync_slope = 0.0;
        slot.sync_span = 0;
        slot.retry = [0; 2];
        slot.restore_contrast = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SampleRate;

    const CFG: Config = Config::new(Mode::Ft4, SampleRate::Hz12000);

    #[test]
    fn soft_bits_keep_signed_rounding_and_saturation() {
        for diff in -16 * 255..=16 * 255 {
            assert_eq!(reliability(diff), (diff / 4).clamp(-100, 100) as i8);
        }
    }

    #[test]
    fn packed_sums_match_scalar_at_both_alignments() {
        let bytes = core::array::from_fn::<_, 256, _>(|i| i as u8);
        for first in 0..=3 {
            for len in 0..=512 - first {
                let mut sums = [-8; 512];
                accumulate(&bytes, first, &mut sums[..len]);
                for (i, &v) in sums[..len].iter().enumerate() {
                    assert_eq!(v, -8 + i16::from(unpack(&bytes, first + i)));
                }
            }
        }
    }

    #[test]
    fn history_wrap_preserves_every_available_delay() {
        for mode in [Mode::Ft4, Mode::Ft8] {
            let mut history = History::new();
            let depth = HISTORY_BYTES / (mode.bins() / 2);
            for tick in 0..depth * 3 {
                let mut row = [0; BINS];
                row[..mode.bins()].fill(tick as i8);
                history.insert(mode, &row[..mode.bins()]);
                for back in 0..depth.min(tick + 1) {
                    let expected = quantize((tick - back) as i8) * 0x11;
                    assert!(history.row(mode, back).iter().all(|&v| v == expected));
                }
            }
        }
    }

    #[test]
    fn crowded_ft8_requires_persistent_distributed_energy() {
        let ft8 = Config::new(Mode::Ft8, SampleRate::Hz12000);
        let mut rx = Receiver::new(ft8);
        let mut row = [0; BINS];
        row[..24].fill(32);
        for _ in 0..8 {
            rx.history.insert(Mode::Ft8, &row);
        }
        assert!(!rx.history.crowded());
        for band in 2..6 {
            row[band * 12] = 16;
        }
        for i in 1..=4 {
            rx.history.insert(Mode::Ft8, &row);
            assert_eq!(rx.history.crowded(), i == 4);
        }
        for _ in 0..20 {
            rx.history.insert(Mode::Ft8, &[0; BINS]);
        }
        assert!(!rx.history.crowded());
        assert!(rx.history.recently_crowded());
        rx.reset(CFG);
        rx.history.insert(Mode::Ft4, &row[..288]);
        assert!(!rx.history.recently_crowded());
        assert!(!rx.history.crowded());
        rx.reset(ft8);
        rx.history.insert(Mode::Ft8, &row);
        assert!(!rx.history.crowded());
    }

    #[test]
    fn ft8_tail_guard_expires_before_the_next_slot() {
        let mut rx = Receiver::new(Config::new(Mode::Ft8, SampleRate::Hz12000));
        rx.tracks[0] = Track {
            rank: FT8_TAIL,
            epoch: 12,
            base: 50.,
            ..Track::EMPTY
        };
        let tail = Peak {
            score: 200,
            base: 50.,
            level: 25,
        };
        admit(&mut rx.tracks, Mode::Ft8, 156, tail, 0., false);
        assert_eq!(rx.tracks[1].rank, 0);
        rx.hops = 157;
        rx.scan(&mut |_| panic!("duplicate candidate"));
        assert_eq!(rx.tracks[0].rank, FT8_TAIL);
        rx.hops += 1;
        rx.scan(&mut |_| panic!("duplicate candidate"));
        assert_eq!(rx.tracks[0].rank, 0);
    }

    #[test]
    fn crowded_ft8_distinguishes_data_from_another_sync() {
        let mut tracks = [Track::EMPTY; TRACKS];
        let peak = Peak {
            score: 90,
            base: 100.,
            level: 20,
        };
        admit(&mut tracks, Mode::Ft8, 12, peak, 0.125, true);
        tracks[0].bits[..30].fill(24);
        tracks[0].check_ft8_data();
        // Five tones of movement in 40 symbols: compare at the new epoch.
        let repeat = Peak {
            score: 120,
            base: 105.,
            ..peak
        };
        admit(&mut tracks, Mode::Ft8, 92, repeat, 0.125, true);
        assert_eq!(tracks[0].epoch, 12);
        assert_eq!(tracks[1].rank, 0);

        // A large margin on two bits does not resolve a tie on the third.
        let mut ghost = [Track::EMPTY; TRACKS];
        admit(&mut ghost, Mode::Ft8, 12, peak, 0.125, true);
        for bits in ghost[0].bits[..30].as_chunks_mut::<3>().0 {
            *bits = [-80, 0, 80];
        }
        ghost[0].check_ft8_data();
        admit(&mut ghost, Mode::Ft8, 92, repeat, 0.125, true);
        assert_eq!(ghost[0].epoch, 92);
        assert_eq!(ghost[1].rank, 0);
    }

    fn sync(block: usize, offset_bins: usize, predicted: i8, shifted: i8) -> History {
        let mut h = History::new();
        for i in 0..=12 {
            let mut row = [-9; 288];
            if i % 4 == 0 {
                let k = 100 + 2 * Mode::Ft4.sync(block)[i / 4] as usize;
                row[k] = predicted;
                row[k + offset_bins] = shifted;
            }
            h.insert(Mode::Ft4, &row);
        }
        h
    }

    fn track() -> Track {
        let mut t = Track {
            base: 50.0,
            lock_base: 50.0,
            level: 15,
            ..Track::EMPTY
        };
        let mut row = [-9; 288];
        row[100] = 20;
        let empty = History::new();
        for i in 1..=29 {
            t.advance(4 * i, CFG, &empty, &row);
        }
        t
    }

    #[test]
    fn marginal_sync_win_keeps_prediction() {
        // Four tones gain 3 points each, below the 18-point jump penalty.
        let mut t = track();
        t.refine(CFG, &sync(1, 8, 12, 15), 1, 33.);
        assert_eq!(t.slope, t.initial);
    }

    #[test]
    fn late_offset_pivots_about_second_sync() {
        let mut t = track();
        t.refine(CFG, &sync(1, 8, 15, -9), 1, 33.);
        t.replay(CFG);
        t.refine(CFG, &sync(2, 1, -9, 15), 2, 66.);
        assert!((t.base + 34.5 * t.slope - 50.).abs() < 0.001);
        assert!((33. * t.slope - 0.5).abs() < 0.02);
        assert_eq!(t.sync_span, 66);
        assert!((66. * t.sync_slope - 0.5).abs() < 0.03);
    }

    #[test]
    fn third_sync_restores_group_one_and_marks_group_two_for_retry() {
        let mut t = track();
        let mut reference = t;
        reference.replay(CFG);
        t.refine(CFG, &sync(1, 8, -9, 15), 1, 33.);
        assert_ne!(t.slope, t.initial);
        assert_eq!(t.sync_span, 33);
        t.replay(CFG);
        assert_ne!(t.bits[..58], reference.bits[..58]);
        assert_ne!(t.contrast, reference.contrast);
        t.bits[58..116].fill(7);
        t.contrast += 123;
        let mut confirmed = t;
        confirmed.refine(CFG, &sync(2, 16, -9, 15), 2, 66.);
        assert_ne!(confirmed.slope, t.initial);
        assert_eq!(confirmed.bits, t.bits);
        t.refine(CFG, &sync(2, 16, 15, -9), 2, 66.);
        assert_eq!(t.slope, t.initial);
        assert_eq!(t.base, t.lock_base);
        assert_eq!(t.bits[..58], reference.bits[..58]);
        assert_eq!(t.sync_span, 0);
        assert_eq!(t.bits[58..116], [7; 58]);
        assert_eq!(t.retry, [127; 2]);
        assert_eq!(t.contrast, reference.contrast + 123);
    }
}
