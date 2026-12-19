"""Native GPUI connection history, real mailbox with a disposable synthetic Editor."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import time

from hierarchy_groups import publish
from review_inputs import need
from scene_documents import state

CASES = {"wrong": "Wrong project or version", "stale": "Stale heartbeat", "busy": "Editor busy",
         "unsupported": "Unsupported command", "reload": "Editor reloaded", "restart": "Editor restarted",
         "timeout": "Timed out", "receipt": "Timed out",
         "conflict": "Conflicting Unity receipts · edits paused"}


def run(case, out, binary, capture):
    root = out / case
    bridge = root / "Library/AgentBridge"
    for folder in (bridge / "inbox", bridge / "outbox", root / "Assets"):
        folder.mkdir(parents=True)
    for name in (".mags-disposable", ".mags-connection-fixture"):
        (root / name).touch()
    identity = dict(protocol=1, projectPath=str(root), unityVersion="Studio protocol fixture", pid=os.getpid())
    recovered = False
    dropped = None
    conflict_at = None
    claimed = []
    ids = set()
    report = root / "report.json"
    env = dict(HOME=str(root), XDG_CONFIG_HOME=str(root / "Library/Preferences"), PATH="/usr/bin:/bin",
               LANG="en_US.UTF-8", MAGS_EDITOR="1", MAGS_EDITOR_LAB=str(root), MAGS_CONNECTION_CASE=case,
               MAGS_DISABLE_STREAM="1", MAGS_CHECK_INPUT="connection-history", MAGS_CHECK_DRAW="1",
               GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull)

    def heartbeat():
        beat = dict(**identity, utcMs=time.time_ns() // 1000000)
        if not recovered:
            if case == "wrong":
                beat["projectPath"] = str(out)
            elif case == "stale":
                beat["utcMs"] -= 12000
            elif case == "busy":
                beat["isCompiling"] = True
            elif case == "restart" and (root / ".reload").exists():
                beat["pid"] += 1
        publish(bridge / "heartbeat.json", beat)

    heartbeat()
    with (root / "input.log").open("x") as log, subprocess.Popen(
            [binary], env=env, cwd=root, stdout=log, stderr=subprocess.STDOUT) as proc:
        try:
            start = last = time.monotonic()
            while proc.poll() is None:
                now = time.monotonic()
                need(now - start < 36, "Desktop timeout")
                if now - last >= .1:
                    heartbeat()
                    last = now
                if conflict_at is not None and now >= conflict_at:
                    reply = f"{dropped}.json"
                    publish(bridge / "studio-receipts" / reply, dict(protocol=1, id=dropped, ok=False))
                    publish(bridge / "outbox" / reply,
                            dict(protocol=1, id=dropped, ok=True, durationMs=1, result=state(0)))
                    conflict_at = None
                for path in (bridge / "inbox").glob("*.json"):
                    request = json.loads(path.read_text())
                    key = request["id"]
                    need(key == path.stem and key not in ids and request["role"] == "studio"
                         and request["protocol"] == 1, "Replayed or misdirected request")
                    ids.add(key)
                    args = request["args"]
                    command = request["command"]
                    name = args.get("action", command)
                    claimed.append(name)
                    taken = path.with_suffix(".json.taken")
                    path.rename(taken)
                    if command == "ping":
                        commands = ["ping", "editor_objects"]
                        if case != "unsupported" or recovered:
                            commands.append("console")
                        value = dict(**identity, epoch="session", commands=commands)
                    elif command == "editor_objects" and name in ("status", "snapshot"):
                        need(args["editorEpoch"] == "session", "Wrong session")
                        value = dict(state(0), rows=[])
                        value["epoch"] = ("next-session" if case == "reload" and not recovered
                                          and (root / ".reload").exists() else "session")
                    else:
                        need(not recovered and not dropped and name == "undo"
                             and case in ("timeout", "receipt", "conflict"), "Unexpected write or retry")
                        dropped = key
                        if case == "conflict":
                            conflict_at = now + .25
                        continue
                    publish(bridge / "outbox" / path.name, dict(protocol=1, id=key, ok=True,
                                                               durationMs=1, result=value))
                    taken.unlink()
                if report.exists() and not recovered:
                    row = json.loads(report.read_text())
                    need(row["open"] and row["desktop"] is not None, "Missing displayed history")
                    need(row["issue"] == CASES[case], f"Incorrect reason {row}")
                    if dropped:
                        need(not row["connected"], "Editing stayed enabled with an unresolved receipt")
                        need(row["id"] == dropped and row["editor"] is None
                             and row["steps"][-1][1] == "Claimed by Unity", "Lost partial history")
                        if case != "conflict":
                            need(row["desktop"] >= 6000, "The write expired before its deadline")
                    if case in ("wrong", "busy", "stale"):
                        need(not claimed, "Attempt before heartbeat validation")
                    if case == "unsupported":
                        need("console" not in claimed, "Unsupported command was sent")
                    if dropped:
                        marker = bridge / "studio-receipts" / f"{dropped}.pending"
                        need(marker.is_file(), "No barrier after timeout")
                        reply = (marker.with_suffix(".json") if case in ("receipt", "conflict")
                                 else bridge / "outbox" / f"{dropped}.json")
                        publish(reply, dict(protocol=1, id=dropped, ok=True))
                    if capture and case in ("receipt", "wrong", "conflict"):
                        subprocess.run([capture, str(proc.pid), str(root / "history.png")], check=True, timeout=5)
                    recovered = True
                    heartbeat()
                    (root / ".retry").touch()
                time.sleep(.01)
        finally:
            if proc.poll() is None:
                proc.kill()
    need(proc.returncode == 0 and recovered and (root / "recovered.json").is_file(), "No native recovery")
    rows = json.loads((root / "recovered.json").read_text())
    need(rows[0]["title"] == "Hierarchy" and rows[1]["title"] == "Connect"
         and any(row["issue"] == CASES[case] for row in rows[2:]), "Missing original history")
    if dropped:
        need("Original request completed" in [s[1] for s in rows[1]["steps"]]
             and claimed.count("undo") == 1 and not list((bridge / "studio-receipts").iterdir()),
             "Unconfirmed recovery or replay")
    need(not any((root / "Assets").iterdir()) and not (root / "ProjectSettings").exists(), "Fixture changed")
    (root / "requests.json").write_text(json.dumps(claimed))
    print(f"PASS {case} · {len(rows)} rows · {claimed.count('undo')} writes", flush=True)


if __name__ == "__main__":
    p = argparse.ArgumentParser()
    p.add_argument("out", type=Path)
    p.add_argument("--binary", required=True, type=Path)
    p.add_argument("--capture", type=Path)
    p.add_argument("--case", choices=CASES, action="append")
    args = p.parse_args()
    args.out.mkdir()
    for item in args.case or CASES:
        run(item, args.out.resolve(), args.binary.resolve(strict=True), args.capture)
