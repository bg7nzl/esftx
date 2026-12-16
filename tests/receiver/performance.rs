// Copyright (c) 2026 bg7nzl <bg7nzl@163.com>
//! Offline, deterministic characterization. See PERFORMANCE.md for units.
use super::*;
use std::fmt::Write;

const SAMPLES_MS: usize = 24;
const GUARD_MS: usize = 4000;

fn slot(mode: Mode) -> usize {
    SAMPLES_MS * if mode == Mode::Ft4 { 7500 } else { 15000 }
}

fn noise_for(seed: u64, len: usize) -> Vec<f64> {
    doppler::gaussian(seed.wrapping_mul(0x9e3779b97f4a7c15), len)
}

fn mix(signal: &[i16], noise: &[f64], snr: i32) -> Vec<i16> {
    // A 1400-peak sinusoid, white noise over 12 kHz, SNR in 2500 Hz.
    // Scale the complete mixture equally, including any strong neighbor.
    assert_eq!(signal.len(), noise.len());
    let sigma = 1400.0 * 2.4_f64.sqrt() * 10f64.powf(-f64::from(snr) / 20.);
    signal
        .iter()
        .zip(noise)
        .map(|(&s, &n)| {
            let sample = ((f64::from(s) + sigma * n) / 8.).round();
            assert!(sample.abs() < 32767., "clipped test signal");
            sample as i16
        })
        .collect()
}

fn station(i: usize) -> (u128, f64, usize) {
    let bits = [CQ, DX, REPLY][i % 3];
    let hz = 320.13 + (i * 73429 % 238000) as f64 / 100.;
    (bits, hz, 420 + i * 37 % 160)
}

#[derive(Default)]
struct Stats {
    inputs: usize,
    targets: usize,
    candidates: usize,
    unexpected: usize,
    dt: Vec<u64>,
    hz: Vec<f64>,
}

impl Stats {
    // Count each transmitted payload at most once, using the first successful
    // candidate, not the estimate nearest the known answer.
    fn run(
        &mut self,
        mode: Mode,
        pcm: &[i16],
        targets: &[(u128, f64)],
        start_ms: i64,
        neighbor: Option<u128>,
    ) {
        let mut rx = Receiver::new(Config::new(mode, SampleRate::Hz24000));
        let mut decoder = Decoder::new();
        let mut seen = 0u32;
        self.inputs += 1;
        self.targets += targets.len();
        for block in pcm.chunks(192) {
            rx.push(block, |c| {
                self.candidates += 1;
                let Some(p) = decoder.decode(&c, 25) else {
                    return;
                };
                let bits = p.bits();
                if Some(bits) == neighbor {
                    return;
                }
                let Some(i) = targets.iter().position(|t| t.0 == bits) else {
                    self.unexpected += 1;
                    return;
                };
                if seen & (1 << i) == 0 {
                    seen |= 1 << i;
                    self.dt.push(c.start_ms.abs_diff(start_ms));
                    self.hz.push((f64::from(c.hz) - targets[i].1).abs());
                }
            });
        }
    }

    fn record(mut self, out: &mut String, mode: Mode, case: &str, setting: i32) {
        let n = self.dt.len();
        write!(
            out,
            "{mode:?},{case},{setting},{},{},{n},{},{}",
            self.inputs, self.targets, self.candidates, self.unexpected
        )
        .unwrap();
        if n == 0 {
            out.push_str(",,,,\n");
        } else {
            self.dt.sort_unstable();
            self.hz.sort_unstable_by(f64::total_cmp);
            let p95 = (95 * n).div_ceil(100) - 1;
            writeln!(
                out,
                ",{},{},{:.4},{:.4}",
                self.dt[p95],
                self.dt[n - 1],
                self.hz[p95],
                self.hz[n - 1]
            )
            .unwrap();
        }
    }
}

fn sensitivity(mode: Mode) -> String {
    let cfg = Config::new(mode, SampleRate::Hz24000);
    let strongest = if mode == Mode::Ft4 { -8 } else { -13 };
    let mut levels: [Stats; 9] = std::array::from_fn(|_| Stats::default());
    for i in 0..160 {
        let (bits, hz, start) = station(i);
        let mut signal = vec![0; slot(mode)];
        add(&mut signal, cfg, bits, hz, 0., start);
        let white = noise_for(1000 + i as u64, signal.len());
        for (j, stats) in levels.iter_mut().enumerate() {
            let pcm = mix(&signal, &white, strongest - j as i32);
            stats.run(mode, &pcm, &[(bits, hz)], start as i64, None);
        }
    }
    let mut out = String::new();
    for (j, stats) in levels.into_iter().enumerate() {
        stats.record(&mut out, mode, "snr_db", strongest - j as i32);
    }
    out
}

