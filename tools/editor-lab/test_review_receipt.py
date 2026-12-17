"""Offline verifier cases on disposable Git histories. All GPUI traces are synthetic."""
import copy
import hashlib
import json
import os
from pathlib import Path
from contextlib import closing
import sqlite3
import subprocess
import tempfile
import unittest

from review_receipt import GATES, LIMIT, STEPS, TALLY, verify


class ReceiptReplay(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        scratch = tempfile.TemporaryDirectory()
        cls.addClassCleanup(scratch.cleanup)
        root = cls.root = Path(scratch.name).resolve()
        env = dict(HOME=str(root), PATH=os.environ["PATH"], GIT_CONFIG_NOSYSTEM="1",
                   GIT_CONFIG_GLOBAL=os.devnull, GIT_ALLOW_PROTOCOL="", GIT_TERMINAL_PROMPT="0",
                   GIT_CONFIG_COUNT="1", GIT_CONFIG_KEY_0="core.hooksPath", GIT_CONFIG_VALUE_0=os.devnull,
                   GIT_AUTHOR_NAME="Lab", GIT_AUTHOR_EMAIL="lab@example.invalid",
                   GIT_COMMITTER_NAME="Lab", GIT_COMMITTER_EMAIL="lab@example.invalid")

        def git(*args):
            return subprocess.check_output(["git", *args], cwd=root, env=env, text=True, timeout=10).strip()

        cls.git = staticmethod(git)
        git("init", "--template=", "-b", "main", "-q")
        (root / ".mags-disposable").touch()
        (root / LIMIT).parent.mkdir(parents=True)
        idea = cls.idea = "idea-0001-update-orchard-scoring"

        def commit(n):
            (root / LIMIT).write_text("class Limit { public const int Goal = %d; }\n" % n)
            git("add", "--", LIMIT)
            git("commit", "-q", "-m", str(n))
            return git("rev-parse", "HEAD")

        base = commit(3)
        git("switch", "-q", "-c", f"studio/{idea}/candidate")
        (root / TALLY).write_text("class Tally { public int Apples; }\n")
        git("add", "--", TALLY)
        head = commit(10)
        git("switch", "-q", "-c", f"studio/{idea}/integration")
        nxt = commit(14)
        git("switch", "-q", "main")
        proof = dict(base=base, head=head, checked=1234, tree=git("rev-parse", head + "^{tree}"))
        (root / ".gamedev-studio").mkdir()
        cls.db = root / ".gamedev-studio/studio.db"
        cls.record = dict(inputs=dict(branch="main", base=base, green=head),
                          checked=1234, tree=proof["tree"], head=head, runs=[],
                          checks=[dict(gate=k, state="passed", count=0) for k in sorted(GATES)])
        cls.pin = "1234:" + json.dumps(["main", base, head])
        cls.events = [("MAGS_CHECK_PROOF", proof)]
        for i, step in enumerate(STEPS):
            live, expanded = i < 4, i in (1, 3)
            painted = {"rv-receipt": "Compile · Simulated"} if live else {}
            if expanded:
                painted.update({
                    "receipt-project": base, "receipt-head": head,
                    "receipt-editor": hashlib.sha256(b"MAGS sample only. No Unity Editor.\n").hexdigest(),
                    "receipt-log": hashlib.sha256(f"Offline sample\n{base}\n{head}\n".encode()).hexdigest(),
                })
            row = dict(id=idea, generation=7 if live else 8, quick=False, busy=False, discard=False,
                       confirm=None, available=live, base=base, head=head if live else nxt, files=[LIMIT, TALLY],
                       destination=dict(branch="main", base=base, head=head, checked=1234) if live else None,
                       failure=None if live else "moved", runChecks=[] if live else None,
                       inspectedRun=0 if expanded else None,
                       receiptSample=dict(synthetic=True, generation=7, armed=live, painted=painted))
            cls.events.append(("MAGS_CHECK_REVIEW", dict(index=i, step=step, review=None if i == 5 else row)))
            if i == 4:
                cls.events.append(("MAGS_SAMPLE_STALE", "callback-refused"))
            if i < 5:
                cls.events.append(("MAGS_SAMPLE_CLICK", step))
        cls.events.append(("MAGS_CHECK_RESULT", dict(base=base, candidate=head, replacement=nxt,
                                                     synthetic=True, executions=0, decisions=0)))

    def setUp(self):
        self.trace = copy.deepcopy(self.events)
        self.rows = [d["review"] for k, d in self.trace if k == "MAGS_CHECK_REVIEW"]
        self.write()

    def write(self, record=None, decision=False):
        with closing(sqlite3.connect(self.db)) as conn, conn:
            conn.execute("CREATE TABLE IF NOT EXISTS meta(key TEXT PRIMARY KEY, value TEXT)")
            conn.execute("DELETE FROM meta")
            for k, v in (("merge-done", "1234"), ("phone-merge-pin", self.pin),
                         ("verified-v1", json.dumps(self.record if record is None else record))):
                conn.execute("INSERT INTO meta VALUES (?,?)", (k + ":" + self.idea, v))
            if decision:
                conn.execute("INSERT INTO meta VALUES (?,?)", ("main-merge:" + self.idea, "yes"))

    def check(self, git=None):
        lines = [k + " " + (d if isinstance(d, str) else json.dumps(d)) for k, d in self.trace]
        return verify(self.root, git or self.git, lines)

    def test_true_sample_is_not_reported_as_real(self):
        out = self.check()
        self.assertTrue(out["synthetic"])
        self.assertEqual((out["executions"], out["decisions"], out["expanded"]), (0, 0, 2))

    def test_missing_painted_digest(self):
        del self.rows[1]["receiptSample"]["painted"]["receipt-editor"]
        self.assertRaises(ValueError, self.check)

    def test_lookalike_log_digest(self):
        self.rows[3]["receiptSample"]["painted"]["receipt-log"] = "0" * 64
        self.assertRaises(ValueError, self.check)

    def test_bool_is_not_selection_index_zero(self):
        self.rows[1]["inspectedRun"] = False
        self.assertRaises(ValueError, self.check)

    def test_collapse_must_retire_painted_sha(self):
        self.rows[2]["receiptSample"]["painted"] = self.rows[1]["receiptSample"]["painted"]
        self.assertRaises(ValueError, self.check)

    def test_duplicate_receipt_click(self):
        self.trace.insert(2, self.trace[2])
        self.assertRaises(ValueError, self.check)

    def test_missing_stale_callback(self):
        self.trace = [item for item in self.trace if item[0] != "MAGS_SAMPLE_STALE"]
        self.assertRaises(ValueError, self.check)

    def test_stale_refresh_generation(self):
        self.rows[4]["generation"] = 7
        self.assertRaises(ValueError, self.check)

    def test_stale_target_showing_sample(self):
        self.rows[4]["receiptSample"]["armed"] = True
        self.assertRaises(ValueError, self.check)

    def test_replaced_private_ref(self):
        def wrong(*args):
            return self.git("rev-parse", "HEAD") if args[-1].endswith("/candidate") else self.git(*args)
        self.assertRaises(ValueError, self.check, wrong)

    def test_relabelled_engine_row(self):
        self.write(dict(self.record, runs=[{"stage": "Compile", "result": "Passed"}]))
        self.assertRaises(ValueError, self.check)

    def test_incomplete_queue_proof(self):
        self.write(dict(self.record, checks=[]))
        self.assertRaises(ValueError, self.check)

    def test_independent_db_decision_disagrees_with_trace(self):
        self.write(decision=True)
        self.assertRaises(ValueError, self.check)


if __name__ == "__main__":
    unittest.main()
