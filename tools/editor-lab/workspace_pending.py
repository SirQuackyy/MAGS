"""Reopen only new, private copies of an already verified --resolve receipt.

The index bytes and journal come from a real GPUI stage. These are simulated
restart boundaries, independent of the core's separate process-exit tests.
No original, live repository, or preexisting output is a destination.
"""
import hashlib
import json
import os
from pathlib import Path
import stat
import subprocess

from workspace_browser import require

CASES = ("prepared", "installed", "unknown")
PERMISSIONS = (".git/mags-stage-reviewed", ".git/mags-resolve-fixture")
MARKERS = (".mags-disposable", ".git/mags-conflict-fixture")
INDEX = ".git/index"
LOCK = ".git/index.lock"
PENDING = ".git/mags-resolve.pending"
TARGET = "A-Notes.txt"
DIGEST = lambda data: hashlib.sha256(data).hexdigest()


def capture(root):
    """Bind bytes and file identity, so even an identical rewrite fails."""
    require(stat.S_ISDIR(root.lstat().st_mode), "Fixture root switched")
    files = {}
    total = 0
    count = 0

    def stop(error):
        raise RuntimeError("Fixture inventory unreadable") from error

    for directory, dirs, names in os.walk(root, onerror=stop, followlinks=False):
        count += len(dirs) + len(names)
        require(count <= 512, "Unexpected number of fixture entries")
        for part in dirs:
            require(stat.S_ISDIR((Path(directory) / part).lstat().st_mode), "Linked fixture folder")
        for name in names:
            path = Path(directory) / name
            relative = path.relative_to(root).as_posix()
            m = path.lstat()
            total += m.st_size
            require(stat.S_ISREG(m.st_mode) and m.st_nlink == 1 and total <= 4 * 1024**2,
                    "Unbounded, shared or linked fixture file")
            with os.fdopen(os.open(path, os.O_RDONLY | os.O_NOFOLLOW), "rb") as stream:
                data = stream.read(m.st_size + 1)
                after = os.fstat(stream.fileno())
            require(len(data) == m.st_size and os.path.samestat(m, after)
                    and m.st_ctime_ns == after.st_ctime_ns, "Fixture changed during inspection")
            files[relative] = (data, (m.st_dev, m.st_ino, m.st_mode, m.st_mtime_ns, m.st_ctime_ns))
    return files


def prepare(source, dest, folder, case):
    require(case in CASES and os.name == "posix", "Unexpected restart mode")
    require(all(source.get(name, (None,))[0] == b"" for name in (*MARKERS, *PERMISSIONS))
            and not any(k in source for k in (LOCK, PENDING, ".git/mags-pending-fixture"))
            and not any(k.startswith("ProjectSettings/") for k in source),
            "Expected an already checked disposable conflict lab")
    require(folder.startswith("mags-recovery-") and len(folder) == len("mags-recovery-") + 16
            and folder[-16:].isascii() and folder[-16:].isalnum(), "Invalid receipt folder")
    f = ".git/" + folder + "/"
    raw = source[f + "resolution.json"][0]
    journal = json.loads(raw)
    candidate = source[f + "candidate.index"][0]
    original = source[f + "before.index"][0]
    manifest = source[f + "manifest.json"][0]
    require(journal["folder"] == folder and journal["path"] == TARGET
            and journal["version"] in (1, 2) and journal["merge"] is None
            and journal["branch"] == "scene/lighting" and journal["manifest"] == DIGEST(manifest)
            and source[".git/HEAD"][0] == b"ref: refs/heads/scene/lighting\n"
            and source[".git/refs/heads/scene/lighting"][0] == (journal["head"] + "\n").encode()
            and DIGEST(source[TARGET][0]) == journal["work"]
            and candidate == source[INDEX][0] and candidate != original
            and DIGEST(candidate) == journal["candidate"] and DIGEST(original) == journal["original"],
            "Resolution changed after verification")
    versions = [[item["role"], item["blob"], item["sha256"]] for item in json.loads(manifest)["versions"]]
    if journal["version"] == 2:
        require(source[TARGET][0] == source[f + "reviewed-merge.txt"][0], "Changed reviewed text")
        versions.append(["merged", journal["blob"], journal["work"]])
    require([p[0] for p in versions[:3]] == ["base", "ours", "theirs"]
            and sum(p[1:] == [journal["blob"], journal["work"]] for p in versions[1:]) == 1,
            "Ambiguous reviewed version")
    # Create only new files, including a journal, without carrying permission
    # to run any mutation or altering the source checkout's actual index.
    payloads = {k: v[0] for k, v in source.items() if k not in PERMISSIONS}
    payloads[".git/mags-pending-fixture"] = b""
    payloads[PENDING] = raw
    if case != "installed":
        payloads[INDEX] = original
        payloads[LOCK] = candidate if case == "prepared" else b"foreign index lock"
    require(all(not Path(k).is_absolute() and ".." not in Path(k).parts for k in payloads),
            "Unsafe fixture name")
    dest.mkdir(mode=0o700)
    for name, data in payloads.items():
        path = dest / name
        path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
        with os.fdopen(os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600), "wb") as f:
            f.write(data)
    require({k: v[0] for k, v in capture(dest).items()} == payloads, "Incomplete restart copy")
    return journal, versions


