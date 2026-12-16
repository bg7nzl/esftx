# esftx — Embedded System FTx

A standalone FT8 / FT4 library with continuous wideband reception, narrowband slot decoding and message encoding/decoding. Both receivers accept 12 kHz or 24 kHz mono `i16` PCM and use LDPC and CRC checks to recover 77-bit payloads. The encoder converts messages or raw payloads into codewords and logical tone sequences. The library uses Rust `no_std`, with no heap, no `unsafe`, and no third-party crates. The build script and examples use `std` on the host.

Originally designed and optimized for the FT4/FT8 receive task on BT9000 (Cortex-M4F), and now released as a standalone `no_std` library; the protocol and algorithms do not depend on BT9000-specific peripherals, and the receiver size and resource budget reflect that target constraint.

## Streaming receive performance quick reference

| Item | FT4 | FT8 |
|---|---:|---:|
| Single-signal 50% decode threshold (estimated) | −13.4 dB | −17.7 dB |
| Single-signal 90% decode threshold (estimated) | −11.7 dB | −16.4 dB |
| Continuous input, DT −3 to +4 s, −8 dB | 568/568 | 568/568 |
| Single-slot input DT, 8/8 at every tested point, −8 dB | −0.56 to +2.20 s | −0.54 to +2.94 s |
| Sweep start-time absolute error P95, −8 dB | 7 ms | 46 ms |
| Sweep frequency absolute error P95, −8 dB | 3.32 Hz | 0.69 Hz |
| Search time step | 12 ms | 80 ms |
| Maximum simultaneous tracks (hypothesis tracks) | 25 | 25 |

Synthetic GFSK, 24 kHz PCM, SNR referenced to 2500 Hz bandwidth. DT is zero at 500 ms after the slot start. Continuous reception imposes no fixed DT window; the table shows the tested range. Feeding audio continuously across slots is recommended. Thresholds come from 160 single-signal white-noise trials per step, not full-system RF sensitivity. See [Performance calibration and reproduction](PERFORMANCE.md) for drift, inversion, curvature, nearby stations, multiple stations, and false-alarm data.

## Quick verification

```sh
cargo test --release --offline
cargo run --release --offline --example pcm -- ft8 12000 < input.s16le
cargo run --release --offline --example pcm -- ft4 24000 -55 < satellite.s16le
```

The example reads raw little-endian signed 16-bit samples from stdin, without a WAV header. The last optional argument is the predicted audio drift in Hz/s (positive for increasing frequency). Results include relative start time, logical zero-tone frequency, configured and current drift, synchronization observations and their reference times when available, a rough 2500 Hz-referenced SNR, and the message or hexadecimal payload.

## Integration

```rust
use esftx::{Config, Decoder, Mode, Receiver, SampleRate};

let config = Config::new(Mode::Ft8, SampleRate::Hz24000);
let mut rx = Receiver::new(config);
let mut decoder = Decoder::new();
let pcm = [0_i16; 192]; // Replace with actual continuous samples; keep rx alive across chunks.
rx.push(&pcm, |candidate| {
    if let Some(payload) = decoder.decode(&candidate, 25) {
        if let Some(message) = payload.message() {
            println!("{} Hz: {}", candidate.hz, message);
        }
    }
});
```

- `push` accepts arbitrary chunks and does not require UTC alignment. Do not recreate the receiver every frame or audio block. `start_ms` starts from the first sample; FT4 includes the leading ramp and does not subtract the nominal slot start time. Call `reset(config)` when changing band, mode, sample rate, or after losing audio.
- `Config::capture` is assigned by the caller and retained by candidates; `inverted` flips tones within the channel without changing the sign of the audio drift. `Candidate::initial_drift_hz_s` is the effective predicted value at capture time (non-finite values are set to zero, clamped to ±100 Hz/s), and `drift_hz_s` is the current value. Equal values mean the prediction was retained or restored, not that the residual is zero.
- `push` delivers **candidates** synchronously. In hard real-time environments, enqueue them in the callback and reuse one `Decoder` in a normal task; do not run LDPC in an interrupt. Queue capacity, overflow, and deduplication are the caller's responsibility.
- Text supports standard messages, directed CQ, `/R`, `/P`, free text, telemetry, and type 4. Unresolved callsign hashes are displayed as hexadecimal in angle brackets. Unimplemented layouts such as contest messages can still be read via `Payload::bits()`; `message()` returns `None` for unknown types.