fn timing(mode: Mode) -> String {
    let cfg = Config::new(mode, SampleRate::Hz24000);
    let offsets: Vec<_> = (-3000..=4000)
        .step_by(20)
        .filter(|&dt| {
            dt % 100 == 0
                || (-800..=-400).contains(&dt)
                || (2000..=2400).contains(&dt)
                || (2700..=3200).contains(&dt)
        })
        .collect();
    let mut rows: Vec<_> = offsets
        .iter()
        .map(|_| (Stats::default(), Stats::default()))
        .collect();
    for i in 0..8 {
        let (bits, hz, _) = station(i + 11);
        let mut signal = vec![0; slot(mode) + 16000 * SAMPLES_MS];
        add(&mut signal, cfg, bits, hz, 0., 8500);
        let pcm = mix(&signal, &noise_for(2000 + i as u64, signal.len()), -8);
        for (&dt, (stream, clipped)) in offsets.iter().zip(&mut rows) {
            // Shift the observation window over the same noise and signal.
            let first = (8000 - dt) as usize * SAMPLES_MS;
            let end = first + slot(mode);
            let start = i64::from(500 + dt);
            let targets = [(bits, hz)];
            if dt % 100 == 0 {
                let full = &pcm[first - GUARD_MS * SAMPLES_MS..end + 5000 * SAMPLES_MS];
                stream.run(mode, full, &targets, start + GUARD_MS as i64, None);
            }
            clipped.run(mode, &pcm[first..end], &targets, start, None);
        }
    }
    let mut out = String::new();
    for (dt, (stream, clipped)) in offsets.into_iter().zip(rows) {
        if stream.inputs != 0 {
            stream.record(&mut out, mode, "stream_dt_ms", dt);
        }
        clipped.record(&mut out, mode, "slot_dt_ms", dt);
    }
    out
}

fn adjacent(mode: Mode) -> String {
    let cfg = Config::new(mode, SampleRate::Hz24000);
    let mut out = String::new();
    // Match the nearest-tone separation across modes in units of half a tone.
    let width = if mode == Mode::Ft4 { 4 } else { 8 };
    for gap in [1, 3, 6, 10] {
        let half_tones = 2 * width + gap;
        for db in [20, 26] {
            let mut stats = Stats::default();
            for i in 0..48 {
                let (_, hz, start) = station(i);
                let hz = 750. + (hz - 320.) * 0.55;
                let sign = if i % 2 == 0 { 1. } else { -1. };
                let other = hz + sign * f64::from(half_tones) * 500. / f64::from(mode.symbol_ms());
                let mut weak = vec![0; slot(mode)];
                let mut strong = weak.clone();
                add(&mut weak, cfg, CQ, hz, 0., start);
                add(&mut strong, cfg, REPLY, other, 0., start);
                let ratio = 10f64.powf(f64::from(db) / 20.);
                for (s, n) in weak.iter_mut().zip(strong) {
                    *s += (f64::from(n) * ratio).round() as i16;
                }
                let pcm = mix(&weak, &noise_for(3000 + i as u64, weak.len()), 0);
                stats.run(mode, &pcm, &[(CQ, hz)], start as i64, Some(REPLY));
            }
            stats.record(
                &mut out,
                mode,
                &format!("neighbor_{db}db_half_tones"),
                half_tones,
            );
        }
    }
    out
}

// A misleading second sync makes the receiver read group 2 on a different
// line. The data and third sync are always on the original carrier.
#[test]
fn false_second_sync_recovers_without_reporting_a_measurement() {
    let mut cfg = Config::new(Mode::Ft4, SampleRate::Hz24000);
    cfg.drift_hz_s = 55.;
    let mut signal = vec![0; slot(cfg.mode)];
    add(&mut signal, cfg, CQ, 1400., 55., 480);
    replace_sync(&mut signal, cfg, CQ, 1400. + 31.68, 55., 480);
    let pcm = mix(&signal, &noise_for(7000, signal.len()), -6);
    let decoded = receive(&mut Receiver::new(cfg), &pcm, 192);
    let (_, c) = decoded.iter().find(|(bits, _)| *bits == CQ).unwrap();
    assert_eq!(c.measured_drift(), None);
    assert_eq!(c.drift_ref_ms(), None);
    assert!(matches!(c.drift, esftx::Drift::Reverted { .. }));
    assert!(c.soft[58..116].iter().any(|&v| v != 0));
    assert_eq!(Decoder::new().decode_once(c, 25), None);
    assert_eq!(Decoder::new().decode(c, 0), None);
}

