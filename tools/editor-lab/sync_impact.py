"""A single same-commit branch transition in a newly created offline Git lab."""
import json
import re
from review_inputs import need

ORIGINAL = "refs/heads/art/harbour"
TWIN = "refs/heads/art/other"
SEQUENCE = ("review", "cancel", "review", "move", "confirm", "blocked", "restored", "return")
CHANGED = "The folder, pairing, branch, Git status or session changed. Review the latest state before syncing."


def verify_sample(i, before, row, sha):
    need(type(i) is int and 0 <= i < len(SEQUENCE) and re.fullmatch("[0-9a-f]{40}", sha),
         "Invalid branch impact observation")
    step = SEQUENCE[i]
    need(type(before) is int and before == (11 if step == "return" else 2),
         "Review appeared in another section")
    expected = dict(status="idle", visible=True, attempts=0, pending=False,
                    reads=(0, 1, 1, 2, 2, 2, 2, 2)[i], checks=int(i >= 5))
    if i in (1, 3, 4):
        expected.update(status="review", branch="art/harbour", sha=sha, paired=False, count=2,
                        rows=[["Assets/Lighting.txt", "—", "Modified"],
                              ["Assets/Storyboard.txt", "Added", "—"]])
    if i >= 5:
        expected.update(status="blocked", warning=CHANGED)
    wanted = dict(step=step, mainFocus=True, source="simulation", online=False, observed=expected)
    need(json.dumps(row, sort_keys=True) == json.dumps(wanted, sort_keys=True),
         f"Unexpected sync impact before {step}")


class ScopeMove:
    """Only the helper moves HEAD. Never change the index or working files."""
    def __init__(self, root, git, ticket):
        self.root = root
        self.git = git
        self.ticket = ticket
        self.identity = (root.stat().st_ino, (root / ".git").stat().st_ino)
        self.sha = git("rev-parse", "HEAD").decode().strip()
        self.step = 0
        self.guard(ORIGINAL)
        info = root / ".git/info"
        info.mkdir(exist_ok=True)
        need(info.is_dir() and not info.is_symlink(), "Missing private Git info folder")
        with (info / "exclude").open("xb") as output:
            output.write(b"/.mags-disposable\n")
        git("update-ref", TWIN, self.sha, "0" * 40)
        self.guard(ORIGINAL)

    def guard(self, expected):
        root = self.root
        repo = root / ".git"
        marker = repo / "mags-sync-fixture"
        need(root.resolve() == root and repo.is_dir() and not repo.is_symlink() and
             (root.stat().st_ino, repo.stat().st_ino) == self.identity and
             (root / ".mags-disposable").is_file() and not (root / "ProjectSettings").exists()
             and marker.is_file() and not marker.is_symlink() and marker.read_text() == self.ticket,
             "Changed offline sync fixture")
        need(re.fullmatch("[0-9a-f]{40}", self.sha) and self.git("remote") == b""
             and self.git("rev-parse", "HEAD").decode().strip() == self.sha
             and self.git("symbolic-ref", "HEAD").decode().strip() == expected,
             "Changed lab checkout or revision")

    def observe(self, before, row, capture=None):
        verify_sample(self.step, before, row, self.sha)
        expected = TWIN if self.step in (4, 5) else ORIGINAL
        self.guard(expected)
        if self.step in (3, 5):
            if self.step == 3 and capture:
                capture()
            target = TWIN if self.step == 3 else ORIGINAL
            self.guard(expected)
            need(self.git("rev-parse", target).decode().strip() == self.sha, "Changed branch target")
            self.git("symbolic-ref", "HEAD", target)
            self.guard(target)
        self.step += 1

    def verify(self):
        need(self.step == len(SEQUENCE), "Missing sync impact input")
        self.guard(ORIGINAL)
        need(self.git("rev-parse", TWIN).decode().strip() == self.sha, "Twin no longer matches")