### Narrowband slot decoding

Use `NarrowReceiver` **instead of** `Receiver` when the band of interest is about 800 Hz wide and the slot boundary is known. It stores a compressed waterfall, not raw PCM. Capture does no synchronization search or LDPC work.

```rust
use esftx::{Config, Mode, NarrowReceiver, SampleRate};

let cfg = Config::new(Mode::Ft4, SampleRate::Hz24000);
let mut rx = NarrowReceiver::new(cfg, 1500); // audio centre, Hz
// Replace the silence with consecutive audio blocks. At 24 kHz an FT4
// slot ends halfway through the 938th block of 192 samples.
let block = [0_i16; 192];
for _ in 0..937 {
    assert_eq!(rx.push(&block), 192);
}
let used = rx.push(&block);
let next_slot = &block[used..];
// After capture, in the worker. LDPC storage is part of rx.
rx.start_decode(20);
while rx.decode_step(|candidate, payload| {
    // Already checked by LDPC and CRC.
    if let Some(message) = payload.message() {
        println!("{} Hz: {}", candidate.hz, message);
    }
}) {
    // The worker can yield between steps.
}
rx.reset(cfg, 1500);
rx.push(next_slot);
```

| Mode | Max capture | Half-symbol hop | Bins × step | First / last bin relative to centre |
|---|---:|---:|---:|---:|
| FT8 | 15 s | 80 ms | 128 × 6.25 Hz | −400 / +393.75 Hz |
| FT4 | 7.5 s | 24 ms | 76 × 10.417 Hz | −395.83 / +385.42 Hz |

- `push` returns the number of **samples** consumed. It never wraps and returns zero when full or after decoding starts. `start_decode` accepts shorter captures, but leaves capture open if no analysis window is complete. The same receiver cannot collect the next slot until `reset`.
- `decode_step` returns `true` while work remains. A step searches one start time, processes one hypothesis, runs up to four LDPC iterations, or changes stages. For blocking operation, use `rx.decode(20, emit)` instead of the loop. Both entry points restart from the unchanged capture, even after an interrupted job.
- Keep the entire tone set and its Doppler excursion inside the window. `center_hz` is clamped to 500 Hz through Nyquist minus 500 Hz. Inversion changes the tone order only. `candidate.hz` is the logical zero tone at frame start, not the window centre.
- The search combines the visible parts of all three FT8 or four FT4 sync arrays. At least 14 FT8 or 12 FT4 sync symbols must be in the capture. Up to six FT8 or eleven FT4 data symbols can fall outside one end. Their soft bits are set to zero (unknown); recovery depends on the remaining evidence.
- The drift grid extends about ±3.26 Hz/s (FT8) or ±70 Hz/s (FT4) around `Config::drift_hz_s`, subject to band edges. These are not guaranteed capture ranges. The receiver refines sync frequencies separately and interpolates between them. `measured_drift()` uses the midpoint between complete sync blocks with usable peaks. For a full first-to-last measurement this is 6320 ms (FT8) or 2520 ms (FT4) from frame start.
- Each pass ranks up to 32 hypotheses. On failure, a nonzero iteration budget allows a retry on the predicted slope if the endpoint displacement differs from the prediction by at most three bins. Each attempt has its own budget.
- If the first pass verifies any messages, the second pass limits power along the re-encoded tone paths of up to eight of them, in sync-score order. It accounts for drift and inversion without overwriting the waterfall. Both passes together emit up to 32 distinct 77-bit payloads, each once per job.

### Streaming spectrum

Use `push_with_spectrum(pcm, on_candidate, on_spectrum)` instead of `push` when spectrum is needed, and do not feed the same PCM block twice. Each completed FFT first delivers one spectrum row via callback, then delivers candidates produced by that row. Each input block may produce zero or multiple rows; no polling is required. `levels` borrows an existing buffer and is valid only during the callback; copy it to use it afterward. Plain `push` does not need to retain spectrum data.

