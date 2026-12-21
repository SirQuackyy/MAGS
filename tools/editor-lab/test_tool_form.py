import json
import unittest
import tool_form as check


class InputProof(unittest.TestCase):
    def log(self, bad=-1, key="draft"):
        rows = []
        for i, step in enumerate(check.STEPS):
            view = dict(step=step, still=True, palette=i in [1, 2], tab="Abilities", first="ability_build", detail="ability_build")
            s = dict(step=step, composer=i >= 7, draft="inserted" if i in [7, 9] else "initial", click=i in [3, 5, 6],
                     form=dict(rows=1, valid=i > 4, preview=i > 5) if i > 3 else None)
            if i == bad:
                (s if key in s else view)[key] = "changed"
            rows.extend(["MAGS_FAVORITE " + json.dumps(view), "MAGS_FORM " + json.dumps(s)])
        return "\n".join(rows)

    def test_draft_side_effects_and_missing_clicks_are_rejected(self):
        self.assertEqual(len(check.verify(self.log())), 10)
        for i, key in [(4, "form"), (6, "composer"), (7, "composer"), (7, "draft"), (8, "draft"), (9, "draft"), (5, "click"), (6, "still"), (3, "detail")]:
            with self.assertRaises(ValueError):
                check.verify(self.log(i, key))
        with self.assertRaises(ValueError):
            check.verify(self.log() + "\nMAGS_RECEIPT unexpected")

    def test_preview_rejects_changed_inputs_drifted_math_inactive_clicks_and_jobs(self):
        rows = []
        for i, step in enumerate(check.COMBAT):
            view = dict(step=step, still=True, palette=i in (1, 2), tab="Abilities",
                        first="ability_design", detail="ability_design")
            report = None
            if i >= 4:
                hit = 6 <= i <= 8
                report = dict(example=True, count=1 if i == 7 else 5, level=1 if i == 4 else 20,
                              target="brute" if hit else None, ability="slash", intact=True,
                              dps=38.33 if i == 4 else 42.33 if hit else 70.0, ttk=9.45 if hit else None)
            rows.extend(["MAGS_FAVORITE " + json.dumps(view),
                         "MAGS_COMBAT " + json.dumps(dict(step=step, empty=True, click=3 <= i <= 8, report=report))])
        log = "\n".join(rows)
        self.assertEqual(len(check.verify_combat(log)), 10)
        for bad in [log.replace("42.33", "42.31"), log.replace("9.45", "9.46"),
                    log.replace('"intact": true', '"intact": false'),
                    log.replace('"empty": true', '"empty": false'),
                    log.replace('"click": true', '"click": false'), log + "\nMAGS_RECEIPT Unexpected"]:
            with self.assertRaises(ValueError):
                check.verify_combat(bad)
