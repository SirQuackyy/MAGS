import sqlite3
import tempfile
import unittest
from pathlib import Path

from execution_replay import compare, replay, trace


class Dispatch(unittest.TestCase):
    def test_long_chain_can_start_early_without_changing_workers(self):
        tasks = [dict(id=k, ms=2) for k in "abc"] + [dict(id="d", ms=5, deps=["c"])]
        result = compare([tasks], 2)["policies"]
        self.assertEqual(result["plan"]["sum_makespan_ms"], 9)
        self.assertEqual(result["critical"]["sum_makespan_ms"], 7)

    def test_fifo_and_aging(self):
        tasks = [dict(id="start", ms=4), dict(id="new", ms=6, deps=["start"]), dict(id="old", ms=1)]
        self.assertEqual(replay(tasks, 1, "plan")[1], [0, 0, 10])
        self.assertEqual(replay(tasks, 1, "fifo")[1], [0, 4, 1])
        self.assertEqual(replay(tasks, 1, "critical", aging_ms=4)[1], [0, 4, 1])

    def test_atomic_claims_and_invalid_graphs(self):
        tasks = [dict(id=k, ms=3, startup_ms=1, claims={"gpu": 1, "editor": 1}) for k in "ab"]
        self.assertEqual(replay(tasks, 2, "plan", {"gpu": 2, "editor": 1})[0], 8)
        for invalid in (tasks, [dict(id="a", ms=1, deps=["a"])],
                        [dict(id="a", ms=1, deps=["absent"])], tasks * 2):
            with self.assertRaises(ValueError):
                replay(invalid, 2, "plan")

    def test_trace_excludes_missing_parent_and_does_not_modify_snapshot(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "trace.db"
            db = sqlite3.connect(path)
            db.executescript("""
                create table tasks(idea_id,task_id,deps,status);
                create table threads(idea_id,task_id,thread_id);
                create table thread_events(thread_id,ts_ms);
                insert into tasks values(1,'a','[]','failed'),(1,'b','["a"]','done'),(2,'c','[]','done');
                insert into threads values(1,'b',1),(2,'c',2);
                insert into thread_events values(1,1),(1,5),(2,2),(2,7);""")
            db.close()
            before = path.read_bytes()
            graphs, states = trace(path)
            self.assertEqual(graphs, [[{"id": "c", "ms": 5, "deps": []}]])
            self.assertEqual(states, {"failed": 1, "done": 2})
            self.assertEqual(path.read_bytes(), before)
