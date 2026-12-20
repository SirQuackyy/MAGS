"""No desktop, Git command, Editor or service. All objects live under TemporaryDirectory."""
import hashlib
import json
from pathlib import Path
from contextlib import closing
import sqlite3
import tempfile
import unittest
import zlib

import workflow_tasks as lab


def trace(seed, pins=None):
    script = [("SEED", seed)] + (lab.retry_script(*pins) if pins else lab.script(seed))
    return "\n".join("MAGS_FLOW_" + event + ((" " + json.dumps(value)) if isinstance(value, dict)
                     else " " + value if value else "") for event, value in script)


class TraceTests(unittest.TestCase):
    def setUp(self):
        self.seed = dict(id=lab.IDEA, synthetic=True, base="1"*40, output="2"*40, snapshot="3"*40, plan="4"*64)
        self.log = trace(self.seed)

    def test_complete(self):
        verified = lab.trace(self.log)
        self.assertEqual((len(verified["states"]), len(verified["keys"]), len(verified["clicks"])), (19, 10, 8))
        self.assertTrue(verified["states"][-1]["timeline"])

    def test_pose_note_requires_reopen_on_the_same_event_and_replacement_refusal(self):
        steps = [
            "CLICK row-light", "CLICK timeline", "CLICK recorded-open-capture", "CAPTURE opened",
            "CLICK saved-motion-sheet", "CAPTURE second-comparison", "CLICK motion-angle-second",
            "CLICK motion-sample-fourth", "CAPTURE motion-pose", "CLICK motion-loop",
            "CAPTURE motion-loop", "CLICK motion-sample-fourth", "CLICK motion-loop", "CLICK motion-full-sheet",
            "CAPTURE motion-sheet-restored", "CLICK motion-sheet-canvas", "CLICK motion-sheet-canvas",
            "CAPTURE motion-clicked-pose", "CLICK motion-time-ruler", "CAPTURE motion-scrubbed-pose",
            "CLICK mark-motion-note", "CLICK motion-full-sheet", "CLICK jump-motion-note",
            "CAPTURE motion-note-restored", "CAPTURE motion-note-left", "CLICK recorded-open-capture",
            "CLICK motion-angle-second", "CLICK motion-sample-fourth", "CLICK saved-motion-sheet",
            "CLICK jump-motion-note", "CAPTURE motion-note-reopened", "CLICK motion-full-sheet",
            "CLICK refresh-output", "CAPTURE rejected", "CAPTURE returned", "DONE",
        ]

        def verify(rows):
            lines = ["SEED " + json.dumps(self.seed), *rows]
            return lab.trace("\n".join("MAGS_FLOW_" + row for row in lines),
                             recorded_capture="motion", motion_layouts=True)

        self.assertTrue(verify(steps)["motionNoteAcrossTabs"])
        self.assertTrue(verify(steps)["motionLoopComparison"])
        for i in range(9, len(steps)):
            with self.subTest(missing=steps[i], index=i), self.assertRaises(ValueError):
                verify(steps[:i] + steps[i + 1:])
        with self.assertRaises(ValueError):
            verify(steps[:21] + ["CLICK recorded-open-capture"] + steps[21:])

    def test_wrong_keys_selection_qa_or_unverified_receipt(self):
        for old, new in [('KEY shift-down', 'KEY down'), ('CLICK graph-base', 'CLICK row-base'),
                         ('"selected": "qa"', '"selected": "light"'), ("1 of 2", "2 of 2"),
                         ('"timeline": true', '"timeline": false'), ('"synthetic": true', '"synthetic": 1'),
                         ('"missing": true', '"missing": false'), ('"task": "light"', '"task": "base"'),
                         ("merged as " + self.seed["snapshot"], "merged as " + self.seed["base"]),
                         ('"graph": true', '"graph": 1'), ('"graph": true', '"graph": 0, "graph": true')]:
            with self.subTest(old=old):
                self.assertIn(old, self.log)
                with self.assertRaises(ValueError):
                    lab.trace(self.log.replace(old, new, 1))

    def test_exact_retry_input_and_incompatible_reports(self):
        before, after = "5"*64, "6"*64
        log = trace(self.seed, [before, after])
        report = lab.trace(log, retry=True)
        self.assertEqual((len(report["states"]), len(report["keys"]), len(report["clicks"])), (11, 3, 7))
        self.assertEqual(report["revisions"], [before, after])
        self.assertEqual(report["states"][7]["state"], "stale")
        with self.assertRaises(ValueError):
            lab.trace(log)
        with self.assertRaises(ValueError):
            lab.trace(self.log, retry=True)
        for old, new in [('KEY shift-enter', 'KEY enter'), ('KEY escape', 'KEY enter'),
                         ('CLICK retry-confirm', 'CLICK retry-back'), ('GUARD provider-uncertain', ''),
                         ('"kept": 1', '"kept": true'), ('"blocked": true', '"blocked": false'),
                         ('["light", "qa"]', '["base", "qa"]'), ('"state": "stale"', '"state": "closed"'),
                         ('"state": "unconfirmed"', '"state": "review"'), (after, before), (before, "0"*64)]:
            with self.subTest(old=old):
                self.assertIn(old, log)
                with self.assertRaises(ValueError):
                    lab.trace(log.replace(old, new), retry=True)
        with self.assertRaises(ValueError):
            lab.trace(log + "\nMAGS_FLOW_FAILED scheduler dispatch", retry=True)

    def test_saved_shader_check_requires_details_and_the_typed_report(self):
        log = "\n".join([
            "MAGS_FLOW_SEED " + json.dumps(self.seed),
            "MAGS_FLOW_CLICK row-light",
            "MAGS_FLOW_CLICK timeline",
            "MAGS_FLOW_CLICK recorded-details",
            "MAGS_FLOW_HISTORY shader-report",
            "MAGS_FLOW_CLICK recorded-open-tool",
            "MAGS_FLOW_HISTORY opened",
            "MAGS_FLOW_CLICK tool-back-to-history",
            "MAGS_FLOW_HISTORY returned",
            "MAGS_FLOW_DONE",
        ])
        self.assertTrue(lab.trace(log, recorded_tool="shader-check")["skippedCompilerDistinguished"])
        for line in ("MAGS_FLOW_CLICK recorded-details", "MAGS_FLOW_HISTORY shader-report"):
            with self.subTest(line=line), self.assertRaises(ValueError):
                lab.trace(log.replace(line + "\n", ""), recorded_tool="shader-check")
        with self.assertRaises(ValueError):
            lab.trace(log, recorded_tool=True)

    def test_failure_duplicate_and_omission(self):
        for extra in ("MAGS_FLOW_DONE", "MAGS_FLOW_CLICK inputs", "MAGS_FLOW_FAILED", "MAGS_RECEIPT {}"):
            with self.subTest(extra=extra), self.assertRaises(ValueError):
                lab.trace(self.log + "\n" + extra)
        for missing in ("GUARD", "CLICK graph-base", "KEY up", "AUDIT"):
            with self.subTest(missing=missing), self.assertRaises(ValueError):
                lab.trace("\n".join(line for line in self.log.splitlines() if missing not in line))


