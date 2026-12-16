// Copyright (c) 2026 bg7nzl <bg7nzl@163.com>
use super::*;
use esftx::NarrowReceiver;
use std::sync::Mutex;

fn results(rx: &mut NarrowReceiver) -> Vec<(u128, Candidate)> {
    let mut hits = Vec::new();
    rx.decode(20, |c, p| {
        assert_eq!(Decoder::new().decode_once(&c, 20), Some(p));
        assert!(!hits.iter().any(|&(bits, _)| bits == p.bits()));
        hits.push((p.bits(), c));
    });
    hits
}

fn record_row(first: f32, step: f32, levels: &[i8]) {
    let mut row = ROW.lock().unwrap();
    row.0 += 1;
    row.1 = first;
    row.2 = step;
    row.3 = levels.len();
}

static ROW: Mutex<(usize, f32, f32, usize)> = Mutex::new((0, 0.0, 0.0, 0));

#[test]
fn spectrum_rows_cover_the_tuned_window() {
    let cfg = Config::new(Mode::Ft8, SampleRate::Hz24000);
    let mut rx = NarrowReceiver::new(cfg, 1500);
    *ROW.lock().unwrap() = (0, 0.0, 0.0, 0);
    let pcm = vec![0i16; 24_000 / 2];
    rx.push_with_spectrum(&pcm, record_row);
    let (rows, first, step, n) = *ROW.lock().unwrap();
    assert!(rows >= 1, "rows {rows}");
    assert!((first - 1_100.0).abs() < 1.0, "first bin {first}");
    assert!((step - 6.25).abs() < 0.01, "step {step}");
    assert_eq!(n, 128);
}

#[test]
fn capture_boundary_replay_retune_and_reset() {
    assert!(size_of::<NarrowReceiver>() <= 13 * 1024);
    let mut cfg = Config::new(Mode::Ft8, SampleRate::Hz12000);
    let mut rx = NarrowReceiver::new(cfg, 1500);
    for (mode, rate, center, duration) in [
        (Mode::Ft8, SampleRate::Hz12000, 1500, 15000),
        (Mode::Ft4, SampleRate::Hz24000, 960, 7500),
    ] {
        cfg.mode = mode;
        cfg.rate = rate;
        cfg.capture += 1;
        let n = fs(cfg) * duration / 1000;
        let mut pcm = vec![0; n + 193];
        for (msg, offset) in [(CQ, -330.), (DX, -42.), (REPLY, 280.)] {
            add(&mut pcm, cfg, msg, f64::from(center) + offset, 0., 503);
        }
        add(&mut pcm, cfg, 12345, f64::from(center) + 700., 0., 503);
        rx.reset(cfg, center);
        assert!(results(&mut rx).is_empty());
        assert_eq!(rx.push(&pcm), n);
        assert_eq!(rx.push(&pcm[..193]), 0);
        let hits = results(&mut rx);
        assert_eq!(hits.len(), 3, "{mode:?}");
        for msg in [CQ, DX, REPLY] {
            assert!(hits
                .iter()
                .any(|&(bits, c)| bits == msg && c.capture == cfg.capture));
        }
        assert_eq!(results(&mut rx), hits);
        rx.reset(cfg, center);
        for block in pcm[..n].chunks(191) {
            assert_eq!(rx.push(block), block.len());
        }
        assert_eq!(results(&mut rx), hits);
        rx.reset(cfg, center);
        rx.push(&vec![0; n]);
        assert!(results(&mut rx).is_empty());
    }
}

#[test]
fn later_syncs_acquire_without_the_first_array() {
    for mode in [Mode::Ft4, Mode::Ft8] {
        let cfg = Config::new(mode, SampleRate::Hz12000);
        let mut pcm = noise(cfg);
        add(&mut pcm, cfg, CQ, 1432.75, 0., 500);
        let end = 500 + if mode == Mode::Ft4 { 5 * 48 } else { 7 * 160 };
        pcm[..end * 12].fill(0);
        let mut rx = NarrowReceiver::new(cfg, 1500);
        rx.push(&pcm);
        let hits = results(&mut rx);
        assert_eq!(hits.len(), 1, "{mode:?}");
        assert_eq!(hits[0].0, CQ);
        assert!(hits[0].1.start_ms.abs_diff(500) < 45);
    }
}

#[test]
fn doppler_both_directions_and_curvature() {
    for (mode, slope, accel, prior, midpoint) in [
        (Mode::Ft4, 60., 0., 0., 2520),
        (Mode::Ft4, -60., 0., -40., 2520),
        (Mode::Ft4, 30., -2., 30., 2520),
        (Mode::Ft8, 1., 0., 0., 6320),
        (Mode::Ft8, -1., 0.025, -1., 6320),
    ] {
        for inverted in [false, true] {
            let mut cfg = Config::new(mode, SampleRate::Hz24000);
            cfg.inverted = inverted;
            cfg.drift_hz_s = prior;
            let mut pcm = noise(cfg);
            add_curved(&mut pcm, cfg, REPLY, 1460., slope, accel, 517);
            let mut rx = NarrowReceiver::new(cfg, 1500);
            rx.push(&pcm);
            let hits = results(&mut rx);
            assert_eq!(hits.len(), 1, "{mode:?} {slope} {inverted}");
            let (bits, c) = hits[0];
            assert_eq!(bits, REPLY);
            assert_eq!(c.initial_drift_hz_s, prior);
            let width = if mode == Mode::Ft4 { 62.5 } else { 43.75 };
            let hz = 1460. + if inverted { width } else { 0. };
            assert!((c.hz - hz).abs() < 0.6 * mode.spacing_hz());
            let (measured, at) = c.measured_drift().unwrap();
            assert_eq!(at, midpoint);
            let expected = slope + accel * f64::from(at) / 1000.;
            let tolerance = if mode == Mode::Ft4 { 2.5 } else { 0.35 };
            assert!(
                (f64::from(measured) - expected).abs() < tolerance,
                "{mode:?} {inverted}: {measured} vs {expected}"
            );
        }
    }
}

