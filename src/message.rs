// Copyright (c) 2026 bg7nzl <bg7nzl@163.com>
use crate::{callsign, CallsignTable};

pub(crate) const TEXT: &[u8] = b" 0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ+-./?";
pub(crate) const LETTERS: &[u8] = b" ABCDEFGHIJKLMNOPQRSTUVWXYZ";
pub(crate) const HASH_BASE: u32 = 2_063_592;
pub(crate) const CALL_BASE: u32 = 6_257_896;
const ACK: [&[u8]; 4] = [b"", b" RRR", b" RR73", b" 73"];

/// The 77 unwhitened bits; bit 76 is the first on the wire.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Payload(pub(crate) u128);

impl Payload {
    pub const fn from_bits(bits: u128) -> Option<Self> {
        if bits >> 77 == 0 {
            Some(Self(bits))
        } else {
            None
        }
    }

    pub const fn bits(self) -> u128 {
        self.0
    }

    /// Ten bytes, most significant bit first, with three trailing zero bits.
    pub fn to_bytes(self) -> [u8; 10] {
        (self.0 << 3).to_be_bytes()[6..].try_into().unwrap()
    }

    /// Reject nonzero padding rather than discarding bits silently.
    pub fn from_bytes(bytes: [u8; 10]) -> Option<Self> {
        if bytes[9] & 7 != 0 {
            return None;
        }
        let mut buf = [0; 16];
        buf[6..].copy_from_slice(&bytes);
        Some(Self(u128::from_be_bytes(buf) >> 3))
    }

    /// Render supported messages. Unknown layouts remain available as raw bits.
    pub fn message(self) -> Option<Message> {
        self.message_with(&mut CallsignTable::<0>::new())
    }

    /// Resolve known hashes, then learn explicit calls from a successful parse.
    pub fn message_with<const N: usize>(self, calls: &mut CallsignTable<N>) -> Option<Message> {
        let mut text = Message {
            bytes: [0; 40],
            len: 0,
        };
        let kind = self.0 & 7;
        let fields = self.0 >> 3;
        match kind {
            0 if fields & 7 == 0 => {
                let n = fields >> 3;
                let bytes = expand::<13>(&mut [(n >> 52) as u32, limb(n >> 26), limb(n)], TEXT)?;
                text.append(trim(&bytes)?.as_bytes())?;
            }
            0 if fields & 7 == 5 => {
                // Three 24-bit groups keep the digit loop on a 32-bit register.
                let n = fields >> 3;
                text.hex((n >> 48) as u32, 6)?;
                text.hex((n >> 24) as u32, 6)?;
                text.hex(n as u32, 6)?;
            }
            1 | 2 => {
                let suffix = if kind == 1 { "/R" } else { "/P" };
                let a = (fields >> 45) as u32;
                let b = ((fields >> 16) & 0x1fff_ffff) as u32;
                text.station(a, suffix, calls)?;
                let split = text.len as usize;
                text.append(b" ")?;
                text.station(b, suffix, calls)?;
                let end = text.len as usize;
                text.exchange(fields as u16)?;
                if a >> 1 >= CALL_BASE {
                    calls.remember(&text.as_str()[..split]);
                }
                if b >> 1 >= CALL_BASE {
                    calls.remember(&text.as_str()[split + 1..end]);
                }
            }
            4 => {
                let n = fields >> 4;
                // The cast keeps exactly the upper 32 bits of the 58-bit call.
                let bytes = expand::<11>(&mut [(n >> 26) as u32, limb(n)], callsign::ALPHABET)?;
                let call = trim(&bytes)?;
                if call.contains(' ') {
                    return None;
                }
                if fields & 1 != 0 {
                    text.append(b"CQ ")?;
                    text.append(call.as_bytes())?;
                } else {
                    let hash = (fields >> 62) as u16;
                    if fields & 8 != 0 {
                        text.append(call.as_bytes())?;
                        text.append(b" ")?;
                    }
                    text.hashed(calls.resolve12(hash), u32::from(hash), 3)?;
                    if fields & 8 == 0 {
                        text.append(b" ")?;
                        text.append(call.as_bytes())?;
                    }
                    text.append(ACK[((fields >> 1) & 3) as usize])?;
                }
                calls.remember(call);
            }
            _ => return None,
        }
        Some(text)
    }
}

// The largest radix is 42. A remainder therefore needs at most six bits,
// leaving 26 bits per subsequent limb for short division on a 32-bit MCU.
fn limb(n: u128) -> u32 {
    n as u32 & ((1 << 26) - 1)
}

fn expand<const N: usize>(number: &mut [u32], alphabet: &[u8]) -> Option<[u8; N]> {
    let radix = alphabet.len() as u32;
    debug_assert!((2..=64).contains(&radix));
    let mut out = [0; N];
    for ch in out.iter_mut().rev() {
        let mut carry = 0;
        for part in &mut *number {
            let dividend = (carry << 26) | *part;
            *part = dividend / radix;
            carry = dividend % radix;
        }
        *ch = alphabet[carry as usize];
    }
    number.iter().all(|&x| x == 0).then_some(out)
}

