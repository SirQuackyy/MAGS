"""Check Workspace comparison, recovery or explicit staging on a disposable offline Git index."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import stat
import subprocess
import sys
import time

from workspace_browser import require


def color_sample(pixel):
    import struct
    import zlib

    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", 32, 24, 8, 2, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress((b"\0" + bytes(pixel) * 32) * 24))
            + chunk(b"IEND", b""))


NEW_BASE = b"Updated common ancestor"
NEW_INCOMING = b"Updated incoming document"
MERGED = b"Notes from the local branch\nNotes from the incoming branch\nJoint lighting decision\n"


DAMAGED = b"Tampered private result"
ARCHIVE_ACTIONS = ("recovery-history down down down hold-damage recovery-recheck up up up "
                   "down down down escape finish").split()


def damage_archived_result(root, log, merged_id):
    # This path is only reachable in a freshly created, disconnected, marked
    # --archive lab. Never follow a link or select a filename from the receipt.
    require(all((root / flag).is_file() for flag in (
        ".mags-disposable", ".git/mags-conflict-fixture", ".git/mags-archive-fixture"))
        and not (root / "ProjectSettings").exists() and not (root / ".git").is_symlink(),
        "Not the disposable recovery lab")
    folders = list((root / ".git").glob("mags-recovery-*"))
    require(len(folders) == 1 and not folders[0].is_symlink() and folders[0].is_dir()
            and folders[0].stat().st_mode & 0o777 == 0o700, "Expected one private recovery folder")
    folder = folders[0]
    raw = (folder / "manifest.json").read_bytes()
    journal = json.loads((folder / "resolution.json").read_bytes())
    digest = hashlib.sha256(MERGED).hexdigest()
    require(journal["version"] == 2 and journal["work"] == digest and journal["blob"] == merged_id
            and journal["folder"] == folder.name and journal["manifest"] == hashlib.sha256(raw).hexdigest()
            and journal["candidate"] == hashlib.sha256((root / ".git/index").read_bytes()).hexdigest(),
            "Unverified archived result")
    rows = [json.loads(s.removeprefix("MAGS_CONFLICT ")) for s in log.read_text().splitlines()
            if s.startswith("MAGS_CONFLICT ")]
    require(len(rows) == 16 and rows[-1]["step"] == "hold-damage"
            and rows[-1]["archive"] == [4, 3, 0, 0]
            and rows[-1]["savedPreview"] == ["merged", merged_id, digest],
            "No verified fourth preview before damage")
    path = folder / "reviewed-merge.txt"
    with os.fdopen(os.open(path, os.O_RDWR | os.O_NOFOLLOW), "r+b") as stream:
        info = os.fstat(stream.fileno())
        require(stat.S_ISREG(info.st_mode) and info.st_nlink == 1 and info.st_mode & 0o777 == 0o600
                and info.st_size == len(MERGED) and stream.read() == MERGED,
                "Missing, linked or altered result file")
        stream.seek(0)
        stream.write(DAMAGED)
        stream.truncate()
        stream.flush()
        os.fsync(stream.fileno())
    (root / ".git/mags-copy-damaged").touch(exist_ok=False)


def run(desktop, out, recovery=None, paired=False, resolve=None, archive=False, pending=False):
    require(not pending or (not archive and resolve in ("ours", "theirs", "merge")),
            "Use --pending with a single supported stage and a fresh lab")
    require(not archive or resolve == "merge", "Use --archive only with --resolve merge")
    desktop = desktop.resolve(strict=True)
    out = out.resolve()
    require(sys.platform == "darwin", "Use a development Mac desktop")
    out.mkdir(mode=0o700)
    root = out / "Conflict Lab"
    root.mkdir()
    home = out / "home"
    home.mkdir()
    env = dict(PATH="/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin",
               HOME=str(home), LANG="en_US.UTF-8", XDG_CONFIG_HOME=str(home),
               GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull, GIT_OPTIONAL_LOCKS="0",
               GIT_CONFIG_COUNT="1", GIT_CONFIG_KEY_0="core.hooksPath", GIT_CONFIG_VALUE_0=os.devnull,
               GIT_AUTHOR_NAME="Lab", GIT_AUTHOR_EMAIL="lab@example.invalid",
               GIT_COMMITTER_NAME="Lab", GIT_COMMITTER_EMAIL="lab@example.invalid",
               GIT_TERMINAL_PROMPT="0", GIT_ALLOW_PROTOCOL="", MAGS_EDITOR="1",
               MAGS_EDITOR_LAB=str(root), MAGS_DISABLE_STREAM="1",
               MAGS_CHECK_INPUT="conflict-review", MAGS_CHECK_DRAW="1")

    def git(*args, data=None):
        return subprocess.run(["git", *args], cwd=root, env=env, input=data, check=True,
                              stdout=subprocess.PIPE, timeout=15).stdout

    git("init", "--template=", "-b", "scene/lighting", "-q")
    (root / ".mags-disposable").touch()
    (root / ".git/mags-conflict-fixture").touch()
    note = root / "Artist.txt"
    note.write_bytes(b"before")
    git("add", "--", "Artist.txt")
    git("commit", "-qm", "Base")
    note.write_bytes(b"unrelated staging")
    git("add", "--", "Artist.txt")
    note.write_bytes(b"unrelated working edit")
    assets = root / "Assets"
    assets.mkdir()
    (assets / "A-Sky.txt").write_bytes(b"worktree decoy")
    (assets / "B-Map.bin").write_bytes(b"unrelated replacement")

    # These blobs and stage assignments exist only in the synthetic index.
    # No Unity YAML, game checkout or import is needed.
    base = [f"Sky layer {i}" for i in range(16)]
    ours = base.copy()
    ours[13] = "Heavy mist"
    ours.insert(1, "Soft shadows")
    theirs = base.copy()
    del theirs[6]
    stages = {
        "Assets/A-Sky.txt": tuple("\n".join(v).encode() for v in [base, ours, theirs]),
        "Assets/B-Map.bin": (b"\0wood", b"\0stone", b"\0copper"),
        "Assets/B-Map.bin.meta": (b"Original import", b"A different import", b"Original import"),
        "Assets/C-Archive.bin": (b"\0old", None, b"\0updated"),
        "Assets/D-New.txt": (None, b"new entry", b"incoming entry"),
    }
    if paired:
        env["MAGS_CONFLICT_PAIR"] = "1"
    if paired or recovery == "both":
        stages["Assets/B-Map.bin"] = tuple(color_sample(rgb) for rgb in
                                          [(80, 88, 160), (240, 166, 36), (67, 187, 140)])
    document = root / "A-Notes.txt"
    if resolve:
        env["MAGS_CONFLICT_RESOLVE"] = resolve
        (root / ".git/mags-resolve-fixture").touch()
        if archive:
            env["MAGS_CONFLICT_MERGED_ARCHIVE"] = "1"
            (root / ".git/mags-archive-fixture").touch(exist_ok=False)
        stages.pop("Assets/A-Sky.txt")
        stages = {document.name: (b"Prior guidance", b"Notes from the local branch",
                                  b"Notes from the incoming branch"), **stages}
        document.write_bytes(MERGED if resolve == "merge" else stages[document.name][2 if resolve == "theirs" else 1])
    records = []
    for path, versions in stages.items():
        for i, blob in enumerate(versions, 1):
            if blob is not None:
                oid = git("hash-object", "-w", "--stdin", data=blob).strip().decode()
                records.append(f"100644 {oid} {i}\t{path}\n")
    git("update-index", "--index-info", data="".join(records).encode())
    require(len(git("ls-files", "-u").splitlines()) == 13, "Expected five conflicts")

    def snapshot():
        return (git("rev-parse", "HEAD"), git("ls-files", "-s"), git("status", "--porcelain"),
                {p.relative_to(root): hashlib.sha256(p.read_bytes()).hexdigest()
                 for p in [root / ".git/index", note, document, *assets.rglob("*")] if p.is_file()})

    merged_id = None
    if resolve == "merge":
        # Calculate the expected object without creating it.
        merged_id = git("hash-object", "--stdin", data=MERGED).strip().decode()
        require(git("cat-file", "--batch-check", data=f"{merged_id}\n".encode())
                == f"{merged_id} missing\n".encode(), "Expected a new result blob")
    before = snapshot()
    log = out / "input.log"
    if recovery:
        env["MAGS_CHECK_INPUT"] = "conflict-recovery"
        if recovery == "stale":
            env["MAGS_CONFLICT_STALE"] = "1"
        if recovery == "history":
            env["MAGS_CONFLICT_HISTORY"] = "1"
        if recovery == "both":
            env["MAGS_CONFLICT_BOTH"] = "1"
    with log.open("xb") as stream:
        with subprocess.Popen([desktop], cwd=out, env=env, stdout=stream, stderr=subprocess.STDOUT) as app:
            try:
                if resolve:
                    deadline = time.monotonic() + 45
                    while '"step":"hold-stage"' not in log.read_text():
                        require(app.poll() is None and time.monotonic() < deadline,
                                "Document review was not reached")
                        time.sleep(0.05)
                    require(before == snapshot() and not list((root / ".git").glob("mags-recovery-*")),
                            "Review or Cancel changed Git or saved an unrequested copy")
                    if resolve == "merge":
                        require(git("cat-file", "--batch-check", data=f"{merged_id}\n".encode())
                                == f"{merged_id} missing\n".encode(), "Review published an unapproved blob")
                    if resolve == "stale":
                        require(not document.is_symlink() and document.stat().st_nlink == 1
                                and document.read_bytes() == stages[document.name][1], "Document replaced")
                        document.write_bytes(b"Independent edit during review")
                        before = snapshot()
                    if resolve == "reopen":
                        require(not document.is_symlink() and document.stat().st_nlink == 1
                                and document.read_bytes() == stages[document.name][1], "Document replaced")
                        updates = []
                        for entry, number, body in [("0-before.txt", 2, b"Unrelated earlier row"),
                                                    (document.name, 1, NEW_BASE),
                                                    (document.name, 3, NEW_INCOMING)]:
                            oid = git("hash-object", "-w", "--stdin", data=body).strip().decode()
                            updates.append(f"100644 {oid} {number}\t{entry}\n")
                        git("update-index", "--index-info", data="".join(updates).encode())
                        document.write_bytes(NEW_INCOMING)
                        before = snapshot()
                        require(len(git("ls-files", "-u").splitlines()) == 14,
                                "The new fixture conflict did not shift row order")
                    (root / ".git/mags-stage-reviewed").touch(exist_ok=False)
                    if archive:
                        while '"step":"hold-damage"' not in log.read_text():
                            require(app.poll() is None and time.monotonic() < deadline,
                                    "Archived result was not reached")
                            time.sleep(0.05)
                        staged_snapshot = snapshot()
                        damage_archived_result(root, log, merged_id)
                if recovery == "stale":
                    deadline = time.monotonic() + 45
                    while '"step":"hold-review"' not in log.read_text():
                        require(app.poll() is None and time.monotonic() < deadline, "Review was not reached")
                        time.sleep(0.05)
                    require(before == snapshot(), "Changes before review")
                    oid = git("hash-object", "-w", "--stdin", data=b"External metadata revision").strip().decode()
                    update = f"100644 {oid} 2\tAssets/B-Map.bin.meta\n"
                    git("update-index", "--index-info", data=update.encode())
                    before = snapshot()
                    (root / ".git/mags-index-shifted").touch()
                if recovery == "history":
                    deadline = time.monotonic() + 45
                    while '"step":"hold-damage"' not in log.read_text():
                        require(app.poll() is None and time.monotonic() < deadline, "History was not reached")
                        time.sleep(0.05)
                    copies = list((root / ".git").glob("mags-recovery-*"))
                    require(len(copies) == 1 and not copies[0].is_symlink(), "Expected one real copy")
                    require(snapshot() == before, "Browsing recovery changed the project")
                    folder = copies[0]
                    modified = folder / "asset-base.bin"
                    missing = folder / "metadata-ours.bin"
                    require(all(f.is_file() and not f.is_symlink() and f.stat().st_nlink == 1
                                for f in (modified, missing)), "Expected private regular files")
                    require(modified.read_bytes() == b"\0wood" and missing.read_bytes() == b"A different import",
                            "Unexpected source under test")
                    modified.write_bytes(b"\0fake")
                    missing.unlink()
                    (root / ".git/mags-copy-damaged").touch()
                app.wait(timeout=60)
                require(app.returncode == 0, "Desktop exited with an error")
            finally:
                if app.poll() is None:
                    app.terminate()
                    app.wait(timeout=10)
    after = snapshot()
    if archive:
        require(after == staged_snapshot, "Archived preview or recheck changed Git or working files")
    if not resolve or resolve in ("stale", "reopen"):
        require(after == before, "Comparison changed index, HEAD, artist edits or working files")
    trace = log.read_text()
    require(not any(s in trace for s in ("MAGS_RECEIPT", "Sky layer", "Soft shadows", "worktree decoy",
                                         "Original import", "Artist.txt", "A-Sky.txt", "A-Notes.txt",
                                         "Independent edit during review", "Notes from the", "Prior guidance", "Joint lighting decision",
                                         NEW_BASE.decode(), NEW_INCOMING.decode(), DAMAGED.decode(), "Unrelated earlier row")),
            "Unexpected action or leaked index or working content")
    rows = [json.loads(s.removeprefix("MAGS_CONFLICT ")) for s in trace.splitlines()
            if s.startswith("MAGS_CONFLICT ")]
    folders = list((root / ".git").glob("mags-recovery-*"))
    if resolve:
        require(trace.count("MAGS_GIT_COMPARE ") == (2 if resolve == "reopen" else 1),
                "Unexpected re-comparison or retry")
        if resolve == "merge":
            require(git("cat-file", "blob", merged_id) == MERGED, "Published text differs from reviewed document")
        verify_resolution(resolve, root, folders, rows, stages, before, after, merged_id, archive)
        if pending:
            from workspace_pending import replay
            replay(desktop, out, root, env, folders[0].name)
        return
    if recovery:
        verify_recovery(recovery, root, folders, rows, stages, before)
        return
    require(not folders, "Comparison alone created a recovery copy")
    if paired:
        verify_pair(rows)
        print("PASS exact image and importer pair, six blob digests, both directions and no writes")
        return
    require(len(rows) == 21, "Incomplete native input")
    require([row["offset"] for row in rows[4:10]] == [0, 6, 13, 6, 1, 6],
            "Next, previous or page navigation lost an aligned position")
    require(rows[4]["groups"] == [1, 7, 14] and rows[4]["counts"] == [[1, 0, 1], [0, 1, 0]],
            "Insertions shifted unchanged lines")
    require(all(not rows[i]["receipt"] for i in (3, 10, 14, 15, 17)),
            "Previous file's receipt survived navigation")
    require([(r["index"], r["pair"]) for r in rows[11:14]] == [(1, 2), (2, 1), (1, 2)],
            "Companion hop displayed the wrong asset or metadata")
    require(rows[11]["stages"] == ["binary"] * 3 and rows[13]["stages"] == ["binary"] * 3,
            "Binary evidence unavailable")
    require(rows[12]["stages"] == ["text"] * 3
            and rows[12]["status"] == ["Common base", "Changed", "Unchanged"],
            "Metadata versions were misclassified")
    require(rows[16]["stages"] == ["binary", "absent", "binary"]
            and rows[16]["status"] == ["Common base", "Missing", "Changed"],
            "Missing side was represented as data")
    require(rows[18]["stages"] == ["absent", "text", "text"]
            and rows[18]["status"] == ["Missing", "Added", "Added"],
            "Add/add was treated as an empty base")
    require(rows[19]["tab"] == rows[20]["tab"] == "Home" and trace.count("MAGS_GIT_COMPARE ") == 6,
            "Wrong focus or double comparison")
    print("PASS 21 GPUI observations, 5 conflicts, 13 index stages, unchanged index, HEAD and working files")


def verify_resolution(mode, root, folders, rows, stages, before, after, merged_id=None, archive=False):
    steps = ("ctrl-0 right right ctrl-alt-i resolve-review resolve-cancel resolve-review "
             "hold-stage resolve-confirm finish").split()
    side = "theirs" if mode == "theirs" else "ours"
    phases = ["idle"] * 5 + [side, "idle", side, side, "stale" if mode in ("stale", "reopen") else "idle"]
    if mode == "merge":
        steps = ("ctrl-0 right right ctrl-alt-i resolve-review resolve-merge resolve-cancel "
                 "resolve-review resolve-merge hold-stage resolve-confirm finish").split()
        phases = ["idle"] * 5 + ["different", "merged", "idle", "different", "merged", "merged", "idle"]
        if archive:
            steps[-1:] = ARCHIVE_ACTIONS
            phases.extend(["idle"] * (len(ARCHIVE_ACTIONS) - 1))
        side = "merged text"
        require(merged_id and before[3][Path("A-Notes.txt")] == hashlib.sha256(MERGED).hexdigest(),
                "Missing merge evidence")
    if mode == "reopen":
        steps[-1:] = ["resolve-reopen", "resolve-review", "resolve-cancel", "finish"]
        phases.extend(["idle", "theirs", "idle"])
    require([r["step"] for r in rows] == steps, "Incomplete document review")
    require([r["resolution"] for r in rows] == phases, "Wrong side, missed cancel or stale check")
    require(all(r["tab"] == "Workspace" and r["view"] == 2 and r["index"] == (1 if mode == "reopen" and i >= 10 else 0)
            for i, r in enumerate(rows) if i >= 3), "Wrong conflict selected")
    require(all(r["recovery"][0] == "idle" and (archive or r["archive"] is None) for r in rows),
            "Unrelated recovery action")
    confirming = steps.index("resolve-confirm")
    require(all(not r["receipt"] for r in rows[:4]) and all(r["receipt"] and r["pair"] is None
            and r["reviewed"] == [3, 0] and r["stages"] == ["text"] * 3 for r in rows[4:confirming + 1]),
            "Wrong review identity or missing comparison")
    require(all(r["staged"] is None for r in (rows[:11] if archive else rows[:-1])) and all(r["conflicts"] == 5 for r in rows[1:confirming + 1]),
            "Receipt or index mutation before confirmation")
    require(not any(os.path.lexists(root / ".git" / name) for name in ("index.lock", "mags-resolve.pending")),
            "Unexpected lock or recovery journal")
    final = rows[-1]
    if mode == "reopen":
        original = stages["A-Notes.txt"]
        latest = [NEW_BASE, original[1], NEW_INCOMING]
        require(after == before and not folders and final["staged"] is None, "Reopen wrote to Git or project")
        for i in range(4, 13):
            expected = original if i < 10 else latest
            r = rows[i]
            require(r["receipt"] and r["conflicts"] == (5 if i < 10 else 6)
                    and r["stages"] == ["text"] * 3 and r["pair"] is None
                    and r["versions"] == [hashlib.sha256(v).hexdigest() for v in expected],
                    "Reopen kept stale data or read the unrelated row")
        print("PASS changed base and new earlier conflict, stale refusal, exact path reopened, fresh review canceled")
        return
    if mode == "stale":
        require(after == before and not folders and final["conflicts"] == 5 and final["staged"] is None
                and final["receipt"], "Changed document was staged or the earlier review was lost")
        print("PASS document changed during review, stale confirmation rejected, worktree and index preserved")
        return

    name = "A-Notes.txt"
    index = Path(".git/index")
    require(before[0] == after[0] and {**after[3], index: before[3][index]} == before[3],
            "Staging changed HEAD or a working file")
    role = 3 if side == "theirs" else 2
    ids = {}
    untouched = []
    for record in before[1].decode().splitlines():
        raw, path = record.split("\t", 1)
        if path == name:
            file_mode, oid, stage = raw.split()
            require(file_mode == "100644" and int(stage) not in ids, "Ambiguous stage")
            ids[int(stage)] = oid
        else:
            untouched.append(record)
    require(set(ids) == {1, 2, 3} and len(set(ids.values())) == 3, "Missing three distinct source stages")
    chosen = ids[role]
    if mode == "merge":
        chosen = merged_id
        require(chosen not in ids.values(), "Merged text matched an original")
        hashes = [hashlib.sha256(v).hexdigest() for v in stages[name]]
        for i, row in enumerate(rows):
            ready = phases[i] == "merged"
            require(row["proposal"] == ([chosen, before[3][Path(name)]] if ready else None)
                    and row["versions"] == (hashes if 4 <= i <= confirming else None),
                    "Proposed result or original hashes changed during manual review")
    expected = sorted([*untouched, f"100644 {chosen} 0\t{name}"])
    require(sorted(after[1].decode().splitlines()) == expected and final["conflicts"] == 4
            and not final["receipt"], "Wrong side installed or an unrelated index entry changed")
    require(len(folders) == 1 and not folders[0].is_symlink() and folders[0].stat().st_mode & 0o777 == 0o700,
            "Missing private document backup")
    folder = folders[0]
    files = {"manifest.sha256", "manifest.json", "before.index", "candidate.index", "resolution.json",
             "asset-base.bin", "asset-ours.bin", "asset-theirs.bin"}
    if mode == "merge":
        files.add("reviewed-merge.txt")
    require({p.name for p in folder.iterdir()} == files and all(
            p.is_file() and not p.is_symlink() and p.stat().st_nlink == 1 and p.stat().st_mode & 0o777 == 0o600
            for p in folder.iterdir()), "Unexpected recovery files or permissions")
    digest = lambda data: hashlib.sha256(data).hexdigest()
    raw = (folder / "manifest.json").read_bytes()
    manifest = json.loads(raw)
    require((folder / "manifest.sha256").read_text() == f"{digest(raw)}  manifest.json\n"
            and manifest["format"] == "mags-git-conflict-v1" and manifest["selected"] == name
            and manifest["indexSha256"] == before[3][index] and manifest["head"] == before[0].decode().strip()
            and manifest["branch"] == "scene/lighting" and len(manifest["versions"]) == 3,
            "Invalid recovery manifest")
    for n, version in enumerate(manifest["versions"], 1):
        label = ("base", "ours", "theirs")[n - 1]
        body = stages[name][n - 1]
        filename = f"asset-{label}.bin"
        require(version["path"] == name and version["file"] == filename and version["stage"] == n
                and version["blob"] == ids[n] and version["sha256"] == digest(body)
                and (folder / filename).read_bytes() == body, "Mismatched saved version")
    require(digest((folder / "before.index").read_bytes()) == before[3][index]
            and digest((folder / "candidate.index").read_bytes()) == after[3][index],
            "Stored index digests differ from Git")
    journal = json.loads((folder / "resolution.json").read_bytes())
    if mode == "merge":
        require((folder / "reviewed-merge.txt").read_bytes() == (DAMAGED if archive else MERGED),
                "Unexpected result bytes or automatic repair")
    require(journal == dict(version=2 if mode == "merge" else 1, branch="scene/lighting", head=manifest["head"], merge=None,
            path=name, folder=folder.name, manifest=digest(raw), blob=chosen, work=before[3][Path(name)],
            original=before[3][index], candidate=after[3][index]), "Wrong resolution journal")
    require(final["staged"] == [chosen, after[3][index], digest(raw)], "Reported staging differs from Git")
    if archive:
        previews = [[label, ids[n], digest(stages[name][n - 1])]
                    for n, label in enumerate(["base", "ours", "theirs"], 1)]
        previews.append(["merged", chosen, digest(MERGED)])
        verify_saved_previews(rows, previews, final["staged"])
        print("PASS 25 GPUI observations, four saved identities, altered result withheld, three originals still verified")
    else:
        print(f"PASS explicit Stage {side.title()}, {len(rows)} GPUI observations, one backed-up index change, no worktree edit")


def verify_saved_previews(rows, previews, receipt):
    selected = [0, 1, 2, 3, 3, 3, 2, 1, 0, 1, 2, 3]
    require(len(rows) == 25 and [r["step"] for r in rows[11:]] == ARCHIVE_ACTIONS,
            "Incomplete archived preview sequence")
    for i, row in enumerate(rows):
        if i >= 11:
            require(row["staged"] == receipt and row["conflicts"] == 4 and not row["receipt"],
                    "Backup verification hid staging, repeated it or revived the conflict")
        if not 12 <= i <= 23:
            require(row["archive"] is None and row["savedPreview"] is None, "Unexpected archive")
            continue
        position = selected[i - 12]
        altered = i >= 17
        proof = None if altered and position == 3 else previews[position]
        require(row["archive"] == [4, position, 0, int(altered)] and row["savedPreview"] == proof,
                "Wrong saved identity, altered result displayed or valid original hidden")


def verify_pair(rows):
    steps = ("ctrl-0 right right down ctrl-alt-i compare-identities compare-identities "
             "compare-pair compare-identities compare-identities compare-pair finish").split()
    require([r["step"] for r in rows] == steps and all(r["tab"] == "Workspace" and r["view"] == 2
            for r in rows[3:]), "Incomplete paired comparison input")
    for i, r in enumerate(rows):
        expected = "text" if 8 <= i <= 10 else "image"
        require(r["expanded"] == (i in (6, 9)), "Details did not open and close on the selected file")
        if i < 5:
            require(not r["receipt"] and r["reviewed"] is None, "Unexpected early comparison")
        else:
            require(r["receipt"] and r["reviewed"] == [3, 3] and r["stages"] == [expected] * 3,
                    "Missing paired blob identity or preview")
            require((r["index"], r["pair"]) == ((2, 1) if expected == "text" else (1, 2)),
                    "Wrong file or companion")
            require(r["recovery"][0] == "idle", "Unexpected recovery operation")


def verify_recovery(mode, root, folders, rows, stages, before):
    status = [r["recovery"][0] for r in rows]
    if mode == "history":
        require(len(rows) == 15 and len(folders) == 1, "History replay or folder count differed")
        require([rows[n]["archive"] for n in (8, 9, 10, 11, 12, 13, 14)] == [
            [6, 0, 0, 0], [6, 1, 0, 0], None, [6, 0, 0, 0], [6, 0, 0, 0], [6, 0, 1, 1], None
        ], "History, keyboard navigation, stale copy warnings or close failed")
        require(all(r["view"] == 2 and r["index"] == 1 and r["receipt"] and r["recovery"][0] == "saved"
                    for r in rows[7:]), "History changed selected conflict or the original receipt")
        require((folders[0] / "asset-base.bin").read_bytes() == b"\0fake"
                and not (folders[0] / "metadata-ours.bin").exists(), "History rewrote a damaged backup")
        print("PASS 15 GPUI observations, saved copy reopened twice, missing and altered files, selection restored")
        return
    if mode == "stale":
        require(len(rows) == 9 and status[6:] == ["review", "review", "stale"],
                "Changed paired metadata was not refused")
        require(not folders, "Stale recovery wrote a directory")
        print("PASS 9 GPUI observations, changed metadata refused, zero recovery output")
        return
    if mode == "both":
        steps = ("ctrl-0 right right down ctrl-alt-i recovery-review recovery-save "
                 "recovery-inspect down down down down recovery-back finish").split()
        require([r["step"] for r in rows] == steps and status == ["idle"] * 6 + ["review"] + ["saved"] * 7,
                "Preserve, inspect both versions or return failed")
        for i, row in enumerate(rows):
            asset = "Assets/B-Map.bin" if i in (8, 9) else "Assets/B-Map.bin.meta" if i in (11, 12) else None
            hashes = [hashlib.sha256(v).hexdigest() for v in stages[asset][1:]] if asset else None
            require(row["preserved"] == hashes
                    and row["archive"] == ([6, i - 7, 0, 0] if 8 <= i <= 12 else None),
                    "Wrong saved pair, tab or digest")
            if i >= 5:
                require(row["tab"] == "Workspace" and row["view"] == 2 and row["index"] == 1
                        and row["receipt"] and row["pair"] == 2 and row["reviewed"] == [3, 3]
                        and row["stages"] == ["image"] * 3 and row["conflicts"] == 5
                        and row["resolution"] == "idle" and row["staged"] is None,
                        "Inspect changed the original conflict, selection or comparison")
    else:
        require(len(rows) == 13 and status[5:] == [
            "idle", "review", "idle", "review", "saved", "rechecked", "idle", "idle"
        ], "Review, Cancel, Save, Verify again or navigation failed")
    require(len(folders) == 1 and not folders[0].is_symlink(), "Expected one private copy")
    folder = folders[0]
    require(folder.stat().st_mode & 0o777 == 0o700, "Directory is not private")
    require(all(p.is_file() and not p.is_symlink() and p.stat().st_mode & 0o777 == 0o600
                for p in folder.iterdir()), "Unexpected file type or permissions")
    raw = (folder / "manifest.json").read_bytes()
    digest = hashlib.sha256(raw).hexdigest()
    require((folder / "manifest.sha256").read_text() == f"{digest}  manifest.json\n",
            "Invalid manifest proof")
    verified = range(7, 14) if mode == "both" else [9, 10]
    require(all(rows[n]["recovery"][1:] == [6, digest] for n in verified),
            "Receipt does not match the generated manifest")
    doc = json.loads(raw)
    require(doc["format"] == "mags-git-conflict-v1" and doc["selected"] == "Assets/B-Map.bin"
            and doc["head"] == before[0].decode().strip() and doc["branch"] == "scene/lighting"
            and doc["indexSha256"] == before[3][Path(".git/index")], "Wrong recovery source")
    expected = {(path, n): body for path in ("Assets/B-Map.bin", "Assets/B-Map.bin.meta")
                for n, body in enumerate(stages[path], 1)}
    require(len(doc["versions"]) == 6 and len(list(folder.iterdir())) == 8, "Missing recovery versions")
    for record in doc["versions"]:
        payload = expected.pop((record["path"], record["stage"]))
        category = "metadata" if record["path"].endswith(".meta") else "asset"
        role = ["indexed", "base", "ours", "theirs"][record["stage"]]
        name = f"{category}-{role}.bin"
        require(record["file"] == name and record["role"] == role and record["mode"] == 0o100644,
                "Wrong recovery classification")
        require((folder / name).read_bytes() == payload and record["bytes"] == len(payload)
                and record["sha256"] == hashlib.sha256(payload).hexdigest(),
                "Wrong copied contents")
        require(f'{record["blob"]} {record["stage"]}\t{record["path"]}\n'.encode() in before[1],
                "Wrong Git object")
    require(not expected, "Incomplete copy")
    if mode == "both":
        print("PASS 14 GPUI observations, saved image and importer pairs inspected in place, no resolution")
    else:
        print("PASS 13 GPUI observations, one verified six-version export, 0700/0600, unchanged HEAD and index")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("desktop", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("--recovery", choices=["save", "stale", "history", "both"], help="Check an explicit recovery copy")
    parser.add_argument("--pair", action="store_true", help="Inspect paired PNG and metadata in both directions")
    parser.add_argument("--resolve", choices=["ours", "theirs", "stale", "reopen", "merge"],
                        help="Review, cancel, recheck and explicitly stage one matching text document")
    parser.add_argument("--archive", action="store_true", help="After --resolve merge, inspect and damage the saved result")
    parser.add_argument("--pending", action="store_true",
                        help="Inspect installed, prepared and invalid journal fixtures from a new reviewed stage")
    args = parser.parse_args()
    if args.pending and (args.archive or args.resolve not in ("ours", "theirs", "merge")):
        parser.error("--pending requires --resolve ours, theirs or merge without --archive")
    if args.archive and args.resolve != "merge":
        parser.error("--archive requires --resolve merge")
    if sum(map(bool, [args.pair, args.recovery, args.resolve])) > 1:
        parser.error("Each scenario needs a fresh output folder")
    run(args.desktop, args.out, args.recovery, args.pair, args.resolve, args.archive, args.pending)
