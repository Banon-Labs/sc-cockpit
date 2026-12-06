//! Protobuf wire-format reader (<https://protobuf.dev/programming-guides/encoding/>).
//!
//! The telemetry frames are decoded without a schema: a length-delimited value
//! counts as a nested message only when every tag in it parses with a field
//! number in 1..2^29-1, a wire type of 0, 1, 2 or 5, varints of at most 10
//! bytes and no overrun. Groups (wire types 3 and 4) are refused, so a frame
//! containing one fails to parse instead of being guessed at. Ported from
//! `research/stream2942_wire.py`.

use std::collections::BTreeMap;
use std::fmt;

pub const MAX_FIELD: u64 = (1 << 29) - 1;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum WireError {
    #[error("truncated varint")]
    TruncatedVarint,
    #[error("varint longer than 10 bytes or above 2^64")]
    VarintTooLong,
    #[error("field number {0} out of range")]
    FieldNumber(u64),
    #[error("unsupported wire type {0}")]
    WireType(u8),
    #[error("value runs past the end of the message")]
    Overrun,
}

/// One raw field value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Raw<'a> {
    Varint(u64),
    I64([u8; 8]),
    Len(&'a [u8]),
    I32([u8; 4]),
}

pub fn varint(b: &[u8], mut i: usize) -> Result<(u64, usize), WireError> {
    let mut v: u64 = 0;
    for k in 0..10 {
        let c = *b.get(i).ok_or(WireError::TruncatedVarint)?;
        i += 1;
        let part = u64::from(c & 0x7f);
        if k == 9 && part > 1 {
            return Err(WireError::VarintTooLong);
        }
        v |= part << (7 * k);
        if c < 0x80 {
            return Ok((v, i));
        }
    }
    Err(WireError::VarintTooLong)
}

/// Iterator over the fields of one message; yields an error once and then stops.
pub struct Fields<'a> {
    b: &'a [u8],
    i: usize,
    failed: bool,
}

pub fn fields(b: &[u8]) -> Fields<'_> {
    Fields { b, i: 0, failed: false }
}

impl<'a> Fields<'a> {
    fn step(&mut self) -> Result<(u32, Raw<'a>), WireError> {
        let (tag, i) = varint(self.b, self.i)?;
        let (n, w) = (tag >> 3, (tag & 7) as u8);
        if !(1..=MAX_FIELD).contains(&n) {
            return Err(WireError::FieldNumber(n));
        }
        let (raw, end) = match w {
            0 => {
                let (v, e) = varint(self.b, i)?;
                (Raw::Varint(v), e)
            }
            1 => {
                let s = self.b.get(i..i + 8).ok_or(WireError::Overrun)?;
                (Raw::I64(s.try_into().expect("8 bytes")), i + 8)
            }
            5 => {
                let s = self.b.get(i..i + 4).ok_or(WireError::Overrun)?;
                (Raw::I32(s.try_into().expect("4 bytes")), i + 4)
            }
            2 => {
                let (len, s) = varint(self.b, i)?;
                let len = usize::try_from(len).map_err(|_| WireError::Overrun)?;
                let e = s.checked_add(len).ok_or(WireError::Overrun)?;
                (Raw::Len(self.b.get(s..e).ok_or(WireError::Overrun)?), e)
            }
            other => return Err(WireError::WireType(other)),
        };
        self.i = end;
        Ok((n as u32, raw))
    }
}