def verify(case, trace, journal, versions):
    require(case in CASES, "Unsupported restart state")
    require(not any(word in trace for word in (
        "MAGS_RECEIPT", "MAGS_GIT_COMPARE", "MAGS_CHECK_FAILED", "panicked at", "resolve-confirm",
        TARGET, "Artist.txt", "A-Sky.txt", "Soft shadows", "Sky layer", "worktree decoy",
        "Prior guidance", "Notes from the", "Joint lighting decision", "foreign index lock",
        journal["folder"])), "Unsafe restart action or fixture contents in log")
    rows = [json.loads(s.removeprefix("MAGS_CONFLICT ")) for s in trace.splitlines()
            if s.startswith("MAGS_CONFLICT ")]
    known = case != "unknown"
    sequence = ("ctrl-0 inspect-interrupted-copy up down recovery-back finish"
                if known else "ctrl-0 right finish")
    require([r["step"] for r in rows] == sequence.split(), "Incomplete read-only restart replay")
    pos, = [i for i, v in enumerate(versions) if i and v[1:] == [journal["blob"], journal["work"]]]
    evidence = {k: journal[k] for k in ("head", "blob", "manifest", "original", "candidate", "work")}
    evidence["lock"] = case == "prepared"
    for i, row in enumerate(rows):
        require(not row["receipt"] and row["stages"] is None and row["staged"] is None
                and row["proposal"] is None and row["resolution"] == "idle"
                and row["recovery"][0] == "idle", "Unexpected write or repeated review")
        active = known and 2 <= i <= 4
        selected = pos - (i == 3)
        require(row["archive"] == ([len(versions), selected, 0, 0] if active else None)
                and row["savedPreview"] == (versions[selected] if active else None),
                "Wrong recovery version or omitted Inspector result")
        if not i:
            require(row["interruption"] is None, "Receipt logged before Workspace")
            continue
        require(row["tab"] == "Workspace" and row["conflicts"] == (4 if case == "installed" else 5)
                and row["view"] == int(not known and i == 2), "Unexpected repository state")
        proof = row["interruption"]
        require(proof["state"] == case and proof["evidence"] == (evidence if known else None),
                "Wrong publication status or unverified evidence")
        if not active:
            require(proof["linked"] is known and proof["withheld"] is (not known),
                    "Missing protected control or unsafe link after journal mismatch")
    return len(rows)


def replay(desktop, out, root, env, folder):
    require(root == out / "Conflict Lab" and env.get("MAGS_EDITOR_LAB") == str(root)
            and env.get("MAGS_CONFLICT_RESOLVE") in ("ours", "theirs", "merge")
            and env.get("MAGS_CHECK_INPUT") == "conflict-review"
            and env.get("MAGS_DISABLE_STREAM") == "1", "Expected a verified local lab")
    source = capture(root)
    for case in CASES:
        branch = out / ("restart-" + case)
        branch.mkdir(mode=0o700)
        home = branch / "home"
        home.mkdir(mode=0o700)
        dest = branch / "Conflict Lab"
        journal, versions = prepare(source, dest, folder, case)
        isolated = {k: v for k, v in env.items() if not k.startswith("MAGS_CONFLICT_")}
        isolated.update(HOME=str(home), XDG_CONFIG_HOME=str(home),
                        MAGS_EDITOR_LAB=str(dest), MAGS_CONFLICT_PENDING=case)
        before = capture(dest)
        log = branch / "input.log"
        with log.open("xb") as stream:
            result = subprocess.run([desktop], cwd=branch, env=isolated, stdout=stream,
                                    stderr=subprocess.STDOUT, timeout=45)
        require(result.returncode == 0, "Desktop failed while inspecting interrupted result")
        require(capture(root) == source and capture(dest) == before, "Files changed during read-only restart")
        n = verify(case, log.read_text(), journal, versions)
        print(f"PASS simulated restart {case}, {n} GPUI observations, index and journal untouched")
