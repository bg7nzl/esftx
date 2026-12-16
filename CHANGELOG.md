# Changelog

## 0.1.3 — 2026-12-16

### Added

`NarrowReceiver::push_with_spectrum` reports each completed capture row (`first_hz`, `step_hz`, floor-relative levels) for a display. `push` is unchanged. Capture, search, and the published measurements are unchanged.

## 0.1.2 — 2026-12-16

### Added

`NarrowReceiver` for FT8 and FT4 slot decoding around a selectable audio centre. It retains about 800 Hz of compressed spectra, follows Doppler drift across sync blocks and treats clipped data as erasures. Call `decode` for blocking operation or `start_decode` and `decode_step` to yield between steps. Capture and decoding share storage, keeping LDPC inside the 13 KiB receiver limit.

If the first pass verifies any messages, a second pass limits power along the re-encoded tone paths of up to eight of them. Regressions require both payloads with a neighbour 12 dB stronger at 37.5 Hz separation (FT8) or about 72.9 Hz (FT4), in both spectrum directions. That check is separate from the single-station sweep.

On the same 160 synthetic slots, narrowband hits are 105/160 against streaming 54/160 for FT4 at −14 dB, and 100/160 against 59/160 for FT8 at −18 dB. All five signal levels are in the [paired measurements](PERFORMANCE.md#6-narrowband-paired-measurements). The streaming public interface is unchanged, and so are the measurements in sections 1–5.

## 0.1.1 — 2026-12-16

### Fixed

Crowded FT8 reception. When several 75 Hz bands stay about 12 dB above the floor, sync scoring compares each Costas tone with competing tones. Repeated locks on one station are suppressed, including the middle sync. After ten data symbols, a weak tone margin lowers a track's rank and a confident margin raises it. A finished track in a crowded passband stays reserved through the trailing Costas block, so that block is not opened as the next frame.

On a fresh receiver, equal-level FT8 stations spaced across 2352 Hz now decode in full: 6 stations 72/72, 12 stations 144/144, 18 stations 216/216, and 25 stations 300/300. One receiver kept for three slots, with staggered starts, two levels, and a new payload on each frequency, must decode at least 18 of 25 messages in every slot, in both spectrum directions. Details are in [PERFORMANCE.md](PERFORMANCE.md).

The public interface, the 25-track limit, and the 13 KiB receiver ceiling are unchanged. Single-signal, drift, inversion, and strong-neighbor results are unchanged.

## 0.1.0 — 2026-12-16

Initial public release.
