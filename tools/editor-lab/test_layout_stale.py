"""Pure replay verifier and guarded external-writer tests. No window or desktop starts."""
import hashlib
import json
import os
from pathlib import Path
import tempfile
import unittest

from layout_library import checked_rows
import layout_stale as staged


def line(phase, index, step):
    panel = 3 <= index <= 6
    palette = index in [1, 2]
    return dict(step=step, phase=phase, index=index, mode="Playtest", active=True, panel=panel,
                focus="name" if panel else "palette" if palette else "main", palette=palette,
                namedRecovery=False, presetsRecovery=False, n=2 if panel else None,
                name="Panorama" if index >= 4 and panel else "", remove=None, renaming=None,
                move=None, error=staged.DENIAL if index == 6 else None, unsaved=False)


def trace(rows):
    return "".join("MAGS_LAYOUT " + json.dumps(row) + "\n" for row in rows)


class Backup(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory(dir=".")
        self.addCleanup(tmp.cleanup)
        self.lab = Path(tmp.name).resolve() / "Project"
        self.named = self.lab / "Library/Preferences/gamedev-studio/editor-named-layouts.json"
        self.named.parent.mkdir(parents=True)
        self.side = self.named.with_suffix(".json.bak")
        self.log = self.lab.parent / "stale-backup.log"
        (self.lab / "Assets").mkdir()
        (self.lab / ".mags-disposable").touch()
        rows = [{"name": name, "mode": mode} for name, mode in staged.NAMES]
        self.named.write_text(json.dumps(dict(version=1, rows=rows)))
        old = json.dumps(dict(version=1, rows=rows[:1]))
        self.side.write_text(json.dumps(dict(version=1, json=old, sha256=hashlib.sha256(old.encode()).hexdigest())))
        self.before = staged.original(self.lab, self.named)
        self.rows = [line("stale-backup", i, step) for i, step in enumerate(staged.STEPS)]
        self.log.write_text(trace(self.rows[:5]))

    def test_exact_focus_and_draft_and_one_external_change(self):
        staged.review(checked_rows("stale-backup", trace(self.rows)))
        updated = staged.external_writer(self.log, self.lab, self.named, self.before, checked_rows)
        self.assertEqual(updated[0], self.before[0])
        self.assertEqual(updated[1].data, self.before[1].data + b"\n")
        with self.assertRaises(ValueError):
            staged.append_once(self.lab, self.named, self.before)
        self.assertEqual(staged.original(self.lab, self.named), updated)

    def test_wrong_phase_or_lost_focus_prevents_the_external_write(self):
        for key, value in [("focus", "main"), ("active", False), ("phase", "other"), ("index", 11),
                           ("n", 1), ("renaming", 0), ("name", "Other"), ("panel", False)]:
            with self.subTest(key=key):
                rows = self.rows[:4] + [dict(self.rows[4], **{key: value})]
                self.log.write_text(trace(rows))
                with self.assertRaises(ValueError):
                    staged.external_writer(self.log, self.lab, self.named, self.before, checked_rows)
                self.assertEqual(staged.original(self.lab, self.named), self.before)

    def test_changed_or_unmarked_project_never_reaches_the_append(self):
        for path in (self.named, self.side, self.lab / ".mags-disposable"):
            before = staged.original(self.lab, self.named)
            raw = path.read_bytes()
            path.write_bytes(raw + b"\n")
            side = self.side.read_bytes()
            with self.assertRaises(ValueError):
                staged.append_once(self.lab, self.named, before)
            self.assertEqual(self.side.read_bytes(), side)
            path.write_bytes(raw)
        (self.lab / "ProjectSettings").mkdir()
        with self.assertRaises(ValueError):
            staged.original(self.lab, self.named)

    def test_require_visible_refusal_and_unchanged_draft(self):
        for key, value in [("name", ""), ("panel", False), ("error", None), ("n", 3), ("remove", 0)]:
            records = self.rows.copy()
            records[6] = dict(records[6], **{key: value})
            with self.assertRaises(ValueError):
                staged.review(records)

    def test_linked_backup_cannot_be_edited(self):
        other = self.side.with_name("other")
        os.link(self.side, other)
        with self.assertRaises(ValueError):
            staged.append_once(self.lab, self.named, self.before)
        self.assertEqual(other.read_bytes(), self.before[1].data)


if __name__ == "__main__":
    unittest.main()
