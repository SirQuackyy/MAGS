"""Check real Scene framing without gestures, or validate a native handles paint log.

Select one saved Pier Lantern in a marked disposable North Pier clone first.
Check wire 2, original wire 3 axes, then wire 3 axes plus the outline. Do not
run the socket check while another camera or desktop client is attached.
"""
import argparse
import hashlib
import json
import math
from pathlib import Path
import socket
import struct
import time
import uuid

import check_handles
from probe import call

SCENE = "Assets/North Pier.unity"
HERE = Path(__file__).resolve().parent
EXTENSION = 1164
MAX_FACES = 96
PROFILES = (
    ("wire2", 56, {}),
    ("wire3", 64, {"cameraNavigation": 1}),
    ("axes", 140, {"cameraNavigation": 1, "selectionAxes": 1, "handleModes": 1}),
    ("outline", 140 + EXTENSION, {"cameraNavigation": 1, "selectionAxes": 1,
                                "handleModes": 1, "selectionOutline": 1}),
)


def need(ok, reason):
    if not ok:
        raise ValueError(reason)


def paint(text):
    summary = check_handles.check(text)
    lines = text.splitlines()
    rows = [json.loads(line.split(" ", 1)[1]) for line in lines if line.startswith("MAGS_HANDLES ")]
    paints = {}
    for index, line in enumerate(lines):
        if not line.startswith("MAGS_OUTLINE "):
            continue
        stream, seq, projection, segments = map(int, line.split()[1:])
        need(stream == rows[0]["stream"] and seq > 0 and projection > 0 and 0 < segments <= 96,
             "Wrong stream or invalid contour")
        key = (stream, seq)
        need(key not in paints or paints[key] == (projection, segments), "Same frame changed silhouette")
        paints[key] = (projection, segments)
    frames = {int(line.split()[1]) for line in lines if line.startswith("MAGS_FRAME ")}
    need(all(seq in frames for _, seq in paints), "Outline without a Scene paint")
    matches = []
    for row in rows:
        observation = paints.get((row["stream"], row["seq"]))
        if observation is None:
            continue
        need(observation[0] == row["projection"], "Wrong silhouette for the observed handle projection")
        if row["selection"] == 1:
            matches.append((row["seq"], row["projection"], observation[1]))
    need(len(matches) >= 2, "Need at least two matched native lantern outline paints")
    return dict(summary, matchedLanternPaints=len(matches), distinctPaints=len(paints),
                segmentRange=[min(n for _, _, n in matches), max(n for _, _, n in matches)])


def decode(meta, expected, last, projection):
    need(len(meta) == expected, "Short Scene header")
    seq, captured, drops, w, h, size, surface = struct.unpack_from("<7Q", meta)
    need(seq > last and captured > 0 and (w, h, size, surface) == (1280, 720, 3686400, 0),
         "Frame sequence, dimensions, pixels or source changed")
    result = dict(seq=seq, captured=captured, dropped=drops, headerBytes=expected, faces=0)
    if expected >= 64:
        need(struct.unpack_from("<Q", meta, 56)[0] == 0, "Unexpected camera input")
    if expected < 140:
        return result
    stamp, x, y, *axes = struct.unpack_from("<Q17f", meta, 64)
    need(all(math.isfinite(v) for v in axes) and 0 <= x <= 1 and 0 <= y <= 1, "Invalid selection axes")
    # A newly opened stream can capture before its first handle status.
    if stamp == 0:
        need(not any(meta[64:]), "Unbound geometry on an unprojected frame")
        return result
    need(stamp == projection, "Frame belongs to a different handle revision")
    result["projection"] = stamp
    if expected == 140:
        return result
    owner, count, reserved = struct.unpack_from("<QHH", meta, 140)
    need(owner == projection and 1 <= count <= MAX_FACES and reserved == 0,
         "Missing, oversized or stale projected mesh")
    need(not any(meta[152 + count * 12:]), "Unexpected bytes after the final triangle")
    for i in range(count):
        ax, ay, bx, by, cx, cy = struct.unpack_from("<6H", meta, 152 + i * 12)
        need((bx-ax)*(cy-ay) > (by-ay)*(cx-ax), "Unexpected face winding")
    result.update(faces=count, triangleSha256=hashlib.sha256(meta[152:152 + count*12]).hexdigest())
    return result