fn trim(bytes: &[u8]) -> Option<&str> {
    let s = core::str::from_utf8(bytes).ok()?.trim_matches(' ');
    (!s.is_empty()).then_some(s)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    bytes: [u8; 40],
    len: u8,
}

impl Message {
    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.bytes[..self.len as usize]).unwrap()
    }

    fn reserve(&mut self, count: usize) -> Option<&mut [u8]> {
        let start = self.len as usize;
        let end = start + count;
        let dst = self.bytes.get_mut(start..end)?;
        self.len = end as u8;
        Some(dst)
    }

    fn append(&mut self, bytes: &[u8]) -> Option<()> {
        self.reserve(bytes.len())?.copy_from_slice(bytes);
        Some(())
    }

    // Emit exactly the low `width` nibbles, including leading zeroes.
    fn hex(&mut self, mut value: u32, width: usize) -> Option<()> {
        for dst in self.reserve(width)?.iter_mut().rev() {
            *dst = b"0123456789ABCDEF"[(value & 15) as usize];
            value >>= 4;
        }
        Some(())
    }

    fn decimal(&mut self, mut value: u16, width: usize) -> Option<()> {
        for dst in self.reserve(width)?.iter_mut().rev() {
            *dst = b'0' + (value % 10) as u8;
            value /= 10;
        }
        Some(())
    }

    fn hashed(&mut self, name: Option<&str>, hash: u32, width: usize) -> Option<()> {
        self.append(b"<")?;
        if let Some(name) = name {
            self.append(name.as_bytes())?;
        } else {
            self.hex(hash, width)?;
        }
        self.append(b">")
    }

    fn station<const N: usize>(
        &mut self,
        field: u32,
        suffix: &str,
        calls: &CallsignTable<N>,
    ) -> Option<()> {
        let id = field >> 1;
        match id {
            0..=2 => self.append(["DE", "QRZ", "CQ"][id as usize].as_bytes())?,
            3..=1002 => {
                self.append(b"CQ ")?;
                self.decimal((id - 3) as u16, 3)?;
            }
            1004..=532443 => {
                let prefix = expand::<4>(&mut [id - 1003], LETTERS)?;
                let modifier = trim(&prefix)?;
                if prefix[3] == b' ' || modifier.contains(' ') {
                    return None;
                }
                self.append(b"CQ ")?;
                self.append(modifier.as_bytes())?;
            }
            HASH_BASE..CALL_BASE => {
                let hash = id - HASH_BASE;
                self.hashed(calls.resolve22(hash), hash, 6)?;
            }
            CALL_BASE.. => {
                let mut n = id - CALL_BASE;
                let mut call = [b' '; 6];
                for c in call[3..].iter_mut().rev() {
                    *c = LETTERS[(n % 27) as usize];
                    n /= 27;
                }
                call[2] = b'0' + (n % 10) as u8;
                call[1] = callsign::ALPHABET[1 + (n / 10 % 36) as usize];
                call[0] = callsign::ALPHABET[(n / 360) as usize];
                let name = trim(&call)?;
                if name.contains(' ') {
                    return None;
                }
                if let Some(rest) = name.strip_prefix("3D0") {
                    self.append(b"3DA0")?;
                    self.append(rest.as_bytes())?;
                } else if call[0] == b'Q' && call[1].is_ascii_alphabetic() {
                    self.append(b"3X")?;
                    self.append(&name.as_bytes()[1..])?;
                } else {
                    self.append(name.as_bytes())?;
                }
            }
            _ => return None,
        }
        if field & 1 != 0 {
            if id < HASH_BASE {
                return None;
            }
            self.append(suffix.as_bytes())?;
        }
        Some(())
    }

    fn exchange(&mut self, field: u16) -> Option<()> {
        let roger = field & 0x8000 != 0;
        let g = field & 0x7fff;
        match g {
            0..=32399 => {
                let a = b'A' + (g / 1800) as u8;
                let b = b'A' + (g / 100 % 18) as u8;
                if roger {
                    self.append(b" R")?;
                }
                self.append(&[b' ', a, b])?;
                self.decimal(g % 100, 2)?;
            }
            32401..=32404 if !roger => self.append(ACK[(g - 32401) as usize])?,
            32405..=32534 => {
                let mut db = g as i16 - 32435;
                // Current on-air convention reuses +51..+70 for -50..-31.
                if (51..=70).contains(&db) {
                    db -= 101;
                }
                self.append(if roger { b" R" } else { b" " })?;
                self.append(if db < 0 { b"-" } else { b"+" })?;
                self.decimal(db.unsigned_abs(), 2)?;
            }
            _ => return None,
        }
        Some(())
    }
}

// Compatibility for callers; payload rendering itself needs no formatter.
impl core::fmt::Write for Message {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        self.append(s.as_bytes()).ok_or(core::fmt::Error)
    }
}

impl core::fmt::Display for Message {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(self.as_str())
    }
}