| Mode | Row interval | Bins | First bin | Bin spacing | First row center time |
|---|---:|---:|---:|---:|---:|
| FT4 | 12 ms | 288 | 125 Hz | 10.4167 Hz | 23 ms |
| FT8 | 80 ms | 432 | 200 Hz | 6.25 Hz | 77 ms |

`Spectrum::center_ms` and `Candidate::start_ms` share the same sample origin and restart after `reset`. Bin `i` is at audio frequency `first_hz + i × step_hz`; inverted mode is also in ascending frequency order. `levels` are `i8` logarithmic powers relative to the row's noise floor, about 0.75 dB per step, clamped to −12..=64, not absolute power. Display range, color, and scroll speed are up to the caller.

### Streaming drift observation and residual

After a successful decode/check, use `candidate.measured_drift()` to get `Some((measured Hz/s, in-frame reference ms))`. It returns `None` when the prediction was retained or restored. `drift_hz_s` is the demodulation tracking value and may incorporate the prior or a local slope; the legacy method `measured_drift_hz_s()` still returns that tracking slope when it differs from the capture prior. To compute a residual, use the paired observation and reference time returned by the new method. Use `drift_ref_ms()` when only the time is needed.

The observation is the frequency change between the centers of the first sync block and the most recently adopted sync block, divided by the time difference. For quadratic frequency variation, this interval's average slope equals the instantaneous slope at its midpoint. The centers of the first, second, and third FT4 sync blocks are at 144, 1728, and 3312 ms within the frame, with reference times of 936 ms or 1728 ms; for FT8 the reference time is 3440 ms. The reference time is independent of when the candidate is delivered. If the prediction is measured from the actual frame start, the residual is `measured − (initial slope + acceleration × reference ms / 1000)`; convert times first if the prediction uses a different origin. The new `Candidate::drift` field distinguishes a retained prediction, an independent observation, and a fallback. When constructing `Candidate` directly without an observation, set `drift: esftx::Drift::Predicted`.

## Encoding and callsign hashing

```rust
use esftx::{CallsignHash, CallsignTable, Mode, Payload};

let cq = Payload::pack("CQ BG7NZL OL63").unwrap();
assert_eq!(Payload::from_bytes(cq.to_bytes()), Some(cq));
assert_eq!(cq.codeword(Mode::Ft8).len(), 174);
assert_eq!(cq.ft8_tones().len(), 79);
assert_eq!(cq.ft4_tones().len(), 105);

let mut calls = CallsignTable::<32>::new();
cq.message_with(&mut calls).unwrap(); // Learn the plaintext callsign.
let reply = Payload::pack("<BG7NZL> PJ4/K1ABC 73").unwrap();
assert_eq!(reply.message_with(&mut calls).unwrap().as_str(), "<BG7NZL> PJ4/K1ABC 73");
assert_eq!(CallsignHash::new("BG7NZL").unwrap().bits22(), 256581);
```

- `pack` accepts uppercase structured messages. Write actual callsigns inside angle brackets, e.g. `<PJ4/K1ABC>`; standard messages use a 22-bit hash and type 4 uses 12 bits. Non-standard plaintext callsigns may be used with `CQ` or paired with an angle-bracketed callsign, the latter optionally with `RRR`, `RR73`, or `73`. Standard reports range from −50 to +50 dB. Combinations that cannot be represented return `EncodeError`; no truncation or silent fallback to free text.
- `Payload::free_text` takes up to 13 characters, and `telemetry` accepts a 71-bit unsigned value. `to_bytes` produces 10 bytes, most significant bit first, with three zero padding bits at the end; `from_bytes` checks the padding bits. `codeword` uses one byte per bit; FT4 is scrambled before CRC calculation. The tone sequence includes all sync blocks, and FT4 also includes the leading and trailing ramp positions with value 0. Waveform generation and device control are handled by upper layers.
- `CallsignTable<N>` is held by the caller and can be shared across frames. `remember` can preload callsigns; `message_with` learns plaintext callsigns after successful resolution. When the table is full, entries are replaced in insertion order, and duplicate insertion does not occupy a new slot. Lookups for 10, 12, or 22 bits all return `None` when the table has no unique match. Unresolved hexadecimal values in angle brackets are for display only; use `Payload` to forward raw payloads.

