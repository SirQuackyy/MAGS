"""Prove a stale named-layout action refuses an external backup-only change.

Only the fresh, private, marker-checked output of layout_library.py --stale-backup
is eligible. The external writer adds one JSON whitespace byte in place after
an authenticated GPUI form observation. It never attempts a second write.
"""
from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass
import json
import os
import stat
import subprocess
import time

from layout_recovery import check, backup

STEPS = ["ctrl-k", "layouts", "enter", "draft", "wait-backup", "enter", "escape", "finish"]
NAMES = [("Lighting", "Studio"), ("Movement", "Playtest")]
DENIAL = "Cannot save. Reopen Layouts to check for changes."


@dataclass(frozen=True)
class Copy:
    data: bytes
    identity: tuple


def identity(st):
    check(stat.S_ISREG(st.st_mode) and st.st_nlink == 1 and st.st_size <= 400_000,
          "Expected private small regular file")
    return st.st_dev, st.st_ino, st.st_ctime_ns, st.st_size


def regular(path):
    check(path.resolve(strict=True) == path, "Linked path")
    token = identity(path.lstat())
    raw = path.read_bytes()
    check(identity(path.lstat()) == token, "Changed during read")
    return Copy(raw, token)


def original(lab, named):
    check(lab.name == "Project" and lab.resolve(strict=True) == lab and
          named == lab / "Library/Preferences/gamedev-studio/editor-named-layouts.json"
          and regular(lab / ".mags-disposable").data == b"" and not os.path.lexists(lab / "ProjectSettings")
          and (lab / "Assets").resolve(strict=True) == lab / "Assets"
          and not any((lab / "Assets").iterdir()), "Unmarked or unexpected project")
    primary = regular(named)
    side = regular(named.with_suffix(".json.bak"))
    raw, previous = backup(named)
    current = json.loads(primary.data)
    check(current["version"] == previous["version"] == 1 and side.data == raw
          and [(r["name"], r["mode"]) for r in current["rows"]] == NAMES
          and current["rows"][:1] == previous["rows"], "Unexpected backup generation")
    return primary, side


def append_once(lab, named, before):
    check(original(lab, named) == before, "Layout changed before external edit")
    side = named.with_suffix(".json.bak")
    check(hasattr(os, "O_NOFOLLOW"), "No link-safe external writer")
    fd = os.open(side, os.O_RDWR | os.O_APPEND | os.O_NOFOLLOW)
    try:
        check(identity(os.fstat(fd)) == before[1].identity and
              os.pread(fd, len(before[1].data) + 1, 0) == before[1].data, "Wrong opened backup")
        check(os.write(fd, b"\n") == 1, "Incomplete external edit")
        os.fsync(fd)
    finally:
        os.close(fd)
    latest = original(lab, named)
    check(latest[0] == before[0] and latest[1].identity[:2] == before[1].identity[:2]
          and latest[1].data == before[1].data + b"\n", "Wrong backup-only change")
    return latest


def review(rows, complete=True):
    check([r["step"] for r in rows] == (STEPS if complete else STEPS[:5])
          and all(r["mode"] == "Playtest" and not r["unsaved"] and not r["namedRecovery"]
                  and not r["presetsRecovery"] for r in rows), "Missing stale-backup evidence")
    check(rows[3]["name"] == "" and all(
          r["panel"] is True and r["n"] == 2 and r["renaming"] is None and r["remove"] is None
          and (i == 3 or r["name"] == "Panorama") and r["error"] == (DENIAL if i == 6 else None)
          for i, r in enumerate(rows[3:7], 3)), "Saved over a changed backup or lost the draft")
    if complete:
        check(rows[-1]["panel"] is False, "Cancel did not close the original form")


def external_writer(log, lab, named, before, checked_rows):
    deadline = time.monotonic() + 18
    while time.monotonic() < deadline:
        # The app is actively appending to this private file.
        check(log.resolve(strict=True) == log, "Unexpected log identity")
        identity(log.lstat())
        data = log.read_bytes()
        if b"MAGS_LAYOUT_GUARD " in data:
            break
        if b'"wait-backup"' in data and data.endswith(b"\n"):
            review(checked_rows("stale-backup", data.decode()), complete=False)
            return append_once(lab, named, before)
        time.sleep(.05)
    raise ValueError("Missing focused layout editor, backup left untouched")


def verify(binary, out, lab, env, named, checked_rows, replay):
    before = original(lab, named)
    log = out / "stale-backup.log"
    with log.open("x") as stream, ThreadPoolExecutor(max_workers=1) as pool:
        change = pool.submit(external_writer, log, lab, named, before, checked_rows)
        subprocess.run([binary], cwd=out, env=dict(env, MAGS_LAYOUT_PHASE="stale-backup"),
                       stdout=stream, stderr=subprocess.STDOUT, timeout=60, check=True)
        after = change.result()
    review(checked_rows("stale-backup", regular(log).data.decode()))
    check(original(lab, named) == after, "Refused save still modified a preference")
    rows, names = replay("after-backup")
    check([r["step"] for r in rows] == ["ctrl-k", "layouts", "enter", "draft", "enter", "finish"]
          and rows[4]["name"] == "Panorama" and rows[4]["n"] == 2 and rows[4]["error"] is None
          and names == NAMES + [("Panorama", "Playtest")], "Freshly reopened layout did not save once")
    raw, previous = backup(named)
    check(json.loads(raw)["json"].encode() == before[0].data
          and json.loads(regular(named).data)["rows"][:2] == previous["rows"],
          "Fresh save lost a previous layout generation")
    print("PASS stale backup refused, draft retained, cancel unchanged, fresh explicit save and backup verified")
