"""Offline verifier tests, using only local temporary directories and SQLite."""
from contextlib import closing
import json
from pathlib import Path
import sqlite3
import tempfile
import unittest

import workspace_journal as lab


def record(step, project, first, pending, sample):
    return dict(step=step, project=project, first=first, pending=pending,
                known=7-pending, sample=sample, painted=True, service=False)


def observations():
    return [
        record("pending", "Alpha", 0, 1, 0),
        "MAGS_THREAD_CLICK thread-journal-next",
        record("last", "Alpha", 6, 1, 0),
        "MAGS_THREAD_CLICK thread-journal-prev",
        record("first", "Alpha", 0, 1, 0),
        "MAGS_THREAD_CLICK thread-journal-reload",
        record("acknowledged", "Alpha", 0, 0, 5),
        record("other-project", "Beta", 0, 2, 8),
        record("foreign-refused", "Beta", 0, 2, 8),
        "MAGS_THREAD_CLICK thread-journal-reload",
        record("still-pending", "Beta", 0, 2, 9),
        record("return", "Alpha", 0, 0, 15),
        "MAGS_THREAD_DONE",
    ]


def trace(items):
    return "\n".join(item if isinstance(item, str) else "MAGS_JOURNAL " + json.dumps(item)
                     for item in items)


class Evidence(unittest.TestCase):
    def test_two_projects_keep_distinct_receipts_and_project_scoped_samples(self):
        result = lab.verify(trace(observations()))
        self.assertEqual((len(result["states"]), result["actualClicks"], result["distinctReads"]), (8, 4, 5))
        self.assertNotIn("pending-journal-", json.dumps(result))

    def test_reject_wrong_window_service_sample_click_and_type(self):
        for index, field, value in [(0, "sample", False), (2, "sample", 1), (2, "first", 0),
                                    (4, "painted", 1), (6, "sample", 0), (6, "known", 6),
                                    (7, "project", "Alpha"), (8, "sample", 10), (8, "first", 6),
                                    (10, "pending", 0), (10, "service", True),
                                    (11, "sample", 2**64), (11, "other", 0)]:
            with self.subTest(index=index, field=field), self.assertRaises(ValueError):
                records = observations()
                records[index][field] = value
                lab.verify(trace(records))
        for index in range(len(observations())):
            rows = observations()
            with self.assertRaises(ValueError):
                lab.verify(trace(rows[:index]+rows[index+1:]))
            with self.assertRaises(ValueError):
                lab.verify(trace(rows[:index]+rows[index:]+[rows[index]]))

    def test_reject_crossed_traces_duplicates_and_raw_evidence(self):
        good = trace(observations())
        for marker in ["pending-journal-Beta-0", lab.PREFIX, "cloud-00000000-",
                       "MAGS_JOB", "MAGS_SYNCED", "MAGS_THREAD_BLOCKED", "MAGS_RECEIPT",
                       "MAGS_DRAFT_FOCUS", "panicked at", "MAGS_THREAD_FAILED", "MAGS_CLOUD"]:
            with self.subTest(marker=marker), self.assertRaises(ValueError):
                lab.verify(good + "\n" + marker)
        for altered in [good.replace('"sample": 0', '"sample": 0, "sample": 0', 1),
                        good.replace("MAGS_JOURNAL ", "junk MAGS_JOURNAL ", 1)]:
            with self.assertRaises(ValueError):
                lab.verify(altered)

    def test_launch_environment_is_private(self):
        env = lab.environment(Path("/tmp/new"), 0)
        self.assertEqual(env["GIT_ALLOW_PROTOCOL"], "")
        self.assertEqual(env["MAGS_DISABLE_STREAM"], "1")
        self.assertEqual(env["MAGS_CHECK_INPUT"], "thread-switch")
        self.assertEqual(env["MAGS_WORKSPACE_JOURNAL"], "1")
        self.assertFalse({"MAGS_THREAD_EVENTS", "MAGS_RESUME_REQUEST", "MAGS_THREAD_RESTORE",
                          "MAGS_THREAD_PICKER", "MAGS_PROJECTS_CHECK", "MAGS_ADAPTER"} & env.keys())


class LocalDisk(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory(dir=".")
        self.addCleanup(tmp.cleanup)
        self.roots, self.baseline = lab.fixture(Path(tmp.name).resolve() / "journal")
        for root, label in zip(self.roots[1:], ("Alpha", "Beta")):
            chat = root / "Library/AgentBridge/chat"
            (chat / "stream").mkdir(parents=True)
            history = lab.expected_history(label)
            history["conversations"].sort(key=lambda item: item["createdMs"], reverse=True)
            history["conversations"][1]["updatedMs"] = 10
            (chat / "history.json").write_text(json.dumps(history))
            stream = dict(lab.expected_stream(label), seq=1, updatedMs=1, text=label+" · Inspecting lights")
            (chat / "stream/fixture-stream.json").write_text(json.dumps(stream))
            self.path = root / ".gamedev-studio/studio.db"
            self.path.parent.mkdir()
            with closing(sqlite3.connect(self.path)) as db:
                db.execute("CREATE TABLE meta(key TEXT PRIMARY KEY, value TEXT)")
                for table in lab.TABLES:
                    db.execute(f"CREATE TABLE {table}(value TEXT)")
                db.executemany("INSERT INTO meta VALUES(?,?)", lab.expected_rows(label))
                db.commit()

    def test_postflight_and_receipt_substitution(self):
        result = lab.verify_disk(self.roots, self.baseline)
        self.assertEqual(result["Alpha"]["acknowledged"], 7)
        self.assertEqual(result["Beta"]["pending"], 2)
        with closing(sqlite3.connect(self.path)) as db:
            db.execute("UPDATE meta SET value=? WHERE key=?", (lab.expected_rows("Alpha")[0][1],
                                                               lab.expected_rows("Beta")[0][0]))
            db.commit()
        with self.assertRaises(ValueError):
            lab.verify_disk(self.roots, self.baseline)

    def test_reject_task_or_new_project_content(self):
        with closing(sqlite3.connect(self.path)) as db:
            db.execute("INSERT INTO tasks VALUES('unexpected')")
            db.commit()
        with self.assertRaises(ValueError):
            lab.verify_disk(self.roots, self.baseline)
        (self.roots[1] / "Assets/other").touch()
        with self.assertRaisesRegex(ValueError, "Unexpected asset"):
            lab.verify_disk(self.roots, self.baseline)

    def test_no_unexpected_chat_or_overwriting_an_existing_project(self):
        with self.assertRaises(FileExistsError):
            lab.fixture(self.roots[0].parent)
        inbox = self.roots[2] / "Library/AgentBridge/chat/inbox"
        inbox.mkdir()
        (inbox / "dispatch").touch()
        with self.assertRaisesRegex(ValueError, "Unexpected dispatch"):
            lab.verify_disk(self.roots, self.baseline)


if __name__ == "__main__":
    unittest.main()
