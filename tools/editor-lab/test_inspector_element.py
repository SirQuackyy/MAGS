"""Offline coverage of the synthetic Inspector peer. No GUI or Unity."""
import copy
import json
from pathlib import Path
import tempfile
import unittest

from inspector_element import (CAPTURE, EPOCH, KEY, READS, RECEIPTS, STATUS, STEPS,
                               ElementPeer, expected, read, run_peer, verify, write)


class CollectionFixture(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.peer = ElementPeer(Path(folder.name))
        self.rows = expected()
        self.serial = 0
        self.ask({}, command="ping")
        self.first = self.ask(dict(action="snapshot", editorEpoch=EPOCH))

    def ask(self, args, step=None, **changes):
        self.serial += 1
        req = dict(id=str(self.serial), role="studio", protocol=1, timeoutMs=6000,
                   command="editor_objects", args=args)
        req.update(changes)
        rows = self.rows[:STEPS.index(step)+1 if step else 0]
        return self.peer.request(req, "\n".join("MAGS_ENUM " + json.dumps(row) for row in rows))

    def cycle(self, steps):
        return [self.ask(read(step), step)["inspector"] for step in steps]

    def stale(self):
        initial = self.cycle(READS[:4])
        self.assertEqual(self.peer.revision, 1)
        self.assertFalse(self.ask(STATUS, "correct")["dirty"])
        self.assertEqual(self.ask(STATUS, "race")["revision"], 2)
        self.assertEqual(self.ask(STATUS, "race")["revision"], 2)
        self.assertFalse(self.peer.sets)
        return initial

    def fresh(self):
        initial = self.stale()
        return initial, self.cycle(READS[4:8])

    def complete(self):
        self.fresh()
        after = self.ask(write(), "apply")
        self.assertTrue(after["componentEdited"] and after["selection"]["dirty"] and after["dirty"])
        nested = after["inspector"]["detail"]
        self.assertEqual(nested["elementEdit"]["digest"], "c"*64)
        self.assertEqual([row["value"] for row in nested["properties"]], [12.25, -4.75])
        self.assertEqual(nested["page"], 1)
        root = self.ask(read("back"), "back")["inspector"]["detail"]
        self.assertNotIn("nested", root)
        self.assertEqual(root["key"], KEY)
        self.assertEqual(root["properties"][1]["path"], "gains")
        messages = []
        for row in self.rows:
            if row["step"] in CAPTURE:
                messages.append("MAGS_ELEMENT_CAPTURE " + row["step"])
            messages.append("MAGS_ENUM " + json.dumps(row))
            if row["step"] in RECEIPTS:
                messages.append('MAGS_RECEIPT "inspect" ok=true ms=1')
        return "\n".join([*messages, "MAGS_ENUM_DONE"])

    def test_same_named_mixer_second_script_and_reordered_invisible_page(self):
        old, new = self.fresh()
        self.assertEqual(len(self.first["inspector"]["components"]), 8)
        self.assertEqual([slot["name"] for slot in old[0]["components"]], ["Mixer", "Mixer"])
        self.assertEqual(old[0]["components"], new[0]["components"])
        self.assertEqual(old[0]["components"][1]["key"], KEY)
        self.assertEqual(new[1]["detail"]["properties"][1]["path"], "gains")
        self.assertEqual(old[2]["detail"]["properties"][0]["value"], .25)
        self.assertEqual(new[2]["detail"]["properties"][0]["value"], 1.25)
        self.assertEqual(old[3]["detail"]["properties"], new[3]["detail"]["properties"])
        self.assertEqual(new[3]["detail"]["elementEdit"]["slot"], 10)
        self.assertNotEqual(old[3]["detail"]["elementEdit"]["digest"], new[3]["detail"]["elementEdit"]["digest"])

    def test_reject_hidden_reorder_without_new_review_even_if_revision_is_refreshed(self):
        old = self.stale()
        for step in ("invalid-enter", "race", "stale-apply", "apply"):
            for args in (write(), dict(write(), revision=1, signature="1"*64,
                                       elementEdit=old[3]["detail"]["elementEdit"])):
                with self.assertRaises(ValueError):
                    self.ask(args, step)
        self.cycle(READS[4:8])
        with self.assertRaises(ValueError):
            self.ask(dict(write(), elementEdit=old[3]["detail"]["elementEdit"]), "apply")
        self.assertEqual(self.peer.values[13], 13.25)
        self.assertFalse(self.peer.sets)

    def test_refuse_alias_wrong_slot_paging_index_and_other_operations(self):
        self.fresh()
        for field, value in (("path", "oldGains.Array.data[13]"), ("path", "gains.Array.data[12]"),
                             ("key", EPOCH+".mixer-a"), ("id", "another"), ("op", "set"), ("kind", "int"),
                             ("elementIndex", 1), ("value", 27.25), ("value", False), ("value", float("nan")),
                             ("propertyPage", 0), ("page", True), ("editorEpoch", "other"),
                             ("revision", 1), ("signature", "1"*64), ("label", "gains")):
            with self.assertRaises(ValueError):
                self.ask(dict(write(), **{field: value}), "apply")
        for group, field, value in (("elementEdit", "parent", "oldGains"), ("elementEdit", "count", 15),
                                    ("elementEdit", "slot", 9), ("elementEdit", "key", EPOCH+".mixer-a"),
                                    ("elementEdit", "digest", "a"*64), ("nested", "index", True),
                                    ("nested", "sourcePage", 1), ("nested", "trail", [13])):
            bad = copy.deepcopy(write())
            bad[group][field] = value
            with self.assertRaises(ValueError):
                self.ask(bad, "apply")
        self.assertFalse(self.peer.sets)

    def test_no_cross_script_read_redirect_or_repeat(self):
        self.cycle(READS[:1])
        for args in (read("page"), dict(read("open"), key=EPOCH+".mixer-a"), read("next")):
            with self.assertRaises(ValueError):
                self.ask(args, "open")
        self.assertEqual(len(self.peer.reads), 1)
        self.assertFalse(self.peer.sets)

    def test_one_fresh_value_then_back_is_exact_and_no_redispatch(self):
        log = self.complete()
        self.assertEqual(verify(self.peer, log, capture=True), self.rows)
        self.assertEqual(len(self.rows), 23)
        self.assertEqual(sum(row["click"] for row in self.rows), 11)
        self.assertEqual(verify(self.peer, "\n".join(s for s in log.splitlines() if "CAPTURE" not in s)), self.rows)
        self.assertEqual(len(self.peer.reads), 9)
        self.assertEqual(self.peer.sets, [write()])
        for req in (write(), read("back")):
            with self.assertRaises(ValueError):
                self.ask(req, "back")
        self.peer.twin[13] = -4.75
        with self.assertRaises(ValueError):
            verify(self.peer, log, capture=True)

    def test_incomplete_evidence_rejected(self):
        log = self.complete()
        for wrong in (log.replace("CAPTURE edit", "CAPTURE dismiss"), log.replace('"index": 13', '"index": 12'),
                      log.replace('"stale": true', '"stale": 1'), log.replace("ok=true", "ok=false"),
                      log.replace("Enter a finite number.", ""), log.replace("Collection changed.", "Applied."),
                      log.replace('"focus": "field"', '"focus": "pane"'), log.replace("ms=1", "ms=-1"),
                      log + "\nMAGS_ENUM_DONE", log.replace("MAGS_ENUM_DONE", "MAGS_ENUM_FAILED denied")):
            with self.assertRaises(ValueError):
                verify(self.peer, wrong, capture=True)
        with self.assertRaises(ValueError):
            verify(self.peer, log)

    def test_mode_isolation_and_marker(self):
        for changes in (dict(protocol=True), dict(id="1"), dict(role="effects"), dict(timeoutMs=1)):
            with self.assertRaises(ValueError):
                self.ask(STATUS, **changes)
        with self.assertRaises(ValueError):
            self.ask(dict(action="snapshot", editorEpoch=EPOCH))
        with self.assertRaises(ValueError):
            run_peer(None, None, 0, None, None, attached=False, element=True, audio_pair=True)
        self.peer.marker.write_text("outside")
        with self.assertRaises(ValueError):
            self.ask(STATUS)


if __name__ == "__main__":
    unittest.main()
