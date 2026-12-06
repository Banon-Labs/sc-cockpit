//! CryXmlB, the binary XML the game ships (SOURCES.md, "Keybinds").
//!
//! Layout (as decoded from the game's own `defaultProfile.xml`; same layout
//! as the reader in the developer's own backseat-gamer project): the magic
//! `CryXmlB\0`, nine little-endian u32 (file size, node table offset and
//! count, attribute table offset and count, child table offset and count,
//! string table offset and size), nodes of 28 bytes (tag, content, attribute
//! count u16, child count u16, parent index i32, first attribute i32, first
//! child i32, unused i32), attributes of 8 bytes (key, value), and
//! NUL-terminated strings. Every offset and index is checked.

pub const MAGIC: &[u8; 8] = b"CryXmlB\0";

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Element {
    pub tag: String,
    pub attrs: Vec<(String, String)>,
    pub text: String,
    pub children: Vec<Element>,
}

impl Element {
    pub fn attr(&self, k: &str) -> Option<&str> {
        self.attrs.iter().find(|(a, _)| a == k).map(|(_, v)| v.as_str())
    }
    /// Depth-first iteration over this element and all descendants.
    pub fn descendants(&self) -> Vec<&Element> {
        let mut out = vec![self];
        let mut i = 0;
        while i < out.len() {
            let e = out[i];
            out.extend(e.children.iter());
            i += 1;
        }
        out
    }
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
#[error("CryXmlB: {0}")]
pub struct CryXmlError(String);

fn u32at(b: &[u8], o: usize) -> Result<u32, CryXmlError> {
    b.get(o..o + 4).map(|s| u32::from_le_bytes(s.try_into().expect("4"))).ok_or_else(|| CryXmlError("table past the end".into()))
}

pub fn is_cryxml(b: &[u8]) -> bool {
    b.starts_with(MAGIC)
}

pub fn parse(b: &[u8]) -> Result<Element, CryXmlError> {
    if !is_cryxml(b) {
        return Err(CryXmlError("not CryXmlB".into()));
    }
    let h = MAGIC.len();
    let mut head = [0usize; 9];
    for (k, v) in head.iter_mut().enumerate() {
        *v = u32at(b, h + 4 * k)? as usize;
    }
    let [size, n_off, n_count, a_off, a_count, _, _, s_off, s_size] = head;
    let too_far = |off: usize, n: usize, w: usize| n.checked_mul(w).and_then(|x| x.checked_add(off)).is_none_or(|e| e > b.len());
    if size > b.len() || s_off.checked_add(s_size).is_none_or(|e| e > b.len()) || n_count == 0 || too_far(n_off, n_count, 28) || too_far(a_off, a_count, 8) {
        return Err(CryXmlError("tables past the end".into()));
    }
    let strings = &b[s_off..s_off + s_size];
    let s = |o: u32| -> Result<String, CryXmlError> {
        let o = o as usize;
        let rest = strings.get(o..).ok_or_else(|| CryXmlError("string offset past the table".into()))?;
        let end = rest.iter().position(|&c| c == 0).ok_or_else(|| CryXmlError("string not terminated".into()))?;
        Ok(String::from_utf8_lossy(&rest[..end]).into_owned())
    };
    let mut nodes: Vec<(Element, i32)> = Vec::with_capacity(n_count);
    for i in 0..n_count {
        let o = n_off + i * 28;
        let tag = u32at(b, o)?;
        let content = u32at(b, o + 4)?;
        let na = u16::from_le_bytes([b[o + 8], b[o + 9]]) as usize;
        let parent = u32at(b, o + 12)? as i32;
        let fa = u32at(b, o + 16)? as i32;
        if fa < 0 || fa as usize + na > a_count {
            return Err(CryXmlError(format!("node {i} attributes past the table")));
        }
        if (i == 0) != (parent < 0) || parent >= i as i32 {
            return Err(CryXmlError(format!("node {i} has parent {parent}")));
        }
        let mut el = Element { tag: s(tag)?, text: s(content)?, ..Element::default() };
        for k in 0..na {
            let ao = a_off + (fa as usize + k) * 8;
            el.attrs.push((s(u32at(b, ao)?)?, s(u32at(b, ao + 4)?)?));
        }
        nodes.push((el, parent));
    }
    // Parents always come before children: attach from the last node back.
    while nodes.len() > 1 {
        let (el, parent) = nodes.pop().expect("len > 1");
        nodes[parent as usize].0.children.insert(0, el);
    }
    Ok(nodes.pop().expect("one node").0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Build CryXmlB for: <root a="1"><kid b="2">t</kid><kid/></root>
    pub(crate) fn sample() -> Vec<u8> {
        let strs = b"\0root\0a\x001\0kid\0b\x002\0t\0";
        let off = |s: &str| {
            let needle: Vec<u8> = [s.as_bytes(), b"\0"].concat();
            strs.windows(needle.len()).position(|w| w == needle.as_slice()).unwrap() as u32
        };
        let empty = 0u32;
        let nodes: Vec<(u32, u32, u16, i32, i32)> =
            vec![(off("root"), empty, 1, -1, 0), (off("kid"), off("t"), 1, 0, 1), (off("kid"), empty, 0, 0, 2)];
        let attrs = [(off("a"), off("1")), (off("b"), off("2"))];
        let head_len = 8 + 36;
        let n_off = head_len;
        let a_off = n_off + nodes.len() * 28;
        let s_off = a_off + attrs.len() * 8;
        let size = s_off + strs.len();
        let mut b = MAGIC.to_vec();
        for v in [size, n_off, nodes.len(), a_off, attrs.len(), 0, 0, s_off, strs.len()] {
            b.extend_from_slice(&(v as u32).to_le_bytes());
        }
        for (tag, content, na, parent, fa) in nodes {
            b.extend_from_slice(&tag.to_le_bytes());
            b.extend_from_slice(&content.to_le_bytes());
            b.extend_from_slice(&na.to_le_bytes());
            b.extend_from_slice(&0u16.to_le_bytes());
            b.extend_from_slice(&parent.to_le_bytes());
            b.extend_from_slice(&fa.to_le_bytes());
            b.extend_from_slice(&(-1i32).to_le_bytes());
            b.extend_from_slice(&0u32.to_le_bytes());
        }
        for (k, v) in attrs {
            b.extend_from_slice(&k.to_le_bytes());
            b.extend_from_slice(&v.to_le_bytes());
        }
        b.extend_from_slice(strs);
        b
    }

    #[test]
    fn parses_tree_attributes_and_text() {
        let root = parse(&sample()).unwrap();
        assert_eq!(root.tag, "root");
        assert_eq!(root.attr("a"), Some("1"));
        assert_eq!(root.children.len(), 2);
        assert_eq!(root.children[0].attr("b"), Some("2"));
        assert_eq!(root.children[0].text, "t");
        assert_eq!(root.descendants().len(), 3);
    }

    #[test]
    fn rejects_bad_input() {
        assert!(parse(b"<xml/>").is_err());
        let mut b = sample();
        b.truncate(60);
        assert!(parse(&b).is_err());
    }
}
