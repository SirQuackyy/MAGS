"""Exercise the native Workspace rail and verify isolation from hidden Git actions."""
import argparse
import json
import os
import re
from pathlib import Path
import subprocess
import uuid
import zlib

from review_inputs import need
from sync_impact import ScopeMove
from sync_pages import Pages

PREVIEWS = {1: "repository", 2: "devices", 5: "jobs", 7: "projects"}
KEYS = ("ctrl-0 right ctrl-alt-right right ctrl-alt-i ctrl-alt-right down ctrl-alt-right "
        "ctrl-alt-right ctrl-alt-left ctrl-alt-left ctrl-alt-left ctrl-alt-left ctrl-1 "
        "ctrl-alt-right").split()


def capture_window(helper, pid, path):
    """Finish one PID-scoped capture before acknowledging or moving a lab ref."""
    need(not path.exists() and not path.is_symlink(), "Reused Workspace preview")
    subprocess.run([helper, str(pid), path], timeout=8, check=True)
    need(path.is_file() and not path.is_symlink() and 45 <= path.stat().st_size <= 64 * 1024**2,
         "Missing or oversized Workspace preview")
    # A killed window helper can leave a PNG signature and a partial data chunk.
    data = path.read_bytes()
    need(data.startswith(b"\x89PNG\r\n\x1a\n"), "Invalid Workspace preview")
    start, pixels = 8, False
    while start + 12 <= len(data):
        length = int.from_bytes(data[start:start+4], "big")
        name = data[start+4:start+8]
        end = start + 8 + length
        need(end + 4 <= len(data) and zlib.crc32(data[start+4:end]) ==
             int.from_bytes(data[end:end+4], "big"), "Damaged Workspace preview")
        if start == 8 or name == b"IHDR":
            need(start == 8 and name == b"IHDR" and length == 13
                 and all(int.from_bytes(data[i:i+4], "big") for i in (16, 20)),
                 "Invalid Workspace preview dimensions")
        if name == b"IEND":
            need(pixels and not length and end + 4 == len(data), "Incomplete Workspace preview")
            return
        pixels |= name == b"IDAT" and length > 0
        start = end + 4
    raise ValueError("Incomplete Workspace preview")


class CheckpointPeer:
    """Single-use, local stdout replies with an acknowledgement before a contradiction."""
    REPLIES = (
        b"MAGS_ROUTE local harbor\nMAGS_HEAD 8\nMAGS_SYNCED\nMAGS_ROUTE cloud harbor\n",
        b"MAGS_ROUTE local harbor\nMAGS_HEAD 9\nMAGS_SYNCED\nMAGS_HEAD 6\n",
    )

    def __init__(self, root):
        self.git = root / ".git"
        need(self.git.is_dir() and not self.git.is_symlink() and
             (root / ".mags-disposable").is_file() and not (root / "ProjectSettings").exists()
             and (self.git / "mags-sync-fixture").is_file(), "Missing offline Sync fixture")
        self.requests = []
        self.sent = 0

    def request(self, ordinal, panel, manual):
        n = len(self.requests) + 1
        need(n in (1, 2) and ordinal == str(n) and panel == 2
             and len(manual) == (1 if n == 1 else 4) and manual[-1][1]["step"] == "click"
             and self.sent == n - 1, "Duplicate or out-of-order Sync once invocation")
        self.requests.append(dict(attempt=n, beforeKey=panel, afterObservation=len(manual)))

    def reply(self, panel, row):
        if row["step"] != "repeat":
            return
        n = self.sent + 1
        need(n in (1, 2) and len(self.requests) == n and panel == 2
             and row["observed"]["attempts"] == n and row["observed"]["disabled"] is True
             and row["observed"]["state"] == "pending", "Reply without the exact pending request")
        with (self.git / f"mags-sync-reply-{n}").open("xb") as output:
            output.write(self.REPLIES[n-1])
        self.sent = n

    def verify(self):
        need(self.sent == len(self.requests) == 2, "Lost or repeated manual request")
        for i, payload in enumerate(self.REPLIES, 1):
            reply = self.git / f"mags-sync-reply-{i}"
            need(reply.is_file() and not reply.is_symlink() and reply.stat().st_size == len(payload)
                 and reply.read_bytes() == payload,
                 "Local response changed")


