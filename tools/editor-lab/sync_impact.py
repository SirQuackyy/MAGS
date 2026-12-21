"""One same-commit branch change or same-status content change in a new offline Git lab."""
import json
import os
import stat
import re
from review_inputs import need

ORIGINAL = "refs/heads/art/harbour"
TWIN = "refs/heads/art/other"
SEQUENCE = ("review", "cancel", "review", "move", "confirm", "blocked", "restored", "return")
CHANGED = "The folder, pairing, branch, Git status or session changed. Review the latest state before syncing."


def verify_sample(i, before, row, sha, *, content=False):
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
    if content:
        wanted["drift"] = "working-bytes"
    need(json.dumps(row, sort_keys=True) == json.dumps(wanted, sort_keys=True),
         f"Unexpected sync impact before {step}")


class ScopeMove:
    """One opt-in change. No adapter, remote, index update or real project."""
    def __init__(self, root, git, ticket, *, content=False):
        self.content = content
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
        if content:
            self.change = WorkingChange(root, git)
        else:
            git("update-ref", TWIN, self.sha, "0" * 40)
        self.guard(ORIGINAL)

    def guard(self, expected):
        root = self.root
        repo = root / ".git"
        marker = repo / "mags-sync-fixture"
        need(re.fullmatch("[a-f0-9]{32}", self.ticket) and
             root.resolve() == root and repo.is_dir() and not repo.is_symlink() and
             (root.stat().st_ino, repo.stat().st_ino) == self.identity and
             (root / ".mags-disposable").is_file() and not (root / ".mags-disposable").is_symlink()
             and not (root / "ProjectSettings").exists()
             and marker.is_file() and not marker.is_symlink() and marker.read_text() == self.ticket,
             "Changed offline sync fixture")
        need(re.fullmatch("[0-9a-f]{40}", self.sha) and self.git("remote") == b""
             and self.git("rev-parse", "HEAD").decode().strip() == self.sha
             and self.git("symbolic-ref", "HEAD").decode().strip() == expected,
             "Changed lab checkout or revision")

    def observe(self, before, row, capture=None):
        verify_sample(self.step, before, row, self.sha, content=self.content)
        if self.content:
            self.guard(ORIGINAL)
            if self.step == 3 and capture:
                capture()
                self.guard(ORIGINAL)
            self.change.observe(self.step)
            if self.step in (3, 5):
                self.guard(ORIGINAL)
            self.step += 1
            return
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
        if self.content:
            self.change.observe(self.step)
        else:
            need(self.git("rev-parse", TWIN).decode().strip() == self.sha, "Twin no longer matches")


class WorkingChange:
    """Change only the already modified, private 8-byte file, once each way."""
    original = b"evening\n"
    other = b"morning\n"

    def __init__(self, root, git):
        need(os.name == "posix", "The file identity check requires POSIX file descriptors")
        self.root, self.git = root, git
        self.index = (root / ".git/index").read_bytes()
        self.head = (root / ".git" / ORIGINAL).read_bytes()
        self.folder = self.identity((root / "Assets").lstat(), folder=True)
        self.file = self.identity((root / "Assets/Lighting.txt").lstat())
        self.observe(0)

    @staticmethod
    def identity(item, folder=False):
        need(stat.S_ISDIR(item.st_mode) if folder else
             stat.S_ISREG(item.st_mode) and item.st_nlink == 1 and item.st_size == 8,
             "Changed type, length or link count of private lighting fixture")
        return item.st_dev, item.st_ino, item.st_mode

    def fixed(self):
        need((self.root / ".git/HEAD").read_bytes() == b"ref: refs/heads/art/harbour\n"
             and (self.root / ".git" / ORIGINAL).read_bytes() == self.head
             and (self.root / ".git/index").read_bytes() == self.index
             and self.git("status", "--porcelain", "--untracked-files=all").splitlines() ==
             [b" M Assets/Lighting.txt", b"A  Assets/Storyboard.txt"],
             "Git scope changed during the same-status file probe")

    def observe(self, step):
        self.fixed()
        expected = self.other if step in (4, 5) else self.original
        directory = os.open(self.root / "Assets", os.O_DIRECTORY | os.O_NOFOLLOW | os.O_RDONLY)
        try:
            need(self.identity(os.fstat(directory), folder=True) == self.folder,
                 "Changed private Assets directory")
            mode = os.O_RDWR if step in (3, 5) else os.O_RDONLY
            fd = os.open("Lighting.txt", mode | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=directory)
            try:
                need(self.identity(os.fstat(fd)) == self.file and os.pread(fd, 9, 0) == expected,
                     "Replaced or edited lighting fixture")
                if step in (3, 5):
                    updated = self.other if step == 3 else self.original
                    need(os.pwrite(fd, updated, 0) == len(updated), "Incomplete fixture change")
                    os.fsync(fd)
                    need(os.pread(fd, 9, 0) == updated and self.identity(os.fstat(fd)) == self.file,
                         "Unverified working bytes")
            finally:
                os.close(fd)
        finally:
            os.close(directory)
        if step in (3, 5):
            self.fixed()
