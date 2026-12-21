"""Exercise only the isolated particle fixture and receipt checks."""
import copy
import json
from pathlib import Path
import tempfile
import unittest

from inspector_audio_pair import PREVIOUS, STATUS
from inspector_particle_pair import (CAPTURE, EMITTER, EPOCH, QUERY, RENDERER, STEPS, TYPES,
                                     ParticlePeer, add, expected, offer, run_peer, verify)


class ParticleFixture(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.peer = ParticlePeer(Path(folder.name))
        self.rows = expected()
        self.serial = 0
        self.ask({}, command="ping")
        self.first = self.ask(dict(action="snapshot", editorEpoch=EPOCH))

    def ask(self, args, step=None, **changes):
        self.serial += 1
        req = dict(id=str(self.serial), role="studio", protocol=1, timeoutMs=6000,
                   command="editor_objects", args=args)
        req.update(changes)
        n = STEPS.index(step)+1 if step else 0
        return self.peer.request(req, "\n".join("MAGS_ENUM " + json.dumps(row) for row in self.rows[:n]))

    def changed(self):
        a = self.ask(QUERY, "search")
        b = self.ask(STATUS, "race")
        self.assertEqual((a["sceneSet"], b["sceneSet"]), ("a"*32, "b"*32))
        for field in ("selection", "epoch", "revision", "treeRevision", "inspector", "inspectorStamp"):
            self.assertEqual(a[field], b[field])
        self.assertFalse(self.peer.sets)
        return a["catalog"]

    def fresh(self):
        original = self.changed()
        fresh = self.ask(QUERY, "search-again")["catalog"]
        self.assertNotEqual(original, fresh)
        original["sceneSet"] = "b"*32
        self.assertEqual(original, fresh)

    def complete(self):
        self.fresh()
        after = self.ask(add(), "confirm")
        self.assertTrue(after["componentEdited"] and after["selection"]["dirty"] and after["dirty"])
        panel = after["inspector"]
        self.assertEqual((panel["count"], panel["page"], panel["pages"], panel["focusSlot"]), (9, 1, 2, 9))
        self.assertEqual(panel["detail"]["key"], RENDERER)
        self.assertEqual(panel["components"][0]["key"], RENDERER)
        self.assertEqual(panel["added"]["particleDefaults"], dict(playOnAwake=False, loop=False))
        self.assertEqual(panel["added"]["companion"], dict(key=EMITTER, slot=8, type=TYPES[1]))
        previous = self.ask(PREVIOUS, "previous")["inspector"]
        self.assertEqual(previous["components"][7]["key"], EMITTER)
        self.assertNotIn("added", previous)
        messages = []
        for row in self.rows:
            if row["step"] in CAPTURE:
                messages.append("MAGS_PARTICLE_PAIR_CAPTURE " + row["step"])
            messages.append("MAGS_ENUM " + json.dumps(row))
            if row["step"] in ("search", "search-again", "confirm", "previous"):
                messages.append('MAGS_RECEIPT "inspect" ok=true ms=1')
        return "\n".join([*messages, "MAGS_ENUM_DONE"])

    def test_keyboard_reviews_and_cancel_return_to_each_exact_row(self):
        catalog = self.ask(QUERY, "search")["catalog"]
        self.assertEqual([item["type"] for item in catalog["items"]], list(TYPES))
        for i, item in enumerate(catalog["items"]):
            self.assertEqual(item["particlePair"], offer(i))
            self.assertEqual(item["particlePair"]["extra"], TYPES[1-i])
            self.assertTrue(item["reason"])
            review, cancel, down = self.rows[3+3*i:6+3*i]
            self.assertEqual([review["row"], cancel["row"], down["row"]], [i]*3)
            self.assertEqual(cancel["review"], offer(i))
            self.assertTrue(cancel["confirm"])
            self.assertFalse(cancel["click"])
            self.assertEqual(down["focus"], "row")
        self.assertFalse(self.peer.sets)

    def test_no_writes_after_scene_change_without_a_new_review(self):
        self.changed()
        for event in ("stale", "escape", "dismiss", "confirm"):
            for scope in ("a", "b"):
                with self.assertRaises(ValueError):
                    self.ask(dict(add(), sceneSet=scope*32), event)
        self.assertFalse(self.peer.sets)
        self.assertEqual(self.peer.revision, 1)

    def test_no_retarget_or_unreviewed_playback(self):
        self.fresh()
        for key, value in (("op", "add"), ("op", "addAudioFilter"), ("type", TYPES[1]),
                           ("revision", 2), ("treeRevision", True), ("sceneSet", "a"*32),
                           ("id", "replacement"), ("signature", "2"*64), ("particlePair", offer(1))):
            with self.assertRaises(ValueError):
                self.ask(dict(add(), **{key: value}), "confirm")
        for key, value in (("primary", TYPES[1]), ("extra", TYPES[0]), ("owner", "another"),
                           ("count", 8), ("playOnAwake", True), ("loop", 0), ("scene", "Assets/Other.unity")):
            wrong = copy.deepcopy(add())
            wrong["particlePair"][key] = value
            with self.assertRaises(ValueError):
                self.ask(wrong, "confirm")
        with self.assertRaises(ValueError):
            self.ask(add(), "fresh")
        self.assertFalse(self.peer.sets)

    def test_one_dispatch_shows_renderer_then_emitter_and_no_redispatch(self):
        trace = self.complete()
        self.assertEqual(verify(self.peer, trace, capture=True), self.rows)
        self.assertEqual(verify(self.peer, "\n".join(s for s in trace.splitlines() if "CAPTURE" not in s)), self.rows)
        self.assertEqual(len(self.rows), 22)
        self.assertEqual(sum(row["click"] for row in self.rows), 5)
        self.assertEqual(self.peer.sets, [add()])
        for req in (add(), PREVIOUS, QUERY):
            with self.assertRaises(ValueError):
                self.ask(req, "emitter")

    def test_bad_capture_or_receipt_never_supplies_proof(self):
        log = self.complete()
        for wrong in (log.replace("MAGS_PARTICLE_PAIR_CAPTURE", "MAGS_AUDIO_PAIR_CAPTURE"),
                      log.replace('"loop": false', '"loop": true'), log.replace('"slot": 8', '"slot": 9'),
                      log.replace('"stale": true', '"stale": 1'), log.replace("ok=true", "ok=false"),
                      log.replace('"focus": "review"', '"focus": "row"'), log.replace("ms=1", "ms=-1"),
                      log + "\nMAGS_ENUM_DONE", log.replace("MAGS_ENUM_DONE", "MAGS_ENUM_FAILED denied")):
            with self.assertRaises(ValueError):
                verify(self.peer, wrong, capture=True)

    def test_one_marked_peer_and_exclusive_mode(self):
        for bad in (dict(protocol=True), dict(id="1"), dict(role="effects"), dict(timeoutMs=1)):
            with self.assertRaises(ValueError):
                self.ask(STATUS, **bad)
        with self.assertRaises(ValueError):
            self.ask(dict(action="snapshot", editorEpoch=EPOCH))
        for extra in (dict(audio_pair=True), dict(element=True), dict(urp_pair="Light")):
            with self.assertRaises(ValueError):
                run_peer(None, None, 0, None, None, attached=False, particles=True, **extra)
        self.peer.marker.write_text("changed")
        with self.assertRaises(ValueError):
            self.ask(STATUS)


if __name__ == "__main__":
    unittest.main()