def run(binary, out, capture=None, sync=False, contradictions=False, details=False, impact=False, impact_bytes=False, pages=False):
    need(sum((details, contradictions, impact, impact_bytes, pages)) <= 1, "Choose a single offline sync peer")
    impact = impact or impact_bytes or pages
    sync = sync or contradictions or details or impact
    binary = binary.resolve(strict=True)
    out = out.resolve()
    out.mkdir()
    root = out / "Lab"
    root.mkdir()
    env = dict(PATH="/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin",
               HOME=str(out), LANG="en_US.UTF-8", XDG_CONFIG_HOME=str(out / "prefs"),
               GIT_TERMINAL_PROMPT="0", GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1",
               GIT_CONFIG_COUNT="1", GIT_CONFIG_KEY_0="core.hooksPath", GIT_CONFIG_VALUE_0=os.devnull,
               GIT_AUTHOR_NAME="Workspace Lab", GIT_AUTHOR_EMAIL="lab@example.invalid",
               GIT_COMMITTER_NAME="Workspace Lab", GIT_COMMITTER_EMAIL="lab@example.invalid",
               MAGS_EDITOR="1", MAGS_EDITOR_LAB=str(root), MAGS_DISABLE_STREAM="1",
               MAGS_CHECK_INPUT="workspace-sections", MAGS_CHECK_DRAW="1",
               MAGS_WORKSPACE_CAPTURE="1" if capture else "0")

    def git(*args):
        return subprocess.check_output(["git", *args], cwd=root, env=env, timeout=10)

    git("init", "-q", "--template=", "-b", "art/harbour")
    (root / ".mags-disposable").touch()
    if sync:
        env.update(MAGS_WORKSPACE_SYNC=uuid.uuid4().hex, GIT_OPTIONAL_LOCKS="0")
        with (root/".git/mags-sync-fixture").open("x") as marker:
            marker.write(env["MAGS_WORKSPACE_SYNC"])
    peer = CheckpointPeer(root) if contradictions else None
    if peer:
        env["MAGS_SYNC_PEER"] = "1"
    if details:
        env["MAGS_SYNC_DETAILS"] = "1"
    (root / "Assets").mkdir()
    (root / "Assets/Lighting.txt").write_text("day\n")
    if pages:
        env["MAGS_SYNC_PAGES"] = "1"
        for n in range(105):
            (root / "Assets" / f"Z{n:03}.txt").write_text("before\n")
    git("add", "Assets")
    git("commit", "-qm", "Check the pier lighting")
    (root / "Assets/Lighting.txt").write_text("evening\n")
    (root / "Assets/Storyboard.txt").write_text("staged separately\n")
    git("add", "Assets/Storyboard.txt")

    if pages:
        for n in range(105):
            path = root / "Assets" / f"Z{n:03}.txt"
            if n == 100:
                path.unlink()
            else:
                path.write_text("after\n")
        move = Pages(root, git, env["MAGS_WORKSPACE_SYNC"])
    else:
        move = ScopeMove(root, git, env["MAGS_WORKSPACE_SYNC"], content=impact_bytes) if impact else None
    if impact:
        env["MAGS_SYNC_IMPACT"] = "1"
        if impact_bytes:
            env["MAGS_SYNC_IMPACT_BYTES"] = "1"

    def state():
        return (git("rev-parse", "HEAD"), git("ls-files", "-s"), git("diff", "--binary"),
                git("remote"), (root/".git/index").read_bytes() if sync else None, [(p.name, p.read_bytes()) for p in sorted((root / "Assets").iterdir())])

    before = state()
    rows, manual = [], []
    with (out / "stderr.log").open("x") as errors, (out / "input.jsonl").open("x") as log:
        with subprocess.Popen([binary], cwd=root, env=env, stdout=subprocess.PIPE, text=True,
                              stderr=errors) as app:
            import threading
            deadline = threading.Timer(90, app.kill)
            deadline.start()
            try:
                for line in app.stdout:
                    if sync:
                        need(env["MAGS_WORKSPACE_SYNC"] not in line, "Private fixture identifier in trace")
                    if line.startswith("MAGS_WORKSPACE_SYNC_REQUEST "):
                        need(peer, "Unexpected local adapter request")
                        peer.request(line.split(" ", 1)[1].rstrip("\n"), len(rows), manual)
                        continue
                    if line.startswith("MAGS_WORKSPACE_SYNC "):
                        need(sync, "Unexpected sync fixture in ordinary Workspace")
                        record = json.loads(line.split(" ", 1)[1])
                        manual.append((len(rows), record))
                        if move:
                            def capture_preview():
                                path = out / "sync-preview.png"
                                capture_window(capture, app.pid, path)
                            move.observe(len(rows), record, capture_preview if capture else None)
                        if peer:
                            peer.reply(len(rows), record)
                        continue
                    if sync:
                        need(not line.startswith(("MAGS_RECEIPT", "MAGS_GIT_COMPARE", "MAGS_LOCAL_LFS",
                                                  "MAGS_QUEUED", "MAGS_SYNCED", "MAGS_CONNECTED", "MAGS_PHONE",
                                                  "MAGS_HEAD", "MAGS_ROUTE", "MAGS_JOBS")), "Unexpected adapter or Git action")
                    if not line.startswith("MAGS_WORKSPACE "):
                        continue
                    row = json.loads(line.split(" ", 1)[1])
                    rows.append(row)
                    print(json.dumps(row), file=log, flush=True)
                    if capture and row["i"] in PREVIEWS:
                        index = row["i"]
                        need(index == len(rows)-1 and row["key"] == KEYS[index]
                             and row.get("active") and row.get("mainFocus") and row.get("sameWindow"),
                             "Unverified capture target")
                        path = out / (PREVIEWS[index] + ".png")
                        capture_window(capture, app.pid, path)
                        # Acknowledge only after the PID-scoped helper returns.
                        # The native side holds this section until the marker.
                        (out / f".workspace-captured-{app.pid}-{index}").touch(exist_ok=False)
                need(app.wait(timeout=10) == 0, "Native Workspace input failed")
            finally:
                deadline.cancel()
                if app.poll() is None:
                    app.kill()
    need(state() == before, "Workspace navigation changed staged or unstaged work")
    if sync:
        with (out/"manual.jsonl").open("x") as log:
            for index, row in manual:
                print(json.dumps(dict(beforeKey=index, **row)), file=log)
        need(not any((root/path).exists() for path in (".mags-workspace.json", "ProjectSettings",
                 ".git/index.lock", ".git/mags-save.pending")), "Unrequested project or service changes")
        diagnostics=(out/"stderr.log").read_text()
        need("MAGS_WORKSPACE_GUARD" not in diagnostics and env["MAGS_WORKSPACE_SYNC"] not in diagnostics,
             "Workspace guard failed or fixture identifier leaked")
        if peer:
            peer.verify()
            with (out / "requests.json").open("x") as output:
                json.dump(peer.requests, output, indent=2)
            verify_contradictions(manual)
            print("PASS offline Sync once. Two requests, two ignored repeats, two visible warnings, watch retained")
        elif move:
            move.verify()
            kind = "same-status content" if impact_bytes else "same-commit branch"
            print(f"PASS local review, cancel, stale {kind} refusal and return. No adapter started")
        elif details:
            verify_details(manual)
            print("PASS offline Sync once. One manual acknowledgement, independent watch, inspected twice, no repeat")
        else:
            verify_manual(manual)
            print("PASS offline Sync once panel, pending click ignored, five simulated outcomes and retained receipt")
    verify(rows, bool(capture))
    print(f"{len(rows)} focused native inputs, 4 sections, both directions, hidden Git and other tab protected")


