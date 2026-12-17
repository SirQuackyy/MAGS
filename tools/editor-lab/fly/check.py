"""One-shot, read-only Scene fly observation on a prepared, closed North Pier clone.

prepare prints the ticket. ready verifies the launched PID. stop ends only the
observer (never Unity). verify reports motion statistics, not a performance pass.
"""
import argparse
import json
import math
import os
from pathlib import Path
import sys
import time
import uuid

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
from storyboard.actor_fixture.check import checked, digest, encoded_hash, fresh, need

RECORD = "Library/MagsFly"
SCRIPT = "Assets/Editor/MagsFlyObserver.cs"
VIEW = "Packages/com.studio.agentbridge/Editor/Commands/ViewportCommand.cs"
NORTH = "Assets/North Pier.unity"
MAX = 300000
HISTORY = "Assets/Editor/MagsFlyHistory.cs"
ALIGNMENT = "Packages/com.studio.agentbridge/Editor/Commands/EditorTransformPreview.cs"


def read(root, rel):
    file = checked(root, rel)
    need(file.is_file() and file.stat().st_nlink == 1 and file.stat().st_size <= 4096, "Unsafe fly receipt")
    return json.loads(file.read_text())


def inputs(root):
    need(root.name == "Lab" and root.resolve(strict=True) == root and not os.path.lexists(root / ".git")
         and not any((p / "ProjectSettings/ProjectVersion.txt").exists() for p in root.parents),
         "Expected an independent physical lab")
    marker = checked(root, ".mags-disposable")
    need(marker.is_file() and marker.stat().st_nlink == 1 and marker.stat().st_size == 0
         and checked(root, "Assets/Editor/PierLab.cs").is_file()
         and checked(root, "ProjectSettings/ProjectVersion.txt").read_text().splitlines()[0]
         == "m_EditorVersion: 6000.5.10f1", "Wrong or unmarked North Pier clone")
    return dict(rootHash=encoded_hash(root.as_posix()), sceneHash=digest(checked(root, NORTH)),
                sceneMeta=digest(checked(root, NORTH + ".meta")), view=digest(checked(root, VIEW)),
                script=digest(HERE / "MagsFlyObserver.cs"))