impl<'a> Iterator for Fields<'a> {
    type Item = Result<(u32, Raw<'a>), WireError>;
    fn next(&mut self) -> Option<Self::Item> {
        if self.failed || self.i >= self.b.len() {
            return None;
        }
        let r = self.step();
        if r.is_err() {
            self.failed = true;
        }
        Some(r)
    }
}

pub fn is_message(v: &[u8]) -> bool {
    !v.is_empty() && fields(v).all(|f| f.is_ok())
}

fn as_text(v: &[u8]) -> Option<&str> {
    let t = std::str::from_utf8(v).ok()?;
    t.chars().all(|c| !c.is_control()).then_some(t)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LenKind {
    Empty,
    Text,
    Message,
    Bytes,
}

/// What a length-delimited value is. A printable string that also parses as a
/// message counts as text when it is ASCII and starts with a letter or digit
/// (entity names such as `DRAK_Clipper_...`); otherwise the message reading
/// wins.
pub fn classify(v: &[u8]) -> LenKind {
    if v.is_empty() {
        return LenKind::Empty;
    }
    let text = as_text(v);
    let msg = is_message(v);
    if let Some(t) = text {
        let first_alnum = t.chars().next().is_some_and(|c| c.is_ascii_alphanumeric());
        if !msg || (t.is_ascii() && first_alnum) {
            return LenKind::Text;
        }
    }
    if msg { LenKind::Message } else { LenKind::Bytes }
}

/// A leaf value of a flattened frame.
#[derive(Debug, Clone, PartialEq)]
pub enum Leaf {
    Varint(u64),
    Fixed32(u32),
    Fixed64(u64),
    Text(String),
    Bytes(Vec<u8>),
    Empty,
}

impl Leaf {
    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Leaf::Varint(v) | Leaf::Fixed64(v) => Some(*v),
            Leaf::Fixed32(v) => Some(u64::from(*v)),
            _ => None,
        }
    }
    pub fn as_f32(&self) -> Option<f32> {
        match self {
            Leaf::Fixed32(u) => Some(f32::from_bits(*u)),
            _ => None,
        }
    }
    pub fn as_text(&self) -> Option<&str> {
        match self {
            Leaf::Text(t) => Some(t),
            _ => None,
        }
    }
}

impl fmt::Display for Leaf {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Leaf::Varint(v) => write!(f, "varint {v}"),
            Leaf::Fixed32(u) => write!(f, "fixed32 f={} u={u}", f32::from_bits(*u)),
            Leaf::Fixed64(u) => write!(f, "fixed64 d={} u={u}", f64::from_bits(*u)),
            Leaf::Text(t) => write!(f, "string {t:?}"),
            Leaf::Bytes(b) => write!(f, "bytes {}", b.iter().map(|x| format!("{x:02x}")).collect::<String>()),
            Leaf::Empty => write!(f, "empty {{}}"),
        }
    }
}

/// Every leaf of a frame, keyed by its field path (`6.1.1`).
///
/// A field that occurs more than once in a message gets a suffix: `[name]` when
/// the element is a message whose field 1 is text (stable across reorders),
/// otherwise `[i]` by position.
pub fn flatten(b: &[u8]) -> Result<BTreeMap<String, Leaf>, WireError> {
    let mut out = BTreeMap::new();
    flatten_into(b, "", &mut out)?;
    Ok(out)
}

