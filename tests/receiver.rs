// Copyright (c) 2026 bg7nzl <bg7nzl@163.com>
use esftx::{Candidate, Config, Decoder, Mode, Payload, Receiver, SampleRate};
use std::{f64::consts::TAU, mem::size_of};

#[path = "receiver/doppler.rs"]
mod doppler;
#[path = "receiver/narrow.rs"]
mod narrow;
#[path = "receiver/performance.rs"]
mod performance;

// Ordinary test runs never write files. Opt in to saving characterization
// data in an existing directory, independently of the test runner's output.
fn report_csv(name: &str, data: &str) {
    if let Some(dir) = std::env::var_os("ESFTX_REPORT_DIR") {
        std::fs::write(std::path::Path::new(&dir).join(name), data).unwrap();
    } else {
        print!("{data}");
    }
}

// Independent reference: solve the sparse equations for each test word.
fn codeword(data: u128, mode: Mode, corrupt_crc: bool) -> [u8; 174] {
    let mut word = [0; 174];
    let mut crc = 0u16;
    let mask = b"01001010010111101000100110110100101100001000101001111001010101011011111000101";
    for i in 0..82 {
        if i < 77 {
            word[i] = ((data >> (76 - i)) & 1) as u8;
            if mode == Mode::Ft4 {
                word[i] ^= mask[i] - b'0';
            }
        }
        let feedback = (crc >> 13) ^ u16::from(word[i]);
        crc = (crc << 1) & 0x3fff;
        if feedback != 0 {
            crc ^= 0x2757;
        }
    }
    crc ^= u16::from(corrupt_crc);
    for i in 0..14 {
        word[77 + i] = (crc >> (13 - i) & 1) as u8;
    }
    let mut eq = [0u128; 83];
    for (r, line) in include_str!("../checks.txt").lines().enumerate() {
        for bit in line
            .split_ascii_whitespace()
            .map(|s| s.parse::<usize>().unwrap())
        {
            eq[r] ^= if bit < 91 {
                u128::from(word[bit]) << 83
            } else {
                1 << (bit - 91)
            };
        }
    }
    for col in 0..83 {
        let pivot = (col..83).find(|&r| eq[r] >> col & 1 != 0).unwrap();
        eq.swap(pivot, col);
        for r in 0..83 {
            if r != col && eq[r] >> col & 1 != 0 {
                eq[r] ^= eq[col];
            }
        }
    }
    for i in 0..83 {
        word[91 + i] = (eq[i] >> 83) as u8;
    }
    word
}

// Numeric wire values for our selected test messages (MSB first).
const CQ: u128 = 0b00000000000000000000000000100010110100011010001100100010100110011011111011001;
const REPLY: u128 = 0b01101000100010010100001000110010110100011010001100100010101111111010100010001;
const DX: u128 = 0b00000000000000000100011011110000010011011110111100011010100010100001100110001;

fn tones(data: u128, mode: Mode) -> Vec<u8> {
    let word = codeword(data, mode, false);
    let (n, map, sync): (_, &[u8], &[&[u8]]) = match mode {
        Mode::Ft4 => (
            2,
            &[0, 1, 3, 2],
            &[
                &[0, 0, 1, 3, 2],
                &[1, 0, 2, 3],
                &[2, 3, 1, 0],
                &[3, 2, 0, 1, 0],
            ],
        ),
        Mode::Ft8 => (
            3,
            &[0, 1, 3, 2, 5, 6, 4, 7],
            &[&[3u8, 1, 4, 0, 6, 5, 2] as &[u8]; 3],
        ),
    };
    let mut symbols = Vec::new();
    for (preamble, block) in sync.iter().zip(word.chunks(29 * n)) {
        symbols.extend_from_slice(preamble);
        for group in block.chunks(n) {
            symbols.push(map[group.iter().fold(0, |v, &b| v * 2 + b as usize)]);
        }
    }
    symbols.extend_from_slice(sync.last().unwrap());
    symbols
}

