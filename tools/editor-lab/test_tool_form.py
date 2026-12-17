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
