import json
import unittest
from check_handles import check


def sample(change=None):
    rows = []
    tool, center, world, projection, revision = 0, False, False, 17, 4
    reply = "select"
    for i, step in enumerate(("ctrl-1 w z x held-z ctrl-3 inspector-z inspector-x ctrl-1 e r scale-x "
                             "w x z other e shear-x w x e recover-x finish").split()):
        if reply:
            rows.append(f'MAGS_RECEIPT "{reply}" ok=true ms=25')
            projection += 1
        reply = None
        shear = i >= 16
        disabled = tool == 3 or (tool == 2 and shear and not world)
        row = dict(step=step, panel="Inspector" if 6 <= i <= 8 else "Scene",
                   selection=int(shear), dirty=False, revision=revision, projection=projection,
                   seq=i + 19, stream=0, tool=tool, center=center, **{"global": world},
                   globalShown=world and tool != 3, globalDisabled=disabled,
                   rotationIssue="shear" if shear else "", gizmo=not (tool == 2 and shear and world),
                   pivot=[0.5, 0.5 if center else 0.7])
        if change and i == change[0]:
            row[change[1]] = change[2]
        rows.append("MAGS_HANDLES " + json.dumps(row))
        if step in ("w", "e", "r"):
            tool = {"w": 1, "e": 2, "r": 3}[step]
        elif step in ("x", "recover-x"):
            world = not world
            reply = "handleMode"
        elif step == "z":
            center = not center
            reply = "handleMode"
        elif step == "other":
            revision += 1
            reply = "select"
    return "\n".join(rows)


class HandleReplayTests(unittest.TestCase):
    def test_confirmed(self):
        self.assertEqual(check(sample())["modeChanges"], 6)

    def test_reject_unverified_state(self):
        for mutation in [(3, "pivot", [0.5, 0.7]), (3, "projection", 18), (4, "seq", 22),
                         (7, "panel", "Scene"), (10, "dirty", True), (11, "globalShown", True),
                         (12, "globalDisabled", False), (15, "revision", 7), (16, "stream", 9),
                         (17, "rotationIssue", ""), (20, "global", False), (21, "gizmo", True),
                         (22, "gizmo", False)]:
            with self.subTest(mutation=mutation), self.assertRaises(ValueError):
                check(sample(mutation))

    def test_reject_lost_and_repeated_requests(self):
        text = sample()
        receipt = 'MAGS_RECEIPT "handleMode" ok=true ms=25'
        for replacement in ["", receipt + "\n" + receipt, receipt.replace("true", "false"),
                            receipt.replace("handleMode", "begin")]:
            with self.subTest(replacement=replacement), self.assertRaises(ValueError):
                check(text.replace(receipt, replacement, 1))