def put(path, data):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(data)


class DiskTests(unittest.TestCase):
    def object(self, kind, data):
        raw = f"{kind} {len(data)}".encode() + b"\0" + data
        oid = hashlib.sha1(raw).hexdigest()
        put(self.git / "objects" / oid[:2] / oid[2:], zlib.compress(raw))
        return oid

    def commit(self, content, parents):
        blob = self.object("blob", content)
        tree = self.object("tree", b"100644 Task-note.txt\0" + bytes.fromhex(blob))
        header = "tree " + tree + "\n" + "".join("parent " + p + "\n" for p in parents)
        body = header + "author T <t@localhost> 1600000000 +0000\ncommitter T <t@localhost> 1600000000 +0000\n\nFixture\n"
        return self.object("commit", body.encode()), tree, blob

    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.out = Path(temp.name).resolve() / "fixture"
        self.roots, self.baseline = lab.fixture(self.out)
        self.project = self.roots[1]
        self.git = self.project / ".git"
        base, _, _ = self.commit(b"Unlit\n", [])
        output, self.tree, self.blob = self.commit(b"Lantern lit\n", [base])
        snapshot, _, _ = self.commit(b"Lantern lit\n", [base, output])
        put(self.git / "HEAD", b"ref: refs/heads/main\n")
        key = lab.sha(lab.compact([lab.IDEA, "base", output]))
        for ref, oid in [("heads/main", output), ("mags/outputs/"+key, output), ("mags/fixture-input", snapshot)]:
            put(self.git / "refs" / ref, (oid + "\n").encode())
        put(self.project / "Task-note.txt", b"Lantern lit\n")
        bp = lab.compact(dict(tasks=[dict(id=i, role=r, deps=d) for i, r, _, d, _ in lab.TASKS]))
        self.seed = dict(id=lab.IDEA, synthetic=True, base=base, output=output, snapshot=snapshot, plan=lab.sha(bp))
        db = self.project / ".gamedev-studio/studio.db"
        db.parent.mkdir()
        self.conn = sqlite3.connect(db)
        self.addCleanup(self.conn.close)
        src = Path(__file__).resolve().parents[2] / "crates/studio-core/src/db.rs"
        schema = src.read_text().split('const SCHEMA: &str = r#"', 1)[1].split('"#;', 1)[0]
        self.conn.executescript(schema)
        self.conn.execute("""INSERT INTO ideas(id,seq,title,prompt,kind,gate,blueprint,created_ms,updated_ms)
                            VALUES(?,1,'test','test','Full-Feature','approved',?,1,1)""", (lab.IDEA, bp.decode()))
        for id_, role, status, deps, thread in lab.TASKS:
            self.conn.execute("""INSERT INTO tasks(idea_id,task_id,role,title,detail,deps,consumes,status,thread_id,updated_ms)
                                VALUES(?,?,?,'','',?,'[]',?,?,1)""", (lab.IDEA, id_, role, json.dumps(deps), status, thread))
            if thread:
                self.conn.execute("""INSERT INTO threads(thread_id,idea_id,task_id,role,cwd,started_ms,last_activity_ms)
                                    VALUES(?,?,?,?,'',1,1)""", (thread, lab.IDEA, id_, role))
        plan = dict(base=base, revision=self.seed["plan"], fallbacks={})
        common = dict(plan=plan, role="unity-systems", assets={}, outputs=[],
                      scope=dict(targets=[], requiredFiles=[], checks=[]))
        first = dict(common, task="base", snapshot=base, predecessors={})
        second = dict(common, task="light", snapshot=snapshot, predecessors=dict(base=output))
        receipt = dict(input=first, commit=output, tree=self.tree, changes={"Task-note.txt": self.blob},
                       assets={}, result=lab.sha(lab.compact("Ready")), runs=[])
        for key, val in [(f"plan-v1:{lab.IDEA}", plan), (f"inputs-v1:{lab.IDEA}:base", first),
                         (f"inputs-v1:{lab.IDEA}:light", second), (f"output-v1:{lab.IDEA}:base", receipt)]:
            self.conn.execute("INSERT INTO meta(key,value) VALUES(?,?)", (key, json.dumps(val)))
        self.conn.commit()

    def verify(self):
        self.assertEqual(self.baseline, lab.identities(self.roots))
        tree, blob = lab.git_proof(self.project, self.seed)
        lab.database(self.project, self.seed, tree, blob)

    def test_retry_cross_checks_receipt_and_reconstructed_pre_post_revisions(self):
        self.conn.execute("UPDATE tasks SET status='failed' WHERE task_id='light'")
        self.conn.execute("UPDATE tasks SET status='cancelled' WHERE task_id='qa'")
        self.conn.execute("INSERT INTO meta VALUES(?,?)", (f"effect-v1:{lab.IDEA}:light:offline",
                                                           '{"state":"uncertain"}'))
        self.conn.commit()
        pins = lab.retry_pins(self.conn)
        self.assertNotEqual(*pins)
        def check():
            lab.database(self.project, self.seed, self.tree, self.blob, pins)
        check()
        with self.assertRaises(ValueError):
            self.verify()
        db_path = self.project / ".gamedev-studio/studio.db"
        self.conn.close()
        original = db_path.read_bytes()
        for sql in ["UPDATE tasks SET retries=1 WHERE task_id='qa'",
                    "UPDATE tasks SET thread_id=NULL WHERE task_id='light'",
                    "UPDATE tasks SET detail='changed' WHERE task_id='base'",
                    "UPDATE ideas SET prompt='other'",
                    "UPDATE tasks SET updated_ms=2 WHERE task_id='qa'",
                    "DELETE FROM meta WHERE key LIKE 'effect-v1:%'",
                    "UPDATE meta SET value='{}' WHERE key LIKE 'effect-v1:%'",
                    "INSERT INTO meta VALUES('mags-local-retry:other','other')",
                    "INSERT INTO meta VALUES('effect-v1:another','{}')"]:
            with self.subTest(sql=sql):
                with closing(sqlite3.connect(db_path)) as conn, conn:
                    conn.execute(sql)
                conn.close()
                with self.assertRaises(ValueError):
                    check()
                db_path.write_bytes(original)
                check()

    def test_three_independent_commits_and_database(self):
        self.verify()
        with self.assertRaises(FileExistsError):
            lab.fixture(self.out)

    def test_reversed_real_parents_rejected_even_when_trace_agrees(self):
        oid, _, _ = self.commit(b"Lantern lit\n", [self.seed["output"], self.seed["base"]])
        self.seed["snapshot"] = oid
        put(self.git / "refs/mags/fixture-input", (oid + "\n").encode())
        lab.trace(trace(self.seed))
        with self.assertRaisesRegex(ValueError, "ordered input parents"):
            self.verify()

    def test_replaced_git_object_or_extra_ref(self):
        extra = self.git / "refs/heads/retargeted"
        put(extra, (self.seed["output"] + "\n").encode())
        with self.assertRaises(ValueError):
            self.verify()
        extra.unlink()
        put(self.git / "objects" / self.blob[:2] / self.blob[2:], zlib.compress(b"blob 1\0x"))
        with self.assertRaises(ValueError):
            self.verify()

    def test_source_change_or_marker_redirect(self):
        path = self.project / "Task-note.txt"
        put(path, b"Changed\n")
        with self.assertRaises(ValueError):
            self.verify()
        put(path, b"Lantern lit\n")
        marker = self.project / lab.MARKERS[1]
        marker.unlink()
        marker.symlink_to(self.roots[0] / lab.MARKERS[1])
        with self.assertRaises(ValueError):
            self.verify()

    def test_metadata_exchange(self):
        self.conn.execute("UPDATE meta SET value='{}' WHERE key LIKE 'output-v1:%'")
        self.conn.commit()
        with self.assertRaises(ValueError):
            self.verify()

    def test_no_new_work_or_wrong_thread(self):
        self.conn.execute("UPDATE tasks SET attempts=1 WHERE task_id='light'")
        self.conn.commit()
        with self.assertRaises(ValueError):
            self.verify()
        self.conn.execute("UPDATE tasks SET attempts=0")
        self.conn.execute("UPDATE threads SET task_id='base' WHERE thread_id='light-thread'")
        self.conn.commit()
        with self.assertRaises(ValueError):
            self.verify()


if __name__ == "__main__":
    unittest.main()