def profile(send, epoch, selection, revision, name, expected, settings):
    owner = uuid.uuid4().hex
    endpoint = Path("/tmp") / ("mags-" + owner)
    endpoint.mkdir(mode=0o700)
    address = endpoint / "frames"
    session = dict(owner=owner, editorEpoch=epoch)
    try:
        with socket.socket(socket.AF_UNIX) as listener:
            listener.bind(str(address))
            listener.listen(1)
            listener.settimeout(6)
            hello = send("viewport_open", dict(session, **settings))
            try:
                need(hello["wire"] == (2 if expected == 56 else 3) and hello["format"] == "BGRA8"
                     and hello["cameraNavigation"] == int(expected >= 64)
                     and hello["selectionAxes"] == int(expected >= 140)
                     and hello.get("selectionOutline", 0) == int(expected > 140),
                     "Wire negotiation differs from the request")
                client, _ = listener.accept()
                with client, client.makefile("rb") as stream:
                    client.settimeout(6)
                    need(stream.read(32) == owner.encode("ascii"), "Unexpected camera owner")
                    state = send("editor_objects", dict(action="status", editorEpoch=epoch))
                    need(state["epoch"] == epoch and state["selection"] == selection
                         and state["revision"] == revision and state["playing"] is False
                         and state["dirty"] is False, "Selection or Editor revision changed")
                    projection = 0
                    if expected >= 140:
                        modes = state["handleModes"]
                        projection = modes["projection"]
                        need(modes["target"] == selection["id"] and modes["revision"] == revision
                             and modes["version"] == 1 and modes["blocked"] == "" and projection > 0,
                             "Selection lacks an authoritative handle projection")
                    frames, last = [], 0
                    for _ in range(12):
                        row = decode(stream.read(expected), expected, last, projection)
                        last = row["seq"]
                        pixels = stream.read(3686400)
                        need(len(pixels) == 3686400 and len(set(pixels[::4096])) > 1, "Short or empty Scene image")
                        if expected >= 140 and "projection" not in row:
                            continue
                        row["imageSha256"] = hashlib.sha256(pixels).hexdigest()
                        frames.append(row)
                        if len(frames) == 2:
                            break
                    need(len(frames) == 2, "No consecutive confirmed Scene images")
                    return dict(profile=name, frames=frames)
            finally:
                need(send("viewport_close", session)["closed"] is True, "Camera release unconfirmed")
    finally:
        address.unlink(missing_ok=True)
        endpoint.rmdir()


def run(root, pid, out):
    need(root.name == "Lab" and root.resolve(strict=True) == root and not (root / ".git").exists()
         and not out.is_relative_to(root) and not out.exists() and not out.is_symlink()
         and out.parent.resolve(strict=True) == out.parent and pid > 0, "Use an isolated Lab and a fresh report file")
    heartbeat = root / "Library/AgentBridge/heartbeat.json"
    for name in (".mags-disposable", SCENE, "Assets/Lantern.prefab", "Assets/Editor/PierLab.cs",
                 "Library/AgentBridge/heartbeat.json"):
        path = root / name
        need(path.is_file() and path.resolve() == path, "Missing or linked lab resource")
    for folder in ("inbox", "jobs", "outbox"):
        path = heartbeat.parent / folder
        need(path.resolve() == path, "Linked mailbox")
    for name in ("ViewportCommand.cs", "PreviewSelectionOutline.cs", "PreviewMeshSnap.cs"):
        path = Path("Packages/com.studio.agentbridge/Editor/Commands") / name
        need((root / path).resolve() == root / path and (root / path).read_bytes() ==
             (HERE.parents[1] / "crates/studio-templates/bundle" / path).read_bytes(),
             "Use the matching embedded selection bridge")

    def send(command, args):
        current = json.loads(heartbeat.read_text())
        need(current["pid"] == pid and current["isPlaying"] is False
             and Path(current["projectPath"]).resolve() == root, "Unexpected Editor PID or project")
        return call(root, command, args)

    ping = send("ping", {})
    epoch = ping["epoch"]
    need(ping["pid"] == pid and ping["unityVersion"] == "6000.5.10f1" and epoch and
         Path(ping["projectPath"]).resolve() == root, "Incorrect attached Editor")
    args = dict(action="snapshot", editorEpoch=epoch)
    before = send("editor_objects", args)
    selection = before["selection"]
    need(before["epoch"] == epoch and before["activeScene"] == SCENE and before["dirty"] is False
         and before["playing"] is False and selection and selection["name"] == "Pier Lantern"
         and selection["scene"] == SCENE and selection["id"].startswith("GlobalObjectId_")
         and sum(r["name"] == "Pier Lantern" for r in before["rows"]) == 2,
         "One saved Pier Lantern must be selected in clean North Pier")
    runs = []
    for case in PROFILES:
        runs.append(profile(send, epoch, selection, before["revision"], *case))
        time.sleep(.12)
    after = send("editor_objects", args)
    need(all(after[k] == before[k] for k in ("selection", "revision", "epoch", "activeScene",
                                              "dirty", "playing", "rows")), "Changed selection or hierarchy")
    result = dict(scope="attached Unity binary Scene stream", selectionUnchanged=True, profiles=runs)
    with out.open("x") as output:
        json.dump(result, output, indent=2)
    return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    actions = parser.add_subparsers(dest="mode", required=True)
    wire = actions.add_parser("wire")
    wire.add_argument("lab", type=Path)
    wire.add_argument("out", type=Path)
    wire.add_argument("--pid", type=int, required=True)
    actions.add_parser("paint").add_argument("log", type=Path)
    args = parser.parse_args()
    if args.mode == "paint":
        print(json.dumps(paint(args.log.read_text()), indent=2))
    else:
        print(json.dumps(run(args.lab.absolute(), args.pid, args.out.absolute()), indent=2))
