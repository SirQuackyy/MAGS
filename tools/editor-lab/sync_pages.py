"""Offline Sync review pages, including a removal beyond the compact Git summary."""
import json

from review_inputs import need
from sync_impact import CHANGED, ORIGINAL, TWIN, ScopeMove

STEPS = "review risk last first cancel review risk move confirm blocked restored return".split()
PAGES = {1: (0, 0), 2: (20, 1), 3: (21, 2), 4: (0, 3), 6: (0, 3), 7: (20, 4), 8: (20, 4)}


def expected(i, head):
    need(type(i) is int and 0 <= i < len(STEPS), "Unexpected extra sync step")
    observed = dict(status="idle", visible=True, attempts=0, pending=False,
                    reads=0 if i == 0 else 1 if i <= 5 else 2, checks=int(i >= 9))
    if i in PAGES:
        page, jumps = PAGES[i]
        rows = [["Assets/Lighting.txt", "—", "Modified"], ["Assets/Storyboard.txt", "Added", "—"]]
        rows.extend([f"Assets/Z{n:03}.txt", "—", "Deleted" if n == 100 else "Modified"] for n in range(105))
        observed.update(status="review", branch="art/harbour", sha=head, paired=False,
                        count=len(rows), page=page, riskCount=1, jumps=jumps, rows=rows[page*5:page*5+5])
    if i >= 9:
        observed.update(status="blocked", warning=CHANGED)
    return dict(step=STEPS[i], mainFocus=True, source="simulation", online=False, observed=observed)


def verify(i, before, row, head):
    need(type(before) is int and before == (11 if i == 11 else 2), "Wrong section")
    need(json.dumps(row, sort_keys=True) == json.dumps(expected(i, head), sort_keys=True),
         "Wrong page, file, risk, review or action count")


class Pages(ScopeMove):
    def observe(self, before, row, capture=None):
        i = self.step
        verify(i, before, row, self.sha)
        branch = TWIN if i in (8, 9) else ORIGINAL
        self.guard(branch)
        if i in (7, 9):
            if i == 7 and capture:
                capture()
            self.guard(branch)
            target = TWIN if i == 7 else ORIGINAL
            need(self.git("rev-parse", target).decode().strip() == self.sha, "Changed branch target")
            self.git("symbolic-ref", "HEAD", target)
            self.guard(target)
        self.step += 1

    def verify(self):
        need(self.step == len(STEPS), "Missing Sync page step")
        self.guard(ORIGINAL)
        need(self.git("rev-parse", TWIN).decode().strip() == self.sha, "Changed twin")
