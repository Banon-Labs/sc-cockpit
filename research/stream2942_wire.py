"""Protobuf wire-format reader (https://protobuf.dev/programming-guides/encoding/).

Strict enough to tell a nested message from a string most of the time: a value only counts as
a message when every tag parses with a field number in 1..2^29-1, a wire type of 0, 1, 2 or 5,
varints of at most 10 bytes, and no overrun. Groups (wire types 3 and 4, deprecated) are
refused, so a frame containing one fails to parse instead of being guessed at.
"""

import struct

MAX_FIELD = (1 << 29) - 1


def varint(b, i):
    v = s = 0
    for _ in range(10):
        if i >= len(b):
            raise ValueError("truncated varint")
        c = b[i]
        i += 1
        v |= (c & 0x7F) << s
        s += 7
        if c < 0x80:
            if v >> 64:
                raise ValueError("varint above 2^64")
            return v, i
    raise ValueError("varint longer than 10 bytes")


def fields(b):
    """Yield (number, wire type, raw value); raise ValueError when b is not a valid message."""
    i = 0
    while i < len(b):
        tag, i = varint(b, i)
        n, w = tag >> 3, tag & 7
        if not 1 <= n <= MAX_FIELD:
            raise ValueError(f"field number {n}")
        if w == 0:
            v, i = varint(b, i)
        elif w == 1:
            v, i = b[i:i + 8], i + 8
        elif w == 5:
            v, i = b[i:i + 4], i + 4
        elif w == 2:
            ln, i = varint(b, i)
            v, i = b[i:i + ln], i + ln
        else:
            raise ValueError(f"wire type {w}")
        if i > len(b):
            raise ValueError("overrun")
        yield n, w, v


def is_message(v):
    try:
        return len(v) > 0 and all(True for _ in fields(v))
    except ValueError:
        return False


def as_text(v):
    try:
        t = v.decode("utf-8")
    except UnicodeDecodeError:
        return None
    return t if t.isprintable() else None


def classify(v):
    """Kind of a length-delimited value: 'empty', 'string', 'message' or 'bytes'.

    A printable string that also parses as a message counts as a string when it is ASCII and
    starts with a letter or digit (entity names such as 'DRAK_Clipper_...'); otherwise the
    message reading wins. Ambiguous cases remain possible; callers print the kind with the
    value so a change of kind is visible.
    """
    if not v:
        return "empty"
    text, msg = as_text(v), is_message(v)
    if text is not None and (not msg or (text.isascii() and text[:1].isalnum())):
        return "string"
    if msg:
        return "message"
    return "bytes"


def value(w, v):
    """Leaf value as (kind, comparable raw, display)."""
    if w == 0:
        return "varint", v, str(v)
    if w == 5:
        u = struct.unpack("<I", v)[0]
        return "fixed32", u, f"f={struct.unpack('<f', v)[0]:g} u={u}"
    if w == 1:
        u = struct.unpack("<Q", v)[0]
        return "fixed64", u, f"d={struct.unpack('<d', v)[0]:g} u={u}"
    kind = classify(v)
    if kind == "string":
        return kind, v, repr(v.decode())
    if kind == "empty":
        return kind, b"", "{}"
    return "bytes", v, v.hex()


def flatten(b, path="", out=None):
    """{path: (kind, raw, display)} for every leaf.

    A field that occurs more than once in a message gets a suffix: [name] when the element is
    a message whose field 1 is a string (stable across reorders), otherwise [i] by position.
    """
    out = {} if out is None else out
    items = list(fields(b))
    counts = {}
    for n, _, _ in items:
        counts[n] = counts.get(n, 0) + 1
    seen = {}
    for n, w, v in items:
        p = f"{path}.{n}" if path else str(n)
        if counts[n] > 1:
            i = seen[n] = seen.get(n, -1) + 1
            key = None
            if w == 2 and classify(v) == "message":
                for fn, fw, fv in fields(v):
                    if fn == 1 and fw == 2 and classify(fv) == "string":
                        key = fv.decode()
                        break
            p += f"[{key}]" if key is not None else f"[{i}]"
        if w == 2 and classify(v) == "message":
            flatten(v, p, out)
        else:
            out[p] = value(w, v)
    return out


def unpack_f32(u):
    return struct.unpack("<f", struct.pack("<I", u))[0]
