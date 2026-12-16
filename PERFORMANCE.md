# esftx receive performance

[Receive sweep CSV](reports/performance.csv) (2026-12-16) · [Doppler CSV](reports/doppler.csv) and [FT4 fallback CSV](reports/recovery.csv) (2026-12-15)

Sections 1–5 describe the continuous `Receiver`. For slot decoding see [Narrowband paired measurements](#6-narrowband-paired-measurements).

**Continuous reception uses no fixed DT window.** At −8 dB, FT4 and FT8 decode at every tested point from 3 seconds early to 4 seconds late. If an upper layer cuts audio by slot, whether the first sync block and the last data group are received limits the decodable range. For weak signals, choose a reference threshold according to the required success rate.

The measurements below are host tests with synthetic PCM; they quantify the decoder's requirements on the input signal. They do not measure BT9000 RF sensitivity, real satellite-pass success rate, MCU cycle counts, power consumption, or worst-case interrupt time.

## 1. Weak-signal capability

| Single-signal decode probability | FT4 estimated threshold | FT8 estimated threshold |
|---|---:|---:|
| 50% | −13.4 dB | −17.7 dB |
| 90% | −11.7 dB | −16.4 dB |

There are 160 trials per step, non-inverted, no drift. Frequency, start time, message, and white-noise seed are varied; within each trial the same signal and noise are reused across SNR steps, changing only the noise amplitude. SNR uses a 2500 Hz reference bandwidth. The table below gives direct measurements; thresholds are obtained by linear interpolation of the hit rate between adjacent 1 dB steps and **do not imply 0.1 dB measurement accuracy**.

| FT4 SNR | Hits / 160 | FT8 SNR | Hits / 160 |
|---:|---:|---:|---:|
| −8 dB | 160 | −13 dB | 160 |
| −9 dB | 160 | −14 dB | 160 |
| −10 dB | 158 | −15 dB | 160 |
| −11 dB | 156 | −16 dB | 154 |
| −12 dB | 138 | −17 dB | 130 |
| −13 dB | 107 | −18 dB | 58 |
| −14 dB | 40 | −19 dB | 19 |
| −15 dB | 4 | −20 dB | 1 |
| −16 dB | 0 | −21 dB | 0 |

For example, FT8 hits 58/160 (36.3%) at −18 dB, whereas it hits 154/160 (96.3%) at −16 dB. The lowest SNR at which occasional decoding succeeds is not suitable as a stable receive threshold.

## 2. DT tolerance

This test defines `DT = actual frame start − slot start − 500 ms`; a positive value means late arrival. The FT4 frame start includes the leading ramp. `Candidate::start_ms` is referenced to the first input sample, not UTC; when converting to DT, the slot start must use the same sample origin.

| Input method, −8 dB, no drift | FT4 | FT8 |
|---|---:|---:|
| Continuous input: −3 to +4 s, 100 ms step | 568/568 | 568/568 |
| Continuous input: maximum start-time absolute error | 9 ms | 57 ms |
| Single slot: range where every tested point hits 8/8 | −0.56 to +2.20 s | −0.54 to +2.94 s |
| Single slot: earliest and latest points still hitting | −0.56, +2.20 s | −0.56, +2.98 s |

Each DT uses 8 recordings with different frequencies and noise; the same synthesized recording is only shifted in sampling window. Continuous input retains 4 seconds before and 5 seconds after the slot. A single slot provides only 7.5 seconds or 15 seconds, with no zero padding, and is densified to a 20 ms step over −0.80 to −0.40, +2.00 to +2.40, and +2.70 to +3.20 seconds. FT8 hits 7/8, 7/8, and 2/8 at −0.56, +2.96, and +2.98 seconds respectively.

The ranges above describe only the tested discrete points and cannot be extrapolated to weaker or more crowded signals. The receiver delivers a candidate at the end of the last data symbol without waiting for trailing sync, so a late signal may still decode even if its tail is truncated. Do not call `reset` every slot; reset only after dropped samples, a mode change, or a tuning interruption.

## 3. Frequency coverage and estimation error

Place the full set of tones within 300–2800 Hz. Non-inverted, no drift, −8 dB, each mode selects 241 equally spaced frequencies, varying start time and noise. The lowest tone sweeps from 300 Hz to `2500 − (tone count − 1) × tone spacing`, so the highest tone ends at 2500 Hz.
Errors are counted only for the first matching candidate that decodes successfully; P95 is the `⌈0.95N⌉`-th item after sorting absolute errors in ascending order.

| Metric | FT4 | FT8 |
|---|---:|---:|
| Tone spacing / search frequency step | 20.833 / 10.417 Hz | 6.25 / 6.25 Hz |
| Search time step | 12 ms | 80 ms |
| Hits | 241/241 | 240/241 |
| Start-time absolute error P95 / max | 7 / 9 ms | 46 / 63 ms |
| Logical zero-tone frequency absolute error P95 / max | 3.32 / 6.82 Hz | 0.69 / 2.00 Hz |

In inverted mode the logical zero tone is at the high-frequency end; the drift sign is still defined relative to the received audio. Search step is not measurement error.

## 4. Drift, inversion, and curvature

The audio base frequency is generated as `f(t) = f₀ + vt + ½at²`, with `t` measured from the frame start. `v` is in Hz/s and `a` in Hz/s². Non-inverted and inverted modes are tested separately, with 12 trials per condition. The `Config::drift_hz_s` clamp of ±100 Hz/s is an input limit, not zero-prior capture capability. Neither mode has an acceleration prior.

### Linear drift (a = 0)

Each row combines rising and falling drift directions. The accurate-prior and prior-offset columns combine non-inverted and inverted modes; the offset column includes both `v − 20` and `v + 20`. A ±20 Hz/s prior offset was not tested for FT8.

| Mode | SNR | Actual drift | Zero prior, non-inverted | Zero prior, inverted | Accurate prior | Prior offset ±20 Hz/s |
|---|---:|---:|---:|---:|---:|---:|
| FT4 | −4 dB | ±60 Hz/s | 24/24 | 24/24 | 48/48 | 96/96 |
| FT4 | −8 dB | ±30 Hz/s | 24/24 | 24/24 | 48/48 | 96/96 |
| FT4 | −8 dB | ±60 Hz/s | 23/24 | 24/24 | 48/48 | 96/96 |
| FT4 | −10 dB | ±60 Hz/s | 23/24 | 21/24 | 48/48 | 95/96 |
| FT8 | −12 dB | ±1 Hz/s | 23/24 | 24/24 | 48/48 | — |

### Curvature (accurate initial slope provided)

Combines non-inverted and inverted spectra, and both signs of acceleration. FT4 initial slopes are 0, ±30, and ±60 Hz/s; FT8 initial slopes are 0 and ±1 Hz/s. The acceleration magnitudes in the two columns differ.

| FT4 acceleration | −8 dB hits | FT8 acceleration | −12 dB hits |
|---:|---:|---:|---:|
| 0 | 120/120 | 0 | 72/72 |
| ±0.5 | 240/240 | ±0.025 | 144/144 |
| ±1 | 239/240 | ±0.05 | 144/144 |
| ±2 | 238/240 | ±0.1 | 137/144 |
| ±4 | 213/240 | ±0.2 | 97/144 |
| ±8 | 36/240 | ±0.5 | 0/144 |

Also tested: FT4 mid-frame reversal, `v = −2.52a`, where the slope crosses zero at 2.52 seconds. At −8 dB with zero prior, ±2, ±4, and ±8 Hz/s² hit 48/48, 46/48, and 8/48 respectively. The complete Doppler matrix contains 1,604 groups and 19,248 runs, with 15,159 hits and no erroneous payloads. The matrix includes extreme conditions; the overall hit rate does not represent real pass success rate.

### FT4 prior error and fallback

Non-inverted, configured slope ±55 Hz/s, 64 trials per combination. The actual slope in the second column equals the configured slope; the third column adds ±20 Hz/s to the configuration, so the actual slope is ±35 or ±75 Hz/s. The last column replaces only symbols 34–37 with a sync block shifted by ±15.84 or ±31.68 Hz to simulate a second-sync false capture; all other symbols are always generated using the configured slope. This is an artificial stress test and cannot be used to infer the probability of false capture or fallback in a real channel. The denominator is all inputs, not only candidates that triggered fallback.

| SNR | Accurate prior | Prior error ±20 Hz/s | Accurate prior, second sync block offset |
|---:|---:|---:|---:|
| −6 dB | 128/128 | 256/256 | 128/128 |
| −8 dB | 128/128 | 255/256 | 122/128 |
| −10 dB | 126/128 | 248/256 | 105/128 |
| −12 dB | 110/128 | 186/256 | 9/128 |

On fallback, the first group is restored using the configured slope. The second group keeps its original soft decisions for the first decode attempt, because they may still be correct when the real drift reverses. Only when the first decode fails and the fallback offset exceeds the threshold does it reduce weights according to each second-group symbol's distance from the restored line and retry once. Both attempts require LDPC and CRC to pass.

## 5. Strong neighbors, multiple stations, and false alarms

### Strong neighbor

The target is at 0 dB and the neighbor is 20 or 26 dB stronger; both start simultaneously with different payloads. Each cell has 48 trials, with the neighbor 24 above and 24 below. The spacing is the frequency difference between the two lowest tones; the table counts only the weak station.

| Mode | Spacing (tones) | Spacing (Hz) | +20 dB | +26 dB |
|---|---:|---:|---:|---:|
| FT4 | 4.5 | 93.75 | 5/48 | 0/48 |
| FT4 | 5.5 | 114.58 | 48/48 | 48/48 |
| FT4 | 7 | 145.83 | 48/48 | 48/48 |
| FT4 | 9 | 187.50 | 48/48 | 48/48 |
| FT8 | 8.5 | 53.13 | 29/48 | 0/48 |
| FT8 | 9.5 | 59.38 | 47/48 | 31/48 |
| FT8 | 11 | 68.75 | 48/48 | 48/48 |
| FT8 | 13 | 81.25 | 48/48 | 48/48 |

### Simultaneous reception

Each station is at +10 dB, equal amplitude, starting simultaneously with different payloads, evenly spaced across a 2352 Hz span. Each step has 12 slots, varying start time, overall frequency shift, and noise. The denominator is transmitted station instances, not slots.

| Stations per slot | Spacing | FT4 hits | FT8 hits |
|---:|---:|---:|---:|
| 6 | 470.4 Hz | 72/72 | 72/72 |
| 12 | 213.82 Hz | 144/144 | 144/144 |
| 18 | 138.35 Hz | 216/216 | 216/216 |
| 25 | 98 Hz | 300/300 | 300/300 |

Each input above starts with a fresh receiver. The 25 tracks are a capacity limit, not a guarantee: different timing hypotheses can consume multiple tracks. A separate regression, `crowded_ft8_across_slots`, keeps one receiver running for three consecutive slots with staggered starts, two signal levels and new payloads each slot. It requires at least 18 of 25 messages in every slot, in both spectrum directions.

### Pure noise

FT4 and FT8 each received 512 independently generated full-slot white-noise segments, both yielding **0 candidates and 0 erroneous payloads**.
This does not prove zero false alarms in real channels. Under an independent identically distributed binomial model, zero events give a one-sided 95% upper bound of `1 − 0.05^(1/512) ≈ 0.58%` on the per-slot false-alarm probability, applicable only to this noise model.

## 6. Narrowband paired measurements

The [paired sweep](reports/narrow.csv) uses the same 1,600 synthetic slot recordings for both receivers. Each combination of mode and input SNR uses 160 trials at 24 kHz, non-inverted, zero drift, 20 LDPC iterations per attempt. The lowest tone varies from 1120.13 to below 1780.13 Hz and the start from 420 to 579 ms. The narrow receiver is centred at 1500 Hz. These frequencies and the iteration limit differ from section 1.

| Mode | SNR | Stream hits | Narrow hits | P95 start error, stream / narrow | P95 frequency error, stream / narrow |
|---|---:|---:|---:|---:|---:|
| FT4 | −8 dB | 160 | 160 | 8 / 3 ms | 3.37 / 2.26 Hz |
| FT4 | −12 dB | 149 | 160 | 9 / 5 ms | 5.69 / 2.55 Hz |
| FT4 | −13 dB | 116 | 151 | 8 / 5 ms | 5.69 / 3.41 Hz |
| FT4 | −14 dB | 54 | 105 | 8 / 6 ms | 5.35 / 3.91 Hz |
| FT4 | −15 dB | 3 | 27 | 4 / 3 ms | 2.38 / 3.37 Hz |
| FT8 | −8 dB | 159 | 160 | 45 / 9 ms | 0.72 / 0.55 Hz |
| FT8 | −16 dB | 153 | 158 | 65 / 16 ms | 1.66 / 0.78 Hz |
| FT8 | −17 dB | 133 | 146 | 60 / 14 ms | 2.01 / 0.84 Hz |
| FT8 | −18 dB | 59 | 100 | 49 / 15 ms | 1.43 / 1.01 Hz |
| FT8 | −19 dB | 11 | 30 | 58 / 11 ms | 1.25 / 1.47 Hz |

P95 is computed on each receiver's own successful decodes, not just shared hits. After CRC verification the narrow receiver uses the known tones to refine the frame-start frequency without changing the sync-based drift measurement. The sweep rejects any unexpected payload. It does not measure frequency or timing errors on missed messages.

This single-station sweep does not measure interference suppression. Separate [narrowband regressions](tests/receiver/narrow.rs) require both payloads with a 12 dB stronger drifting neighbour at 37.5 Hz separation (FT8) or about 72.9 Hz (FT4), in both spectrum directions. They check that stepped and blocking decoding agree and that replay leaves the capture intact.

Clipping tests use FT8 at DT −2200 and +3400 ms with +1 Hz/s drift, and FT4 at DT −1100 and +2450 ms with +60 Hz/s drift. They check the missing soft bits and the shortened drift measurement baseline. These are selected test points, not guaranteed DT limits. The continuous receiver's Doppler matrix and DT limits do not apply to the narrow receiver.

## 7. Reproduction and resources

Linux x86_64, Rust 1.99.1, Release. All sweeps use 24 kHz mono `i16`, GFSK and full-sample-bandwidth white Gaussian noise. The three streaming sweeps use 192 samples per block and at most 25 LDPC iterations per attempt. The paired sweep feeds each slot as one chunk. Except for cases with deliberately replaced sync blocks, single-signal waveforms maintain continuous phase. A hit requires passing checks and matching the expected 77-bit payload; each target counts once per input. SNR is set by the synthesizer and is not back-calculated from the uncalibrated `Candidate::snr_db`. Regular regressions also cover 12 kHz.

Run from the project root. The commands below write to a temporary directory and do not overwrite data in the repository:

```sh
cargo test --release --offline --locked
out=$(mktemp -d)
ESFTX_REPORT_DIR="$out" cargo test --release --offline --locked --test receiver -- --ignored --test-threads=1
diff -u reports/performance.csv "$out/performance.csv"
diff -u reports/doppler.csv "$out/doppler.csv"
diff -u reports/recovery.csv "$out/recovery.csv"
diff -u reports/narrow.csv "$out/narrow.csv"
```

- [Receive sweep](tests/receiver/performance.rs): 434 groups, 8,354 inputs. `setting` is interpreted as dB, ms, half-tone spacing, or station count according to `case`. `inputs` is the number of inputs, `targets` is transmitted station instances, `hits` is the number of hits, `candidates` is the number of candidates before decoding, and `unexpected` is the number of valid payloads not belonging to any known transmitter. Error columns are blank when there are no hits.
- [Doppler sweep](tests/receiver/doppler.rs): `initial_hz_s` is the actual initial slope of the synthesized signal; `prior_hz_s` is the predicted value passed to the receiver. Do not confuse either with candidate field names.
- [Fallback study](tests/receiver/performance.rs): 32 groups, 2,048 inputs. `offset_hz_s` is actual slope minus configured slope; `decoy` marks whether sync blocks were replaced. `hit_mask_hex` records 64 hit/miss results bit by bit starting from the least significant bit, allowing case-by-case checking with the same message, frequency, timing, and noise.
- `thumbv7em-none-eabihf`, `nightly-2026-10-01`, Cortex-M4, `opt-level=z`:
  `Receiver` 13,288 B plus `Decoder` 870 B, or `NarrowReceiver` 13,296 B including LDPC. Each `Candidate` is 208 B; optional
  `CallsignTable<N>` is `16 × N + 4` B. Object sizes exclude call stacks and external buffers.
