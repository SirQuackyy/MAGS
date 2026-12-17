"""Synthetic peer and transcript only. No application, project or Editor."""
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from inspector_enum import EPOCH, FIRST, KEY, Peer, SECOND, SOURCE, STEPS, run, verify


def trace(stop="finish", change=None):
    lines = []
    for i, step in enumerate(STEPS):
        text = {3: "Start", 4: "First", 5: "Start", 6: "Last", 8: "Start", 9: "Last",
                10: "Last", 11: "Last", 14: "Start", 15: "Last"}.get(i)
        details = i not in (0, 1, 10, 11, 12)
        row = dict(i=i, step=step, text=text, revision=1 + int(i >= 10) + int(i == 16),
                   stale=step in ("stale-apply", "reject"), refused=step == "reject", expanded=details,
                   click=step.endswith(("picker", "last")) or step in ("open", "reopen-component"),
                   focus="field" if text else "pane", dirty=step == "finish", confirmed=step == "finish",
                   options=(FIRST if i < 10 else SECOND) if details else None,
                   value=(2 if step == "finish" else 0) if details else None)
        row.update((change or {}).get(step, {}))
        lines.append("MAGS_ENUM " + json.dumps(row))
        if step in ("picker", "fresh-picker", "finish"):
            lines.insert(-1, 'MAGS_RECEIPT "inspect" ok=true ms=31')
        if step == stop:
            break
    if stop == "finish":
        lines.append("MAGS_ENUM_DONE")
    return "\n".join(lines)


class EnumPeer(unittest.TestCase):
    def setUp(self):
        work = tempfile.TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.out = Path(work.name).resolve()
        self.peer = Peer(self.out)
        self.count = 0
        self.base = dict(action="inspect", editorEpoch=EPOCH, page=0, propertyPage=0, key=KEY, id=SOURCE)
        self.write = dict(self.base, op="set", path="route", signature="2" * 64, revision=2, value=2)

    def send(self, args, step, **envelope):
        self.count += 1
        request = dict(id=str(self.count), protocol=1, role="studio", command="editor_objects",
                       args=args, timeoutMs=6000)
        request.update(envelope)
        return self.peer.request(request, trace(step) if step else "")

    def opened(self):
        ping = self.send({}, None, command="ping")
        self.assertEqual(ping["epoch"], EPOCH)
        initial = self.send(dict(action="snapshot", editorEpoch=EPOCH), None)
        self.assertEqual(initial["selection"]["id"], SOURCE)
        first = self.send(dict(self.base, op="read", revision=1), "open")
        route, flags = first["inspector"]["detail"]["properties"]
        self.assertEqual(route["options"].index("Last"), 3)
        self.assertEqual(route["enumChoice"], 1)
        self.assertNotIn("enumChoice", flags)
        self.assertFalse(flags["editable"])
        self.assertNotIn("options", flags)

    def changed(self):
        self.opened()
        status = dict(action="status", editorEpoch=EPOCH, componentOverview=True)
        old = self.send(status, "race-last")
        updated = self.send(status, "race")
        self.assertEqual((old["revision"], updated["revision"]), (1, 2))
        self.assertEqual(old["inspectorStamp"], updated["inspectorStamp"])
        second = self.send(dict(self.base, op="read", revision=2), "reopen-component")
        self.assertEqual(second["inspector"]["detail"]["properties"][0]["options"].index("Last"), 2)

    def test_only_new_index_can_be_written_and_never_replayed(self):
        self.changed()
        result = self.send(self.write, "apply")
        self.assertEqual(result["revision"], 3)
        self.assertTrue(result["dirty"] and result["componentEdited"])
        self.assertEqual(result["inspector"]["detail"]["properties"][0]["value"], 2)
        with self.assertRaises(ValueError):
            self.send(self.write, "apply")
        self.assertEqual(len(verify(self.peer, trace())), 17)
        self.assertFalse(list((self.peer.root / "Assets").iterdir()))

    def test_refuses_cancel_reordered_and_stale_or_ambiguous_writes(self):
        self.opened()
        for step in ("cancel", "race", "stale-apply"):
            with self.subTest(step=step), self.assertRaises(ValueError):
                self.send(dict(self.write, value=3, revision=1, signature="1" * 64), step)
        self.assertEqual(self.peer.sets, [])

    def test_rejects_flags_wrong_key_stale_ticket_unapproved_and_non_integer(self):
        self.changed()
        for delta in [dict(path="audience"), dict(value=3), dict(value=True), dict(value=2.0),
                      dict(value="2"), dict(editorEpoch="old"), dict(signature="1" * 64),
                      dict(revision=1), dict(id="other"), dict(key="other"), dict(page=1),
                      dict(options=FIRST), dict(action="undo"), dict(op="remove")]:
            with self.subTest(delta=delta), self.assertRaises(ValueError):
                self.send(dict(self.write, **delta), "apply")
        with self.assertRaises(ValueError):
            self.send(self.write, "stale-apply")
        self.assertEqual(self.peer.sets, [])

    def test_verifier_rejects_weak_or_partial_receipts(self):
        self.changed()
        self.send(self.write, "apply")
        for step, wrong in [("cancel", dict(text=None)), ("last", dict(click=False)),
                            ("stale-apply", dict(stale=False)), ("reject", dict(refused=False)),
                            ("fresh-picker", dict(options=FIRST)), ("apply", dict(focus="pane")),
                            ("finish", dict(value=3)), ("finish", dict(confirmed=False))]:
            with self.subTest(step=step), self.assertRaises(ValueError):
                verify(self.peer, trace(change={step: wrong}))
        for bad in [trace("apply"), trace() + "\nMAGS_ENUM_FAILED", trace() + "\nMAGS_ENUM_DONE",
                    trace().replace("ok=true", "ok=false"), trace() + '\nMAGS_RECEIPT "undo" ok=true ms=1']:
            with self.assertRaises(ValueError):
                verify(self.peer, bad)

    def test_rejects_changed_marker_repeated_id_and_wrong_role(self):
        self.send({}, None, command="ping", id="first")
        for override in [dict(id="first"), dict(role="tester"), dict(protocol=True)]:
            with self.assertRaises(ValueError):
                self.send({}, None, command="ping", **override)
        (self.peer.root / ".mags-enum-fixture").write_text("different")
        with self.assertRaises(ValueError):
            self.send({}, None, command="ping")

    def test_never_uses_an_existing_directory_or_a_project(self):
        with patch("inspector_enum.subprocess.Popen") as spawn:
            with self.assertRaises(FileExistsError):
                run(self.out, Path(__file__))
            spawn.assert_not_called()
        (self.peer.root / "ProjectSettings").mkdir()
        with self.assertRaises(ValueError):
            self.peer.isolated()
