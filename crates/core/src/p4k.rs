//! Reading single members out of `Data.p4k` (SOURCES.md, "Keybinds").
//!
//! Facts relied on: `Data.p4k` is a zip64 archive (PKWARE APPNOTE) whose
//! members are stored (method 0) or zstd-compressed (method 100, a CIG
//! extension). A member is encrypted when its central extra field is longer
//! than 168 bytes and byte 168 is non-zero (scdatatools, MIT); encrypted
//! members are refused, never decrypted. The stored CRC is not the content's
//! CRC-32, so it is not checked; the decoded size is.
//!
//! The central directory holds about 1.4 million entries, so it is streamed,
//! not loaded whole.

use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;

const EOCD: &[u8; 4] = b"PK\x05\x06";
const Z64_LOCATOR: &[u8; 4] = b"PK\x06\x07";
const Z64_EOCD: u32 = 0x0606_4b50;
const CENTRAL: u32 = 0x0201_4b50;
const LOCAL: u32 = 0x0403_4b50;
const TAIL: u64 = 22 + 0xffff;
const ENCRYPTED_AT: usize = 168;
pub const STORED: u16 = 0;
pub const ZSTD: u16 = 100;

#[derive(Debug, thiserror::Error)]
pub enum P4kError {
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Format(String),
}

