"""Offline verification of the disposable field finder peer. No desktop launch."""
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from inspector_fields import (CLICKS, EPOCH, READS, SIGNATURE, STEPS, TEXT, FieldPeer,
                              expected_request, run, verify)


class FieldSearch(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.directory = Path(tmp.name).resolve()
        self.peer = FieldPeer(self.directory)
        self.lines = []
        self.serial = 0
        self.state = self.send(dict(action="snapshot", editorEpoch=EPOCH))

    def send(self, args, **changes):
        self.serial += 1
        req = dict(role="studio", id=str(self.serial), protocol=1, command="editor_objects",
                   args=args, timeoutMs=6000)
        req.update(changes)
        return self.peer.request(req, "\n".join(self.lines))

    def play(self, stop=None):
        for i, step in enumerate(STEPS):
            detail = self.state["inspector"].get("detail", {})
            found = detail.get("fieldFind", {})
            query = found.get("request", {})
            path = detail["properties"][found["index"]]["path"] if found else None
            row = dict(i=i, step=step, focus="field" if step in TEXT else "pane", click=step in CLICKS,
                       revision=self.state["revision"], dirty=self.state["dirty"], text=TEXT.get(step),
                       key=detail.get("key"), propertyPage=detail.get("page"), query=query.get("query"),
                       count=found.get("count"), hit=query.get("hit"), index=found.get("index"),
                       path=path, refused=step == "finish")
            self.lines.append("MAGS_ATTACHED " + json.dumps(row))
            if step == stop:
                return
            if step in READS:
                self.state = self.send(expected_request(step))
                if step == "submit-stale":
                    bad = self.state["inspector"]["detail"]
                    self.assertEqual(bad["fieldFind"]["index"], 2)
                    self.assertEqual(bad["properties"][2]["path"], "gain2")
                    self.lines.append('MAGS_RECEIPT "inspect" ok=false ms=3')
                    self.state = self.send(dict(action="status", editorEpoch=EPOCH, componentOverview=True))
                else:
                    self.lines.append('MAGS_RECEIPT "inspect" ok=true ms=2')
        self.lines.append("MAGS_ATTACHED_DONE")

    def test_label_and_path_matches_cross_pages_and_clear_recovers(self):
        self.play()
        rows = verify(self.peer, "\n".join(self.lines))
        self.assertEqual([r["path"] for r in rows if r["path"]], ["fog.color", "rim.tint", "fog.color"])
        self.assertEqual(sum(r["click"] for r in rows), 6)
        self.assertEqual(self.peer.reads, READS)
        self.assertFalse(self.peer.sets)
        self.assertTrue(self.peer.recovered)
        with self.assertRaises(ValueError):
            self.send(expected_request("open"))

    def test_crossed_epoch_revision_component_page_query_and_mutation_are_rejected(self):
        self.play("submit")
        request = expected_request("submit")
        for change in (dict(editorEpoch="other"), dict(id="other"), dict(revision=True), dict(key="route"),
                       dict(propertyPage=1), dict(page=1), dict(path="fog.color"), dict(op="set", value=2),
                       dict(fieldFind=dict(query="Tint", hit=1, signature=SIGNATURE)),
                       dict(fieldFind=dict(query="Tint", hit=0, signature="a" * 64)),
                       dict(fieldFind=dict(query="Gain", hit=0, signature=SIGNATURE)),
                       dict(fieldFind=dict(query="Tint", hit=0, signature=SIGNATURE, path="rim.tint"))):
            with self.subTest(change=change), self.assertRaises(ValueError):
                self.send(dict(request, **change))
        for wrong in (dict(role="qa"), dict(id="1"), dict(protocol=True), dict(command="play_mode")):
            with self.assertRaises(ValueError):
                self.send(request, **wrong)
        self.assertEqual(self.peer.reads, ["open"])
        self.assertEqual(self.peer.revision, 1)
        self.assertFalse(self.peer.sets)

    def test_refusal_receipt_shape_focus_and_order_required(self):
        self.play()
        trace = "\n".join(self.lines)
        for wrong in (trace.replace("ok=false", "ok=true"), trace.replace('"refused": true', '"refused": false'),
                      trace.replace('"focus": "field"', '"focus": "pane"', 1), trace.replace("rim.tint", "gain0"),
                      trace.replace('"propertyPage": 1', '"propertyPage": 0'), trace.replace('"hit": 1', '"hit": 0'),
                      trace.replace("MAGS_ATTACHED_DONE", ""), trace + '\nMAGS_RECEIPT "inspect" ok=true ms=8'):
            with self.assertRaises(ValueError):
                verify(self.peer, wrong)
        self.peer.recovered = False
        with self.assertRaises(ValueError):
            verify(self.peer, trace)

    def test_must_use_the_current_page_after_next(self):
        self.play("prev")
        with self.assertRaises(ValueError):
            self.send(dict(expected_request("prev"), propertyPage=0))
        self.assertEqual(self.peer.reads, ["open", "submit", "next"])

    def test_challenge_is_exclusive_and_no_launch_under_an_existing_root(self):
        self.play("open")
        marker = self.peer.root / ".mags-script-filter-fixture"
        marker.write_text(self.peer.nonce)
        with self.assertRaises(ValueError):
            self.send(expected_request("open"))
        with patch("inspector_enum.subprocess.Popen") as launch:
            with self.assertRaises(FileExistsError):
                run(self.directory, Path(__file__))
            launch.assert_not_called()

    def test_replaced_finder_challenge_is_rejected(self):
        self.play("open")
        self.peer.markers[1].write_text("changed")
        with self.assertRaises(ValueError):
            self.send(expected_request("open"))
        self.assertEqual(self.peer.reads, [])


if __name__ == "__main__":
    unittest.main()
