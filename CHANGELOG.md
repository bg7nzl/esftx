# Changelog

## 0.1.1 — 2026-12-16

### Fixed

Crowded FT8 reception. When several 75 Hz bands stay about 12 dB above the floor, sync scoring compares each Costas tone with competing tones. Repeated locks on one station are suppressed, including the middle sync. After ten data symbols, a weak tone margin lowers a track's rank and a confident margin raises it. A finished track in a crowded passband stays reserved through the trailing Costas block, so that block is not opened as the next frame.

On a fresh receiver, equal-level FT8 stations spaced across 2352 Hz now decode in full: 6 stations 72/72, 12 stations 144/144, 18 stations 216/216, and 25 stations 300/300. One receiver kept for three slots, with staggered starts, two levels, and a new payload on each frequency, must decode at least 18 of 25 messages in every slot, in both spectrum directions. Details are in [PERFORMANCE.md](PERFORMANCE.md).

The public interface, the 25-track limit, and the 13 KiB receiver ceiling are unchanged. Single-signal, drift, inversion, and strong-neighbor results are unchanged.

## 0.1.0 — 2026-12-16

Initial public release.