def verify_details(manual):
    # Each observation is taken before the named action, after a fresh paint.
    expected = [
        ("click", "idle", None, False), ("repeat", "pending", None, False),
        ("checkpoint", "pending", None, False), ("inspect", "confirmed", 7, False),
        ("advance", "confirmed", 7, True), ("hide", "confirmed", 11, True),
        ("inspect-again", "confirmed", 11, False), ("show", "confirmed", 11, True),
        ("return", "confirmed", 11, True),
    ]
    need(len(manual) == len(expected), "Wrong receipt inspection count")
    for i, ((panel, row), (step, state, watch, expanded)) in enumerate(zip(manual, expected)):
        need(type(panel) is int and panel == (11 if step == "return" else 2),
             "Receipt reached the wrong Workspace panel")
        details = None
        if watch:
            direction = "an older" if watch == 7 else "a newer"
            details = dict(title=f"Last watch reported {direction} checkpoint", warning=True,
                           observation=f"Before 7  ·  Manual 8  ·  Last watch {watch}",
                           expanded=expanded, visible=True,
                           process="Adapter finished and acknowledged sync" if expanded else None,
                           limits=("The adapter supplies no service-accepted manifest digest, "
                                   "archive commit or device delivery receipt.") if expanded else None)
        target = dict(state=state, attempts=int(i > 0), disabled=state == "pending",
                      receipt=watch is not None, connected=False, details=details)
        wanted = dict(step=step, observed=target, mainFocus=True, online=False, source="simulation")
        need(json.dumps(row, sort_keys=True) == json.dumps(wanted, sort_keys=True),
             f"Unexpected receipt or active watch at {i} ({step})")


