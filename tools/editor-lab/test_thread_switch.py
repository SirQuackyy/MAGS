"""Offline negative checks for the native thread-switch replay verifier."""
import json
from pathlib import Path
import sqlite3
import tempfile
import unittest

import thread_switch as lab


def trace():
    return "\n".join(r if isinstance(r, str) else "MAGS_THREAD " + json.dumps(r)
                     for r in lab.EXPECTED)


class TraceTests(unittest.TestCase):
    def test_draft_focus_is_ordered_once_per_exact_project(self):
        rows = ["MAGS_PROJECTS click recent-switch", "MAGS_DRAFT_FOCUS Alpha ctrl-k enter stale-rejected",
                "MAGS_SWITCH {}", "MAGS_PROJECTS click recent-switch",
                "MAGS_DRAFT_FOCUS Beta cmd-k enter stale-rejected", "MAGS_SWITCH {}"]
        log = "\n".join(rows)
        self.assertEqual(lab.verify_draft_focus(log, True), [rows[1], rows[4]])
        for altered in (rows[:4] + rows[5:], rows + [rows[1]], rows[:1] + [rows[4]] + rows[2:],
                        [rows[1], rows[0]] + rows[2:], rows[:1] + ["ambiguous " + rows[1]] + rows[2:]):
            with self.assertRaises(ValueError):
                lab.verify_draft_focus("\n".join(altered), True)
        with self.assertRaises(ValueError):
            lab.verify_draft_focus(log, False)

    def test_full_sequence(self):
        accepted = lab.verify(trace())
        self.assertEqual(len(accepted["observations"]), 13)
        self.assertEqual(accepted["keys"], ["ctrl-z", "ctrl-shift-z", "ctrl-z"])
        self.assertEqual(accepted["clicks"], ["thread-arm", "thread-second", "thread-primary"])

    def test_populated_projects_require_the_complete_panel_sequence(self):
        lines = ["MAGS_PROJECTS " + s for s in lab.PROJECT_STEPS]
        joined = "\n".join(lines)
        log = trace().replace("MAGS_THREAD_DONE", joined + "\nMAGS_THREAD_DONE")
        self.assertEqual(lab.verify(log, True)["projectReplay"], lines)
        for bad in (trace(), log.replace("Alpha two-projects", "Beta two-projects"),
                    log.replace("stale-refused", "pending"), log + "\nBeta query draft",
                    log.replace("resume-scene", "resume-knowledge"), log + "\n" + lines[0],
                    joined + "\n" + trace()):
            with self.assertRaises(ValueError):
                lab.verify(bad, True)
        with self.assertRaises(ValueError):
            lab.verify(log)

    def test_delayed_mirror_requires_exact_slot_ownership_and_draft_restore(self):
        lines = [("MAGS_SLOT " if "visible" in row else "MAGS_THREAD ") + json.dumps(row)
                 for row in lab.SLOT_EVENTS]
        body = "\n".join(lines)
        log = trace().replace("MAGS_THREAD_DONE", body + "\nMAGS_THREAD_DONE")
        report = lab.verify(log, events=True)
        self.assertEqual(len(report["observations"]), 15)
        self.assertEqual(len(report["engineHandoffs"]), 5)
        self.assertEqual(report["engineHandoffs"][1]["active"], "Alpha")
        for bad in (trace(), log.replace(lines[1], ""), log.replace(lines[4], lines[1]),
                    log.replace('"lane": "A+"', '"lane": "B+"', 1),
                    log.replace('"active": "Alpha"', '"active": "Beta"', 1),
                    log.replace('"global": 1', '"global": true', 1),
                    log.replace('"background": true', '"background": false', 1),
                    log.replace('"foreignIdeas": 0', '"foreignIdeas": 1', 1),
                    log.replace('MAGS_SLOT ', 'MAGS_THREAD ', 1),
                    log.replace('MAGS_SLOT ', 'other MAGS_SLOT ', 1),
                    log.replace('beta-active', 'alpha-active'), log + "\n" + lines[0]):
            with self.assertRaises(ValueError):
                lab.verify(bad, events=True)
        with self.assertRaises(ValueError):
            lab.verify(log)
        with self.assertRaises(ValueError):
            lab.verify(log, projects=True, events=True)

    def test_real_picker_clicks_require_both_restored_owners_and_background_receipts(self):
        def marker(row):
            if isinstance(row, str):
                return row
            kind = "SLOT" if "visible" in row else "SWITCH" if "reused" in row else "THREAD"
            return f"MAGS_{kind} " + json.dumps(row)
        extra = "\n".join(map(marker, lab.SLOT_EVENTS + lab.SWITCH_EVENTS))
        log = trace().replace("MAGS_THREAD_DONE", extra + "\nMAGS_THREAD_DONE")
        result = lab.verify(log, switch=True)
        self.assertEqual(len(result["observations"]), 17)
        self.assertEqual(len(result["engineHandoffs"]), 7)
        self.assertEqual([s["to"] for s in result["switches"]], ["Alpha", "Beta"])
        self.assertEqual(result["projectReplay"], lab.SWITCH_CLICKS * 2)
        with self.assertRaises(ValueError):
            lab.verify(log, events=True)
        for old, new in [('recent-switch', 'resume-scene'), ('"policy": "keep-running"', '"policy": "close"'),
                         ('"reused": true', '"reused": 1'), ('"paused": "Alpha"', '"paused": "Beta"'),
                         ('"from": "Beta"', '"from": "Alpha"'), ('"loaded": 2', '"loaded": 3'),
                         ('"service": false', '"service": true'), ('"saved": true', '"saved": false'),
                         ('"backgroundNotice": true', '"backgroundNotice": false'),
                         ('"alpha-switch"', '"beta-switch"'), ('MAGS_SWITCH ', 'MAGS_SLOT ')]:
            with self.subTest(old=old):
                self.assertIn(old, log)
                with self.assertRaises(ValueError):
                    lab.verify(log.replace(old, new, 1), switch=True)

    def test_pending_reviews_and_repair_notes_cannot_follow_the_project_switch(self):
        def line(row):
            if isinstance(row, str):
                return row
            kind = "SLOT" if "visible" in row else "SWITCH" if "reused" in row else "THREAD"
            return f"MAGS_{kind} " + json.dumps(row)
        extra = "\n".join(map(line, lab.SLOT_EVENTS + lab.guarded_events()))
        log = trace().replace("MAGS_THREAD_DONE", extra + "\nMAGS_THREAD_DONE")
        report = lab.verify(log, switch=True, workflow_guards=True)
        self.assertEqual([r["workflowGuards"]["repairDraft"] for r in report["switches"]],
                         ["absent", "restored"])
        for old, new in [('"retired": true', '"retired": false'),
                         ('"previousInputCleared": true', '"previousInputCleared": 1'),
                         ('"absent"', '"restored"'), ('"restored"', '"absent"'),
                         ('"workflowGuards"', '"unguarded"'), ('MAGS_THREAD_DONE', 'Beta repair draft')]:
            self.assertIn(old, log)
            with self.subTest(old=old), self.assertRaises(ValueError):
                lab.verify(log.replace(old, new, 1), switch=True, workflow_guards=True)
        with self.assertRaises(ValueError):
            lab.verify(log, switch=True)
        with self.assertRaises(ValueError):
            lab.verify(trace(), workflow_guards=True)

    def test_identity_order_stream_and_stage(self):
        for key, replacement in (('"Alpha"', '"Beta"'), ('"second"', '"primary"'),
                                 ('"sequence": 2', '"sequence": 1'),
                                 ('"confirmed": true', '"confirmed": false'),
                                 ('"confirmed": false', '"confirmed": 0'),
                                 ('"lighting", "levels"', '"levels", "lighting"'),
                                 ('"characters": 12', '"characters": 0'),
                                 ('"step": ', '"step": "", "step": ')):
            with self.subTest(key=key):
                self.assertIn(key, trace())
                with self.assertRaises(ValueError):
                    lab.verify(trace().replace(key, replacement, 1))

    def test_no_send_retry_or_draft_exposure(self):
        for extra in ("MAGS_THREAD_DONE", "MAGS_THREAD_CLICK thread-arm", "MAGS_THREAD_BLOCKED",
                      "MAGS_THREAD_FAILED", "MAGS_RECEIPT {}", "Second unsent", "panicked at main"):
            with self.subTest(extra=extra), self.assertRaises(ValueError):
                lab.verify(trace() + "\n" + extra)

    def test_first_click_and_final_observation_required(self):
        for drop in ("thread-arm", "beta-original"):
            with self.subTest(drop=drop), self.assertRaises(ValueError):
                lab.verify("\n".join(line for line in trace().splitlines() if drop not in line))