## Streaming design and boundaries

After polyphase low-pass filtering, FT8 uses 1024 points per symbol; FT4 uses 512 points per symbol, zero-padded to 1024. Both share one 512-point complex FFT workspace, scaled uniformly per window; after extracting power, the workspace is reused for sync pre-screening. Values are normalized to each row's median noise and stored in a non-uniform 4-bit quantization to retain short-term spectrum data. Place the full channel within 300–2800 Hz. Each receiver runs one mode at a time and retains at most 25 hypothesis tracks, without buffering a whole slot. Different timing hypotheses may consume multiple tracks.

- FT4 searches every 12 ms at half a tone spacing. It normally uses a Tukey window, switching to a Hann window for the next window after detecting a strong peak. The first group's data is temporarily stored as a gradually widening narrow spectrum in the soft-decision buffer; the second sync block is searched ±5 tones relative to the prediction, and a frequency-offset peak replaces the slope only if its score after the offset penalty still beats the prediction. When a correction occurs, the 58 unused reserved bytes of the third group preserve the first group's soft decisions extracted along the predicted line. If the third sync block's predicted line scores higher, it restores the original line, the first group's soft decisions, and the corresponding power. The second group cannot be re-read, so its original soft decisions are retained, and the frequency difference between the read position and the restored line at both ends of that group is recorded for retry if decoding fails. Otherwise, if the third sync block confirms a new frequency offset, the last group is tracked using the local slope from the second to third sync block. Linear drift of ±60 Hz/s at zero prior has been verified with synthetic signals; still provide a prior when a reliable estimate is available.
- FT8 searches every 80 ms. For weak signals it may retain adjacent half-symbol timing hypotheses; if frequencies are close and soft decisions are correlated, it combines the first 57 data symbols and uses the earlier-completed track for the last symbol.

Both modes deliver candidates at the end of the last data symbol without waiting for the trailing sync.
The decoder uses layered normalized min-sum, checks all 83 constraints and the CRC, then descrambles the FT4 data bits.

`Decoder::decode` first tries the original soft decisions. Only when an FT4 fallback occurred, the second-group offset exceeds 0.25 tones, and the first decode fails does it retry once with per-symbol down-weighting. Offsets ≤0.25 tones are kept, ≥0.65 tones are set to zero (unknown), with linear weighting in between. Each attempt has its own `iterations` budget; passing 0 performs only one hard-decision check. Use `decode_once` when strictly limiting total iterations; it does not perform the down-weighted retry.

## Receiver resources and limits

`thumbv7em-none-eabihf` Release compiler layout: `Receiver` 13,288 B plus a separate 870 B `Decoder`; `NarrowReceiver` 13,296 B **including LDPC**. The latter reuses capture storage during decoding. Each external `Candidate` costs 208 B and the optional callsign table costs `16 × N + 4` B. Object sizes exclude the stack, queues and other external buffers. On small targets, initialize the receiver statically and call `reset` in place.

The streaming receiver relies on successful capture by the first sync block. Narrowband interference suppression acts on spectral power, not the original waveform. Neither receiver uses prior-message assistance or orbital prediction. SNR is uncalibrated, and synthetic-signal regressions cannot infer real-hardware sensitivity.

Current-version data: [receive performance details](reports/performance.csv) · [Doppler sweep details](reports/doppler.csv) · [FT4 fallback details](reports/recovery.csv) · [narrowband comparison](reports/narrow.csv). Version history: [Changelog](CHANGELOG.md).
Historical archive: [receive test report before dual-slope fallback](reports/2026-12-15.md).

## Rights

Copyright © 2026 bg7nzl <bg7nzl@163.com>. Original code and documentation are released under the [MIT License](./LICENSE).

MIT covers only this project's original code and documentation. This library only handles encoding and decoding of audio, messages, and channel symbols; it does not control a transmitter. Using the FT4/FT8 names or protocol definitions also requires complying with the QEX §9 conditions, including the prohibition on robotic or unattended communication; full conditions are in [Protocol provenance, applicable conditions, and matrix verification](./PROVENANCE.md).
