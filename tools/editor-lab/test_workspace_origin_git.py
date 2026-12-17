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