#[test]
fn wire_values() {
    // Independent numerical fingerprints from black-box channel symbol output.
    for (mode, expected) in [
        (Mode::Ft4, "001321033112330313113130103311132210230200000230130122122333023131123103222332022113001102102131320032010"),
        (Mode::Ft8, "3140652000000001066045210615474427373140652337227556662032376400730401743140652"),
    ] {
        let actual: String = tones(CQ, mode).iter().map(|&x| (x + b'0') as char).collect();
        assert_eq!(actual, expected);
        let p = Payload::pack("CQ BG7NZL OL63").unwrap();
        let encoded = match mode {
            Mode::Ft4 => p.ft4_tones().to_vec(),
            Mode::Ft8 => p.ft8_tones().to_vec(),
        };
        assert_eq!(encoded, tones(CQ, mode));
    }
}

#[test]
fn encoded_basis_matches_independent_solver() {
    for mode in [Mode::Ft4, Mode::Ft8] {
        for bits in (0..77).map(|i| 1 << i).chain([0, (1 << 77) - 1, DX, REPLY]) {
            let p = Payload::from_bits(bits).unwrap();
            assert_eq!(p.codeword(mode), codeword(bits, mode, false));
            let expected = tones(bits, mode);
            match mode {
                Mode::Ft4 => assert_eq!(p.ft4_tones().as_slice(), expected),
                Mode::Ft8 => assert_eq!(p.ft8_tones().as_slice(), expected),
            }
        }
    }
}

#[test]
fn formats_and_reserved_types() {
    for (value, text) in [
        (CQ, "CQ BG7NZL OL63"),
        (DX, "CQ DX K1ABC FN42"),
        (REPLY, "DL1ABC BG7NZL R-17"),
        (
            0b00000001011011011100001101001111010001110010110011000110011001010101110000000,
            "HELLO BG7NZL",
        ),
        (
            0b01010110101100000000000110100011101000110001000111001010101000000000010001100,
            "CQ PJ4/K1ABC",
        ),
        (
            0b01011010001101000110010001010011010001000100101000010001100111111011111001001,
            "BG7NZL DL1ABC -31",
        ),
    ] {
        assert_eq!(
            Payload::from_bits(value)
                .unwrap()
                .message()
                .unwrap()
                .as_str(),
            text
        );
    }
    assert!(Payload::from_bits(1 << 77).is_none());
    assert!(Payload::from_bits(7).unwrap().message().is_none());
}

#[test]
fn fec_corrects_errors_and_rejects_valid_parity_with_bad_crc() {
    let mut worker = Decoder::new();
    for mode in [Mode::Ft4, Mode::Ft8] {
        let mut c = Candidate {
            mode,
            capture: 4,
            start_ms: 0,
            hz: 830.0,
            snr_db: -11,
            initial_drift_hz_s: 0.0,
            drift_hz_s: 0.0,
            drift: esftx::Drift::Predicted,
            soft: [0; 174],
        };
        assert_eq!(worker.decode(&c, 25), None);
        let soft = |b| if b == 0 { 50 } else { -50 };
        // Exercise every boundary between the 27/32/32-bit system chunks.
        for bits in (0..77).map(|i| 1 << i).chain([(1 << 77) - 1]) {
            c.soft = codeword(bits, mode, false).map(soft);
            assert_eq!(worker.decode(&c, 0).unwrap().bits(), bits);
        }
        c.soft = codeword(CQ, mode, true).map(soft);
        assert_eq!(worker.decode(&c, 25), None);
        c.soft = codeword(CQ, mode, false).map(soft);
        assert_eq!(worker.decode(&c, 0).unwrap().bits(), CQ);
        for i in [0, 12, 57, 78, 128, 171] {
            c.soft[i] *= -1;
        }
        assert_eq!(worker.decode(&c, 0), None);
        assert_eq!(worker.decode(&c, 15).unwrap().bits(), CQ);
    }
}

fn fs(cfg: Config) -> usize {
    if cfg.rate == SampleRate::Hz12000 {
        12000
    } else {
        24000
    }
}

// Gaussian smoothing of the instantaneous frequency by direct integration
// of a normal density. The phase is continuous across symbol boundaries.
fn add(buf: &mut [i16], cfg: Config, bits: u128, hz: f64, slope: f64, start_ms: usize) {
    add_curved(buf, cfg, bits, hz, slope, 0.0, start_ms);
}