fn flatten_into(b: &[u8], path: &str, out: &mut BTreeMap<String, Leaf>) -> Result<(), WireError> {
    let items: Vec<(u32, Raw<'_>)> = fields(b).collect::<Result<_, _>>()?;
    let mut counts: BTreeMap<u32, usize> = BTreeMap::new();
    for (n, _) in &items {
        *counts.entry(*n).or_default() += 1;
    }
    let mut seen: BTreeMap<u32, usize> = BTreeMap::new();
    for (n, raw) in items {
        let mut p = if path.is_empty() { n.to_string() } else { format!("{path}.{n}") };
        if counts[&n] > 1 {
            let i = seen.entry(n).and_modify(|x| *x += 1).or_insert(0);
            let key = match raw {
                Raw::Len(v) if classify(v) == LenKind::Message => fields(v).flatten().find_map(|(fnum, fr)| match fr {
                    Raw::Len(t) if fnum == 1 && classify(t) == LenKind::Text => std::str::from_utf8(t).ok().map(str::to_owned),
                    _ => None,
                }),
                _ => None,
            };
            match key {
                Some(k) => p.push_str(&format!("[{k}]")),
                None => p.push_str(&format!("[{i}]")),
            }
        }
        match raw {
            Raw::Varint(v) => {
                out.insert(p, Leaf::Varint(v));
            }
            Raw::I32(b4) => {
                out.insert(p, Leaf::Fixed32(u32::from_le_bytes(b4)));
            }
            Raw::I64(b8) => {
                out.insert(p, Leaf::Fixed64(u64::from_le_bytes(b8)));
            }
            Raw::Len(v) => match classify(v) {
                LenKind::Message => flatten_into(v, &p, out)?,
                LenKind::Text => {
                    out.insert(p, Leaf::Text(String::from_utf8_lossy(v).into_owned()));
                }
                LenKind::Empty => {
                    out.insert(p, Leaf::Empty);
                }
                LenKind::Bytes => {
                    out.insert(p, Leaf::Bytes(v.to_vec()));
                }
            },
        }
    }
    Ok(())
}

/// Minimal protobuf writer, used for demo frames and tests.
#[derive(Default, Debug, Clone)]
pub struct Writer {
    pub buf: Vec<u8>,
}

impl Writer {
    pub fn new() -> Self {
        Self::default()
    }
    fn put_varint(&mut self, mut v: u64) {
        loop {
            let b = (v & 0x7f) as u8;
            v >>= 7;
            if v == 0 {
                self.buf.push(b);
                return;
            }
            self.buf.push(b | 0x80);
        }
    }
    fn tag(&mut self, n: u32, w: u8) {
        self.put_varint((u64::from(n) << 3) | u64::from(w));
    }
    pub fn varint(&mut self, n: u32, v: u64) -> &mut Self {
        self.tag(n, 0);
        self.put_varint(v);
        self
    }
    pub fn f32(&mut self, n: u32, v: f32) -> &mut Self {
        self.tag(n, 5);
        self.buf.extend_from_slice(&v.to_le_bytes());
        self
    }
    pub fn bytes(&mut self, n: u32, v: &[u8]) -> &mut Self {
        self.tag(n, 2);
        self.put_varint(v.len() as u64);
        self.buf.extend_from_slice(v);
        self
    }
    pub fn text(&mut self, n: u32, v: &str) -> &mut Self {
        self.bytes(n, v.as_bytes())
    }
    pub fn message(&mut self, n: u32, f: impl FnOnce(&mut Writer)) -> &mut Self {
        let mut inner = Writer::new();
        f(&mut inner);
        self.bytes(n, &inner.buf)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn varint_round_trip_and_limits() {
        let mut w = Writer::new();
        w.varint(1, u64::MAX);
        let (tag, i) = varint(&w.buf, 0).unwrap();
        assert_eq!(tag, 8);
        assert_eq!(varint(&w.buf, i).unwrap().0, u64::MAX);
        assert_eq!(varint(&[0x80], 0), Err(WireError::TruncatedVarint));
        assert_eq!(varint(&[0xff; 11], 0), Err(WireError::VarintTooLong));
    }

    #[test]
    fn nested_text_float_and_repeated_by_name() {
        let mut w = Writer::new();
        w.message(3, |v| {
            v.message(2, |s| {
                s.text(1, "DRAK_Clipper_1");
                s.varint(5, 1);
            });
        });
        w.message(4, |g| {
            g.message(4, |e| {
                e.text(1, "gun_a");
                e.varint(2, 1);
            });
            g.message(4, |e| {
                e.text(1, "gun_b");
            });
        });
        w.message(6, |a| {
            a.message(1, |v| {
                v.message(1, |h| {
                    h.f32(1, 100.0);
                    h.f32(2, 100.0);
                });
            });
        });
        let m = flatten(&w.buf).unwrap();
        assert_eq!(m["3.2.1"].as_text(), Some("DRAK_Clipper_1"));
        assert_eq!(m["3.2.5"].as_u64(), Some(1));
        assert_eq!(m["4.4[gun_a].2"].as_u64(), Some(1));
        assert_eq!(m["4.4[gun_b].1"].as_text(), Some("gun_b"));
        assert_eq!(m["6.1.1.1"].as_f32(), Some(100.0));
    }

    #[test]
    fn groups_and_overruns_are_errors() {
        assert_eq!(flatten(&[0x0b]), Err(WireError::WireType(3)));
        assert_eq!(flatten(&[0x0a, 0x05, 0x01]), Err(WireError::Overrun));
        assert_eq!(flatten(&[0x00]), Err(WireError::FieldNumber(0)));
    }

    #[test]
    fn empty_message_is_empty_leaf() {
        let mut w = Writer::new();
        w.bytes(4, &[]);
        assert_eq!(flatten(&w.buf).unwrap()["4"], Leaf::Empty);
    }
}
