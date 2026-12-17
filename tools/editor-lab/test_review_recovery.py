"""Real local Git histories. GPUI events here are synthetic verifier tests."""
import copy
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

from review_recovery import LIMIT, NOTE, TALLY, verify


class CheckRecovery(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        tmp = tempfile.TemporaryDirectory()
        cls.addClassCleanup(tmp.cleanup)
        root = Path(tmp.name).resolve()
        cls.root = root
        env = dict(HOME=str(root), PATH=os.environ["PATH"], GIT_CONFIG_NOSYSTEM="1",
                   GIT_CONFIG_GLOBAL=os.devnull, GIT_ALLOW_PROTOCOL="", GIT_TERMINAL_PROMPT="0",
                   GIT_CONFIG_COUNT="1", GIT_CONFIG_KEY_0="core.hooksPath", GIT_CONFIG_VALUE_0=os.devnull,
                   GIT_AUTHOR_NAME="Lab", GIT_AUTHOR_EMAIL="lab@example.invalid",
                   GIT_COMMITTER_NAME="Lab", GIT_COMMITTER_EMAIL="lab@example.invalid")

        def git(*args):
            return subprocess.check_output(["git", *args], cwd=root, env=env, text=True, timeout=10).strip()

        cls.git = staticmethod(git)
        git("init", "--template=", "-b", "main", "-q")
        (root / LIMIT).parent.mkdir(parents=True)
        idea = "idea-0001-update-orchard-scoring"

        def score(value):
            (root / LIMIT).write_text("class Limit { public const int Goal = %d; }\n" % value)
            git("add", "--", LIMIT)
            git("commit", "-q", "-m", str(value))
            return git("rev-parse", "HEAD")

        initial = score(3)
        git("switch", "-q", "-c", f"studio/{idea}/candidate")
        (root / TALLY).write_text("class Tally { public int Apples; }\n")
        git("add", "--", TALLY)
        old = score(10)
        git("switch", "-q", "main")
        (root / NOTE).write_text("Independent project change.\n")
        git("add", "--", NOTE)
        moved = score(6)
        # Exercise a real conflicting pair without changing the active index.
        conflict = subprocess.run(["git", "merge-tree", "--write-tree", old, moved],
                                  cwd=root, env=env, capture_output=True, text=True, timeout=10)
        if conflict.returncode != 1 or LIMIT not in conflict.stdout:
            raise AssertionError("Fixture did not conflict on the intended path")
        base = score(3)
        git("switch", "-q", f"studio/{idea}/candidate")
        git("merge", "--no-ff", "-q", "-m", "Recheck", base)
        new = git("rev-parse", "HEAD")
        git("branch", f"studio/{idea}/integration", new)
        git("switch", "-q", "main")
        git("merge", "--no-ff", "-q", "-m", "Merge", new)
        merged = git("rev-parse", "HEAD")
        (root / "Library").mkdir()
        (root / "Library/Local-draft.txt").write_bytes(b"Keep this unpublished draft.\n")
        cls.events = []
        for i, failure in enumerate((None, "moved", "conflict", "dirty", None)):
            shown, head = (initial, old) if i < 4 else (base, new)
            pin = {"base": shown, "head": head, "checked": 100 if i < 4 else 400}
            proof = {**pin, "tree": git("rev-parse", head + "^{tree}")}
            if i == 0:
                cls.events.append(("PROOF", proof))
            title = {1: "Review out of date", 2: "Merge conflict", 3: "Unsaved changes"}.get(i)
            view = dict(notice=None if not title else dict(label=title, limit=i == 2, recheck=True, raw=False),
                        id=idea, generation=1 if i < 4 else 2, busy=False, discard=False,
                        quick=False, confirm=None, retry=bool(failure), available=not failure,
                        base=shown, head=head, files=[LIMIT, TALLY], failure=failure,
                        destination=None if failure else dict(pin, branch="main"))
            cls.events.append(("REVIEW", dict(index=i, step="rv-recheck" if failure else "rv-merge", review=view)))
            if i == 4:
                cls.events.append(("PROOF", proof))
            gate = {2: "conflicts", 3: "integration"}.get(i)
            blocked = dict(gate=dict(gate=gate, count=1, state="blocked"), checked=100*i) if gate else None
            cls.events.append(("RECOVERY", dict(index=i, before=[initial, moved, moved, base, base][i],
                                               after=[moved, moved, base, base, base][i],
                                               published=head, blocked=blocked)))
        cls.events += [("REVIEW", dict(index=5, step="finish", review=None)),
                       ("RESULT", dict(base=base, candidate=new, merge=merged))]

    def check(self, events, git=None):
        lines = ["MAGS_CHECK_" + name + " " + json.dumps(data) for name, data in events]
        return verify(self.root, git or self.git, lines)

    def test_disconnected_history(self):
        self.assertEqual(self.check(self.events)["result"]["merge"], self.git("rev-parse", "HEAD"))

    def test_no_repeated_or_skipped_review(self):
        for drop in (True, False):
            events = copy.deepcopy(self.events)
            events[5:6] = [] if drop else events[5:6] * 2
            with self.assertRaises(ValueError):
                self.check(events)

    def test_stale_or_unavailable_receipts(self):
        for index, path, value in (
            (3, ("review", "failure"), "other"),
            (5, ("review", "notice", "limit"), False),
            (5, ("review", "notice", "raw"), True),
            (7, ("review", "notice", "recheck"), False),
            (5, ("review", "available"), True),
            (6, ("blocked", "gate", "count"), 0),
            (8, ("blocked", "checked"), 200),
            (9, ("review", "generation"), 1),
            (9, ("review", "destination", "checked"), 100),
            (9, ("review", "head"), self.events[0][1]["head"]),
            (10, ("tree",), self.events[0][1]["tree"]),
            (11, ("published",), self.events[0][1]["head"]),
        ):
            with self.subTest(index=index, path=path):
                events = copy.deepcopy(self.events)
                obj = events[index][1]
                for key in path[:-1]:
                    obj = obj[key]
                obj[path[-1]] = value
                with self.assertRaises(ValueError):
                    self.check(events)

    def test_reject_wrong_merge_parents_and_lost_work(self):
        for key in ("--format=%P", ":Project-note.txt", "remote"):
            def changed(*args):
                return "unexpected" if key in " ".join(args) else self.git(*args)
            with self.subTest(key=key), self.assertRaises(ValueError):
                self.check(self.events, changed)

    def test_reject_damaged_private_archive(self):
        path = self.root / "Library/Local-draft.txt"
        original = path.read_bytes()
        try:
            path.write_bytes(b"other draft")
            with self.assertRaises(ValueError):
                self.check(self.events)
        finally:
            path.write_bytes(original)


if __name__ == "__main__":
    unittest.main()
