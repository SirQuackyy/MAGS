"""Fresh, provider-free Git and SQLite data for the Restore proof reader."""
import json
from pathlib import Path
import sqlite3
import subprocess
import tempfile
import unittest

from restore_review import (BRANCH, IDEA, PROJECTS, SAVED, TASK, TABLES, environment, fixture,
                            inventory, verify)


class RestoreReviewTests(unittest.TestCase):
    def setUp(self):
        box = tempfile.TemporaryDirectory()
        self.addCleanup(box.cleanup)
        self.home = Path(box.name).resolve() / "home"
        self.roots, _ = fixture(self.home)
        self.env = environment(self.home, 0)

    def git(self, root, *args):
        return subprocess.run(["git", *args], cwd=root, env=self.env, stdout=subprocess.PIPE,
                              check=True, timeout=10).stdout.decode().strip()

    def create(self, root, label):
        self.git(root, "init", "--template=", "-q", "-b", "main")
        (root / "Beacon.txt").write_bytes(b"Project baseline\n")
        (root / ".gitignore").write_bytes(b"*.cache\n")
        self.git(root, "add", "--", "Beacon.txt", ".gitignore")
        self.git(root, "commit", "-qm", "Baseline")
        wt = root / "worktrees" / TASK
        self.git(root, "worktree", "add", "-q", "-b", BRANCH, str(wt))
        (wt / "Beacon.txt").write_bytes(f"{label} saved\n".encode())
        self.git(wt, "add", "--", "Beacon.txt")
        snapshot = self.git(wt, "commit-tree", self.git(wt, "write-tree"), "-p", "HEAD", "-m", "Snapshot")
        self.git(wt, "update-ref", SAVED, snapshot)
        (wt / "Beacon.txt").write_bytes(f"{label} current\n".encode())
        self.git(wt, "add", "--", "Beacon.txt")
        if self.env.get("MAGS_RESTORE_FILTER") == "1":
            (wt / "Z-Removed.txt").write_bytes(f"{label} newer file\n".encode())
            self.git(wt, "add", "--", "Z-Removed.txt")
        self.git(wt, "commit", "-qm", "Current files")
        (wt / "draft.txt").write_bytes(b"Private unsaved draft\n")
        (wt / "keep.cache").write_bytes(b"Private ignored bytes\n")
        store = root / ".gamedev-studio"
        store.mkdir()
        db = sqlite3.connect(store / "studio.db")
        db.executescript("CREATE TABLE meta(key,value);CREATE TABLE tasks(task_id,status,attempts);"
                         "CREATE TABLE checkpoints(id,idea_id,task_id,step,worktree,ref_name,commit_oid,thread_id,next_turn_id);"
                         "CREATE TABLE ideas(id,gate);")
        for table in TABLES[2:]:
            db.execute("CREATE TABLE " + table + "(id)")
        db.execute("INSERT INTO meta VALUES (?, 'fixture')", ("mags-pause:" + IDEA,))
        db.execute("INSERT INTO ideas VALUES (?, 'approved')", (IDEA,))
        db.executemany("INSERT INTO tasks VALUES (?, 'done', 1)", [("light",), ("qa",)])
        db.execute("INSERT INTO checkpoints VALUES (1,?,'light',1,?,?,?,NULL,NULL)",
                   (IDEA, str(wt), SAVED, snapshot))
        db.commit()
        db.close()
        return inventory(root, label, self.env)

    def test_filtered_restore_requires_both_visits_and_exact_files(self):
        self.env["MAGS_RESTORE_FILTER"] = "1"
        records = {name: self.create(root, name)[0] for name, root in zip(PROJECTS, self.roots[1:])}
        trace = []
        for name in PROJECTS:
            trace.append("MAGS_RESTORE_READY " + name)
            for phase in (["review", "held"] if name == "Alpha" else ["review"]):
                trace.extend(["MAGS_PROJECTS click restore-review", "MAGS_RESTORE " + json.dumps(
                    dict(project=name, phase=phase, review=records[name]))])
                if phase == "review":
                    for action in ("restore-removed", "restore-all"):
                        trace.extend(["MAGS_PROJECTS click " + action, f"MAGS_RESTORE_FILTER {name} {action}"])
                    trace.extend(["MAGS_PROJECTS click restore-cancel", "MAGS_RESTORE_CANCEL " + name])
        valid = "\n".join(trace + ["MAGS_RESTORE_DONE", "MAGS_THREAD_DONE"])
        self.assertEqual(verify(valid, records, True)["inputClicks"], 9)
        with self.assertRaises(ValueError):
            verify(valid, records)
        for bad in [valid.replace("MAGS_RESTORE_FILTER Alpha restore-all", ""),
                    valid.replace("Beta restore-removed", "Alpha restore-removed"),
                    valid.replace("click restore-all", "click restore-confirm"),
                    valid.replace(records["Alpha"]["removal"], records["Beta"]["removal"]),
                    valid + "\nZ-Removed.txt"]:
            with self.assertRaises(ValueError):
                verify(bad, records, True)
        (self.roots[1] / "worktrees" / TASK / "Z-Removed.txt").write_bytes(b"changed")
        with self.assertRaises(ValueError):
            inventory(self.roots[1], "Alpha", self.env)

    def test_real_project_identity_and_contamination(self):
        root = self.roots[1]
        seeded = self.create(root, "Alpha")
        self.assertEqual(inventory(root, "Alpha", self.env), seeded)
        self.assertEqual(seeded[0]["id"], 1)
        self.assertEqual(seeded[0]["reset"], ["light", "qa"])
        wt = root / "worktrees" / TASK
        (wt / "draft.txt").write_bytes(b"changed")
        with self.assertRaises(ValueError):
            inventory(root, "Alpha", self.env)
        (wt / "draft.txt").write_bytes(b"Private unsaved draft\n")
        self.assertNotEqual(inventory(root, "Alpha", self.env), seeded)
        self.git(wt, "update-ref", "refs/mags/restore-pending/lab", "HEAD")
        with self.assertRaises(ValueError):
            inventory(root, "Alpha", self.env)

    def test_held_review_switch_is_exact_and_never_confirmed(self):
        records = {name: self.create(root, name)[0] for name, root in zip(PROJECTS, self.roots[1:])}
        def observed(name, phase):
            return "MAGS_RESTORE " + json.dumps(dict(project=name, phase=phase, review=records[name]))
        review, cancel = "MAGS_PROJECTS click restore-review", "MAGS_PROJECTS click restore-cancel"
        rows = ["MAGS_RESTORE_READY Alpha", review, observed("Alpha", "review"), cancel, "MAGS_RESTORE_CANCEL Alpha",
                review, observed("Alpha", "held"), "MAGS_RESTORE_READY Beta", review, observed("Beta", "review"),
                cancel, "MAGS_RESTORE_CANCEL Beta", "MAGS_RESTORE_DONE", "MAGS_THREAD_DONE"]
        valid = "\n".join(rows)
        self.assertEqual(verify(valid, records)["inputClicks"], 5)
        for changed in [rows[:-1], rows[:4] + rows[5:], rows[:9] + [rows[2]] + rows[10:],
                        rows + [review], rows + ["MAGS_PROJECTS click restore-confirm"],
                        rows + ["MAGS_RESTORE_BLOCKED"], rows + ["MAGS_RECEIPT"], rows + ["Beacon.txt"]]:
            with self.assertRaises(ValueError):
                verify("\n".join(changed), records)
        for invalid in [valid.replace('"staleOwnerRefused": true', '"staleOwnerRefused": false'),
                        valid.replace('"id": 1', '"id": true'), valid.replace('"qa"', '"another-task"')]:
            with self.assertRaises(ValueError):
                verify(invalid, records)


if __name__ == "__main__":
    unittest.main()
