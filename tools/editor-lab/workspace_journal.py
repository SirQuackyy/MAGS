"""Native offline Workspace receipt replay against two new same-name Studios.

Seven synthetic rows are inserted in each fresh local DB by the disconnected
debug driver. It changes one fixture row conditionally to simulate the arrival
of an acknowledgement. No service, submission, provider or Unity is involved.
The optional hold is after Alpha's acknowledgement, for a local screen capture.
"""
import argparse
from contextlib import closing
import hashlib
import json
import mmap
import os
from pathlib import Path
import sqlite3
import subprocess
import sys

from thread_switch import (PROJECTS, TABLES, exact, expected_history, expected_stream,
                           file, fingerprint, fixture, need, payload, unique)

PREFIX = "desktop-submit-v1:"
STATES = [
    ("pending", "Alpha", 0, 1, 0),
    "MAGS_THREAD_CLICK thread-journal-next",
    ("last", "Alpha", 6, 1, 0),
    "MAGS_THREAD_CLICK thread-journal-prev",
    ("first", "Alpha", 0, 1, 0),
    "MAGS_THREAD_CLICK thread-journal-reload",
    ("acknowledged", "Alpha", 0, 0, 1),
    ("other-project", "Beta", 0, 2, 2),
    ("foreign-refused", "Beta", 0, 2, 2),
    "MAGS_THREAD_CLICK thread-journal-reload",
    ("still-pending", "Beta", 0, 2, 3),
    ("return", "Alpha", 0, 0, 4),
    "MAGS_THREAD_DONE",
]


def verify(log):
    for marker in ("pending-journal-", "cloud-00000000-", PREFIX, "panicked at",
                   "MAGS_RECEIPT", "MAGS_THREAD_BLOCKED", "MAGS_THREAD_FAILED",
                   "MAGS_CHECK_FAILED", "MAGS_SWITCH", "MAGS_PROJECTS", "MAGS_SLOT",
                   "MAGS_DRAFT_FOCUS", "MAGS_SYNC", "MAGS_JOB", "MAGS_CLOUD"):
        need(marker not in log, "Unexpected dispatch, failure, other replay or raw local record")
    lines = [line for line in log.splitlines() if "MAGS_JOURNAL" in line or "MAGS_THREAD" in line]
    need(len(lines) == len(STATES), "Missing or repeated receipt input")
    samples, states = [], []
    for line, expected in zip(lines, STATES):
        if isinstance(expected, str):
            need(line == expected, "Wrong receipt control order or missing shutdown")
            continue
        need(line.startswith("MAGS_JOURNAL "), "Ambiguous journal marker")
        row = json.loads(line.split(" ", 1)[1], object_pairs_hook=unique)
        need(type(row) is dict and type(row.get("sample")) is int
             and 0 <= row["sample"] < 2**64, "Bad local sample identity")
        step, project, first, pending, group = expected
        if group == len(samples):
            need(not samples or row["sample"] > samples[-1], "Refresh reused an earlier sample")
            samples.append(row["sample"])
        need(exact(row, dict(step=step, project=project, first=first, pending=pending,
                             known=7-pending, sample=samples[group], painted=True, service=False)),
             "Incorrect ownership, page, read identity or service claim")
        states.append(row)
    return dict(states=states, actualClicks=4, distinctReads=len(samples),
                evidence="Window input and local SQLite with synthetic receipts. No service or submission.")


def environment(home, hold_ms):
    return dict(PATH="/usr/bin:/bin:/usr/sbin:/sbin", LANG="en_US.UTF-8", HOME=str(home),
                XDG_CONFIG_HOME=str(home / "prefs"), XDG_DATA_HOME=str(home / "data"),
                GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull, GIT_ALLOW_PROTOCOL="",
                GIT_CEILING_DIRECTORIES=str(home), GIT_TERMINAL_PROMPT="0", GIT_OPTIONAL_LOCKS="0",
                GIT_CONFIG_COUNT="1", GIT_CONFIG_KEY_0="core.hooksPath", GIT_CONFIG_VALUE_0=os.devnull,
                MAGS_EDITOR="1", MAGS_EDITOR_LAB=str(home / "ThreadLab"), MAGS_CHECK_INPUT="thread-switch",
                MAGS_CHECK_DRAW="1", MAGS_DISABLE_STREAM="1", MAGS_THREAD_HOLD_MS=str(hold_ms),
                MAGS_WORKSPACE_JOURNAL="1")


def expected_rows(label):
    need(label in PROJECTS, "Unknown project identity")
    return [(PREFIX + str(i) + "0"*63,
             f"pending-journal-Beta-{i}" if label == "Beta" and i < 2 else
             f"cloud-00000000-1111-4222-8333-{label[0].lower()}{i:011x}") for i in range(7)]


