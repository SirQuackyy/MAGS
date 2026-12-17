"""In-memory protocol checks. No application or Unity process needed."""
import unittest
from inclusion import InclusionPeer, CHECK, CHANGE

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


if __name__ == "__main__":
    unittest.main()
