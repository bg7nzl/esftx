// Copyright (c) 2026 bg7nzl <bg7nzl@163.com>
use super::*;

#[test]
fn sync_measurement_tracks_the_baseline_midpoint() {
    // The tracking rate may be smoothed or pivoted. Check the independent
    // observation against the derivative of the generated carrier.
    for (mode, slope, accel, midpoint_ms) in [
        (Mode::Ft4, 20., 2., 1728),
        (Mode::Ft4, -20., -2., 1728),
        (Mode::Ft8, 1., 0.025, 3440),
        (Mode::Ft8, -1., -0.025, 3440),
    ] {
        for inverted in [false, true] {
            let mut cfg = Config::new(mode, SampleRate::Hz24000);
            cfg.inverted = inverted;
            let mut pcm = vec![0; fs(cfg) * 15];
            add_curved(&mut pcm, cfg, REPLY, 1425.0, slope, accel, 480);
            let decoded = receive(&mut Receiver::new(cfg), &pcm, 192);
            let (_, c) = decoded.iter().find(|(p, _)| *p == REPLY).unwrap();
            let (rate, at) = c.measured_drift().unwrap();
            assert_eq!(at, midpoint_ms);
            let expected = slope + accel * f64::from(at) / 1000.;
            // Require the observed frequency change to be within half
            // an FFT bin over the full sync-to-sync interval.
            let tolerance = match mode {
                Mode::Ft4 => 0.5 / (0.096 * 3.168),
                Mode::Ft8 => 0.5 / (0.160 * 5.760),
            };
            assert!(
                (f64::from(rate) - expected).abs() < tolerance,
                "{mode:?} {inverted} {rate} vs {expected}"
            );
        }
    }
}

#[test]
fn lost_third_sync_keeps_the_earlier_observation_time() {
    let cfg = Config::new(Mode::Ft4, SampleRate::Hz24000);
    let mut pcm = vec![0; fs(cfg) * 7];
    add(&mut pcm, cfg, CQ, 1500., 20., 480);
    pcm[(480 + 66 * 48) * 24..(480 + 72 * 48) * 24].fill(0);
    let decoded = receive(&mut Receiver::new(cfg), &pcm, 192);
    let (_, c) = decoded.iter().find(|(p, _)| *p == CQ).unwrap();
    let (rate, at) = c.measured_drift().unwrap();
    assert_eq!(at, 936);
    assert!((rate - 20.).abs() < 3.);
}

#[test]
fn inverted_drift_and_curvature() {
    for (mode, slope, accel, prior) in [
        (Mode::Ft4, 60.0, 0.0, 0.0),
        (Mode::Ft4, -60.0, 0.0, -40.0),
        (Mode::Ft4, 30.0, -1.0, 30.0),
        (Mode::Ft4, -30.0, 1.0, -30.0),
        (Mode::Ft8, 1.0, 0.0, 1.0),
        (Mode::Ft8, -1.0, 0.025, -1.0),
    ] {
        let mut cfg = Config::new(mode, SampleRate::Hz24000);
        cfg.inverted = true;
        cfg.drift_hz_s = prior;
        let mut pcm = noise(cfg);
        add_curved(&mut pcm, cfg, REPLY, 1425.0, slope, accel, 480);
        let decoded = receive(&mut Receiver::new(cfg), &pcm, 192);
        let (_, c) = decoded
            .iter()
            .find(|(p, _)| *p == REPLY)
            .unwrap_or_else(|| panic!("{mode:?} slope={slope} accel={accel} prior={prior}"));
        let top = if mode == Mode::Ft4 { 3.0 } else { 7.0 };
        assert!((c.hz - 1425.0 - top * mode.spacing_hz()).abs() < 0.6 * mode.spacing_hz());
        assert_eq!(c.drift_hz_s.signum(), slope.signum() as f32);
    }
}

#[test]
fn ft4_mid_frame_reversal() {
    for inverted in [false, true] {
        for accel in [-1.0, 1.0] {
            let mut cfg = Config::new(Mode::Ft4, SampleRate::Hz12000);
            cfg.inverted = inverted;
            let mut pcm = noise(cfg);
            // f'(t) = a(t - 2.52), so the audio reverses at 105*48/2 ms.
            add_curved(&mut pcm, cfg, DX, 1390.0, -2.52 * accel, accel, 500);
            let decoded = receive(&mut Receiver::new(cfg), &pcm, 192);
            assert!(decoded.iter().any(|(p, _)| *p == DX), "{inverted} {accel}");
        }
    }
}

// Offline characterization, not a pass/fail claim at extreme curvature.
// cargo test --release --test receiver doppler::sweep -- --ignored --nocapture
const TRIALS: usize = 12;

pub(super) fn gaussian(mut seed: u64, len: usize) -> Vec<f64> {
    let mut uniform = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        ((seed >> 12) as f64 + 0.5) / (1u64 << 52) as f64
    };
    let mut samples = Vec::with_capacity(len);
    for _ in 0..len / 2 {
        let radius = (-2.0 * uniform().ln()).sqrt();
        let (s, c) = (TAU * uniform()).sin_cos();
        samples.extend([radius * s, radius * c]);
    }
    samples
}