fn replace_sync(clean: &mut [i16], cfg: Config, bits: u128, hz: f64, slope: f64, start: usize) {
    let mut shifted = vec![0; clean.len()];
    add(&mut shifted, cfg, bits, hz, slope, start);
    let sync = (start + 34 * 48) * SAMPLES_MS..(start + 38 * 48) * SAMPLES_MS;
    clean[sync.clone()].copy_from_slice(&shifted[sync]);
}

fn recovery_case(prior: i32, offset: i32, decoy: bool) -> String {
    let mut cfg = Config::new(Mode::Ft4, SampleRate::Hz24000);
    cfg.drift_hz_s = prior as f32;
    let mut rx = Receiver::new(cfg);
    let mut rows = String::new();
    let mut hits = [0u64; 4];
    let snrs = [-6, -8, -10, -12];
    for i in 0..64 {
        let (bits, hz, start) = station(i);
        let hz = 800. + (hz - 320.) * 0.5;
        let slope = f64::from(prior + offset);
        let mut clean = vec![0; slot(cfg.mode)];
        add(&mut clean, cfg, bits, hz, slope, start);
        if decoy {
            let shift = [10., -10., 20., -20.][i % 4] * 33. * 0.048;
            replace_sync(&mut clean, cfg, bits, hz + shift, slope, start);
        }
        let white = noise_for(7000 + i as u64, clean.len());
        for (j, &snr) in snrs.iter().enumerate() {
            let pcm = mix(&clean, &white, snr);
            rx.reset(cfg);
            let decoded = receive(&mut rx, &pcm, 192);
            assert!(decoded.iter().all(|(p, _)| *p == bits));
            hits[j] |= u64::from(!decoded.is_empty()) << i;
        }
    }
    for (snr, mask) in snrs.into_iter().zip(hits) {
        writeln!(
            rows,
            "{prior},{offset},{decoy},{snr},{},64,{mask:016x}",
            mask.count_ones()
        )
        .unwrap();
    }
    rows
}

#[test]
#[ignore = "paired FT4 prior errors and false second synchronizations"]
fn recovery() {
    let mut csv = String::from("prior_hz_s,offset_hz_s,decoy,snr_db,hits,trials,hit_mask_hex\n");
    for prior in [-55, 55] {
        let jobs = [(-20, false), (20, false), (0, false), (0, true)];
        let handles = jobs
            .map(|(offset, decoy)| std::thread::spawn(move || recovery_case(prior, offset, decoy)));
        for handle in handles {
            csv.push_str(&handle.join().unwrap());
        }
    }
    report_csv("recovery.csv", &csv);
}

fn other_cases(mode: Mode) -> String {
    let cfg = Config::new(mode, SampleRate::Hz24000);
    let mut out = String::new();
    let mut accuracy = Stats::default();
    let top = if mode == Mode::Ft4 { 3. } else { 7. };
    for i in 0..241 {
        let (_, _, start) = station(i);
        let hz = 300. + i as f64 / 240. * (2500. - top * 1000. / f64::from(mode.symbol_ms()));
        let mut signal = vec![0; slot(mode)];
        add(&mut signal, cfg, CQ, hz, 0., start);
        let pcm = mix(&signal, &noise_for(4000 + i as u64, signal.len()), -8);
        accuracy.run(mode, &pcm, &[(CQ, hz)], start as i64, None);
    }
    accuracy.record(&mut out, mode, "band_snr_db", -8);
    for n in [6, 12, 18, 25] {
        let mut stats = Stats::default();
        for i in 0..12 {
            let mut signal = vec![0; slot(mode)];
            let start = 420 + i * 37 % 160;
            let mut targets = Vec::new();
            for j in 0..n {
                let bits = CQ + ((j as u128) << 3);
                let hz = 310. + i as f64 * 0.73 + j as f64 * 2352. / f64::from(n - 1);
                targets.push((bits, hz));
                let mut station = vec![0; slot(mode)];
                add(&mut station, cfg, bits, hz, 0., start);
                for (v, s) in signal.iter_mut().zip(station) {
                    *v += s / 2;
                }
            }
            // Half-amplitude signals need half the noise RMS for +10 dB each.
            let mut white = noise_for(5000 + i as u64, signal.len());
            white.iter_mut().for_each(|v| *v *= 0.5);
            stats.run(
                mode,
                &mix(&signal, &white, 10),
                &targets,
                start as i64,
                None,
            );
        }
        stats.record(&mut out, mode, "stations", n);
    }
    let mut noise = Stats::default();
    for i in 0..512 {
        let pcm = mix(&vec![0; slot(mode)], &noise_for(6000 + i, slot(mode)), -10);
        noise.run(mode, &pcm, &[], 0, None);
    }
    noise.record(&mut out, mode, "noise", 0);
    out
}