fn add_curved(
    buf: &mut [i16],
    cfg: Config,
    bits: u128,
    hz: f64,
    slope: f64,
    accel: f64,
    start_ms: usize,
) {
    let rate = fs(cfg);
    let mut symbols = tones(bits, cfg.mode);
    let (samples, bt, top) = match cfg.mode {
        Mode::Ft4 => (rate * 48 / 1000, 1.0, 3),
        Mode::Ft8 => (rate * 160 / 1000, 2.0, 7),
    };
    if cfg.inverted {
        for tone in &mut symbols {
            *tone = top - *tone;
        }
    }
    let mut tail = vec![0.0; samples];
    let mut area = 0.0;
    for i in (0..samples).rev() {
        area += (-(5.336 * bt * i as f64 / samples as f64).powi(2)).exp();
        tail[i] = area;
    }
    let mut phase: f64 = 0.0;
    let start = rate * start_ms / 1000;
    for (i, &tone) in symbols.iter().enumerate() {
        let prev = symbols[i.saturating_sub(1)] as f64;
        let next = symbols.get(i + 1).copied().unwrap_or(tone) as f64;
        let y = tone as f64;
        for j in 0..samples {
            let t = i * samples + j;
            let offset =
                y + ((prev - y) * tail[j] + (next - y) * tail[samples - 1 - j]) / (2.0 * area);
            // t=0 is the first frame sample. Inversion mirrors tone indices
            // only: drift and acceleration are signed in received audio.
            let seconds = t as f64 / rate as f64;
            let carrier = hz + slope * seconds + 0.5 * accel * seconds * seconds;
            phase += TAU * (carrier / rate as f64 + offset / samples as f64);
            buf[start + t] = buf[start + t].saturating_add((phase.sin() * 1400.0) as i16);
        }
    }
}

fn noise(cfg: Config) -> Vec<i16> {
    seeded_noise(cfg, 21)
}

fn seeded_noise(cfg: Config, mut state: u32) -> Vec<i16> {
    let count = fs(cfg) * if cfg.mode == Mode::Ft4 { 8 } else { 15 };
    (0..count)
        .map(|_| {
            state = state.wrapping_mul(1664525).wrapping_add(1013904223);
            (state as i32 >> 18) as i16
        })
        .collect()
}

fn receive(rx: &mut Receiver, pcm: &[i16], chunk: usize) -> Vec<(u128, Candidate)> {
    let mut worker = Decoder::new();
    let mut found = Vec::new();
    for block in pcm.chunks(chunk) {
        rx.push(block, |c| {
            if let Some(p) = worker.decode(&c, 25) {
                found.push((p.bits(), c));
            }
        });
    }
    found
}

#[test]
fn spectrum_follows_analysis_windows_not_input_blocks() {
    for (mode, bins, first, step, center, hop) in [
        (Mode::Ft4, 288, 125., 1000. / 96., 23, 12),
        (Mode::Ft8, 432, 200., 6.25, 77, 80),
    ] {
        for rate in [SampleRate::Hz12000, SampleRate::Hz24000] {
            let mut cfg = Config::new(mode, rate);
            cfg.capture = 42;
            cfg.inverted = true;
            let mut pcm = vec![0; fs(cfg) * 15];
            for (i, v) in pcm[..fs(cfg) / 2].iter_mut().enumerate() {
                *v = ((TAU * 1500. * i as f64 / fs(cfg) as f64).sin() * 4000.) as i16;
            }
            add(&mut pcm, cfg, CQ, 930., 0., 800);
            let mut rx = Receiver::new(cfg);
            let mut expected = vec![];
            rx.push(&pcm, |c| expected.push(c));
            assert!(!expected.is_empty());
            for chunk in [191, pcm.len()] {
                rx.reset(cfg);
                let mut actual = vec![];
                let mut n = 0;
                for block in pcm.chunks(chunk) {
                    rx.push_with_spectrum(
                        block,
                        |c| actual.push(c),
                        |row| {
                            assert_eq!((row.mode, row.capture), (mode, 42));
                            assert_eq!(row.levels.len(), bins);
                            assert_eq!(row.center_ms, center + hop * n);
                            assert!((row.first_hz - first).abs() < 0.001);
                            assert!((row.step_hz - step).abs() < 0.001);
                            if row.center_ms < 400 {
                                let peak =
                                    row.levels.iter().enumerate().max_by_key(|p| p.1).unwrap().0;
                                assert!((row.first_hz + peak as f32 * step - 1500.).abs() < 0.01);
                            }
                            n += 1;
                        },
                    );
                }
                assert_eq!(n, 1 + (15000 - i64::from(mode.symbol_ms())) / hop);
                assert_eq!(actual, expected);
            }
        }
    }
}

