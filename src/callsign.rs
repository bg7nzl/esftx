// Copyright (c) 2026 bg7nzl <bg7nzl@163.com>
pub(crate) const ALPHABET: &[u8] = b" 0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ/";

// A type-4 field is right justified. Hashing the same call instead appends
// zero digits to the right, before multiplying modulo 2^64.
pub(crate) fn call_number(call: &str) -> Option<u64> {
    if !(1..=11).contains(&call.len()) {
        return None;
    }
    call.bytes().try_fold(0u64, |n, ch| {
        let digit = match ch {
            b'0'..=b'9' => ch - b'0' + 1,
            b'A'..=b'Z' => ch - b'A' + 11,
            b'/' => 37,
            _ => return None,
        };
        Some(n * 38 + u64::from(digit))
    })
}

/// The three protocol hashes share the high bits of a single product.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CallsignHash(u32);

impl CallsignHash {
    /// Uppercase letters, digits and slash; omit angle brackets.
    pub fn new(call: &str) -> Option<Self> {
        let mut padded = call_number(call)?;
        for _ in call.len()..11 {
            padded *= 38;
        }
        Some(Self((padded.wrapping_mul(47_055_833_459) >> 42) as u32))
    }

    pub const fn bits22(self) -> u32 {
        self.0
    }

    pub const fn bits12(self) -> u16 {
        (self.0 >> 10) as u16
    }

    pub const fn bits10(self) -> u16 {
        (self.0 >> 12) as u16
    }
}

#[derive(Clone, Copy)]
struct Entry {
    hash: CallsignHash,
    name: [u8; 11],
    len: u8,
}

impl Entry {
    fn call(&self) -> &str {
        core::str::from_utf8(&self.name[..self.len as usize]).unwrap()
    }
}

/// Caller-owned FIFO of distinct calls. Unknown and ambiguous lookups both
/// return `None`. Capacity zero disables learning.
pub struct CallsignTable<const N: usize> {
    entries: [Entry; N],
    next: usize,
}

impl<const N: usize> Default for CallsignTable<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> CallsignTable<N> {
    pub const fn new() -> Self {
        Self {
            entries: [Entry {
                hash: CallsignHash(0),
                name: [0; 11],
                len: 0,
            }; N],
            next: 0,
        }
    }

    /// Returns true when the call is stored (including an existing entry).
    pub fn remember(&mut self, call: &str) -> bool {
        if N == 0 {
            return false;
        }
        let Some(hash) = CallsignHash::new(call) else {
            return false;
        };
        if self
            .entries
            .iter()
            .any(|e| e.hash == hash && e.call() == call)
        {
            return true;
        }
        let entry = &mut self.entries[self.next];
        entry.name[..call.len()].copy_from_slice(call.as_bytes());
        entry.hash = hash;
        entry.len = call.len() as u8;
        self.next += 1;
        if self.next == N {
            self.next = 0;
        }
        true
    }

    fn unique(&self, matches: impl Fn(CallsignHash) -> bool) -> Option<&str> {
        let mut hits = self
            .entries
            .iter()
            .filter(|e| e.len != 0 && matches(e.hash));
        let first = hits.next()?;
        hits.next().is_none().then(|| first.call())
    }

    pub fn resolve22(&self, value: u32) -> Option<&str> {
        self.unique(|h| h.bits22() == value)
    }

    pub fn resolve12(&self, value: u16) -> Option<&str> {
        self.unique(|h| h.bits12() == value)
    }

    pub fn resolve10(&self, value: u16) -> Option<&str> {
        self.unique(|h| h.bits10() == value)
    }
}