#[test]
#[ignore = "synthetic performance characterization; run in release mode"]
fn sweep() {
    let mut csv = String::from("mode,case,setting,inputs,targets,hits,candidates,unexpected,dt_p95_ms,dt_max_ms,hz_p95,hz_max\n");
    for mode in [Mode::Ft4, Mode::Ft8] {
        let jobs = [sensitivity, timing, adjacent, other_cases];
        let handles = jobs.map(|job| std::thread::spawn(move || job(mode)));
        for handle in handles {
            csv.push_str(&handle.join().unwrap());
        }
    }
    report_csv("performance.csv", &csv);
}

fn narrow_trial(cfg: Config, i: usize, snr: i32) -> (u128, f64, usize, Vec<i16>) {
    let (bits, _, start) = station(i);
    let hz = 1120.13 + (i * 73429 % 66000) as f64 / 100.;
    let mut signal = vec![0; slot(cfg.mode)];
    add(&mut signal, cfg, bits, hz, 0., start);
    let white = noise_for(1000 + i as u64, signal.len());
    (bits, hz, start, mix(&signal, &white, snr))
}

#[test]
fn narrow_weak_signals_off_grid() {
    for (mode, snr) in [(Mode::Ft4, -13), (Mode::Ft8, -17)] {
        let cfg = Config::new(mode, SampleRate::Hz24000);
        let mut rx = esftx::NarrowReceiver::new(cfg, 1500);
        let mut hits = 0;
        for i in 0..8 {
            let (bits, hz, start, pcm) = narrow_trial(cfg, i, snr);
            rx.reset(cfg, 1500);
            rx.push(&pcm);
            rx.decode(20, |c, p| {
                assert_eq!(p.bits(), bits);
                assert!(c.start_ms.abs_diff(start as i64) < u64::from(mode.symbol_ms()) / 4);
                assert!((f64::from(c.hz) - hz).abs() < f64::from(mode.spacing_hz()) / 4.);
                hits += 1;
            });
        }
        assert!(hits >= 6, "{mode:?} {hits}/8");
    }
}

// The same input, iteration limit and payload checks on both paths.
// Never reuse the full-band sweep's unrelated frequency draws as a baseline.
#[test]
#[ignore = "paired slot receiver characterization; run in release mode"]
fn narrow_sweep() {
    let mut csv = String::from("mode,receiver,snr_db,trials,hits,dt_p95_ms,hz_p95\n");
    for mode in [Mode::Ft4, Mode::Ft8] {
        let cfg = Config::new(mode, SampleRate::Hz24000);
        let levels = match mode {
            Mode::Ft4 => [-8, -12, -13, -14, -15],
            Mode::Ft8 => [-8, -16, -17, -18, -19],
        };
        let jobs = levels.map(|snr| {
            std::thread::spawn(move || {
                let mut decoder = Decoder::new();
                let mut stream = Receiver::new(cfg);
                let mut narrow = esftx::NarrowReceiver::new(cfg, 1500);
                let mut errors = [(Vec::new(), Vec::new()), (Vec::new(), Vec::new())];
                for i in 0..160 {
                    let (bits, hz, start, pcm) = narrow_trial(cfg, i, snr);
                    let mut record = |index: usize, c: Candidate, p: Payload| {
                        assert_eq!(p.bits(), bits);
                        errors[index].0.push(c.start_ms.abs_diff(start as i64));
                        errors[index].1.push((f64::from(c.hz) - hz).abs());
                    };
                    stream.reset(cfg);
                    let mut seen = false;
                    stream.push(&pcm, |c| {
                        if let Some(p) = decoder.decode(&c, 20) {
                            assert_eq!(p.bits(), bits);
                            if !seen {
                                record(0, c, p);
                                seen = true;
                            }
                        }
                    });
                    narrow.reset(cfg, 1500);
                    assert_eq!(narrow.push(&pcm), pcm.len());
                    narrow.decode(20, |c, p| record(1, c, p));
                }
                let mut rows = String::new();
                for (name, (mut dt, mut hz)) in ["stream", "narrow"].into_iter().zip(errors) {
                    let hits = dt.len();
                    write!(rows, "{mode:?},{name},{snr},160,{hits},").unwrap();
                    if hits > 0 {
                        let k = (95 * hits).div_ceil(100) - 1;
                        dt.sort_unstable();
                        hz.sort_by(f64::total_cmp);
                        writeln!(rows, "{},{:.4}", dt[k], hz[k]).unwrap();
                    } else {
                        rows.push_str(",\n");
                    }
                }
                rows
            })
        });
        for job in jobs {
            csv.push_str(&job.join().unwrap());
        }
    }
    report_csv("narrow.csv", &csv);
}
