"""Synthetic peer and verifier tests only. No native processes or projects."""
import copy
import json
from pathlib import Path
import tempfile
import unittest

from inspector_audio_pair import (AUDIO, CAPTURE, EPOCH, FILTER, FILTERS, PREVIOUS, QUERY, SOURCE, STATUS,
                                  AudioPeer, add, expected, offer, run_peer, through, verify)


class AudioFixture(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.peer = AudioPeer(Path(folder.name))
        self.rows = expected()
        self.serial = 0
        self.ask({}, command="ping")
        self.first = self.ask(dict(action="snapshot", editorEpoch=EPOCH))

    def ask(self, args, step=None, **changes):
        self.serial += 1
        req = dict(id=str(self.serial), role="studio", protocol=1, timeoutMs=6000,
                   command="editor_objects", args=args)
        req.update(changes)
        rows = self.rows[:through(step) if step else 0]
        return self.peer.request(req, "\n".join("MAGS_ENUM " + json.dumps(row) for row in rows))

    def changed(self):
        before = self.ask(QUERY, "search")
        after = self.ask(STATUS, "race")
        self.assertEqual(before["sceneSet"], "a" * 32)
        self.assertEqual(after["sceneSet"], "b" * 32)
        for field in ("selection", "epoch", "revision", "treeRevision", "inspector", "inspectorStamp"):
            self.assertEqual(before[field], after[field])
        self.assertFalse(self.peer.sets)
        return before["catalog"]

    def fresh(self):
        old = self.changed()
        new = self.ask(QUERY, "search-again")["catalog"]
        self.assertNotEqual(old, new)
        old["sceneSet"] = "b" * 32
        self.assertEqual(old, new)

    def complete(self):
        self.fresh()
        result = self.ask(add(), "confirm")
        data = result["inspector"]
        self.assertEqual(result["selection"]["id"], SOURCE)
        self.assertTrue(result["dirty"] and result["selection"]["dirty"])
        self.assertEqual((data["page"], data["pages"], data["count"], data["focusSlot"]), (1, 2, 9, 9))
        self.assertEqual(data["detail"]["key"], FILTER)
        self.assertEqual(data["components"][0]["key"], FILTER)
        self.assertEqual(data["added"]["companion"], dict(slot=8, key=AUDIO, type=offer()["extra"],
                                                         playOnAwake=False, clipAssigned=False))
        returned = self.ask(PREVIOUS, "previous")["inspector"]
        self.assertNotIn("added", returned)
        self.assertEqual(returned["components"][7]["key"], AUDIO)
        messages = []
        for row in self.rows:
            if row["step"] in CAPTURE:
                messages.append("MAGS_AUDIO_PAIR_CAPTURE " + row["step"])
            messages.append("MAGS_ENUM " + json.dumps(row))
            if row["step"] in ("search", "search-again", "confirm", "previous"):
                messages.append('MAGS_RECEIPT "inspect" ok=true ms=1')
        messages.append("MAGS_ENUM_DONE")
        return messages

    def test_six_reviews_cancel_to_exact_row_and_base_is_never_a_fallback(self):
        items = self.ask(QUERY, "search")["catalog"]["items"]
        self.assertEqual([i["name"] for i in items[:6]], ["Audio " + n + " Filter" for n in FILTERS])
        self.assertEqual(len(set(i["audioPair"]["primary"] for i in items[:6])), 6)
        self.assertEqual(items[6]["type"], "UnityEngine.AudioBehaviour, UnityEngine.AudioModule")
        for i, item in enumerate(items[:6]):
            review, cancel, down = self.rows[3 + 3*i:6 + 3*i]
            self.assertEqual([review["row"], cancel["row"], down["row"]], [i]*3)
            self.assertEqual(cancel["review"], item["audioPair"])
            self.assertEqual([review["focus"], cancel["focus"], down["focus"]], ["row", "review", "row"])
        for step in ("cancel", "legacy", "pick", "race"):
            with self.assertRaises(ValueError):
                self.ask(dict(add(), sceneSet="a"*32), step)
        self.assertFalse(self.peer.sets)

    def test_missing_or_rebound_row_does_not_authorize_a_scene_change(self):
        self.ask(QUERY, "search")
        for i, key, wrong in ((4, "review", offer(1)), (5, "row", 1), (8, "focus", "pane"),
                              (19, "confirm", 1), (22, "row", 0), (24, "dirty", 0)):
            original = self.rows[i][key]
            self.rows[i][key] = wrong
            with self.assertRaises(ValueError):
                self.ask(STATUS, "race")
            self.rows[i][key] = original
        self.assertEqual(self.peer.scope, "a")
        self.assertFalse(self.peer.sets)

    def test_stale_scene_same_stamp_cannot_add_without_reopening(self):
        self.changed()
        for step in ("stale", "escape", "dismiss", "confirm"):
            for scope in ("a", "b"):
                with self.assertRaises(ValueError):
                    self.ask(dict(add(), sceneSet=scope*32), step)
        self.assertFalse(self.peer.sets)
        self.assertEqual(self.peer.revision, 1)

    def test_refuse_wrong_grant_defaults_and_redirect_to_base_or_listener(self):
        self.fresh()
        grant = add()
        for field, value in (("signature", "2"*64), ("sceneSet", "a"*32), ("id", "twin"),
                             ("revision", True), ("treeRevision", 2), ("op", "add"), ("page", 1),
                             ("editorEpoch", "other"), ("label", "Audio Chorus Filter"), ("audioPair", offer(1))):
            with self.assertRaises(ValueError):
                self.ask(dict(grant, **{field: value}), "confirm")
        for field, value in (("owner", "other"), ("count", 8), ("playOnAwake", 0), ("clipAssigned", True),
                             ("extra", "UnityEngine.AudioListener, UnityEngine.AudioModule"),
                             ("primary", "UnityEngine.AudioBehaviour, UnityEngine.AudioModule"),
                             ("scene", "Assets/Other.unity")):
            wrong = copy.deepcopy(grant)
            wrong["audioPair"][field] = value
            with self.assertRaises(ValueError):
                self.ask(wrong, "confirm")
        with self.assertRaises(ValueError):
            self.ask(grant, "fresh")
        self.assertFalse(self.peer.sets)

    def test_one_confirmation_expands_filter_then_source_on_prior_page(self):
        log = self.complete()
        self.assertEqual(verify(self.peer, "\n".join(log), capture=True), self.rows)
        self.assertEqual(verify(self.peer, "\n".join(s for s in log if "CAPTURE" not in s)), self.rows)
        for args in (add(), QUERY, PREVIOUS):
            with self.assertRaises(ValueError):
                self.ask(args, "source")
        self.assertEqual(len(self.peer.sets), 1)

    def test_no_silent_receipt_loss_or_capture_reordering(self):
        lines = self.complete()
        trace = "\n".join(lines)
        self.assertEqual(len(self.rows), 35)
        self.assertEqual([s.split()[-1] for s in lines if "CAPTURE" in s], list(CAPTURE))
        for wrong in (trace.replace("CAPTURE pick", "CAPTURE confirm"), trace.replace("ms=1", "ms=-1"),
                      trace.replace('"slot": 8', '"slot": 9'), trace.replace('"stale": true', '"stale": 1'),
                      trace.replace('"confirm": false', '"confirm": true'), trace.replace("ok=true", "ok=false"),
                      trace.replace('"playOnAwake": false', '"playOnAwake": true'), trace + "\nMAGS_ENUM_DONE",
                      trace.replace("MAGS_ENUM_DONE", "MAGS_ENUM_FAILED denied")):
            with self.assertRaises(ValueError):
                verify(self.peer, wrong, capture=True)
        with self.assertRaises(ValueError):
            verify(self.peer, trace)

    def test_no_changed_marker_combined_modes_wrong_role_or_second_attachment(self):
        for change in (dict(protocol=True), dict(id="1"), dict(role="effects"), dict(timeoutMs=1)):
            with self.assertRaises(ValueError):
                self.ask(STATUS, **change)
        with self.assertRaises(ValueError):
            self.ask({}, command="ping")
        self.peer.marker.write_text("invalid")
        with self.assertRaises(ValueError):
            self.ask(STATUS)
        for flag in (dict(urp_pair="Light"), dict(ui_child=True), dict(physics=True)):
            with self.assertRaises(ValueError):
                run_peer(None, None, 0, None, None, attached=False, audio_pair=True, **flag)


if __name__ == "__main__":
    unittest.main()
