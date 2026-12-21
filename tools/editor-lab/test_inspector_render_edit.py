"""Offline verification of the synthetic Renderer peer. No Studio or Unity launch."""
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from inspector_enum import EPOCH, KEY, SOURCE, ReplayInterrupted, check_completion, guard_stop, run_peer
from inspector_render_edit import AFTER, BEFORE, RendererPeer, expected, grant, verify


class RendererReplay(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.peer = RendererPeer(Path(tmp.name))
        self.serial = 0
        self.trace = ["MAGS_ENUM " + json.dumps(row) for row in expected()]
        self.ref = dict(action="inspect", id=SOURCE, key=KEY, page=0, propertyPage=0, editorEpoch=EPOCH)
        self.edit = dict(**self.ref, revision=2, op="set", path="m_RenderingLayerMask", kind="RenderingLayerMask",
                         value=2147483681, renderingReview=grant(2), signature="2" * 64)
        self.ask({}, 0, "ping")
        self.ask(dict(action="snapshot", editorEpoch=EPOCH), 0)

    def ask(self, args, count, command="editor_objects"):
        self.serial += 1
        req = dict(id=str(self.serial), role="studio", protocol=1, timeoutMs=6000, command=command, args=args)
        return self.peer.request(req, "\n".join(self.trace[:count]))

    def review(self):
        panel = self.ask(dict(**self.ref, revision=1, op="read"), 2)["inspector"]
        row, old = panel["detail"]["properties"]
        self.assertEqual(row["renderingMaskPreview"]["slots"][5], "Glow")
        self.assertEqual(row["value"], "2147483649")
        self.assertEqual(old["label"], row["label"])
        self.assertNotIn("renderingMaskEdit", old)
        with self.assertRaises(ValueError):
            self.ask(self.edit, 7)
        self.ask(dict(action="status", editorEpoch=EPOCH, componentOverview=True), 10)
        with self.assertRaises(ValueError):
            self.ask(self.edit, 11)
        panel = self.ask(dict(**self.ref, revision=2, op="read"), 13)["inspector"]
        names = panel["detail"]["properties"][0]["renderingMaskPreview"]["slots"]
        self.assertEqual([names[5], names[13], names[31]], ["Bloom", "Bloom", ""])
        self.assertFalse(self.peer.sets)

    def interrupted(self, reason, count=14):
        ordered = self.trace[:count]
        for i in (16, 13, 2):
            if count >= i:
                ordered.insert(i, 'MAGS_RECEIPT "inspect" ok=true ms=35')
        ordered.append("MAGS_ENUM_FAILED " + reason)
        return "\n".join(ordered)

    def test_exact_bd_prefix_and_specific_guard_failures_are_never_a_pass(self):
        self.review()
        legacy = self.interrupted("Unexpected focus before fresh-toggle")
        with self.assertRaisesRegex(ReplayInterrupted, r"fresh-toggle .*specific cause unavailable.*14/17.*2 reads, 0 accepted writes"):
            check_completion(verify, self.peer, legacy)
        for cause in ("inactive-window", "active-window-changed", "keyboard-focus",
                      "ime", "pending-input", "modifier", "inspector-window", "overlay"):
            with self.subTest(cause=cause), self.assertRaisesRegex(ReplayInterrupted, cause):
                verify(self.peer, self.interrupted(f"Input guard before fresh-toggle: {cause}"))
        self.assertFalse(self.peer.sets)

    def test_wrong_edit_or_extra_request_cannot_be_labeled_as_just_an_interruption(self):
        self.review()
        good = self.interrupted("Unexpected focus before fresh-toggle")
        for bad in (good.replace("Bloom", "Glow"), good.replace("ok=true", "ok=false"),
                    good.replace("fresh-toggle", "apply"), good.replace("MAGS_ENUM_FAILED", "MAGS_ENUM_DONE\nMAGS_ENUM_FAILED"),
                    good + "\nMAGS_ENUM_DONE", good + "\nMAGS_ENUM_FAILED another",
                    good.replace("MAGS_ENUM_FAILED", 'MAGS_RECEIPT "inspect" ok=true ms=35\nMAGS_ENUM_FAILED')):
            with self.assertRaises(ValueError) as error:
                check_completion(verify, self.peer, bad)
            self.assertNotIsInstance(error.exception, ReplayInterrupted)
        self.ask(self.edit, 16)
        with self.assertRaises(ValueError) as error:
            verify(self.peer, good)
        self.assertNotIsInstance(error.exception, ReplayInterrupted)
        with self.assertRaisesRegex(ReplayInterrupted, "1 accepted write"):
            verify(self.peer, self.interrupted("Input guard before finish: modifier", 16))
        self.assertEqual(self.peer.sets, [AFTER])

    def test_related_replays_preserve_original_failure_and_do_not_log_unrecognized_text(self):
        self.assertIsNone(guard_stop("MAGS_ENUM_FAILED Unexpected active window at /private/example"))
        self.assertIsNone(guard_stop("MAGS_ENUM_FAILED Clipped or disordered MAGS_RENDERING"))
        self.assertIsNone(guard_stop("MAGS_ENUM_FAILED Fixture owner changed before down"))
        def failed(peer, log):
            raise ValueError("Missing reviewed pair")
        with self.assertRaisesRegex(ValueError, "Input gate before review") as error:
            check_completion(failed, self.peer, "MAGS_ENUM_FAILED Unexpected active window at review")
        self.assertEqual(str(error.exception.__cause__), "Missing reviewed pair")
        with self.assertRaises(ValueError):
            check_completion(lambda _p, _l: True, self.peer, "MAGS_ENUM_FAILED anything")

    def test_only_exact_bit_with_unchanged_unnamed_high_slot_survives(self):
        self.review()
        panel = self.ask(self.edit, 16)["inspector"]
        row, old = panel["detail"]["properties"]
        self.assertEqual(row["value"], "2147483681")
        self.assertEqual(BEFORE ^ row["renderingMaskPreview"]["mask"], 32)
        self.assertEqual(old["renderingMaskPreview"]["mask"], 0)
        self.assertEqual(self.peer.sets, [AFTER])
        receipt = 'MAGS_RECEIPT "inspect" ok=true ms=2'
        ordered = self.trace.copy()
        for i in (16, 13, 2):
            ordered.insert(i, receipt)
        ordered.append("MAGS_ENUM_DONE")
        self.assertEqual(verify(self.peer, "\n".join(ordered)), expected())
        for trace in [ordered[:-1], ordered + [receipt], [x.replace("Bloom", "Glow") for x in ordered],
                      [x.replace(str(AFTER), "33") for x in ordered],
                      [x.replace('"0, 5"', '"0, 13"') for x in ordered]]:
            with self.assertRaises(ValueError):
                verify(self.peer, "\n".join(trace))
        with self.assertRaises(ValueError):
            self.ask(self.edit, 16)

    def test_old_duplicate_or_renumbered_layers_cannot_be_applied(self):
        self.review()
        for key, value in [("renderingReview", grant(1)), ("renderingReview", {**grant(2), "mask": 1}),
                           ("renderingReview", None), ("layerTable", grant(2)["slots"]),
                           ("previousMask", -2147483647), ("value", 33), ("value", -2147483615),
                           ("value", BEFORE | (1 << 13)), ("value", True), ("revision", 1),
                           ("path", "effects"), ("kind", "LayerMask"), ("kind", "ScriptFlags"),
                           ("editorEpoch", "other"), ("propertyPage", 1), ("signature", "1" * 64)]:
            with self.assertRaises(ValueError, msg=key):
                self.ask({**self.edit, key: value}, 16)
        with self.assertRaises(ValueError):
            self.ask(self.edit, 15)
        self.assertFalse(self.peer.sets)

    def test_changed_marker_and_mixed_modes_never_issue_a_request(self):
        self.peer.marker.write_text("changed")
        with self.assertRaises(ValueError):
            self.ask(dict(**self.ref, revision=1, op="read"), 2)
        with patch("inspector_enum.subprocess.Popen") as spawn:
            for other in ("rendering", "layers", "flags", "rotation", "attached"):
                options = {"attached": False, "render_edit": True, other: True}
                with self.assertRaises(ValueError):
                    run_peer(self.peer.root, Path(__file__), 0, RendererPeer, verify, **options)
            spawn.assert_not_called()


if __name__ == "__main__":
    unittest.main()
