"""Exercise the synthetic mailbox, expected page order and failures without a desktop launch."""
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from inspector_attached import (ASSEMBLY, FIRST, SECOND, AttachedPeer, ScriptPeer, CLICKS, EPOCH,
                                READS, SCRIPT_CLICKS, SCRIPT_READS, SIGNATURE, expected_request, run, verify)


class Attached(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name).resolve()
        self.peer = AttachedPeer(self.root)
        self.lines = []
        self.serial = 0
        self.state = self.send(dict(action="snapshot", editorEpoch=EPOCH))

    def send(self, args, **override):
        self.serial += 1
        req = dict(role="studio", id=str(self.serial), protocol=1, command="editor_objects",
                   args=args, timeoutMs=6000)
        req.update(override)
        return self.peer.request(req, "\n".join(self.lines))

    def play(self, stop=None):
        scripts = self.peer.scripts
        clicks = SCRIPT_CLICKS if scripts else CLICKS
        for i, step in enumerate(self.peer.steps):
            panel = self.state["inspector"]
            view = panel.get("browse", {})
            field = step in ("type", "submit")
            obs = dict(i=i, step=step, revision=self.state["revision"], dirty=self.state["dirty"],
                       click=step in clicks, focus="field" if field else "pane",
                       text={"type": "", "submit": ASSEMBLY if scripts else "Lamp"}.get(step), back="detail" in panel,
                       page=panel["page"], key=panel.get("detail", {}).get("key"), slot=panel.get("focusSlot"),
                       slots=[r["slot"] for r in view["items"]] if view else None,
                       query=view.get("query"), filter=view.get("filter"),
                       resultsPage=view.get("page"), count=view.get("count"))
            if scripts:
                obs.update(assemblies=[r.get("scriptAssembly") for r in view["items"]] if view else None,
                           assembly=panel["components"][1]["scriptAssembly"] if "detail" in panel else None,
                           refused=step == "finish")
            self.lines.append("MAGS_ATTACHED " + json.dumps(obs))
            if step == stop:
                return
            if step in self.peer.expected_reads:
                self.state = self.send(expected_request(step, scripts))
                if step == "race":
                    self.assertEqual(self.state["inspector"]["components"][1]["scriptAssembly"], FIRST)
                    self.lines.append('MAGS_RECEIPT "inspect" ok=false ms=14')
                    self.state = self.send(dict(action="status", editorEpoch=EPOCH, componentOverview=True))
                else:
                    self.lines.append('MAGS_RECEIPT "inspect" ok=true ms=14')
        self.lines.append("MAGS_ATTACHED_DONE")

    def scripts(self):
        root = self.root / "scripts"
        root.mkdir()
        self.peer = ScriptPeer(root)
        self.state = self.send(dict(action="snapshot", editorEpoch=EPOCH))

    def test_scripts_identity_rejection_and_recovery_after_identical_reads(self):
        self.scripts()
        self.play()
        trace = "\n".join(self.lines)
        rows = {r["step"]: r for r in verify(self.peer, trace)}
        self.assertEqual(self.peer.reads, SCRIPT_READS)
        self.assertEqual(sum(r["click"] for r in rows.values()), 8)
        self.assertEqual(rows["missing"]["filter"], "disabled")
        self.assertEqual(rows["scripts"]["slots"], [2])
        self.assertEqual(rows["scripts"]["assemblies"], [None])
        self.assertEqual(rows["target"]["assemblies"], [FIRST, SECOND])
        self.assertEqual(rows["back"]["assembly"], SECOND)
        self.assertEqual(rows["race"]["slots"], [17, 18])
        self.assertTrue(rows["finish"]["refused"])
        self.assertEqual(expected_request("target", True), expected_request("race", True))
        self.assertFalse(self.peer.sets)
        for wrong in (trace.replace("ok=false", "ok=true"), trace.replace("ok=true", "ok=false", 1),
                      trace.replace('"refused": true', '"refused": false'), trace.replace(SECOND, FIRST),
                      trace.replace('"slots": [17, 18]', '"slots": [18, 17]')):
            with self.assertRaises(ValueError):
                verify(self.peer, wrong)

    def test_scripts_must_keep_the_exact_query_membership_and_challenge(self):
        self.scripts()
        self.play("submit")
        request = expected_request("submit", True)
        for browse in (dict(filter="all", query=ASSEMBLY, page=0), dict(filter="scripts", query="Lamp", page=0),
                       dict(filter="scripts", query=ASSEMBLY, page=1)):
            with self.assertRaises(ValueError):
                self.send(dict(request, browse=browse))
        self.assertEqual(self.peer.reads, ["off", "missing", "scripts"])
        self.peer.challenge.write_text("changed")
        with self.assertRaises(ValueError):
            self.send(request)

    def test_complete_trace_chooses_second_duplicate_and_returns_to_same_order(self):
        self.play()
        rows = verify(self.peer, "\n".join(self.lines))
        self.assertEqual(len(rows), 12)
        self.assertEqual(sum(row["click"] for row in rows), 8)
        self.assertEqual(rows[6]["slots"], rows[8]["slots"])
        self.assertEqual(rows[7]["key"], "lamp.18")
        self.assertEqual(rows[10]["count"], 0)
        self.assertFalse(list((self.peer.root / "Assets").iterdir()))
        with self.assertRaises(ValueError):
            self.send(expected_request("back"))

    def test_refuses_another_duplicate_and_all_writes(self):
        self.play("target")
        request = expected_request("target")
        for change in [dict(key="lamp.17"), dict(focusSlot=17), dict(focusSlot=True),
                       dict(editorEpoch="alias"), dict(id="other"), dict(revision=2),
                       dict(op="set", value=1), dict(op="remove"), dict(op="toggle"),
                       dict(action="undo"), dict(expectedSlots="b" * 64)]:
            with self.subTest(change=change), self.assertRaises(ValueError):
                self.send(dict(request, **change))
        self.assertEqual(self.peer.reads, READS[:3])

    def test_back_only_accepts_previous_membership_and_query(self):
        self.play("back")
        original = expected_request("back")
        self.assertEqual(original["expectedSlots"], SIGNATURE)
        for change in [dict(page=2), dict(key="lamp.18"), dict(expectedSlots="b" * 64),
                       dict(browse=dict(query="Lamp", filter="disabled", page=0)),
                       dict(browse=dict(query="", filter="disabled", page=1))]:
            with self.subTest(change=change), self.assertRaises(ValueError):
                self.send(dict(original, **change))
        with self.assertRaises(ValueError):
            self.send(original, role="tester")
        with self.assertRaises(ValueError):
            self.send(original, id="1")
        panel = self.send(original)["inspector"]
        self.assertEqual([item["slot"] for item in panel["browse"]["items"]], [17, 18])
        self.assertNotIn("detail", panel)

    def test_verifier_rejects_wrong_focus_reorder_or_weak_evidence(self):
        self.play()
        trace = "\n".join(self.lines)
        for step, fields in [("type", dict(focus="pane")), ("submit", dict(text="")),
                             ("target", dict(click=False)), ("back", dict(key="lamp.17")),
                             ("clear", dict(slots=[18, 17])), ("clear", dict(resultsPage=0)),
                             ("missing", dict(query="")), ("close", dict(filter="all")),
                             ("finish", dict(dirty=True)), ("finish", dict(revision=True))]:
            changed = self.lines.copy()
            index = next(i for i, line in enumerate(changed) if f'"step": "{step}"' in line)
            row = json.loads(changed[index].removeprefix("MAGS_ATTACHED "))
            changed[index] = "MAGS_ATTACHED " + json.dumps(dict(row, **fields))
            with self.subTest(step=step), self.assertRaises(ValueError):
                verify(self.peer, "\n".join(changed))
        for bad in [trace.replace("ok=true", "ok=false"), trace.replace("MAGS_ATTACHED_DONE", ""),
                    trace + "\nMAGS_ENUM_FAILED", trace + '\nMAGS_RECEIPT "inspect" ok=true ms=4']:
            with self.assertRaises(ValueError):
                verify(self.peer, bad)
        self.lines[2], self.lines[3] = self.lines[3], self.lines[2]
        with self.assertRaises(ValueError):
            verify(self.peer, "\n".join(self.lines))

    def test_requires_fresh_non_project_fixture_and_both_challenges(self):
        with patch("inspector_enum.subprocess.Popen") as launch:
            with self.assertRaises(FileExistsError):
                run(self.root, Path(__file__))
            launch.assert_not_called()
        self.peer.marker.write_text("different")
        with self.assertRaises(ValueError):
            self.peer.isolated()
        self.peer.marker.write_text(self.peer.nonce)
        (self.peer.root / ".mags-enum-fixture").write_text("different")
        with self.assertRaises(ValueError):
            self.peer.isolated()
