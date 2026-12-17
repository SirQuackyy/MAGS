"""Exercise the Access fixture verifier offline, without a desktop process."""
import json
from pathlib import Path
import re
import struct
import tempfile
import unittest

import tool_access_input as replay


def rows():
    phases = ("palette query locate example level inspect deny allow idea choose-save blocked "
              "switch switch-back restore refresh fold finish").split()
    roles = {6: "ideation-generalist", 7: "audio-sound", 8: "unity-systems",
             9: "ideation-generalist", 10: "ideation-generalist", 11: "ideation-generalist",
             12: "unity-systems", 13: "ideation-generalist", 14: "ideation-generalist",
             15: "ideation-generalist"}
    hits = {3: "combat-example", 4: "combat-level", 5: "access-toggle", 6: "audio-sound",
            7: "unity-systems", 8: "ideation-generalist", 9: "access-save", 10: "Restricted",
            11: "unity-systems", 12: "ideation-generalist", 13: "access-template",
            14: "form-view", 15: "access-toggle"}
    states = []
    for i, step in enumerate(phases):
        form = None
        if i >= 4:
            form = dict(action="save" if i in (10, 11, 12, 13) else "template", preview=None, access=None)
            if i in roles:
                name = roles[i]
                status, reason = ("No role grant", replay.NO_GRANT) if i == 7 else (
                    ("Restricted", replay.RESTRICTED) if i in (10, 11, 13) else ("No project", replay.NO_PROJECT))
                form["access"] = dict(role=name, grant=i != 7, status=status, reason=reason,
                                      worktree=i in (7, 8, 12))
            if i not in range(10, 15):
                level = 1 if i in (4, 15, 16) else 20
                form["preview"] = dict(example=True, count=5, level=level, target=None,
                                       ability="slash", dps=38.33 if level == 1 else 70., ttk=None, intact=True)
        states.append(dict(step=step, tab="Lighting" if i < 3 else "Abilities", form=form,
                           hit=[1030., 318.] if i in hits else None, click=i in hits and i != 10,
                           control=hits.get(i, ""), detail="ability_design" if i >= 3 else None,
                           palette=step in ("query", "locate"), still=True, draftIntact=True))
    return states


def trace(observations, shifted=False):
    lines = ["MAGS_ACCESS " + json.dumps(row) for row in observations]
    lines.insert(13 if shifted else 11, "MAGS_ACCESS_VISIBLE")
    return "\n".join(lines + ["MAGS_ACCESS_DONE", ""])


class AccessInputTest(unittest.TestCase):
    def test_rust_steps_match_all_inputs_including_non_click_capture(self):
        records = replay.verify(trace(rows()))
        self.assertEqual(len(records), 17)
        self.assertEqual(sum(r["click"] for r in records), 12)
        source = Path(__file__).resolve().parents[2] / "crates/gamedev-studio/src/app/editor/favorite_check/access.rs"
        steps = re.findall(r'^    \("([^"]+)", "([^"]*)"\),$', source.read_text(), re.M)
        self.assertEqual(steps, [(r["step"], r["control"]) for r in records])

    def test_settings_require_two_more_hits_and_the_same_level_twenty_preview(self):
        state = rows()
        state[6:6] = [dict(state[6], step="settings", control="access-settings"),
                      dict(state[6], step="return", control="access-back", tab="Toolchain", detail=None)]
        self.assertEqual(sum(r["click"] for r in replay.verify(trace(state, True), True)), 14)
        with self.assertRaises(ValueError):
            replay.verify(trace(state, True))
        with self.assertRaises(ValueError):
            replay.verify(trace(rows()), True)
        for index, key, value in [(6, "hit", None), (7, "detail", "ability_design"), (7, "tab", "Setup"),
                                  (7, "form", state[4]["form"]), (8, "draftIntact", False)]:
            altered = state.copy()
            altered[index] = dict(state[index], **{key: value})
            with self.assertRaises(ValueError):
                replay.verify(trace(altered, True), True)

    def test_no_dispatch_duplicate_stage_or_missing_capture(self):
        log = trace(rows())
        for invalid in (log + "MAGS_RECEIPT dispatch", log + "MAGS_ACCESS_DONE", log + "panicked at",
                        log.replace("MAGS_ACCESS_VISIBLE", ""), trace(rows()[:-1]),
                        log.replace('"grant": false', '"grant": false, "grant": false')):
            with self.assertRaises(ValueError):
                replay.verify(invalid)

    def test_measured_hits_and_prior_draft_cannot_be_inferred(self):
        for i, key, v in [(4, "hit", None), (5, "still", False), (6, "click", False),
                          (7, "draftIntact", False), (8, "hit", [-1, 5]), (10, "click", True),
                          (10, "hit", None), (12, "tab", "Audio"), (15, "detail", "ability_build")]:
            state = rows()
            state[i][key] = v
            with self.subTest(i=i, key=key), self.assertRaises(ValueError):
                replay.verify(trace(state))

    def test_scope_denial_stale_preview_and_selected_role(self):
        for i, key, v in [(7, "grant", True), (8, "worktree", False), (10, "status", "No project"),
                          (11, "reason", "Ready"), (12, "role", "audio-sound"), (13, "grant", False)]:
            state = rows()
            state[i]["form"]["access"][key] = v
            with self.subTest(i=i, key=key), self.assertRaises(ValueError):
                replay.verify(trace(state))
        for i, source in [(8, 4), (10, 9), (14, 15), (16, 9)]:
            state = rows()
            state[i]["form"]["preview"] = state[source]["form"]["preview"]
            with self.assertRaises(ValueError):
                replay.verify(trace(state))

    def test_disposable_identity_and_no_saved_draft(self):
        with tempfile.TemporaryDirectory() as d:
            base = Path(d).resolve()
            png = base / "snapshot.png"
            png.write_bytes(b"\x89PNG\r\n\x1a\n" + bytes(8) + struct.pack(">II", 32, 16))
            out = base / "lab"
            lab, env = replay.prepare(out, png, 800)
            self.assertTrue((lab / ".mags-access-lab").is_file())
            self.assertFalse((lab / ".mags-sound-lab").exists())
            self.assertEqual(env["MAGS_PIN_PHASE"], "access")
            self.assertEqual(env["GIT_ALLOW_PROTOCOL"], "")
            self.assertNotIn("MAGS_SOUND_HOLD_MS", env)
            self.assertNotIn("MAGS_ACCESS_SETTINGS", env)
            _, variant = replay.prepare(base / "settings-lab", png, 800, settings=True)
            self.assertEqual(variant["MAGS_ACCESS_SETTINGS"], "1")
            with self.assertRaises(ValueError):
                replay.prepare(out, png, 800)
            before = replay.snapshot(lab)
            prefs = lab / "Library/Preferences/gamedev-studio"
            prefs.mkdir(parents=True)
            (prefs / "editor-tools.json").write_text('{"favorites":[],"recent":["ability_design"]}')
            replay.unchanged(lab, before, png)
            (prefs / "config.toml").write_text("Keep the combat request.")
            with self.assertRaises(ValueError):
                replay.unchanged(lab, before, png)
            (prefs / "config.toml").write_text("")
            (lab / "Library/AgentBridge/inbox").mkdir()
            with self.assertRaises(ValueError):
                replay.unchanged(lab, before, png)
