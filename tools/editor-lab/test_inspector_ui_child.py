"""Protocol and trace contracts only. No desktop or Unity run."""
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from inspector_ui_child import (CHILD, EPOCH, FINAL, NAME, PAGE, RECT, SOURCE, STATUS,
                                ChildPeer, create, expected, offer, run_peer, verify)


class UiChildReview(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.peer = ChildPeer(Path(directory.name))
        self.rows = ["MAGS_ENUM " + json.dumps(x) for x in expected()]
        self.n = 0
        self.ask({}, 0, "ping")
        self.ask(dict(action="snapshot", editorEpoch=EPOCH), 0)

    def ask(self, args, count, command="editor_objects"):
        self.n += 1
        return self.peer.request(dict(id=str(self.n), protocol=1, role="studio", command=command,
                                      timeoutMs=6000, args=args), "\n".join(self.rows[:count]))

    def review(self):
        first = self.ask(PAGE, 3)["catalog"]
        self.assertEqual(first["items"][0]["uiChild"], offer())
        state = self.ask(STATUS, 8)
        self.assertEqual(state["revision"], 1)
        second = self.ask(PAGE, 12)["catalog"]
        self.assertEqual(first["signature"], second["signature"])
        self.assertNotEqual(first["sceneSet"], second["sceneSet"])
        self.assertEqual(first["items"], second["items"])

    def test_exact_child_and_a_separate_review_on_the_new_selection(self):
        self.review()
        reply = self.ask(create(), 14)
        self.assertEqual(reply["selection"]["parent"], SOURCE)
        self.assertEqual(reply["selection"]["name"], NAME)
        self.assertEqual([c["type"] for c in reply["inspector"]["components"]], [RECT])
        self.assertEqual(reply["catalog"]["items"][0]["reason"], "")
        self.assertEqual(reply["catalog"]["query"], "UnityEngine.Canvas")
        self.assertNotIn("uiChild", reply["catalog"]["items"][0])
        final = self.ask(FINAL, 14)
        self.assertEqual([g["id"] for g in final["rows"]], [SOURCE, "sibling", CHILD])
        for request in (create(), FINAL, PAGE, dict(create(), id=CHILD, op="add")):
            with self.assertRaises(ValueError):
                self.ask(request, 14)
        trace = self.rows.copy()
        receipt = 'MAGS_RECEIPT "inspect" ok=true ms=1'
        for i in (14, 12, 3):
            trace.insert(i, receipt)
        trace.insert(17, 'MAGS_RECEIPT "snapshot" ok=true ms=3')
        trace.append("MAGS_ENUM_DONE")
        self.assertEqual(verify(self.peer, "\n".join(trace)), expected())
        for changed in (trace[:-1], trace + [receipt], [trace[3], *trace[:3], *trace[4:]],
                        [s.replace('"stale": true', '"stale": 1') for s in trace],
                        [s.replace('"rect": true', '"rect": false') for s in trace],
                        [s.replace('"focus": "review"', '"focus": "pane"') for s in trace],
                        trace[:3] + ["MAGS_ENUM_FAILED"] + trace[3:]):
            with self.assertRaises(ValueError):
                verify(self.peer, "\n".join(changed))

    def test_wrong_review_does_not_switch_the_selected_object(self):
        self.review()
        for key, value in (("sceneSet", "a"*32), ("id", CHILD), ("type", "UnityEngine.Canvas, Another"),
                           ("label", "Button"), ("op", "add"), ("revision", True), ("query", "UI"),
                           ("signature", "e"*64), ("editorEpoch", "old"), ("treeRevision", 0),
                           ("uiChild", dict(offer(), layer=4)), ("uiChild", dict(offer(), name="UI Element")),
                           ("uiChild", dict(offer(), parent="sibling")), ("uiChild", dict(offer(), count=0)),
                           ("value", "1")):
            with self.subTest(key=key), self.assertRaises(ValueError):
                self.ask(dict(create(), **{key: value}), 14)
        with self.assertRaises(ValueError):
            self.ask(create(), 13)
        self.assertEqual(self.peer.state()["selection"]["id"], SOURCE)
        self.assertFalse(self.peer.sets)

    def test_interruption_and_unverified_project_cannot_authorize_a_write(self):
        self.ask(PAGE, 3)
        with self.assertRaises(ValueError):
            self.ask(create(), 4)
        self.rows[7] = self.rows[7].replace('"confirm": true', '"confirm": false')
        with self.assertRaises(ValueError):
            self.ask(STATUS, 8)
        self.peer.marker.write_text("other")
        with self.assertRaises(ValueError):
            self.ask(STATUS, 9)
        self.assertEqual(self.peer.scope, "a")
        self.assertFalse(self.peer.sets)

    def test_cannot_combine_with_other_native_edit_modes(self):
        with patch("inspector_enum.subprocess.Popen") as launch, self.assertRaises(ValueError):
            run_peer(None, None, 0, ChildPeer, verify, attached=False, ui_child=True, prefab_mask=True)
        launch.assert_not_called()


if __name__ == "__main__":
    unittest.main()