def verify_manual(manual):
    expected = [
        ("click", "idle", 0), ("repeat", "pending", 1), ("no-ack", "pending", 1),
        ("click", "unconfirmed", 1), ("not-started", "pending", 2),
        ("click", "not-started", 2), ("conflict", "pending", 3),
        ("click", "conflict", 3), ("restricted", "pending", 4),
        ("click", "restricted", 4), ("confirmed", "pending", 5),
        ("show", "confirmed", 5), ("return", "confirmed", 5)]
    need(len(manual) == len(expected), f"Observed {len(manual)} of {len(expected)} Sync once states")
    for i, ((before, row), (step, status, attempts)) in enumerate(zip(manual, expected)):
        need(before == (11 if step == "return" else 2), "Input reached the wrong Workspace panel")
        target = dict(state=status, attempts=attempts, disabled=status == "pending",
                      receipt=status not in ("idle", "pending"), connected=False)
        wanted = dict(step=step, observed=target, mainFocus=True, online=False, source="simulation")
        need(json.dumps(row, sort_keys=True) == json.dumps(wanted, sort_keys=True),
             f"Unexpected Sync once simulation outcome at {i} ({step})")


def verify_contradictions(manual):
    expected = [
        ("click", "idle", 0), ("repeat", "pending", 1), ("wrong-route", "pending", 1),
        ("click", "unconfirmed", 1), ("repeat", "pending", 2), ("regression", "pending", 2),
        ("show", "unconfirmed", 2), ("return", "unconfirmed", 2),
    ]
    warning = ("Sync unconfirmed. The workspace or checkpoint report changed. "
               "Verify the destination before syncing again.")
    need(len(manual) == len(expected), "Missing or repeated observations for conflicting sync reports")
    last_age = 0
    for i, ((panel, row), (step, state, attempts)) in enumerate(zip(manual, expected)):
        need(panel == (11 if step == "return" else 2), "Warning reached the wrong section")
        paint = None
        if state == "pending":
            paint = dict(text="Manual sync pending · waiting for confirmation", visible=True, color=0xa9b7c9)
        if state == "unconfirmed":
            presented = row["observed"].get("presentation")
            need(isinstance(presented, dict) and isinstance(presented.get("text"), str),
                 "Missing visible warning")
            text = presented["text"]
            match = re.fullmatch(r"Manual sync · (0|[1-9][0-9]?)s ago · " + re.escape(warning), text)
            need(match and int(match[1]) <= 90, "Missing or stale unconfirmed warning")
            age = int(match[1])
            need(step != "return" or age >= last_age, "Warning replaced on navigation")
            last_age = age
            paint = dict(text=text, visible=True, color=0xffc577)
        target = dict(state=state, attempts=attempts, disabled=state == "pending",
                      receipt=state == "unconfirmed", connected=False, manualHead=None,
                      presentation=paint, watch=dict(open=True, checkpoint="Checkpoint 7",
                                                     route="Local first · harbor", conflict=True))
        wanted = dict(step=step, observed=target, mainFocus=True, online=False, source="simulation")
        need(json.dumps(row, sort_keys=True) == json.dumps(wanted, sort_keys=True),
             f"Unexpected contradictory sync report at {i} ({step})")