class DiskTests(unittest.TestCase):
    def setUp(self):
        base = tempfile.TemporaryDirectory()
        self.addCleanup(base.cleanup)
        self.out = Path(base.name).resolve() / "fixture"
        self.roots, self.before = lab.fixture(self.out)
        for root, project in zip(self.roots[1:], lab.PROJECTS):
            chat = root / "Library/AgentBridge/chat"
            (chat / "stream").mkdir(parents=True)
            (chat / "history.json").write_text(json.dumps(lab.expected_history(project)))
            stream = dict(lab.expected_stream(project), updatedMs=20)
            (chat / "stream/fixture-stream.json").write_text(json.dumps(stream))
            db = root / ".gamedev-studio/studio.db"
            db.parent.mkdir()
            conn = sqlite3.connect(db)
            try:
                for table in lab.TABLES:
                    conn.execute(f"CREATE TABLE {table}(id TEXT)")
                conn.commit()
            finally:
                conn.close()

    def verify(self):
        return lab.verify_disk(self.roots, self.before)

    def test_two_clean_databases_and_exact_streams(self):
        self.assertEqual(set(self.verify()), {"Alpha", "Beta"})
        with self.assertRaises(FileExistsError):
            lab.fixture(self.out)

    def test_saved_switch_settings_and_pause_have_separate_owners(self):
        for root in self.roots[1:]:
            conn = sqlite3.connect(root / ".gamedev-studio/studio.db")
            try:
                conn.execute("CREATE TABLE meta(key TEXT PRIMARY KEY, value TEXT NOT NULL)")
                if root == self.roots[1]:
                    conn.execute("INSERT INTO meta VALUES('mags-sync-paused','yes')")
                conn.commit()
            finally:
                conn.close()
        settings = self.out / "prefs/gamedev-studio/config.toml"
        settings.parent.mkdir(parents=True)
        cfg = f'last_project = {json.dumps(str(self.roots[2]))}\n'
        for root in self.roots[1:]:
            cfg += f'[[projects]]\nname="Pier"\npath={json.dumps(str(root))}\n'
        cfg += '[workspace]\nbackground="keep-running"\nmax_background=1\n'
        settings.write_text(cfg)
        self.assertEqual(lab.switch_preferences(self.roots)["lastProject"], "Beta")
        lab.verify_disk(self.roots, self.before, switch=True)
        for changed in [cfg.replace("Beta", "Alpha", 1), cfg.replace("keep-running", "close"),
                        cfg.replace("max_background=1", "max_background=true"), cfg + 'daily_cap=2\n']:
            settings.write_text(changed)
            with self.assertRaises(ValueError):
                lab.switch_preferences(self.roots)
        conn = sqlite3.connect(self.roots[2] / ".gamedev-studio/studio.db")
        try:
            conn.execute("INSERT INTO meta VALUES('mags-sync-paused','yes')")
            conn.commit()
        finally:
            conn.close()
        with self.assertRaises(ValueError):
            lab.verify_disk(self.roots, self.before, switch=True)

    def test_missing_or_stale_stream(self):
        stream = self.roots[1] / "Library/AgentBridge/chat/stream/fixture-stream.json"
        stream.write_text(json.dumps(dict(lab.expected_stream("Alpha"), seq=1, updatedMs=50)))
        with self.assertRaises(ValueError):
            self.verify()
        stream.unlink()
        with self.assertRaises(ValueError):
            self.verify()

    def test_no_claimed_requests(self):
        inbox = self.roots[2] / "Library/AgentBridge/chat/inbox"
        inbox.mkdir()
        self.verify()
        (inbox / "request.json.taken").touch()
        with self.assertRaises(ValueError):
            self.verify()

    def test_no_applied_edit_or_unsent_draft_persisted(self):
        path = self.roots[1] / "Library/AgentBridge/chat/history.json"
        for prop, value in (("state", "applied"), ("text", "First unsent")):
            history = lab.expected_history("Alpha")
            history["conversations"][1]["messages"][0][prop] = value
            path.write_text(json.dumps(history))
            with self.subTest(prop=prop), self.assertRaises(ValueError):
                self.verify()

    def test_no_queued_idea(self):
        conn = sqlite3.connect(self.roots[2] / ".gamedev-studio/studio.db")
        try:
            conn.execute("INSERT INTO ideas VALUES('bad')")
            conn.commit()
        finally:
            conn.close()
        with self.assertRaises(ValueError):
            self.verify()

    def test_cross_project_symlink_rejected(self):
        rel = "Library/AgentBridge/chat/history.json"
        path = self.roots[2] / rel
        path.unlink()
        path.symlink_to(self.roots[1] / rel)
        with self.assertRaises(ValueError):
            self.verify()

    def test_project_file_or_marker_replacement(self):
        marker = self.roots[1] / lab.MARKERS[1]
        marker.rename(marker.with_suffix(".prior"))
        marker.touch()
        with self.assertRaises(ValueError):
            self.verify()


if __name__ == "__main__":
    unittest.main()