#[test]
fn different_stations_and_chunk_boundaries() {
    for mode in [Mode::Ft4, Mode::Ft8] {
        for rate in [SampleRate::Hz12000, SampleRate::Hz24000] {
            let cfg = Config::new(mode, rate);
            let mut buf = noise(cfg);
            add(&mut buf, cfg, CQ, 561.2, 0.0, 480);
            add(&mut buf, cfg, REPLY, 1475.6, 0.0, 720);
            add(&mut buf, cfg, DX, 2672.9, 0.0, 567);
            let mut rx = Receiver::new(cfg);
            let result = receive(&mut rx, &buf, 191);
            rx.reset(cfg);
            assert_eq!(result, receive(&mut rx, &buf, buf.len()));
            let mut decoded: Vec<_> = result.iter().map(|x| x.0).collect();
            decoded.sort();
            assert_eq!(decoded, [CQ, DX, REPLY], "{cfg:?}");
        }
    }
}

#[test]
fn ft4_predict_then_refine() {
    for (actual, prior) in [(55.0, 35.0), (-55.0, -75.0), (60.0, 0.0), (-60.0, 0.0)] {
        let mut cfg = Config::new(Mode::Ft4, SampleRate::Hz24000);
        cfg.drift_hz_s = prior;
        cfg.capture = 234;
        let mut buf = noise(cfg);
        add(&mut buf, cfg, REPLY, 1357.4, actual, 500);
        let found = receive(&mut Receiver::new(cfg), &buf, 192);
        let (_, c) = found.iter().find(|x| x.0 == REPLY).unwrap();
        assert_eq!(c.capture, 234);
        assert_eq!(c.initial_drift_hz_s, prior);
        assert_eq!(c.measured_drift_hz_s(), Some(c.drift_hz_s));
        let (observed, at) = c.measured_drift().unwrap();
        assert_eq!(at, 1728);
        assert!((observed - actual as f32).abs() < 4.);
        assert!((c.hz - 1357.4).abs() < 7.0);
        assert!((c.drift_hz_s - actual as f32).abs() < 4.0);
        assert!((c.start_ms - 500).abs() <= 12);
    }
}

#[test]
fn ft4_exact_prediction_survives_reset_and_queue() {
    let mut cfg = Config::new(Mode::Ft4, SampleRate::Hz12000);
    cfg.inverted = true;
    let mut rx = Receiver::new(cfg);
    for (input, expected) in [(37.123, 37.123), (f32::NAN, 0.), (-130., -100.)] {
        cfg.drift_hz_s = input;
        rx.reset(cfg);
        let mut pcm = vec![0; 7 * fs(cfg)];
        add(&mut pcm, cfg, CQ, 1475.0, f64::from(expected), 500);
        let found = receive(&mut rx, &pcm, 256);
        rx.reset(Config::new(Mode::Ft8, SampleRate::Hz24000));
        let (_, c) = found.iter().find(|x| x.0 == CQ).unwrap();
        assert_eq!(c.initial_drift_hz_s, expected);
        assert_eq!(c.measured_drift_hz_s(), None, "{input}");
        assert_eq!(c.drift_ref_ms(), None);
        assert_eq!(c.measured_drift(), None);
    }
}

