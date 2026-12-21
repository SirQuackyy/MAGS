"""Strict evidence checks. These fixtures do not run GPUI or Unity."""
import json
import unittest

from hierarchy_delete import STEPS, TWIN, verify


def fixture():
    controls = {
        "ack-cancel": "cancel", "ack-escape": "cancel", "escape": "cancel",
        "ack-stale": "cancel", "tab": "cancel", "switch-twin": "confirm",
        "ack-confirm": "cancel", "held-enter": "confirm", "ime-enter": "confirm",
        "ctrl-z": "confirm", "enter": "cancel",
    }
    output = []
    for i, step in enumerate(STEPS):
        focus = "confirm" if i == 28 else controls.get(step, "editor")
        button = focus != "editor"
        output.append(dict(i=i, step=step, busy=step == "finish",
                           action="reviewDelete" if step.startswith("ack-") else
                           "deleteObject" if step == "finish" else None,
                           panel="Scene" if i < 3 else "Project" if i in (20, 21) else "Hierarchy",
                           prefab=i in (16, 17), projectBlocked=i in (21, 22),
                           selected="first" if i in (14, 15) else "second",
                           path=TWIN if button else None, ready=button and i not in (14, 15),
                           focus=focus))
    return output


def lines(rows):
    return ["MAGS_DELETE_INPUT " + json.dumps(row) for row in rows]


class HierarchyDeleteEvidence(unittest.TestCase):
    def test_complete(self):
        self.assertEqual(verify(lines(fixture())), fixture())

    def test_missing_duplicate_or_blocked(self):
        data = lines(fixture())
        for invalid in (data[:-1], data + [data[-1]], data + ["MAGS_DELETE_STOP aborted"]):
            with self.assertRaises(ValueError):
                verify(invalid)

    def test_reject_ineligible_unsafe_or_incomplete_steps(self):
        for i, key, bad in [(1, "action", "reviewDelete"), (5, "panel", "Project"),
                            (6, "path", TWIN[:-5]), (7, "focus", "confirm"),
                            (9, "action", None), (10, "busy", True), (14, "ready", True),
                            (15, "focus", "confirm"), (15, "selected", "second"),
                            (17, "prefab", False), (21, "projectBlocked", False),
                            (21, "action", "deleteObject"), (26, "action", "deleteObject"),
                            (27, "action", "undo"), (29, "action", None)]:
            with self.subTest(i=i, key=key):
                data = fixture()
                data[i][key] = bad
                with self.assertRaises(ValueError):
                    verify(lines(data))


if __name__ == "__main__":
    unittest.main()
