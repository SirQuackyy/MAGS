"""The Git fixture is private and disposable. This does not start the desktop."""
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

from sync_impact import CHANGED, SEQUENCE, ORIGINAL, TWIN, ScopeMove, verify_sample


def observation(i, oid):
    observed = {"status":"idle", "visible":True, "attempts":0, "pending":False,
                "checks":int(i >= 5), "reads":min((i+1)//2, 2)}
    if i in (1, 3, 4):
        observed.update(status="review", branch="art/harbour", sha=oid, paired=False, count=2,
                        rows=[["Assets/Lighting.txt", "—", "Modified"], ["Assets/Storyboard.txt", "Added", "—"]])
    if i >= 5:
        observed.update(status="blocked", warning=CHANGED)
    return dict(step=SEQUENCE[i], observed=observed, online=False, mainFocus=True, source="simulation")


class ImpactTest(unittest.TestCase):
    def test_counterfeit_scope_or_transfer_cannot_pass(self):
        oid = "a"*40
        for i, patch in ((1, dict(branch="art/other")), (3, dict(rows=[])), (4, dict(sha="b"*40)),
                         (5, dict(checks=0)), (6, dict(warning="Sent")), (7, dict(visible=False)),
                         (5, dict(attempts=1)), (0, dict(attempts=False)), (3, dict(paired=True))):
            row = observation(i, oid)
            row["observed"].update(patch)
            with self.subTest(i=i, patch=patch), self.assertRaises(ValueError):
                verify_sample(i, 2 if i < 7 else 11, row, oid)

    def test_private_branch_move_and_return_preserves_index_and_working_tree(self):
        self.exercise()

    @unittest.skipUnless(os.name == "posix", "Pinned file descriptor probe")
    def test_private_same_length_edit_and_return_keeps_the_branch_and_index(self):
        self.exercise(content=True)

    @unittest.skipUnless(os.name == "posix", "Pinned file descriptor probe")
    def test_replaced_and_externally_changed_bytes_cannot_be_restored_over(self):
        for drift in ("replaced", "external", "hardlink", "index"):
            with self.subTest(drift=drift):
                self.exercise(content=True, drift=drift)

    def test_branch_and_byte_evidence_are_not_interchangeable(self):
        for i in (0, 3, 4, 5, 6, 7):
            oid = "a"*40
            row = observation(i, oid)
            before = 11 if i == 7 else 2
            with self.assertRaises(ValueError):
                verify_sample(i, before, row, oid, content=True)
            row["drift"] = "working-bytes"
            with self.assertRaises(ValueError):
                verify_sample(i, before, row, oid)
            row["observed"]["attempts"] = 1
            with self.assertRaises(ValueError):
                verify_sample(i, before, row, oid, content=True)

    def exercise(self, content=False, drift=None):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp).resolve()
            env = dict(PATH=os.environ["PATH"], HOME=temp, GIT_CONFIG_NOSYSTEM="1",
                       GIT_CONFIG_GLOBAL=os.devnull, GIT_OPTIONAL_LOCKS="0",
                       GIT_CONFIG_COUNT="1", GIT_CONFIG_KEY_0="core.hooksPath", GIT_CONFIG_VALUE_0=os.devnull,
                       GIT_TERMINAL_PROMPT="0", GIT_ALLOW_PROTOCOL="", GIT_AUTHOR_NAME="Private lab",
                       GIT_AUTHOR_EMAIL="lab@example.invalid", GIT_COMMITTER_NAME="Private lab",
                       GIT_COMMITTER_EMAIL="lab@example.invalid")

            def git(*args):
                return subprocess.check_output(["git", *args], cwd=root, env=env, timeout=10)

            git("init", "-q", "--template=", "-b", "art/harbour")
            (root/".mags-disposable").touch()
            ticket = "a"*32
            (root/".git/mags-sync-fixture").write_text(ticket)
            (root/"Assets").mkdir()
            a, b = root/"Assets/Lighting.txt", root/"Assets/Storyboard.txt"
            a.write_text("day\n")
            git("add", "Assets")
            git("commit", "-qm", "local only")
            a.write_text("evening\n")
            b.write_text("staged separately\n")
            git("add", "Assets/Storyboard.txt")
            saved = [(p, p.read_bytes()) for p in [a, b, root/".git/index", root/".git/HEAD"]]
            move = ScopeMove(root, git, ticket, content=content)
            with self.assertRaises(ValueError):
                move.verify()
            self.assertEqual(git("status", "--porcelain").splitlines(),
                             [b" M Assets/Lighting.txt", b"A  Assets/Storyboard.txt"])
            for i, step in enumerate(SEQUENCE):
                row = observation(i, move.sha)
                if content:
                    row["drift"] = "working-bytes"
                if drift and i == 5:
                    if drift == "replaced":
                        a.rename(root/".git/kept")
                        a.write_bytes(b"morning\n")
                    elif drift == "external":
                        a.write_bytes(b"outside\n")
                    elif drift == "hardlink":
                        os.link(a, root/".git/linked")
                    elif drift == "index":
                        b.write_text("another stage\n")
                        git("add", "Assets/Storyboard.txt")
                    with self.assertRaises(ValueError):
                        move.observe(2, row)
                    self.assertEqual(a.read_bytes(), b"outside\n" if drift == "external" else b"morning\n")
                    return
                move.observe(11 if step=="return" else 2, row)
                expected = TWIN if not content and i in (3, 4) else ORIGINAL
                self.assertEqual(git("symbolic-ref", "HEAD").decode().strip(), expected)
                if content:
                    self.assertEqual(a.read_bytes(), b"morning\n" if i in (3, 4) else b"evening\n")
                    self.assertEqual((root/".git/index").read_bytes(), saved[2][1])
            move.verify()
            for path, unchanged in saved:
                self.assertEqual(path.read_bytes(), unchanged)
            (root/".git/mags-sync-fixture").write_text("new ticket")
            with self.assertRaises(ValueError):
                move.verify()
