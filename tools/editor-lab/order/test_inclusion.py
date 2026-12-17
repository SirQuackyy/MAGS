"""In-memory protocol checks. No application or Unity process needed."""
import tempfile
import unittest
from pathlib import Path
from inclusion import InclusionPeer, CHECK, CHANGE, acknowledge, captured_trace

READ = dict(target="macos", editorEpoch="profiles")
ON = dict(**READ, op="setEnabled", stamp="c"*64, slot=1, enabled=True, guid=f"{2:032x}")
OFF = dict(ON, stamp="d"*64, enabled=False)


def trace(peer, n=None):
    rows = [f"MAGS_ORDER {i} {step}" for i, step in enumerate(peer.steps[:n])]
    if n is None:
        rows.append("MAGS_INCLUSION verified=" + ("false" if peer.stale else "true"))
    return rows


class SceneTests(unittest.TestCase):
    def test_two_reviews_restore_all_slots(self):
        p = InclusionPeer(False)
        initial = p.respond(CHECK, READ, [])
        changed = p.respond(CHANGE, ON, trace(p, 7))
        self.assertEqual(changed, p.respond(CHECK, READ, []))
        self.assertEqual(p.respond(CHANGE, OFF, trace(p, 9)), initial)
        self.assertEqual(p.respond(CHECK, READ, []), initial)
        self.assertTrue(p.verify(trace(p))["restored"])

    def test_stale_guid_requires_uncertainty_and_no_second_write(self):
        p = InclusionPeer(True)
        p.respond(CHECK, READ, [])
        receipt = p.respond(CHANGE, ON, trace(p, 7))
        now = p.respond(CHECK, READ, [])
        self.assertEqual(now["scenes"], receipt["scenes"])
        self.assertNotEqual(now["sceneInventory"]["slots"][2], receipt["sceneInventory"]["slots"][2])
        self.assertTrue(p.verify(trace(p))["unconfirmed"])
        for lines in [trace(p)[:-1], trace(p) + ["MAGS_INCLUSION verified=true"], trace(p)[1:]]:
            with self.assertRaises(ValueError):
                p.verify(lines)
        with self.assertRaises(ValueError):
            p.respond(CHANGE, OFF, trace(p, 9))

    def test_refuses_false_slot_duplicate_or_unreviewed_write(self):
        p = InclusionPeer(False)
        p.respond(CHECK, READ, [])
        for args in [dict(ON, slot=True), dict(ON, enabled=1), dict(ON, guid=f"{1:032x}"),
                     dict(ON, target="ios"), dict(ON, stamp="a"*64), dict(ON, slot=2)]:
            with self.subTest(args=args), self.assertRaises(ValueError):
                p.respond(CHANGE, args, trace(p, 7))
        with self.assertRaises(ValueError):
            p.respond(CHANGE, ON, trace(p, 6))
        p.respond(CHANGE, ON, trace(p, 7))
        with self.assertRaises(ValueError):
            p.respond(CHANGE, ON, trace(p, 7))
        with self.assertRaises(ValueError):
            p.respond("build_player", {}, [])


class CaptureTests(unittest.TestCase):
    def setUp(self):
        temporary = self.enterContext(tempfile.TemporaryDirectory())
        self.root = Path(temporary).resolve()/"Scene order"
        (self.root/"Library").mkdir(parents=True)
        self.image = self.root.parent/"order.png"
        self.token = "a"*32
        self.peer = InclusionPeer(False)
        self.lines = trace(self.peer, 5)
        self.peer.respond(CHECK, READ, [])

    def ack(self):
        return acknowledge(self.root, 456, self.token, "inclusion", self.peer, self.lines)

    def test_exactly_one_acknowledged_png_before_reopening_the_review(self):
        # The peer verifies only the screenshot container, not its visual content.
        self.image.write_bytes(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR" + (480).to_bytes(4, "big")*2 +
                               b"x"*12 + b"IEND" + b"x"*4)
        receipt = self.ack()
        self.assertEqual((self.root/"Library/order-review.ack").read_text(), f"456:4:inclusion:{self.token}")
        with self.assertRaises(FileExistsError):
            self.ack()
        self.assertFalse((self.root/"Library/order-review.tmp").exists())
        steps = trace(self.peer)
        ack = "MAGS_ORDER_CAPTURED 4 order-cancel"
        captured_trace(steps[:5]+[ack]+steps[5:], self.token, receipt)
        captured_trace(steps, None, None)
        for bad in (steps, [ack]+steps, steps+[ack], steps[:5]+[ack, ack]+steps[5:],
                    steps[:5]+[ack, self.token]+steps[5:]):
            with self.assertRaises(ValueError):
                captured_trace(bad, self.token, receipt)
        with self.assertRaises(ValueError):
            captured_trace(steps[:5]+[ack]+steps[5:], None, None)

    def test_missing_image_clipped_or_delayed_review_never_acknowledged(self):
        with self.assertRaises(ValueError):
            self.ack()
        self.image.write_bytes(b"not an image"*8)
        with self.assertRaises(ValueError):
            self.ack()
        self.lines = trace(self.peer, 6)
        with self.assertRaises(ValueError):
            self.ack()
        self.lines = trace(self.peer, 5)
        self.peer.respond(CHANGE, ON, trace(self.peer, 7))
        with self.assertRaises(ValueError):
            self.ack()
        self.assertFalse((self.root/"Library/order-review.ack").exists())


if __name__ == "__main__":
    unittest.main()