def verify(rows, capture):
    need([r["key"] for r in rows] == KEYS, "Missed or repeated input")
    need(all(r.get("active") is True and r.get("mainFocus") is True and r.get("sameWindow") is True
             and r.get("sceneFocus") is False for r in rows), "Unverified window activation or focus")
    need(all(type(r.get("activationRequested")) is bool for r in rows)
         and sum(r["activationRequested"] for r in rows) <= 1, "Repeated activation attempt")
    for index, row in enumerate(rows):
        expected_ack = index - 1 if capture and index - 1 in PREVIEWS else None
        need("captureAck" in row and row["captureAck"] == expected_ack,
             "Stale or missing capture acknowledgment")
    git_section, sync, jobs, projects = "Git & LFS", "Sync & devices", "Cloud jobs", "Projects"
    expected = [git_section, git_section, sync, sync, sync, jobs, jobs, projects, git_section,
                projects, jobs, sync, git_section, "", ""]
    need([r["section"] for r in rows] == expected, "Wrong section or shortcut leaked out of Workspace")
    need(all(row["i"] == i and not row["live"] and not row["project"] for i, row in enumerate(rows)),
         "Unexpected session or input ordering")
    need(all(r["tab"] == "Workspace" and r["checked"] for r in rows[:13]), "Git did not load")
    need(rows[0]["view"] == "History" and all(r["view"] == "Changes" and
         r["index"] == rows[1]["index"] for r in rows[1:13]), "Input changed the hidden Git browser")
    need(rows[-1]["tab"] == rows[-2]["tab"] != "Workspace", "Wrong focus handler")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--capture-helper", type=Path)
    parser.add_argument("--sync", action="store_true", help="Exercise simulated manual sync controls without any adapter")
    parser.add_argument("--sync-contradictions", action="store_true",
                        help="Use a disposable local peer to test warnings for conflicting route and checkpoint reports")
    parser.add_argument("--sync-details", action="store_true",
                        help="Inspect one simulated confirmation while the independent watch advances")
    parser.add_argument("--sync-impact", action="store_true",
                        help="Review local edits, cancel, and refuse a same-commit branch change before sync")
    parser.add_argument("--sync-impact-bytes", action="store_true",
                        help="Refuse a same-length edit after review while branch, HEAD, Git status and index stay fixed")
    parser.add_argument("--sync-pages", action="store_true",
                        help="Click through 107 changes, jump to a removal and refuse a moved checkout")
    args = parser.parse_args()
    run(args.binary, args.out, args.capture_helper, args.sync, args.sync_contradictions, args.sync_details, args.sync_impact, args.sync_impact_bytes, args.sync_pages)