#[test]
fn ft4_near_far_both_sides() {
    let cfg = Config::new(Mode::Ft4, SampleRate::Hz24000);
    for sign in [-1.0, 1.0] {
        let mut buf = noise(cfg);
        let mut neighbor = vec![0; buf.len()];
        let hz = 1234.5;
        add(&mut neighbor, cfg, REPLY, hz + sign * 5.5 / 0.048, 0.0, 500);
        // 20:1 amplitude (+26 dB), with enough headroom to avoid clipping.
        for (v, s) in buf.iter_mut().zip(neighbor) {
            *v = *v / 6 + 20 * s;
        }
        add(&mut buf, cfg, CQ, hz, 0.0, 500);
        let found = receive(&mut Receiver::new(cfg), &buf, 192);
        for expected in [CQ, REPLY] {
            assert!(found.iter().any(|x| x.0 == expected), "{sign} {expected}");
        }
    }
}

#[test]
fn ft8_distinct_payloads_at_capacity() {
    let cfg = Config::new(Mode::Ft8, SampleRate::Hz12000);
    let mut buf = noise(cfg);
    let mut signal = vec![0; buf.len()];
    let stations = (0..25).map(|i| (CQ + (i << 3), 300.0 + 98.0 * i as f64));
    for (bits, hz) in stations.clone() {
        signal.fill(0);
        add(&mut signal, cfg, bits, hz, 0.0, 480);
        for (v, &s) in buf.iter_mut().zip(&signal) {
            *v += s / 2;
        }
    }
    let found = receive(&mut Receiver::new(cfg), &buf, 191);
    for (bits, hz) in stations {
        assert!(
            found
                .iter()
                .any(|(p, c)| *p == bits && (c.hz - hz as f32).abs() < 4.0),
            "missing station at {hz} Hz"
        );
    }
}

#[test]
fn crowded_ft8_across_slots() {
    // Stagger both the timing and the level. Each frequency carries a new
    // message next slot, so a stale track cannot count as a new decode.
    let mut cfg = Config::new(Mode::Ft8, SampleRate::Hz12000);
    for inverted in [false, true] {
        cfg.inverted = inverted;
        let mut rx = Receiver::new(cfg);
        for slot in 0..3 {
            let mut pcm = seeded_noise(cfg, 40 + slot as u32);
            let mut signal = vec![0; pcm.len()];
            let stations = (0..25).map(|i| {
                let bits = CQ + (((slot * 25 + i) as u128) << 3);
                (
                    bits,
                    310. + i as f64 * 98.,
                    420 + (i * 37 + slot * 47) % 160,
                )
            });
            for (bits, hz, start) in stations.clone() {
                signal.fill(0);
                add(&mut signal, cfg, bits, hz, 0., start);
                let divisor = if bits & 8 == 0 { 2 } else { 1 };
                for (sample, s) in pcm.iter_mut().zip(&signal) {
                    *sample += s / divisor;
                }
            }
            let found = receive(&mut rx, &pcm, 191);
            let hits = stations
                .filter(|(bits, _, _)| found.iter().any(|(p, _)| p == bits))
                .count();
            assert!(hits >= 18, "inverted={inverted}, slot={slot}: {hits}/25");
        }
    }
}

#[test]
fn weak_signals_between_analysis_windows() {
    // Uniform white noise across 6 kHz. Scale its RMS relative to the
    // 1400-peak sinusoid, with SNR referenced to a 2500 Hz bandwidth.
    for (mode, snr, start) in [(Mode::Ft4, -12.0, 498), (Mode::Ft8, -18.0, 520)] {
        let cfg = Config::new(mode, SampleRate::Hz12000);
        let peak = 1400.0 * (1.5_f64 * 6000.0 / 2500.0).sqrt() * 10f64.powf(-snr / 20.0);
        let mut hits = 0;
        for seed in 21..29 {
            let mut buf = seeded_noise(cfg, seed);
            for v in &mut buf {
                *v = (f64::from(*v) * peak / 8192.0) as i16;
            }
            add(&mut buf, cfg, CQ, 1200.0, 0.0, start);
            let found = receive(&mut Receiver::new(cfg), &buf, 257);
            hits += usize::from(found.iter().any(|x| x.0 == CQ));
        }
        println!("{mode:?} {hits}/8");
        assert!(hits >= 4, "{mode:?}: {hits}/8");
    }
}

