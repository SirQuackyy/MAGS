"""Offline verifier tests. These synthetic traces never stand in for a GPUI run."""
import json
from pathlib import Path
import tempfile
import unittest

import shortcut_owner as owner


def fixture(change=None):
    lines = []
    for i, step in enumerate(owner.STEPS):
        field = i in (7, 8, 9, 10)
        active = "Inspector" if i in (14, 15, 16, 17, 18, 24) else "Main"
        target = "Inspector" if i in (17, 18, 19, 20, 21, 24) else "Main"
        row = dict(i=i, step=step, active=active, target=target,
                   root=not field, field=field, text="i" if i in (8, 9) else "",
                   menu=True, move="I", inspect="Cmd+U", detached=i > 13,
                   panel="Inspector" if i == 13 else "Scene" if active == "Main" else "Inspector",
                   targetActive=target == active, tool=1 if i in (3, 4, 5, 23, 24, 25) else 2)
        if change and i == change[0]:
            row.update(change[1])
        lines.append("MAGS_OWNER " + json.dumps(row))
        if i in owner.ROUTES:
            lines.append("MAGS_CONTROL_ROUTE " + owner.ROUTES[i])
        if active != target:
            lines.append("MAGS_OWNER_BLOCK " + ("action" if step.startswith("menu-") else "key"))
    return lines + ["MAGS_OWNER_DONE"]


class Ownership(unittest.TestCase):
    def reject(self, trace):
        with self.assertRaises(ValueError):
            owner.verify(trace, "darwin")

    def test_complete(self):
        self.assertEqual(owner.verify(fixture(), "darwin"),
                         dict(observations=26, editorCommands=9, inactiveWindowRefusals=6,
                              menuEntriesMatched=True))

    def test_late_duplicate_or_missing_route(self):
        lines = fixture()
        index = lines.index("MAGS_CONTROL_ROUTE Tool(1)")
        self.reject(lines[:index] + lines[index + 1:])
        self.reject(lines[:index] + [lines[index]] + lines[index:])
        self.reject(lines[:index] + [lines[index+1], lines[index]] + lines[index+2:])
        self.reject(lines + ["MAGS_CONTROL_ROUTE Undo"])

    def test_stale_event_must_reach_guard(self):
        lines = fixture()
        index = lines.index("MAGS_OWNER_BLOCK action")
        for replacement in ([], ["MAGS_OWNER_BLOCK key"], ["MAGS_CONTROL_ROUTE Undo"],
                            ["MAGS_OWNER_BLOCK action", "MAGS_CONTROL_ROUTE Undo"]):
            self.reject(lines[:index] + replacement + lines[index + 1:])

    def test_both_directions_and_focus(self):
        for change in [(14, {"targetActive": True}), (15, {"root": False}), (18, {"target": "Main"}),
                       (19, {"detached": False}), (21, {"active": "Inspector"}), (23, {"tool": 2}),
                       (24, {"panel": "Scene"}), (25, {"root": False})]:
            with self.subTest(change=change):
                self.reject(fixture(change))

    def test_profile_or_text_drift(self):
        for change in [(0, {"inspect": "Cmd+3"}), (3, {"move": "W"}), (5, {"menu": False}),
                       (7, {"field": False}), (8, {"text": ""}), (9, {"tool": 1}),
                       (10, {"text": "i"}), (11, {"field": True})]:
            self.reject(fixture(change))

    def test_incomplete_or_replayed(self):
        lines = fixture()
        self.reject(lines[:-1])
        self.reject(lines[:-2] + ["MAGS_OWNER_DONE"])
        self.reject(lines + lines)
        self.reject(lines[:-1] + ["MAGS_OWNER_FAILED", "MAGS_OWNER_DONE"])

    def test_private_lab_only(self):
        with tempfile.TemporaryDirectory() as parent:
            out = Path(parent) / "out"
            env = owner.prepare(out)
            owner.unchanged(out, env)
            self.assertEqual(env["HOME"], str(out))
            self.assertNotIn("GITHUB_TOKEN", env)
            self.assertEqual(env["MAGS_DISABLE_STREAM"], "1")
            with self.assertRaises(FileExistsError):
                owner.prepare(out)
            (out / "Lab" / "Assets" / "leak").touch()
            with self.assertRaises(ValueError):
                owner.unchanged(out, env)

    def test_ticket_and_profile_changes_rejected(self):
        with tempfile.TemporaryDirectory() as parent:
            out = Path(parent) / "out"
            env = owner.prepare(out)
            with self.assertRaises(ValueError):
                owner.unchanged(out, dict(env, MAGS_SHORTCUT_NONCE="0" * 32))
            (Path(env["XDG_CONFIG_HOME"]) / "gamedev-studio/editor-shortcuts.json").write_text("{}")
            with self.assertRaises(ValueError):
                owner.unchanged(out, env)


if __name__ == "__main__":
    unittest.main()
