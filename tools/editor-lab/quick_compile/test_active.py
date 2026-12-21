"""Offline only. No desktop, Editor, real projects or engine decisions."""
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import active
import receipt as r
import test_receipt


class ActiveCase(unittest.TestCase):
    def setUp(self):
        fixture = test_receipt.ArchiveCase()
        fixture.setUp()
        p = fixture.packet
        self.ticket = "3"*64
        self.run = dict(seal=p["seed"], decision="Apply")
        self.checks = fixture.compiles
        self.shown = dict(ticket=self.ticket, generation=5, id="idea-0001-speed", base="a"*40, head="b"*40,
                          failed=p["failed"], checked=120, diff=p["diff"], editor=p["editor"],
                          log=p["log"], failedLog=self.checks[0]["log"])
        self.trace(False)

    def trace(self, discard):
        self.run["decision"] = "Discard" if discard else "Apply"
        d = self.shown
        self.result = dict(ticket=self.ticket,id=d["id"],base=d["base"],head=d["head"],
                           discarded=discard,merge=None if discard else "f"*40,decisions=1)
        self.rows = []
        self.events = [("MAGS_UNITY_COMPILER",v) for v in self.checks] + [("MAGS_ACTIVE_OPEN",d)]
        for i, step in enumerate(active.STEPS[self.run["decision"]]):
            confirm = i in (5,7)
            painted = {} if confirm else {"rv-previous":"Earlier failure · CS0103","rv-receipt":"Compile passed"}
            if i in (1,3):
                painted.update({"receipt-project":d["base"],"receipt-head":d["head"],"receipt-editor":d["editor"],
                                "receipt-log":d["log"],"receipt-failed":d["failed"],"receipt-failed-log":d["failedLog"]})
            row=dict(i=i,step=step,generation=5,ticket=self.ticket,selected=i in (1,3),confirm=confirm,painted=painted)
            self.rows.append(row)
            self.events += [("MAGS_ACTIVE_EXPECT",step),("MAGS_ACTIVE_REVIEW",row),("MAGS_ACTIVE_CLICK",step)]
        self.events.append(("MAGS_ACTIVE_RESULT",self.result))

    def verify(self):
        lines = [key+" "+(value if isinstance(value,str) else json.dumps(value)) for key,value in self.events]
        return active.checks(lines,self.run,self.ticket)

    def test_failed_producer_never_reaches_decision_checks(self):
        failed = "MAGS_CHECK_FAILED active Quick Edit producer"
        with self.assertRaisesRegex(ValueError, "Producer stopped at unknown, unclassified"):
            active.check_producer([failed])
        stages = ["MAGS_QUICK_STAGE " + name for name in active.STAGES]
        with self.assertRaisesRegex(ValueError, "Producer stopped at gates, changed-import"):
            active.check_producer(stages[:5] + ["MAGS_QUICK_STOP changed-import", failed])
        for noise in [["MAGS_QUICK_STOP escaped-private-value"], [stages[0], stages[0]],
                      stages[::-1], stages[:-1], ["MAGS_QUICK_STAGE /private/value"]]:
            with self.assertRaises(ValueError) as caught:
                active.check_producer(noise)
            self.assertNotIn("private", str(caught.exception))
        active.check_producer(stages)
        self.events.insert(0, ("MAGS_QUICK_STOP", "new-import"))
        with self.assertRaises(ValueError):
            self.verify()

    def test_both_distinct_decisions(self):
        for discard in (True,False):
            self.trace(discard)
            self.assertEqual(self.verify(), (self.shown,self.result))

    def test_no_double_or_unconfirmed_dispatch(self):
        for discard in (True,False):
            self.trace(discard)
            self.events.insert(-1,self.events[-2])
            with self.assertRaises(ValueError):
                self.verify()
            self.trace(discard)
            self.rows[5]["confirm"] = False
            with self.assertRaises(ValueError):
                self.verify()

    def test_no_hidden_failed_revision_or_substituted_hash(self):
        for name in ("receipt-failed","receipt-failed-log","receipt-project","receipt-head","receipt-log","receipt-editor"):
            self.trace(False)
            del self.rows[1]["painted"][name]
            with self.assertRaises(ValueError):
                self.verify()
            self.trace(True)
            self.rows[3]["painted"][name]="0"*64
            with self.assertRaises(ValueError):
                self.verify()

    def test_no_stale_selection_ticket_or_issuer(self):
        for k,v in (("generation",4),("i",False),("selected",0),("ticket","7"*64)):
            self.trace(False)
            self.rows[0][k]=v
            with self.assertRaises(ValueError):
                self.verify()
        self.trace(False)
        self.checks[1]["editor"]="2"*64
        with self.assertRaises(ValueError):
            self.verify()

    def test_wrong_decision_branch_or_attempt_order(self):
        self.run["decision"]="Discard"
        with self.assertRaises(ValueError):
            self.verify()
        self.trace(False)
        self.result["merge"]=self.shown["base"]
        with self.assertRaises(ValueError):
            self.verify()
        self.trace(True)
        self.events[0],self.events[1]=self.events[1],self.events[0]
        with self.assertRaises(ValueError):
            self.verify()

    def test_failed_or_contaminated_run(self):
        for tag in ("MAGS_CHECK_FAILED","MAGS_ARCHIVE_CLICK","MAGS_SAMPLE_CLICK","MAGS_ACTIVE_EXPECT"):
            self.trace(False)
            self.events.append((tag,"rv-merge"))
            with self.assertRaises(ValueError):
                self.verify()

    def test_existing_output_refused_before_launch(self):
        with tempfile.TemporaryDirectory() as t, patch("active.subprocess.run") as launched:
            d=Path(t).resolve()
            with self.assertRaises(ValueError):
                active.launch(d/"missing","a"*64,d/"QuickCompile","a"*64,d,"Apply")
            launched.assert_not_called()

    def test_real_disposable_git_blobs_index_parents_and_trees(self):
        with tempfile.TemporaryDirectory() as t:
            root=Path(t).resolve()
            env=r.environment(root,root)
            def git(*args):
                return subprocess.check_output(["/usr/bin/git",*args],env=env,cwd=root,
                                               stderr=subprocess.DEVNULL).decode().strip()
            git("init","--template=","-q","-b","main")
            source=root/r.seed.CODE
            source.parent.mkdir(parents=True)
            def tree(data):
                source.write_bytes(data)
                git("add",r.seed.CODE)
                return git("write-tree")
            tree(r.BEFORE)
            git("commit","-qm","baseline")
            base=git("rev-parse","HEAD")
            failed=git("commit-tree",tree(active.BROKEN),"-p",base,"-m","failed")
            approved=tree(r.AFTER)
            head=git("commit-tree",approved,"-p",base,"-m","candidate")
            shown=dict(base=base,head=head,failed=failed)
            tree(r.BEFORE)
            self.assertEqual(active.verify_git(root,shown,dict(discarded=True,merge=None),approved,env),base)
            tree(r.AFTER)
            merge=git("commit-tree",approved,"-p",base,"-p",head,"-m","two parents")
            git("update-ref","refs/heads/main",merge,base)
            result=dict(discarded=False,merge=merge)
            self.assertEqual(active.verify_git(root,shown,result,approved,env),merge)
            with self.assertRaises(ValueError):
                active.verify_git(root,shown,result,"1"*40,env)
            tree(active.BROKEN)
            with self.assertRaises(ValueError):
                active.verify_git(root,shown,result,approved,env)

    def test_real_sqlite_and_archive_readback_detects_prior_log_replacement(self):
        with tempfile.TemporaryDirectory() as t:
            root=Path(t).resolve()
            studio=root/".gamedev-studio"
            studio.mkdir()
            d=self.shown
            idea=d["id"]
            identity=(str(r.seed.EDITOR)+" "+r.seed.VERSION+"\n").encode()
            def record(head,text):
                data=identity+text
                log=studio/"verification"/head/"run-abc012"/"Compile.log"
                log.parent.mkdir(parents=True)
                log.write_bytes(data)
                return dict(head=head,log=r.digest(data),editor=d["editor"],archive="run-abc012")
            fail=dict(record(d["failed"],r.seed.CODE.encode()+b": error CS0103: MissingSpeed"),idea=idea,at=95)
            good=dict(record(d["head"],b"Csc out/Assembly-CSharp.dll"),result="Passed",stage="Compile",xml=None)
            d.update(failedLog=fail["log"],log=good["log"])
            proof=dict(head=d["head"],tree="d"*40,checked=d["checked"],runs=[good],checks=[{}],
                       inputs=dict(green=d["head"],branch="main",base=d["base"]))
            meta={"quick-edit":"1","merge-done":"120","verified-v1":json.dumps(proof),
                  "quick-compile-failure-v1":json.dumps(fail),"main-merge":json.dumps(dict(commit=self.result["merge"]))}
            con=sqlite3.connect(studio/"studio.db")
            with con:
                con.executescript("CREATE TABLE ideas(id,gate); CREATE TABLE tasks(idea_id,task_id,role,status);"
                                  "CREATE TABLE checkpoints(idea_id,task_id,commit_oid); CREATE TABLE review_items(id);"
                                  "CREATE TABLE meta(key,value);")
                con.execute("INSERT INTO ideas VALUES(?, 'approved')",(idea,))
                con.execute("INSERT INTO tasks VALUES(?,'quick-edit','unity-systems','done')",(idea,))
                con.execute("INSERT INTO checkpoints VALUES(?,'quick-edit',?)",(idea,d["failed"]))
                con.executemany("INSERT INTO meta VALUES(?,?)",[(k+":"+idea,v) for k,v in meta.items()])
            con.close()
            self.assertEqual(active.verify_db(root,d,self.result)[0],proof["tree"])
            path=studio/"verification"/d["failed"]/"run-abc012"/"Compile.log"
            path.write_bytes(path.read_bytes()+b".")
            with self.assertRaises(ValueError):
                active.verify_db(root,d,self.result)