#[derive(Clone, Copy)]
struct Channel {
    inverted: bool,
    slope: f64,
    accel: f64,
}

fn measure(mode: Mode, channel: Channel, noise: &[Vec<f64>]) -> String {
    use std::fmt::Write;
    let Channel {
        inverted,
        slope,
        accel,
    } = channel;
    let mut cfg = Config::new(mode, SampleRate::Hz24000);
    cfg.inverted = inverted;
    let (snrs, priors): (&[i32], &[_]) = match mode {
        Mode::Ft4 => (&[-4, -8, -10], &[0.0, slope, slope - 20.0, slope + 20.0]),
        Mode::Ft8 => (&[-12], &[0.0, slope]),
    };
    let mut hits = [[0; 4]; 3];
    let mut clean = vec![0; noise[0].len()];
    let mut pcm = clean.clone();
    let mut rx = Receiver::new(cfg);
    for (trial, white) in noise.iter().enumerate() {
        let hz = 1110.25 + (trial * 379 % 730) as f64;
        let start = 480 + trial * 29 % 160;
        let bits = [CQ, DX, REPLY][trial % 3];
        clean.fill(0);
        add_curved(&mut clean, cfg, bits, hz, slope, accel, start);
        for (i, &snr) in snrs.iter().enumerate() {
            // White noise over fs/2, SNR in 2500 Hz. Halve both to avoid clipping.
            let sigma =
                1400.0 * (fs(cfg) as f64 / 10000.0).sqrt() * 10f64.powf(-f64::from(snr) / 20.0);
            for ((dst, &signal), &n) in pcm.iter_mut().zip(&clean).zip(white) {
                *dst = ((f64::from(signal) + sigma * n) * 0.5).round() as i16;
            }
            for (j, &prior) in priors.iter().enumerate() {
                if priors[..j].contains(&prior) {
                    continue;
                }
                cfg.drift_hz_s = prior as f32;
                rx.reset(cfg);
                let decoded = receive(&mut rx, &pcm, 192);
                assert!(decoded.iter().all(|(p, _)| *p == bits), "wrong payload");
                hits[i][j] += usize::from(!decoded.is_empty());
            }
        }
    }
    let mut rows = String::new();
    for (i, &snr) in snrs.iter().enumerate() {
        for (j, &prior) in priors.iter().enumerate() {
            if !priors[..j].contains(&prior) {
                writeln!(
                    rows,
                    "{mode:?},{inverted},{slope},{accel},{prior},{snr},{},{TRIALS}",
                    hits[i][j]
                )
                .unwrap();
            }
        }
    }
    rows
}

#[test]
#[ignore = "full paired AWGN matrix; run in release mode"]
fn sweep() {
    let mut csv =
        String::from("mode,inverted,initial_hz_s,accel_hz_s2,prior_hz_s,snr_db,hits,trials\n");
    for mode in [Mode::Ft4, Mode::Ft8] {
        let (samples, slopes, accelerations): (usize, &[_], &[_]) = match mode {
            Mode::Ft4 => (
                180000,
                &[-60., -30., 0., 30., 60.],
                &[0., 0.5, 1., 2., 4., 8.],
            ),
            Mode::Ft8 => (360000, &[-1., 0., 1.], &[0., 0.025, 0.05, 0.1, 0.2, 0.5]),
        };
        // Reuse identical noise, timing, center frequency and payload for all
        // comparisons within a trial, including the two spectral orientations.
        let noise: Vec<_> = (1..=TRIALS)
            .map(|i| gaussian((i as u64).wrapping_mul(0x9e3779b97f4a7c15), samples))
            .collect();
        let mut cases = Vec::new();
        for inverted in [false, true] {
            for &slope in slopes {
                for &a in accelerations {
                    cases.push(Channel {
                        inverted,
                        slope,
                        accel: a,
                    });
                    if a != 0.0 {
                        cases.push(Channel {
                            inverted,
                            slope,
                            accel: -a,
                        });
                    }
                }
            }
            if mode == Mode::Ft4 {
                for accel in [-8., -4., -2., -1., -0.5, 0.5, 1., 2., 4., 8.] {
                    cases.push(Channel {
                        inverted,
                        slope: -2.52 * accel,
                        accel,
                    });
                }
            }
        }
        let workers = std::thread::available_parallelism()
            .map_or(1, usize::from)
            .min(4);
        std::thread::scope(|scope| {
            let handles: Vec<_> = cases
                .chunks(cases.len().div_ceil(workers))
                .map(|chunk| {
                    let noise = &noise;
                    scope.spawn(move || {
                        chunk
                            .iter()
                            .map(|&c| measure(mode, c, noise))
                            .collect::<String>()
                    })
                })
                .collect();
            for handle in handles {
                csv.push_str(&handle.join().unwrap());
            }
        });
    }
    report_csv("doppler.csv", &csv);
}
