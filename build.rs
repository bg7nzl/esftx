// Copyright (c) 2026 bg7nzl <bg7nzl@163.com>
use std::{env, f64::consts::PI, fmt::Write, fs, path::PathBuf};

// Row-reduce H = [A | B] into [B^-1 A | I] over GF(2). Each row of
// the left half then gives one parity bit directly from the 91 data bits.
fn parity_masks(mut rows: [(u128, u128); 83]) -> [[u32; 3]; 83] {
    for col in 0..83 {
        let mask = 1 << col;
        let pivot = (col..83).find(|&i| rows[i].1 & mask != 0).unwrap();
        rows.swap(col, pivot);
        let (left, right) = rows[col];
        for (i, (a, b)) in rows.iter_mut().enumerate() {
            if i != col && *b & mask != 0 {
                *a ^= left;
                *b ^= right;
            }
        }
    }
    rows.map(|(a, _)| [a as u32, (a >> 32) as u32, (a >> 64) as u32])
}

fn lowpass(period: usize, phases: usize, taps: usize) -> Vec<i16> {
    let fc = 0.5 * phases as f64 / period as f64;
    let mut bank = Vec::new();
    for lag in 0..phases {
        let kernel: Vec<_> = (0..taps)
            .map(|k| {
                let x = k as f64 - (taps / 2) as f64 - lag as f64 / phases as f64;
                let sinc = if x == 0.0 {
                    2.0 * fc
                } else {
                    (2.0 * PI * fc * x).sin() / (PI * x)
                };
                sinc * (0.5 + 0.5 * (2.0 * PI * x / taps as f64).cos())
            })
            .collect();
        let scale = 16384.0 / kernel.iter().sum::<f64>();
        bank.extend(kernel.iter().map(|x| (x * scale).round() as i16));
    }
    bank
}

fn main() {
    println!("cargo:rerun-if-changed=checks.txt");
    println!("cargo:rerun-if-changed=build.rs");
    let mut tables = String::new();
    let mut edges = Vec::new();
    let mut degree = [0; 174];
    let mut rows = [(0, 0); 83];
    for (i, line) in include_str!("checks.txt").lines().enumerate() {
        let start = edges.len();
        for bit in line.split_whitespace() {
            let bit: u8 = bit.parse().unwrap();
            degree[bit as usize] += 1;
            if bit < 91 {
                rows[i].0 ^= 1 << (90 - bit);
            } else {
                rows[i].1 ^= 1 << (bit - 91);
            }
            edges.push(bit);
        }
        assert_eq!(edges.len() - start, if i < 59 { 6 } else { 7 });
    }
    assert_eq!(degree, [3; 174]);
    writeln!(tables, "pub static EDGES: [u8;522] = {edges:?};").unwrap();
    let masks = parity_masks(rows);
    writeln!(tables, "pub static PARITY: [[u32;3];83] = {masks:?};").unwrap();
    for (mode, period, taps) in [(8, 15, 128), (4, 9, 48)] {
        for (rate, phases, len) in [(24, 4, taps), (12, 8, taps / 2)] {
            let bank = lowpass(period, phases, len);
            // Prove an i32 accumulator can hold any full-scale input.
            for kernel in bank.chunks(len) {
                assert!(kernel.iter().map(|&c| i32::from(c).abs()).sum::<i32>() < 65535);
            }
            writeln!(
                tables,
                "pub static FIR{mode}_{rate}: [i16;{}] = {bank:?};",
                bank.len()
            )
            .unwrap();
        }
    }
    // Complex baseband at 4 kHz. Both narrow modes keep only ±400 Hz.
    let narrow = lowpass(3, 1, 32);
    let fractional = lowpass(5, 2, 32);
    writeln!(tables, "pub static BASE4: [i16;32] = {narrow:?};").unwrap();
    writeln!(tables, "pub static BASE8: [i16;64] = {fractional:?};").unwrap();
    // Q15 coefficients, generated only on the build host.
    let q15 = |v: f64| (32767.0 * v).round() as i16;
    let twiddles: Vec<_> = (0..512)
        .map(|i| {
            let a = PI * i as f64 / 512.0;
            [q15(a.cos()), q15(-a.sin())]
        })
        .collect();
    writeln!(tables, "pub static ROT: [[i16;2];512] = {twiddles:?};").unwrap();
    // Symmetric about the centre of a periodic window. Only store half.
    for (name, n, alpha) in [("HANN4", 512, 1.0), ("WIN4", 512, 0.3), ("WIN8", 1024, 0.5)] {
        let window: Vec<_> = (0..=n / 2)
            .map(|i| {
                let t = (2.0 * i as f64 / (n as f64 * alpha)).min(1.0);
                q15(0.5 - 0.5 * (PI * t).cos())
            })
            .collect();
        writeln!(
            tables,
            "pub static {name}: [i16;{}] = {window:?};",
            window.len()
        )
        .unwrap();
    }
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    fs::write(out.join("tables.rs"), tables).unwrap();
}
