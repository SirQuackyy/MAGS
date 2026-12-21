"""Offline fixtures for the projected Scene stream and actual-paint receipt checker."""
import json
import struct
import unittest

import check_outline as outline
from test_check_handles import sample


def block(size, stamp=991):
    packet = bytearray(size)
    struct.pack_into("<7Q", packet, 0, 3, 700, 0, 1280, 720, 3686400, 0)
    if size >= 140:
        struct.pack_into("<Q2f", packet, 64, stamp, .25, .5)
    if size > 140 and stamp:
        struct.pack_into("<QHH6H", packet, 140, stamp, 1, 0, 1, 1, 50000, 1, 1, 50000)
    return packet


def trace():
    rows = []
    for line in sample().splitlines():
        rows.append(line)
        if line.startswith("MAGS_HANDLES "):
            row = json.loads(line.split(" ", 1)[1])
            rows.append(f'MAGS_OUTLINE 0 {row["seq"]} {row["projection"]} 37')
            rows.append(f'MAGS_FRAME {row["seq"]} 55 123456')
    return "\n".join(rows)


class OutlineTests(unittest.TestCase):
    def test_prior_layouts_keep_their_original_pixel_offsets(self):
        self.assertEqual([size for _, size, _ in outline.PROFILES], [56, 64, 140, 1304])
        for name, size, options in outline.PROFILES:
            packet = block(size)
            got = outline.decode(packet, size, 2, 991)
            self.assertEqual(got["faces"], int(name == "outline"))
            self.assertEqual(got["headerBytes"], size)
            self.assertEqual("selectionOutline" in options, name == "outline")
            with self.assertRaises(ValueError):
                outline.decode(packet[:-1], size, 2, 991)
            with self.assertRaises(ValueError):
                outline.decode(packet, size, 3, 991)

    def test_stale_projection_or_game_image_cannot_be_a_scene_outline(self):
        for offset, value in ((48, 1), (56, 1), (64, 990), (140, 989)):
            packet = block(1304)
            struct.pack_into("<Q", packet, offset, value)
            with self.assertRaises(ValueError):
                outline.decode(packet, 1304, 0, 991)

    def test_no_partial_faces_after_selection_loss(self):
        packet = block(1304)
        packet[64:] = bytes(1240)
        self.assertNotIn("projection", outline.decode(packet, 1304, 0, 991))
        packet[150] = 1
        with self.assertRaises(ValueError):
            outline.decode(packet, 1304, 0, 991)

    def test_empty_overflow_backface_padding_and_reserved_bits_fail(self):
        for index, value in ((148, 0), (148, 97), (150, 1), (1303, 1), (156, 1)):
            packet = block(1304)
            struct.pack_into("<H" if index == 156 else "<B", packet, index, value)
            with self.assertRaises(ValueError):
                outline.decode(packet, 1304, 0, 991)

    def test_native_receipts_require_both_paint_and_matching_lantern_revision(self):
        text = trace()
        self.assertEqual(outline.paint(text)["matchedLanternPaints"], 7)
        for changed in (sample(), text.replace("MAGS_FRAME 35 ", "UNPAINTED 35 "),
                        text.replace("MAGS_OUTLINE 0 35 ", "MAGS_OUTLINE 1 35 "),
                        text.replace("MAGS_OUTLINE 0 35 ", "MAGS_OUTLINE 0 35 9#"),
                        text.replace(" 37\nMAGS_FRAME", " 98\nMAGS_FRAME")):
            with self.assertRaises(ValueError):
                outline.paint(changed)

    def test_replayed_sequence_cannot_gain_a_new_projection(self):
        text = trace()
        first = next(line for line in text.splitlines() if line.startswith("MAGS_OUTLINE 0 35 "))
        projection = int(first.split()[3])
        with self.assertRaises(ValueError):
            outline.paint(text.replace(first, f"MAGS_OUTLINE 0 35 {projection + 1} 37"))
        with self.assertRaises(ValueError):
            outline.paint(text + "\nMAGS_OUTLINE 0 35 124 3")


if __name__ == "__main__":
    unittest.main()
