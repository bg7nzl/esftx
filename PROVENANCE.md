# esftx provenance record

The original implementation and documentation of this project are released under the [MIT License](LICENSE); copyright holder: bg7nzl <bg7nzl@163.com>. MIT covers only this project's original code and documentation and does not alter the existing terms of protocol parameters, QEX reference data, third-party names, or other pre-existing material. The third-party materials and protocol usage conditions recorded here are independent of MIT and are not additional MIT restrictions. `checks.txt` is derived from `parity.dat` in the QEX reference package and makes no claim to original expression; `parity.dat` is reference data covered by the conditional public-domain declaration in QEX §9. Using FT4/FT8 protocol definitions or names still requires complying with the QEX §9 conditions below.
The following distinguishes original implementations, numbers required for interoperability, and external verification tools.

## Protocol

Steve Franke (K9AN), Bill Somerville (G4WJS), Joe Taylor (K1JT),
[The FT4 and FT8 Communication Protocols](https://wsjt.sourceforge.io/FT4_FT8_QEX.pdf),
QEX, July/August 2020.

- §2, Tables 1/2, Appendix A, Table 7: 77-bit fields, callsign space, callsign hashes, grid locators, and the FT4 XOR sequence.
- §3: calculate CRC-14 after appending five zeros to the 77 bits; polynomial `0x2757`, or `0x6757` including the x^14 term; LDPC(174,91).
- §4–5, Tables 3/4: bit-to-tone mapping, sync sequences, symbol lengths, and GFSK parameters.
- §9: the authors made a conditional public-domain declaration for the protocol description and reference material [14],
  **which does not place the WSJT-X source code or paper layout in the public domain**. The QEX paper PDF is marked
  "Reprinted with permission; copyright ARRL"; this repository contains no paper text, PDF, or layout, and records only the protocol facts required for interoperability.

Under §9, using the FT4/FT8 names requires complying with the protocol definition; robotic or unattended communication is explicitly prohibited; multi-stream operation such as DXpedition Mode must follow the WSJT-X 2.1 User Guide specified therein; reserved message types must not be assigned new meanings without permission. Non-compliant automatic or multi-stream systems cannot use those names and must be incompatible with the protocol as required by the original text. This project only handles encoding and decoding of audio, messages, and channel symbols; it does not control a transmitter, conduct communication, or assign new meanings to reserved types. These conditions are prerequisites for using FT4/FT8 protocol definitions or names and are not additional MIT terms; integrators should independently review whether the complete system complies with these conditions.

## Sole external matrix input

The only source is [QEX reference material 14](https://www.arrl.org/files/file/QEX%20Binaries/2020/ft4_ft8_protocols.tgz) published by ARRL. Archive SHA-256: `19d680a2676490a829245b90d386b72c8f2ea857fcaff3c872a7bcd9ba784f84`.
`ft4_ft8_public/parity.dat` SHA-256: `a9a1e1cd67d3c83b078c16d2ad83807ce6f5a6aaf84839a2cf5875353909085e`.

`tools/check_matrix.py` reads the 174 triplets from `parity.dat`, reverse-indexes them by parity relation, converts to zero-based bit indices, sorts first by row weight and then by bit index, and generates `checks.txt`. It verifies all parity equations for the 91 basis vectors using only `generator.dat`. `build.rs` builds `[A | B]` from `checks.txt` and eliminates the right 83 columns to the identity matrix over GF(2), producing the `B⁻¹A` needed for encoding. Each parity bit corresponds to three `u32` masks. The build does not run Python and does not access the network.

Optional verification (project root, Python 3 stdlib):

```sh
curl -fsSL 'https://www.arrl.org/files/file/QEX%20Binaries/2020/ft4_ft8_protocols.tgz' |
  python3 tools/check_matrix.py
```

Add `--print` to output the reconstructed full `checks.txt`. If the archive digest changes, first verify the source and contents.

## Implementation and interoperability

- esftx was originally designed and optimized for the FT4/FT8 receive task on BT9000 (Cortex-M4F), and is now released as a standalone `no_std` library; the protocol and algorithms do not depend on BT9000-specific peripherals, and the receiver size and resource budget reflect that target constraint.
- esftx is a Rust receive and message encoding/decoding library for embedded devices. The streaming receiver processes audio block by block, performing spectrum analysis, sync search, and signal tracking in fixed-size buffers. A separate narrowband receiver stores about 800 Hz of compressed spectra for one FT4 or FT8 slot, then searches and decodes after capture, reusing that fixed-size buffer.
- Callsign hashing multiplies the left-aligned, space-padded 11-digit base-38 number by `47055833459` and takes the top 22, 12, or 10 bits of the low 64 bits of the product. Plaintext callsigns in type 4 are right-aligned.
- `build.rs` generates resampling coefficients and twiddle factors from window, sinc, and sine definitions; the rest of the implementation uses generic mathematical methods such as real FFTs, log spectra, peak interpolation, and layered normalized min-sum. These methods, protocol parameters, names, and external tools are not original expressions of this project, and this project claims no rights in them.
- Interoperability checks use the external Ubuntu `wsjtx` package `2.7.0~rc3+repack-1build2`, running only `ft8code`, `ft4code`, and `ft8sim`. The bit strings and tone sequences in tests are numeric results for chosen messages, e.g. `ft8code 'CQ BG7NZL OL63'`. These programs are not linked, packaged, or required to be installed. Modern implementations interpret code points +51 to +70 as −50 to −31 dB, overlapping the paper's reported range; this library adopts the modern device interpretation while raw bits remain readable. Standard-message `RR73` is encoded as acknowledgment code 32403; the identically named grid 32373 also displays as `RR73`.
- The test synthesizer performs elimination over GF(2) itself to compute parity bits and generates audio by numerical integration of a Gaussian kernel. Tests do not require any recordings, external encoders, or third-party crates.

Before accepting any future contributions, verify their provenance and MIT license compatibility.
