// Copyright (c) 2026 bg7nzl <bg7nzl@163.com>
use crate::{
    callsign::{call_number, ALPHABET},
    message::{CALL_BASE, HASH_BASE, LETTERS, TEXT},
    CallsignHash, Payload,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EncodeError {
    Layout,
    Callsign,
    MixedSuffixes,
    Exchange,
    FreeText,
    Telemetry,
}

impl Payload {
    /// Pack an uppercase structured message (types 1, 2 and 4). Enclose
    /// a call to be hashed in `<...>`. Never falls back to truncated text.
    pub fn pack(message: &str) -> Result<Self, EncodeError> {
        let mut words = message.split_ascii_whitespace();
        let first = words.next().ok_or(EncodeError::Layout)?;
        let mut second = words.next().ok_or(EncodeError::Layout)?;
        let token = match first {
            "DE" => Some(0),
            "QRZ" => Some(1),
            "CQ" => Some(if let Some(id) = modifier(second) {
                second = words.next().ok_or(EncodeError::Callsign)?;
                id
            } else {
                2
            }),
            _ => None,
        };
        let extra = words.next().unwrap_or("");
        let grid = words.next();
        if words.next().is_some() || (grid.is_some() && extra != "R") {
            return Err(EncodeError::Layout);
        }
        let a = token.map(|id| (id * 2, None)).or_else(|| station(first));
        let b = station(second);
        if let (Some((a, sa)), Some((b, sb))) = (a, b) {
            if sa.is_some() && sb.is_some() && sa != sb {
                return Err(EncodeError::MixedSuffixes);
            }
            if b >> 1 < CALL_BASE && a >> 1 < CALL_BASE {
                return Err(EncodeError::Callsign);
            }
            let kind = if sa.or(sb) == Some(b'P') { 2 } else { 1 };
            let ex = exchange(extra, grid).ok_or(EncodeError::Exchange)?;
            return Ok(Self(
                (u128::from(a) << 48) | (u128::from(b) << 19) | (u128::from(ex) << 3) | kind,
            ));
        }
        // Type 4: one explicit 58-bit call, and either CQ or a 12-bit hash.
        let (plain, hash, flags) = if token == Some(2) {
            if !extra.is_empty() {
                return Err(EncodeError::Exchange);
            }
            (second, second, 1u8)
        } else if let Some(hash) = bracketed(first) {
            (second, hash, 0)
        } else if let Some(hash) = bracketed(second) {
            (first, hash, 8)
        } else {
            return Err(EncodeError::Callsign);
        };
        let ack = ["", "RRR", "RR73", "73"]
            .iter()
            .position(|&s| s == extra)
            .ok_or(EncodeError::Exchange)?;
        if !looks_like_call(plain) {
            return Err(EncodeError::Callsign);
        }
        let number = call_number(plain).ok_or(EncodeError::Callsign)?;
        let h = CallsignHash::new(hash).ok_or(EncodeError::Callsign)?;
        Ok(Self(
            (u128::from(h.bits12()) << 65)
                | (u128::from(number) << 7)
                | (u128::from(flags) << 3)
                | ((ack as u128) << 4)
                | 4,
        ))
    }

    /// Type 0.0: up to 13 characters in the base-42 alphabet.
    pub fn free_text(text: &str) -> Result<Self, EncodeError> {
        if !(1..=13).contains(&text.len()) || text.trim_matches(' ').is_empty() {
            return Err(EncodeError::FreeText);
        }
        let n = text
            .bytes()
            .try_fold(0u128, |n, ch| {
                let digit = TEXT.iter().position(|&c| c == ch)?;
                Some(n * 42 + digit as u128)
            })
            .ok_or(EncodeError::FreeText)?;
        Ok(Self(n << 6))
    }

    /// Type 0.5: an unsigned 71-bit telemetry value.
    pub fn telemetry(value: u128) -> Result<Self, EncodeError> {
        if value >> 71 != 0 {
            return Err(EncodeError::Telemetry);
        }
        Ok(Self((value << 6) | (5 << 3)))
    }
}

fn modifier(word: &str) -> Option<u32> {
    if word.len() == 3 && word.bytes().all(|b| b.is_ascii_digit()) {
        Some(3 + word.parse::<u32>().ok()?)
    } else if (1..=4).contains(&word.len()) && word.bytes().all(|b| b.is_ascii_uppercase()) {
        Some(
            1003 + word
                .bytes()
                .fold(0, |n, b| n * 27 + u32::from(b - b'A' + 1)),
        )
    } else {
        None
    }
}

fn looks_like_call(word: &str) -> bool {
    word.bytes().any(|b| b.is_ascii_digit()) && word.bytes().any(|b| b.is_ascii_uppercase())
}

fn bracketed(word: &str) -> Option<&str> {
    word.strip_prefix('<')?
        .strip_suffix('>')
        .filter(|s| looks_like_call(s))
}

// Return the complete 29-bit station field and any suffix that constrains i3.
fn station(word: &str) -> Option<(u32, Option<u8>)> {
    if let Some(call) = bracketed(word) {
        let id = HASH_BASE + CallsignHash::new(call)?.bits22();
        return Some((id * 2, None));
    }
    let (name, suffix) = match word.as_bytes() {
        [stem @ .., b'/', s @ (b'R' | b'P')] => (stem, Some(*s)),
        bytes => (bytes, None),
    };
    // The two extended prefixes share the reserved 3D0 and Q-letter spaces.
    let (a, b, d, tail) = match name {
        [b'3', b'D', b'A', b'0', rest @ ..] => (b'3', b'D', b'0', rest),
        [b'3', b'X', c @ b'A'..=b'Z', d, rest @ ..] => (b'Q', *c, *d, rest),
        [b'3', b'D', b'0', ..] | [b'Q', b'A'..=b'Z', ..] => return None,
        [a, b, d @ b'0'..=b'9', rest @ ..] => (*a, *b, *d, rest),
        [b, d, rest @ ..] => (b' ', *b, *d, rest),
        _ => return None,
    };
    if !d.is_ascii_digit() || !(1..=3).contains(&tail.len()) {
        return None;
    }
    let index = |alphabet: &[u8], ch| alphabet.iter().position(|&c| c == ch).map(|i| i as u32);
    let prefix = index(&ALPHABET[..37], a)? * 36 + index(&ALPHABET[1..37], b)?;
    let mut n = prefix * 10 + u32::from(d - b'0');
    for i in 0..3 {
        n = n * 27 + index(LETTERS, tail.get(i).copied().unwrap_or(b' '))?;
    }
    Some(((CALL_BASE + n) * 2 + u32::from(suffix.is_some()), suffix))
}

fn exchange(word: &str, grid: Option<&str>) -> Option<u16> {
    if grid.is_none() {
        if let Some(i) = ["", "RRR", "RR73", "73"].iter().position(|&s| s == word) {
            return Some(32401 + i as u16);
        }
    }
    if let [a @ b'A'..=b'R', b @ b'A'..=b'R', c @ b'0'..=b'9', d @ b'0'..=b'9'] =
        grid.unwrap_or(word).as_bytes()
    {
        let square = 18 * u16::from(a - b'A') + u16::from(b - b'A');
        return Some(
            (u16::from(grid.is_some()) << 15)
                | (100 * square + u16::from(10 * (c - b'0') + d - b'0')),
        );
    }
    let report = word.strip_prefix('R').unwrap_or(word);
    if grid.is_some() || !matches!(report.as_bytes(), [b'+' | b'-', b'0'..=b'9', b'0'..=b'9']) {
        return None;
    }
    let db = report.parse::<i16>().ok()?;
    let encoded = match db {
        -50..=-31 => db + 101,
        -30..=50 => db,
        _ => return None,
    };
    Some((u16::from(report != word) << 15) | (32435 + encoded) as u16)
}