#[test]
fn clipped_pcm_and_reset() {
    let mut rx = Receiver::new(Config::new(Mode::Ft4, SampleRate::Hz12000));
    for mode in [Mode::Ft8, Mode::Ft4] {
        let cfg = Config::new(mode, SampleRate::Hz24000);
        let mut buf = vec![0; 15 * fs(cfg)];
        add(&mut buf, cfg, REPLY, 1500.0, 0.0, 480);
        for s in &mut buf {
            *s = s.saturating_mul(25);
        }
        assert!(buf.contains(&i16::MIN) && buf.contains(&i16::MAX));
        rx.reset(cfg);
        let found = receive(&mut rx, &buf, 192);
        assert!(found.iter().any(|x| x.0 == REPLY), "{mode:?}");
    }
}

#[test]
fn strong_inverted_and_discontinuous_audio() {
    for mode in [Mode::Ft4, Mode::Ft8] {
        let mut cfg = Config::new(mode, SampleRate::Hz12000);
        cfg.inverted = true;
        let mut buf = vec![0; 15 * fs(cfg)];
        add(&mut buf, cfg, CQ, 1500.0, 0.0, 500);
        let mut rx = Receiver::new(cfg);
        let cut = fs(cfg) * 3;
        rx.push(&buf[..cut], |_| panic!("premature candidate"));
        rx.reset(cfg);
        assert!(receive(&mut rx, &buf[cut..], 173).is_empty());
        cfg.capture = 22;
        rx.reset(cfg);
        let found = receive(&mut rx, &buf, 313);
        let (_, c) = found.iter().find(|x| x.0 == CQ).unwrap();
        assert_eq!(c.capture, 22);
        let max_tone = if mode == Mode::Ft4 { 3.0 } else { 7.0 };
        assert!((c.hz - 1500.0 - max_tone * mode.spacing_hz()).abs() < 4.0);
    }
}

#[test]
fn continuous_frames_and_deferred_decode() {
    let mut cfg = Config::new(Mode::Ft4, SampleRate::Hz12000);
    cfg.capture = 11;
    let mut buf = vec![0; fs(cfg) * 15];
    add(&mut buf, cfg, CQ, 986.0, 0.0, 500);
    add(&mut buf, cfg, REPLY, 986.0, 0.0, 8000);
    let mut queue = Vec::new();
    let mut rx = Receiver::new(cfg);
    for block in buf.chunks(257) {
        rx.push(block, |c| queue.push(c));
    }
    rx.reset(Config::new(Mode::Ft8, SampleRate::Hz24000));
    let mut worker = Decoder::new();
    let decoded: Vec<_> = queue
        .iter()
        .filter_map(|c| {
            assert_eq!(c.capture, 11);
            worker.decode(c, 25).map(|p| (p.bits(), c.start_ms))
        })
        .collect();
    assert_eq!(decoded.len(), 2);
    for ((bits, ms), (expected, start)) in decoded.into_iter().zip([(CQ, 500), (REPLY, 8000)]) {
        assert_eq!(bits, expected);
        assert!((ms - start).abs() < 24);
    }
}

#[test]
fn silence_noise_and_size() {
    println!(
        "receiver {} decoder {} candidate {}",
        size_of::<Receiver>(),
        size_of::<Decoder>(),
        size_of::<Candidate>()
    );
    assert!(size_of::<Receiver>() <= 13 * 1024);
    for mode in [Mode::Ft4, Mode::Ft8] {
        let cfg = Config::new(mode, SampleRate::Hz12000);
        let mut rx = Receiver::new(cfg);
        let mut buf = noise(cfg);
        let mut count = 0;
        let mut decoder = Decoder::new();
        rx.push(&buf, |c| {
            count += 1;
            assert!(decoder.decode(&c, 25).is_none());
        });
        assert!(count <= 4, "{mode:?} noise produced {count} candidates");
        buf.fill(0);
        rx.reset(cfg);
        rx.push(&buf, |_| panic!("silent input"));
    }
}
