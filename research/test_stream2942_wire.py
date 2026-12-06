"""Tests for stream2942_wire, with messages built by hand from the protobuf encoding guide
(https://protobuf.dev/programming-guides/encoding/). Run: python3 -m unittest test_stream2942_wire
"""
import struct
import unittest

from stream2942_wire import classify, fields, flatten, varint


def vi(n):
    out = bytearray()
    while True:
        b = n & 0x7F
        n >>= 7
        out.append(b | (0x80 if n else 0))
        if not n:
            return bytes(out)


def tag(n, w):
    return vi(n << 3 | w)


def ld(n, payload):
    return tag(n, 2) + vi(len(payload)) + payload


def f32(n, x):
    return tag(n, 5) + struct.pack("<f", x)


class Wire(unittest.TestCase):
    def test_varint_bounds(self):
        self.assertEqual(varint(vi(300), 0), (300, 2))
        with self.assertRaises(ValueError):
            varint(b"\x80", 0)  # truncated
        with self.assertRaises(ValueError):
            varint(b"\xff" * 11, 0)  # too long

    def test_groups_and_field_zero_refused(self):
        with self.assertRaises(ValueError):
            list(fields(tag(1, 3)))
        with self.assertRaises(ValueError):
            list(fields(b"\x00\x01"))

    def test_classify(self):
        self.assertEqual(classify(b""), "empty")
        self.assertEqual(classify(b"DRAK_Clipper_1"), "string")
        self.assertEqual(classify(f32(1, 100.0) + f32(2, 100.0)), "message")
        self.assertEqual(classify(b"\xff\xfe"), "bytes")

    def test_nested_and_floats(self):
        frame = ld(6, ld(1, ld(1, f32(1, 100.0) + f32(2, 100.0))))
        flat = flatten(frame)
        self.assertEqual(set(flat), {"6.1.1.1", "6.1.1.2"})
        self.assertEqual(flat["6.1.1.1"][0], "fixed32")

    def test_repeated_keyed_by_name(self):
        gun = lambda name, ready: ld(4, ld(1, name) + tag(3, 0) + vi(ready))
        both = flatten(gun(b"gun_a", 1) + gun(b"gun_b", 1))
        self.assertIn("4[gun_a].3", both)
        self.assertIn("4[gun_b].3", both)
        # a single element is not suffixed, and a removed element does not shift the other
        only_b = flatten(gun(b"gun_b", 0) + gun(b"gun_c", 1))
        self.assertIn("4[gun_b].3", only_b)

    def test_empty_message_is_a_leaf(self):
        self.assertEqual(flatten(ld(4, b""))["4"][0], "empty")


if __name__ == "__main__":
    unittest.main()
