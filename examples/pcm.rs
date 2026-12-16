// Copyright (c) 2026 bg7nzl <bg7nzl@163.com>
use esftx::{CallsignTable, Config, Decoder, Mode, Receiver, SampleRate};
use std::io::{self, Read};

fn main() -> io::Result<()> {
    let mut args = std::env::args().skip(1);
    let mode = match args.next().as_deref() {
        Some("ft4") => Mode::Ft4,
        Some("ft8") => Mode::Ft8,
        _ => panic!("usage: pcm ft4|ft8 12000|24000 [drift_hz_s] < mono.s16le"),
    };
    let rate = match args.next().as_deref() {
        Some("12000") => SampleRate::Hz12000,
        Some("24000") => SampleRate::Hz24000,
        _ => panic!("expected 12000 or 24000"),
    };
    let mut cfg = Config::new(mode, rate);
    if let Some(drift) = args.next() {
        cfg.drift_hz_s = drift.parse().expect("expected drift in Hz/s");
    }
    let mut rx = Receiver::new(cfg);
    let mut decoder = Decoder::new();
    let mut calls = CallsignTable::<64>::new();
    let mut audio = io::stdin().lock();
    let mut buf = [0; 1024];
    let mut samples = [0; 512];
    let mut n = 0;
    let mut candidates = 0;
    loop {
        let read = audio.read(&mut buf[n..])?;
        if read == 0 {
            break;
        }
        n += read;
        for (dst, pair) in samples.iter_mut().zip(buf[..n].as_chunks::<2>().0) {
            *dst = i16::from_le_bytes([pair[0], pair[1]]);
        }
        rx.push(&samples[..n / 2], |c| {
            candidates += 1;
            if let Some(p) = decoder.decode(&c, 25) {
                print!(
                    "{:>8} ms {:7.1} Hz {:+6.1} -> {:+6.1} Hz/s ",
                    c.start_ms, c.hz, c.initial_drift_hz_s, c.drift_hz_s,
                );
                if let Some((rate, at_ms)) = c.measured_drift() {
                    print!("sync {rate:+.2} Hz/s at +{at_ms} ms ");
                } else {
                    print!("predicted ");
                }
                print!("{:+3} dB  ", c.snr_db);
                match p.message_with(&mut calls) {
                    Some(text) => println!("{text}"),
                    None => println!("0x{:020x}", p.bits()),
                }
            }
        });
        buf[0] = buf[n - 1];
        n %= 2;
    }
    if n != 0 {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    eprintln!("{candidates} candidates");
    Ok(())
}
