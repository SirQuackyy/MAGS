"""Disposable Git plumbing tests. No editor, network, hooks, filters, or GUI."""
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from workspace_origin import fixture


class LocalOriginTests(unittest.TestCase):
    def test_independent_tips_and_local_bytes_with_and_without_cached_objects(self):
        for pull in (False, True):
            with self.subTest(pull=pull), TemporaryDirectory() as tmp:
                case = Path(tmp) / "run"
                (base, _, tip, _), env, check = fixture(case, pull)
                self.assertEqual(env["GIT_ALLOW_PROTOCOL"], "")
                before = check()
                self.assertEqual(before, check())
                self.assertEqual(before[2], b"Unstaged edits must survive")
                git, origin = case / "Workspace/.git/refs", case / "origin.git/refs"
                self.assertEqual((git / "heads/pier").read_text().strip(), base)
                self.assertEqual((origin / "heads/pier").read_text().strip(), tip)
                self.assertEqual((git / "remotes/origin/pier").read_text().strip(),
                                 tip if pull else base)
                self.assertFalse((git.parent / "FETCH_HEAD").exists())
                with self.assertRaises(FileExistsError):
                    fixture(case, pull)

    def test_push_tracks_the_exact_original_destination_and_excludes_drafts(self):
        with TemporaryDirectory() as tmp:
            case = Path(tmp) / "run"
            (base, _, last, _), env, check = fixture(case, push=True)
            self.assertEqual(env["GIT_ALLOW_PROTOCOL"], "")
            before = check()
            self.assertEqual(before, check())
            local = case / "Workspace/.git/refs"
            origin = case / "origin.git/refs/heads/pier"
            self.assertEqual(origin.read_text().strip(), base)
            self.assertEqual((local / "heads/pier").read_text().strip(), last)
            self.assertEqual((local / "remotes/origin/pier").read_text().strip(), base)
            self.assertNotIn("objects/" + last[:2] + "/" + last[2:], before[1])
            (case / "Workspace/Beacon.txt").write_text("Changed after review")
            with self.assertRaises(ValueError):
                check()
            self.assertEqual(origin.read_text().strip(), base)

    def test_unrelated_stages_and_foreign_lock_remain_identifiable(self):
        for blocked in ("conflict", "lock"):
            with self.subTest(blocked=blocked), TemporaryDirectory() as tmp:
                case = Path(tmp) / "run"
                _, _, check = fixture(case, push=True, blocked=blocked)
                before = check()
                self.assertEqual(check(), before)
                name = "Different.txt" if blocked == "conflict" else ".git/refs/heads/pier.lock"
                (case / "Workspace" / name).write_bytes(b"fixture changed")
                with self.assertRaises(ValueError):
                    check()

    def test_one_byte_change_after_setup_invalidates_pull_fixture(self):
        with TemporaryDirectory() as tmp:
            case = Path(tmp) / "run"
            _, _, check = fixture(case, True)
            check()
            draft = case / "Workspace/Beacon.txt"
            draft.write_bytes(draft.read_bytes()[:-1] + b"x")
            with self.assertRaises(ValueError):
                check()


if __name__ == "__main__":
    unittest.main()

class DivergentOriginTests(unittest.TestCase):
    def test_both_committed_tips_remain_private_and_dirty_edits_are_not_reviewed_as_commits(self):
        with TemporaryDirectory() as temp:
            case = Path(temp) / "private"
            ids, env, check = fixture(case, push=True, fork=True)
            self.assertEqual(env["MAGS_ORIGIN_FORK"], "1")
            base, first, last, _, remote = ids
            self.assertEqual(len(set((base, first, last, remote))), 4)
            before = check()
            self.assertEqual(before, check())
            self.assertNotIn("objects/" + remote[:2] + "/" + remote[2:], before[0])
            self.assertNotIn("objects/" + last[:2] + "/" + last[2:], before[1])
            (case / "Workspace/Beacon.txt").write_text("Changed after read")
            with self.assertRaises(ValueError):
                check()

    def test_ambiguous_operation_rejected_without_creating_input_directory(self):
        with TemporaryDirectory() as temp:
            case = Path(temp) / "private"
            with self.assertRaises(ValueError):
                fixture(case, pull=True, fork=True)
            self.assertFalse(case.exists())
