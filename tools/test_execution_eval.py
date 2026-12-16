import json
import sqlite3
import unittest

from execution_eval import summarize


class Evaluation(unittest.TestCase):
    def test_denominator_includes_missing_evidence_cost_and_abandonment(self):
        db = sqlite3.connect(":memory:")
        self.addCleanup(db.close)
        db.executescript("""
        CREATE TABLE meta(key TEXT PRIMARY KEY,value TEXT);
        CREATE TABLE ideas(id,created_ms);
        CREATE TABLE tasks(idea_id,status,attempts,retries);
        CREATE TABLE token_usage(idea_id,input,cached_input,output,reasoning,total);
        INSERT INTO ideas VALUES('left',100),('right',200);
        INSERT INTO tasks VALUES('left','done',1,0),('right','cancelled',2,1);
        INSERT INTO token_usage VALUES('left',12,5,4,3,16);
        INSERT INTO meta VALUES('ab:bad','invalid'),('merge-done:left','300');
        """)
        add = lambda k, v: db.execute("INSERT INTO meta VALUES(?,?)", (k, json.dumps(v)))
        add("ab:run", dict(prompt="private", a={"idea": "left"}, b={"idea": "right"}))
        for i in ("left", "right"):
            add("plan-v1:" + i, dict(base="b" * 40))
        summary = summarize(db)
        self.assertEqual(summary["invalid_pairs"], 1)
        self.assertEqual(summary["outcomes"], {"unverified": 1, "cancelled": 1})
        self.assertNotIn("private", str(summary))
        self.assertIsNone(summary["play_ms"]["p50"])
        add("effect-v1:right:request", {"state": "unknown"})
        gates = ("tasks", "conflicts", "rules", "codeHealth", "coverage", "revisions")
        add("verified-v1:left", dict(head="a" * 40, tree="f" * 40, checked=300, inputs={"green": "a" * 40},
                                     checks=[dict(gate=g, state="passed") for g in gates],
                                     runs=[dict(head="a" * 40, stage="PlayMode", xml="e" * 64)]))
        summary = summarize(db)
        self.assertEqual(summary["outcomes"], {"checked": 1, "unknown effect": 1})
        self.assertEqual(summary["play_ms"]["p95"], 200)
        self.assertEqual(summary["pairs"][0]["a"]["tokens"]["total"], 16)
        self.assertIsNone(summary["pairs"][0]["b"]["provider_cost"])
        db.execute("DELETE FROM meta WHERE key='plan-v1:right'")
        self.assertEqual(summarize(db)["play_samples"], 0)