#[test]
fn clipped_sync_windows_and_noise_only() {
    for mode in [Mode::Ft4, Mode::Ft8] {
        let cfg = Config::new(mode, SampleRate::Hz12000);
        let mut rx = NarrowReceiver::new(cfg, 1500);
        let mut pcm = noise(cfg);
        rx.push(&pcm);
        assert!(results(&mut rx).is_empty());
        let sym = mode.symbol_ms() as usize;
        let frame = if mode == Mode::Ft4 { 105 } else { 79 };
        add(&mut pcm, cfg, DX, 1540., 0., 500);
        for (first, last) in [(500 + sym, 500 + frame * sym), (0, 500 + (frame - 1) * sym)] {
            rx.reset(cfg, 1500);
            rx.push(&pcm[first * 12..last * 12]);
            rx.start_decode(20);
            assert!(rx.decode_step(|_, _| panic!("unexpected early result")));
            assert_eq!(rx.push(&[0; 192]), 0);
            // Restart a paused search without discarding the partial capture.
            let hits = results(&mut rx);
            assert_eq!(rx.push(&[0; 192]), 0);
            assert_eq!(hits.len(), 1, "{mode:?} {first}..{last}");
            assert_eq!(hits[0].0, DX);
            assert!(hits[0].1.start_ms.abs_diff(500 - first as i64) <= (sym / 3) as u64);
        }
    }
}

#[test]
fn overlapping_drifting_stations_survive_pause_and_replay() {
    // The stronger station is 12 dB up. Its outer tones fall in, or
    // immediately beside, the weaker station's channel.
    for (mode, slope, spacing, len) in [
        (Mode::Ft8, 0.7, 37.5, 360000),
        (Mode::Ft4, 22., 0.875 * 83.333, 180000),
    ] {
        for i in 0..2 {
            let mut cfg = Config::new(mode, SampleRate::Hz24000);
            cfg.inverted = i == 1;
            let start = 430 + i * 37;
            let hz = 1480.13 + (i * 73429 % 5600) as f64 / 100.;
            let mut weak = vec![0; len];
            let mut strong = vec![0; len];
            add(&mut weak, cfg, DX, hz, slope, start);
            add(&mut strong, cfg, CQ, hz + spacing, slope, start + i * 11);
            let noise = doppler::gaussian((200 + i as u64).wrapping_mul(0x9e3779b97f4a7c15), len);
            for ((s, w), n) in strong.iter_mut().zip(weak).zip(noise) {
                *s = ((4. * f64::from(*s) + f64::from(w) + 5450. * n) / 2.).round() as i16;
            }
            let mut rx = NarrowReceiver::new(cfg, 1500);
            rx.push(&strong);
            rx.start_decode(20);
            let mut hits = vec![];
            let mut calls = 0;
            loop {
                let more = rx.decode_step(|c, p| hits.push((p.bits(), c)));
                calls += 1;
                assert!(calls < 1300);
                if !more {
                    break;
                }
                assert_eq!(rx.push(&[0; 192]), 0);
            }
            assert_eq!(
                hits.iter().map(|h| h.0).collect::<Vec<_>>(),
                [CQ, DX],
                "{mode:?} {i}"
            );
            assert!(!rx.decode_step(|_, _| panic!("repeated a completed job")));
            assert_eq!(results(&mut rx), hits);
            rx.start_decode(20);
            assert!(rx.decode_step(|_, _| panic!("unexpected early result")));
            rx.reset(cfg, 1500);
            assert!(!rx.decode_step(|_, _| panic!("stale job")));
            assert_eq!(rx.push(&[0; 192]), 192);
        }
    }
}

#[test]
fn clipped_data_is_erased_and_drift_uses_visible_syncs() {
    for (mode, slope, offsets, refs) in [
        (Mode::Ft8, 1., [-2200, 3400], [9200, 3440]),
        (Mode::Ft4, 60., [-1100, 2450], [3312, 1728]),
    ] {
        let cfg = Config::new(mode, SampleRate::Hz24000);
        let slot = if mode == Mode::Ft4 { 180000 } else { 360000 };
        let mut pcm = vec![0; slot + 192000];
        add(&mut pcm, cfg, CQ, 1430.13, slope, 4500);
        for (dt, expected_ref) in offsets.into_iter().zip(refs) {
            let first = (4000 - dt) as usize * 24;
            let mut rx = NarrowReceiver::new(cfg, 1500);
            rx.push(&pcm[first..first + slot]);
            let hits = results(&mut rx);
            assert_eq!(hits.len(), 1, "{mode:?} {dt}");
            let (bits, c) = hits[0];
            assert_eq!(bits, CQ);
            assert!(c.start_ms.abs_diff(500 + dt) < 40);
            let erased = if dt < 0 { &c.soft[..6] } else { &c.soft[168..] };
            assert_eq!(erased, [0; 6]);
            assert_eq!(c.drift_ref_ms(), Some(expected_ref), "{mode:?} {dt}");
        }
    }
}