def inspect_db(path, label):
    file(path)
    for suffix in ("-wal", "-shm", "-journal"):
        sidecar = path.with_name(path.name + suffix)
        if os.path.lexists(sidecar):
            file(sidecar)
    with closing(sqlite3.connect(path.as_uri() + "?mode=ro", uri=True)) as conn:
        conn.execute("PRAGMA query_only=ON")
        conn.execute("PRAGMA trusted_schema=OFF")
        rows = conn.execute("SELECT key,value FROM meta WHERE key GLOB 'desktop-submit-*' ORDER BY key").fetchall()
        need(rows == expected_rows(label), "Missing, rewritten or duplicated acknowledgement")
        need(not conn.execute("SELECT 1 FROM meta WHERE key GLOB 'mags-sync-*' LIMIT 1").fetchone(),
             "Unexpected sync settings")
        for table in TABLES:
            need(not conn.execute(f"SELECT 1 FROM {table} LIMIT 1").fetchone(), "Unexpected task or provider work")
    return dict(acknowledged=7 if label == "Alpha" else 5, pending=0 if label == "Alpha" else 2,
                verifiedRows=len(rows), emptyTaskTables=True)


def verify_disk(roots, baseline):
    need(fingerprint(roots) == baseline, "Project, Assets or marker identity changed")
    need(not os.path.lexists(roots[0] / "Library/AgentBridge/chat"), "Chat written in inactive project")
    result = {}
    need(len(roots) == 1 + len(PROJECTS), "Missing marked project")
    for root, label in zip(roots[1:], PROJECTS):
        need(root.name == "Pier" and root.parent.name == label, "Wrong marked project")
        chat = root / "Library/AgentBridge/chat"
        need(chat.resolve(strict=True) == chat and {p.name for p in chat.iterdir()}
             <= {"inbox", "history.json", "stream"}, "Unexpected conversation output")
        inbox = chat / "inbox"
        if os.path.lexists(inbox):
            need(inbox.resolve(strict=True) == inbox and not any(inbox.iterdir()), "Unexpected dispatch")
        # thread-switch's normal Alpha mode later advances both records.
        # This variant leaves both at the exact seeded revision.
        history = expected_history(label)
        if label == "Alpha":
            history["conversations"].reverse()
            history["conversations"][1]["updatedMs"] = 10
        need(exact(payload(chat / "history.json"), history), "Unexpected saved conversation change")
        stream = chat / "stream/fixture-stream.json"
        need(list(stream.parent.iterdir()) == [stream], "Unexpected stream")
        data = payload(stream)
        stamp = data.pop("updatedMs", None)
        expected = dict(expected_stream(label), seq=1, text=f"{label} · Inspecting lights")
        need(type(stamp) is int and stamp > 0 and exact(data, expected), "Unexpected stream update")
        result[label] = inspect_db(root / ".gamedev-studio/studio.db", label)
    return result


def binary_identity(binary):
    need(binary.is_file() and os.access(binary, os.X_OK), "Missing development executable")
    with binary.open("rb") as stream, mmap.mmap(stream.fileno(), 0, access=mmap.ACCESS_READ) as data:
        need(data[:4] in (b"\xcf\xfa\xed\xfe", b"\xca\xfe\xba\xbe", b"\xca\xfe\xba\xbf"),
             "Expected a macOS executable")
        for marker in (b"MAGS_THREAD_BLOCKED", b"MAGS_THREAD_DONE", b".mags-thread-fixture",
                       b"MAGS_WORKSPACE_JOURNAL", b"MAGS_JOURNAL ", b"thread-journal-next"):
            need(data.find(marker) >= 0, "Missing opt-in journal driver")
        return hashlib.sha256(data).hexdigest()


def run(binary, out, hold_ms):
    need(sys.platform == "darwin" and 0 <= hold_ms <= 3500, "Use a Mac and a 0–3500 ms hold")
    binary = binary.resolve(strict=True)
    pin = binary_identity(binary)
    need(not os.path.lexists(out) and out.parent.is_dir(), "Use a fresh output directory")
    out = out.resolve()
    roots, baseline = fixture(out)
    log = out / "input.log"
    with log.open("x") as stream:
        subprocess.run([binary], cwd=out, env=environment(out, hold_ms), stdout=stream,
                       stderr=subprocess.STDOUT, check=True, timeout=70)
    need(binary_identity(binary) == pin, "Desktop binary changed during the replay")
    result = verify(file(log).read_text())
    result.update(projects=verify_disk(roots, baseline), binarySha256=pin,
                  logSha256=hashlib.sha256(log.read_bytes()).hexdigest())
    with (out / "verified.json").open("x") as stream:
        json.dump(result, stream, indent=2)
        stream.write("\n")
    print(json.dumps(result))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("--hold-ms", type=int, default=0)
    args = parser.parse_args()
    run(args.binary, args.out, args.hold_ms)