fn fmt_err(s: impl Into<String>) -> P4kError {
    P4kError::Format(s.into())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Member {
    pub name: String,
    pub method: u16,
    pub compressed_size: u64,
    pub size: u64,
    pub header_offset: u64,
    pub encrypted: bool,
}

fn u16le(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([b[o], b[o + 1]])
}
fn u32le(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(b[o..o + 4].try_into().expect("4 bytes"))
}
fn u64le(b: &[u8], o: usize) -> u64 {
    u64::from_le_bytes(b[o..o + 8].try_into().expect("8 bytes"))
}

/// (entry count, central directory size, offset).
fn directory(f: &mut File) -> Result<(u64, u64, u64), P4kError> {
    let len = f.metadata()?.len();
    let start = len.saturating_sub(TAIL);
    f.seek(SeekFrom::Start(start))?;
    let mut tail = Vec::new();
    f.read_to_end(&mut tail)?;
    let e = tail.windows(4).rposition(|w| w == EOCD).ok_or_else(|| fmt_err("no end-of-central-directory record"))?;
    if e + 22 > tail.len() {
        return Err(fmt_err("end-of-central-directory record truncated"));
    }
    let mut count = u64::from(u16le(&tail, e + 10));
    let mut cd_size = u64::from(u32le(&tail, e + 12));
    let mut cd_off = u64::from(u32le(&tail, e + 16));
    if count == 0xffff || cd_size == 0xffff_ffff || cd_off == 0xffff_ffff {
        let loc = tail[..e].windows(4).rposition(|w| w == Z64_LOCATOR).ok_or_else(|| fmt_err("zip64 locator missing"))?;
        if loc + 20 > tail.len() {
            return Err(fmt_err("zip64 locator truncated"));
        }
        let z64 = u64le(&tail, loc + 8);
        if z64 + 56 > len {
            return Err(fmt_err("zip64 end record past the end of the file"));
        }
        f.seek(SeekFrom::Start(z64))?;
        let mut rec = [0u8; 56];
        f.read_exact(&mut rec)?;
        if u32le(&rec, 0) != Z64_EOCD {
            return Err(fmt_err("bad zip64 end record signature"));
        }
        count = u64le(&rec, 32);
        cd_size = u64le(&rec, 40);
        cd_off = u64le(&rec, 48);
    }
    if cd_off.checked_add(cd_size).is_none_or(|end| end > len) {
        return Err(fmt_err("central directory past the end of the file"));
    }
    Ok((count, cd_size, cd_off))
}

fn zip64(extra: &[u8], mut size: u64, mut csize: u64, mut offset: u64) -> Result<(u64, u64, u64), P4kError> {
    let mut q = 0;
    while q + 4 <= extra.len() {
        let (tp, ln) = (u16le(extra, q), usize::from(u16le(extra, q + 2)));
        if tp == 0x0001 {
            let (mut r, end) = (q + 4, (q + 4 + ln).min(extra.len()));
            for v in [&mut size, &mut csize, &mut offset] {
                if *v == 0xffff_ffff {
                    if r + 8 > end {
                        return Err(fmt_err("zip64 extra block too short"));
                    }
                    *v = u64le(extra, r);
                    r += 8;
                }
            }
            return Ok((size, csize, offset));
        }
        q += 4 + ln;
    }
    if [size, csize, offset].contains(&0xffff_ffff) {
        return Err(fmt_err("member needs a zip64 extra block and has none"));
    }
    Ok((size, csize, offset))
}

fn key(name: &str) -> String {
    name.replace('/', "\\").to_ascii_lowercase()
}

/// Find one member by name (case and slash direction ignored).
pub fn find(path: &Path, name: &str) -> Result<Member, P4kError> {
    let want = key(name);
    let mut f = File::open(path)?;
    let (count, cd_size, cd_off) = directory(&mut f)?;
    f.seek(SeekFrom::Start(cd_off))?;
    let mut r = BufReader::with_capacity(1 << 20, f.take(cd_size));
    let mut head = [0u8; 46];
    for i in 0..count {
        r.read_exact(&mut head).map_err(|_| fmt_err(format!("central directory entry {i} truncated")))?;
        if u32le(&head, 0) != CENTRAL {
            return Err(fmt_err(format!("bad central directory signature at entry {i}")));
        }
        let flags = u16le(&head, 8);
        let method = u16le(&head, 10);
        let (csize, size) = (u64::from(u32le(&head, 20)), u64::from(u32le(&head, 24)));
        let (nlen, elen, clen) = (usize::from(u16le(&head, 28)), usize::from(u16le(&head, 30)), usize::from(u16le(&head, 32)));
        let offset = u64::from(u32le(&head, 42));
        let mut var = vec![0u8; nlen + elen + clen];
        r.read_exact(&mut var).map_err(|_| fmt_err(format!("central directory entry {i} truncated")))?;
        let raw_name = &var[..nlen];
        let n = if flags & 0x800 != 0 { String::from_utf8_lossy(raw_name).into_owned() } else { raw_name.iter().map(|&c| c as char).collect() };
        if key(&n) != want {
            continue;
        }
        let extra = &var[nlen..nlen + elen];
        let (size, csize, offset) = zip64(extra, size, csize, offset)?;
        let encrypted = extra.len() > ENCRYPTED_AT && extra[ENCRYPTED_AT] != 0;
        return Ok(Member { name: n, method, compressed_size: csize, size, header_offset: offset, encrypted });
    }
    Err(fmt_err(format!("{name} not in {}", path.display())))
}

/// A member's bytes, decoded and size-checked. `max_size` caps the decoded size.
pub fn read(path: &Path, m: &Member, max_size: u64) -> Result<Vec<u8>, P4kError> {
    if m.encrypted {
        return Err(fmt_err(format!("{} is encrypted", m.name)));
    }
    if m.method != STORED && m.method != ZSTD {
        return Err(fmt_err(format!("{}: unsupported compression method {}", m.name, m.method)));
    }
    if m.size > max_size || m.compressed_size > max_size {
        return Err(fmt_err(format!("{}: {} bytes is over the {max_size}-byte limit", m.name, m.size)));
    }
    let mut f = File::open(path)?;
    f.seek(SeekFrom::Start(m.header_offset))?;
    let mut head = [0u8; 30];
    f.read_exact(&mut head)?;
    if u32le(&head, 0) != LOCAL {
        return Err(fmt_err(format!("{}: bad local header signature", m.name)));
    }
    if u16le(&head, 8) != m.method {
        return Err(fmt_err(format!("{}: local header method differs from the central directory", m.name)));
    }
    let skip = u64::from(u16le(&head, 26)) + u64::from(u16le(&head, 28));
    f.seek(SeekFrom::Current(skip as i64))?;
    let mut data = vec![0u8; m.compressed_size as usize];
    f.read_exact(&mut data)?;
    if m.method == ZSTD {
        data = zstd::bulk::decompress(&data, m.size as usize).map_err(|e| fmt_err(format!("{}: {e}", m.name)))?;
    }
    if data.len() as u64 != m.size {
        return Err(fmt_err(format!("{}: decoded {} bytes, expected {}", m.name, data.len(), m.size)));
    }
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tiny zip with one stored member and one zstd member (method 100).
    fn build_zip(members: &[(&str, u16, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut central = Vec::new();
        for (name, method, content) in members {
            let data = if *method == ZSTD { zstd::bulk::compress(content, 3).unwrap() } else { content.to_vec() };
            let off = out.len() as u32;
            out.extend_from_slice(&LOCAL.to_le_bytes());
            out.extend_from_slice(&[20, 0, 0, 0]);
            out.extend_from_slice(&method.to_le_bytes());
            out.extend_from_slice(&[0; 8]); // time, date, crc
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(&(content.len() as u32).to_le_bytes());
            out.extend_from_slice(&(name.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(name.as_bytes());
            out.extend_from_slice(&data);
            central.extend_from_slice(&CENTRAL.to_le_bytes());
            central.extend_from_slice(&[20, 0, 20, 0, 0, 0]);
            central.extend_from_slice(&method.to_le_bytes());
            central.extend_from_slice(&[0; 8]);
            central.extend_from_slice(&(data.len() as u32).to_le_bytes());
            central.extend_from_slice(&(content.len() as u32).to_le_bytes());
            central.extend_from_slice(&(name.len() as u16).to_le_bytes());
            central.extend_from_slice(&[0; 12]); // extra, comment, disk, attrs
            central.extend_from_slice(&off.to_le_bytes());
            central.extend_from_slice(name.as_bytes());
        }
        let cd_off = out.len() as u32;
        out.extend_from_slice(&central);
        out.extend_from_slice(EOCD);
        out.extend_from_slice(&[0; 4]);
        out.extend_from_slice(&(members.len() as u16).to_le_bytes());
        out.extend_from_slice(&(members.len() as u16).to_le_bytes());
        out.extend_from_slice(&(central.len() as u32).to_le_bytes());
        out.extend_from_slice(&cd_off.to_le_bytes());
        out.extend_from_slice(&[0, 0]);
        out
    }

    #[test]
    fn finds_and_reads_stored_and_zstd_members() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("Data.p4k");
        std::fs::write(&p, build_zip(&[("Data\\a.txt", STORED, b"hello"), ("Data\\Libs\\b.xml", ZSTD, b"<x/>")])).unwrap();
        let m = find(&p, "data/libs/B.XML").unwrap();
        assert_eq!(m.method, ZSTD);
        assert_eq!(read(&p, &m, 1 << 20).unwrap(), b"<x/>");
        let a = find(&p, "Data\\a.txt").unwrap();
        assert_eq!(read(&p, &a, 1 << 20).unwrap(), b"hello");
        assert!(find(&p, "missing").is_err());
        assert!(read(&p, &a, 2).is_err());
    }
}