def prepare(root, history=False):
    facts = inputs(root)
    if history:
        fresh(root, HISTORY)
        fresh(root, HISTORY + ".meta")
        facts.update(history=digest(HERE / "MagsFlyHistory.cs"), alignment=digest(checked(root, ALIGNMENT)))
    fresh(root, "Temp/UnityLockfile")
    fresh(root, SCRIPT)
    fresh(root, SCRIPT + ".meta")
    work = fresh(root, RECORD)
    heartbeat = checked(root, "Library/AgentBridge/heartbeat.json")
    if heartbeat.is_file():
        need(time.time_ns() // 1_000_000 - read(root, "Library/AgentBridge/heartbeat.json")["utcMs"] > 15000,
             "Recent Editor heartbeat. Use a closed fresh clone.")
    lease = dict(**facts, ticket=uuid.uuid4().hex, issuedMs=time.time_ns() // 1_000_000)
    work.mkdir(mode=0o700, parents=True)
    with (work / "lease.json").open("x") as output:
        json.dump(lease, output)
    with (root / SCRIPT).open("xb") as output:
        output.write((HERE / "MagsFlyObserver.cs").read_bytes())
    if history:
        with (root / HISTORY).open("xb") as output:
            output.write((HERE / "MagsFlyHistory.cs").read_bytes())
    return lease["ticket"]


def ready(root, pid):
    facts = inputs(root)
    work = checked(root, RECORD)
    lease = read(work, "lease.json")
    first = read(work, "ready.json")
    ticket = lease["ticket"]
    need(type(pid) is int and pid > 0 and first["pid"] == pid and first["ticket"] == ticket
         and uuid.UUID(hex=ticket).hex == ticket and checked(work, "issued").read_text() == ticket
         and first["initialDirty"] is False and first["sceneHash"] == lease["sceneHash"]
         and first["reason"] == "ready" and first["startedUtcMs"] >= lease["issuedMs"]
         and digest(checked(root, SCRIPT)) == lease["script"]
         and all(lease[key] == value for key, value in facts.items()), "Wrong Editor, lease, scene or script")
    if "history" in lease:
        need(lease["history"] == digest(checked(root, HISTORY)) == digest(HERE / "MagsFlyHistory.cs")
             and lease["alignment"] == digest(checked(root, ALIGNMENT))
             and checked(work, "history.jsonl").is_file(), "Wrong camera history observer or bridge")
    return first


def stop(root, pid):
    first = ready(root, pid)
    work = checked(root, RECORD)
    if not (work / "closed.json").is_file():
        fresh(work, "stop")
        tmp = fresh(work, "stop.tmp")
        with tmp.open("x") as stream:
            stream.write(first["ticket"])
        os.link(tmp, work / "stop")
        tmp.unlink()
        deadline = time.monotonic() + 20
        while not (work / "closed.json").is_file() and time.monotonic() < deadline:
            time.sleep(.2)
        need((work / "closed.json").is_file(), "No terminal receipt. Preserve the lab and do not resubmit.")
    if "history" in read(work, "lease.json"):
        deadline = time.monotonic() + 5
        while not (work / "history-closed.json").is_file() and time.monotonic() < deadline:
            time.sleep(.2)
    return verify(root, pid)


def vector(row, key, length):
    values = row[key]
    need(type(values) is list and len(values) == length and all(
        type(x) in (float, int) and math.isfinite(x) for x in values), "Invalid camera pose")
    return values


def travel_axes(p, q, previous):
    # The bridge applies rotation first, then translates along that new
    # camera's local axes. Project world movement using the destination pose.
    x, y, z, w = (v / math.hypot(*q) for v in q)
    right = (1-2*(y*y+z*z), 2*(x*y+w*z), 2*(x*z-w*y))
    forward = (2*(x*z+w*y), 2*(y*z-w*x), 1-2*(x*x+y*y))
    delta = tuple(a-b for a, b in zip(p, previous))
    def dot(axis):
        return sum(a*b for a, b in zip(delta, axis))
    return dot(right), dot(forward)


def measure(stream, receipt, interval=None, history=False):
    previous = None
    moved = turned = both = total = 0
    window = dict(samples=0, sessions=0, moved=0, rotated=0, simultaneousUpdates=0,
                  forwardWhileTurning=0., rightWhileTurning=0., turningDistance=0.)
    if interval is not None:
        start, end = interval
        need(type(start) is int and type(end) is int and start < end, "Supply both interval endpoints in UTC ms")
    for line in stream:
        total += 1
        need(total <= MAX and len(line) <= 2048, "Oversized sample set")
        row = json.loads(line)
        p = vector(row, "p", 3)
        q = vector(row, "q", 4)
        need(abs(math.hypot(*q) - 1) < 1e-4 and row["dirty"] is False and row["orthographic"] is False
             and all(type(row[k]) is int and row[k] >= 0 for k in ("session","tick","utcMs","ack","seq"))
             and type(row["elapsedMs"]) in (float, int) and 0 <= row["elapsedMs"] <= 1200000
             and receipt["startedUtcMs"] <= row["utcMs"] <= receipt["endedUtcMs"]
             and 1 <= row["tick"] <= receipt["ticks"], "Invalid or dirty camera sample")
        if history:
            expected = previous["seq"] + 1 if previous and row["session"] == previous["session"] else 1
            need(row["seq"] == expected and row["tick"] == total and
                 row["utcMs"] <= row["observedMs"] <= receipt["endedUtcMs"] and
                 row["elapsedMs"] == row["utcMs"] - receipt["startedUtcMs"],
                 "Gap in recorded Unity camera history")
        inside = interval is not None and start <= row["utcMs"] <= end
        if inside:
            window["samples"] += 1
            if not previous or previous["utcMs"] < start or previous["session"] != row["session"]:
                window["sessions"] += 1
        if previous:
            need(row["session"] in (previous["session"], previous["session"] + 1)
                 and row["tick"] > previous["tick"] and row["utcMs"] >= previous["utcMs"]
                 and row["elapsedMs"] >= previous["elapsedMs"], "Stale or reordered observation")
            if row["session"] == previous["session"]:
                need(row["tick"] == previous["tick"] + 1 and row["ack"] >= previous["ack"]
                     and row["seq"] >= previous["seq"], "Missing update or regressing frame acknowledgement")
                travel = math.dist(p, previous["p"]) > 1e-5
                rotation = min(math.dist(q, previous["q"]), math.dist(q, [-x for x in previous["q"]])) > 1e-5
                moved += travel
                turned += rotation
                both += travel and rotation
                if inside and previous["utcMs"] >= start:
                    window["moved"] += travel
                    window["rotated"] += rotation
                    if travel and rotation:
                        window["simultaneousUpdates"] += 1
                        right, forward = travel_axes(p, q, previous["p"])
                        window["rightWhileTurning"] += right
                        window["forwardWhileTurning"] += forward
                        window["turningDistance"] += math.dist(p, previous["p"])
        else:
            need(row["session"] == 1, "Missing first camera session")
        previous = row
    need(previous and total == receipt["count"] and previous["session"] == receipt["sessions"],
         "No preview camera or missing observations")
    result = dict(samples=total, sessions=receipt["sessions"], moved=moved, rotated=turned,
                  simultaneousUpdates=both, sceneUnchanged=True, reason=receipt["reason"])
    if interval is not None:
        need(window["samples"] >= 2 and window["sessions"] == 1, "Insufficient or interrupted camera interval")
        result["interval"] = dict(window, startMs=start, endMs=end)
    return result


def verify(root, pid, interval=None):
    first = ready(root, pid)
    work = checked(root, RECORD)
    receipt = read(work, "closed.json")
    samples = checked(work, "samples.jsonl")
    need(all(first[k] == receipt[k] for k in ("pid", "ticket", "sceneHash", "startedUtcMs"))
         and receipt["reason"] in ("stop", "timeout", "row-limit", "quit")
         and all(receipt[k] is False for k in ("initialDirty","dirtySeen","finalDirty"))
         and samples.stat().st_size <= MAX * 512 and digest(samples) == receipt["samplesHash"],
         "Observer failed, scene changed, or capture was truncated")
    with samples.open("rb") as stream:
        result = measure(stream, receipt, interval)
    lease = read(work, "lease.json")
    if "history" in lease:
        record = read(work, "history-closed.json")
        history = checked(work, "history.jsonl")
        need(record["reason"] in ("closed", "quit") and record["dirtySeen"] is False
             and record["pid"] == pid and all(record[k] == lease[k] for k in ("ticket", "alignment", "history"))
             and history.stat().st_size <= MAX*512 and digest(history) == record["samplesHash"],
             "Missing or invalid frame history")
        with history.open("rb") as stream:
            result["history"] = measure(stream, dict(record, ticks=record["count"]), interval, history=True)
    return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=("prepare", "ready", "stop", "verify"))
    parser.add_argument("lab", type=Path)
    parser.add_argument("--pid", type=int)
    parser.add_argument("--start-ms", type=int, help="verify only, inclusive UTC ms")
    parser.add_argument("--end-ms", type=int, help="verify only, inclusive UTC ms")
    parser.add_argument("--history", action="store_true", help="prepare the additional per-capture pose reader")
    args = parser.parse_args()
    try:
        root = args.lab.absolute()
        need(not args.history or args.action == "prepare", "--history is a prepare option")
        if args.start_ms is not None or args.end_ms is not None:
            need(args.action == "verify", "Intervals are available for verified observations only")
            print(json.dumps(verify(root, args.pid, (args.start_ms, args.end_ms))))
        elif args.action == "prepare":
            print(prepare(root, args.history))
        else:
            result = dict(ready=ready, stop=stop, verify=verify)[args.action](root, args.pid)
            print(json.dumps({k: v for k, v in result.items() if k != "ticket"}))
    except RuntimeError as exc:
        sys.exit(str(exc))
    except (ValueError, OSError, KeyError, TypeError, IndexError):
        sys.exit("Unverified fly fixture or incomplete camera trace.")
