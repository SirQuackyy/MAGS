"""Native review/cancel/swap/restore with a synthetic, offline two-scene peer."""
import argparse
from concurrent.futures import ThreadPoolExecutor
import json
import secrets
import os
from pathlib import Path
import subprocess
import sys
import time

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from hierarchy_groups import publish
from review_inputs import need


def run(out, binary, capture, case=""):
    peer = None
    if case:
        from inclusion import InclusionPeer
        peer = InclusionPeer(case == "inclusion-stale", locate=case == "locate-active")
    root = out / "Scene order"
    bridge = root / "Library/AgentBridge"
    for path in (bridge / "inbox", bridge / "outbox", root / "Assets"):
        path.mkdir(parents=True)
    for name in (".mags-disposable", ".mags-order-peer"):
        (root / name).touch()
    identity = dict(projectPath=str(root), pid=os.getpid(), unityVersion="Profile fixture")
    original = ["Assets/North Pier.unity", "Assets/Harbour.unity"]
    scenes = list(original)
    state = dict(epoch="profiles", activeScene=original[0], playing=False, paused=False, dirty=False,
                 revision=1, treeRevision=1, assetRevision=37, selection=None)
    issued = []
    stamps = []
    seen = set()

    def respond(req):
        key = req["id"]
        name = req["command"]
        args = req["args"]
        need(req["protocol"] == 1 and key not in seen and req["role"] == "studio", "Duplicate or wrong sender")
        seen.add(key)
        if name == "ping":
            return dict(**identity, epoch=state["epoch"],
                        commands=["ping", "editor_objects", "build_preflight", "build_scene_order"])
        need(args["editorEpoch"] == state["epoch"], "Wrong Editor session")
        if name == "editor_objects":
            need(args["action"] in ("snapshot", "status"), "Unexpected edit")
            return dict(**state, rows=[], limited=False)
        if peer is not None:
            return peer.respond(name, args, log.read_text().splitlines())
        issued.append(name)
        stamp = ("a" if scenes == original else "b") * 64
        if name == "build_scene_order":
            need(args == {"editorEpoch": "profiles", "target": "macos", "from": 0, "to": 1, "stamp": stamp},
                 "Changed target, stale review, or wrong direction")
            need(len(stamps) < 2, "Unexpected duplicate write")
            stamps.append(stamp)
            scenes.reverse()
        else:
            need(name == "build_preflight" and args == {"editorEpoch": "profiles", "target": "macos"},
                 "Unexpected build, publish, or mutation")
        return dict(schema=1, target="macos", epoch="profiles", module=True, host=True, disabled=1,
                    orderStamp=("a" if scenes == original else "b") * 64,
                    scenes=[dict(index=i, path=p, found=True, dirty=False) for i, p in enumerate(scenes)])

    env = dict(PATH="/usr/bin:/bin", HOME=str(out), XDG_CONFIG_HOME=str(out / "prefs"),
               LANG="en_US.UTF-8", MAGS_EDITOR="1", MAGS_EDITOR_LAB=str(root),
               MAGS_CHECK_INPUT="build-order", MAGS_DISABLE_STREAM="1", MAGS_CHECK_DRAW="1",
               MAGS_ORDER_CAPTURE="1" if capture else "0",
               GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull)
    token = secrets.token_hex(16) if capture and case else None
    if case:
        env["MAGS_ORDER_CASE"] = case
    if token:
        env["MAGS_ORDER_CAPTURE_TOKEN"] = token
    screenshot = None
    confirmed = None
    cancel_step = peer.steps.index("order-cancel") if peer else 3
    cancel = f"MAGS_ORDER {cancel_step} order-cancel"
    log = out / "input.log"
    beat = bridge / "heartbeat.json"
    publish(beat, dict(**identity, protocol=1, utcMs=time.time_ns() // 1000000))
    with ThreadPoolExecutor(max_workers=1) as worker, log.open("x") as f, subprocess.Popen(
            [binary], env=env, cwd=out, stdout=f, stderr=subprocess.STDOUT) as proc:
        try:
            start = last = time.monotonic()
            while proc.poll() is None:
                now = time.monotonic()
                need(now - start < 55, "Native replay timed out")
                if now - last > .2:
                    publish(beat, dict(**identity, protocol=1, utcMs=time.time_ns() // 1000000))
                    last = now
                for path in (bridge / "inbox").glob("*.json"):
                    request = json.loads(path.read_text())
                    need(path.stem == request["id"], "Wrong request ID")
                    path.unlink()
                    publish(bridge / "outbox" / path.name, dict(protocol=1, id=path.stem, ok=True,
                                                              result=respond(request)))
                if capture and screenshot is None and cancel in log.read_text().splitlines():
                    need(not stamps and (peer is None or len(peer.operations) == 1), "Write before review")
                    # Keep serving heartbeats and reads while the PID-scoped capture runs.
                    screenshot = worker.submit(subprocess.run, [capture, str(proc.pid), str(out / "order.png")],
                                               timeout=5, check=True)
                if screenshot is not None and screenshot.done() and confirmed is None:
                    screenshot.result()
                    if token:
                        from inclusion import acknowledge
                        need(proc.poll() is None, "Lost the reviewed window during capture")
                        confirmed = acknowledge(root, proc.pid, token, case, peer, log.read_text().splitlines())
                    else:
                        confirmed = True
                time.sleep(.01)
        finally:
            if proc.poll() is None:
                proc.kill()
    if capture:
        need(screenshot is not None, "Did not observe Cancel before capture")
        screenshot.result()
    if peer is not None:
        from inclusion import captured_trace
        need(proc.returncode == 0, "Check the input log")
        lines = log.read_text().splitlines()
        proof = peer.verify(lines)
        captured_trace(lines, token, confirmed, peer)
        if confirmed:
            proof["reviewCaptureSha256"] = confirmed
        need(not list((bridge / "studio-receipts").iterdir()) and not list((root / "Assets").iterdir()),
             "Unresolved operation or asset change")
        (out / "verified.json").write_text(json.dumps(proof))
        print("PASS", case, proof)
        return
    need(proc.returncode == 0 and "MAGS_ORDER 8 finish" in log.read_text(), "Check native input log")
    need(issued == ["build_preflight", "build_scene_order", "build_preflight",
                    "build_scene_order", "build_preflight"] and scenes == original and len(stamps) == 2,
         "Unexpected writes or roll back")
    need(not list((bridge / "studio-receipts").iterdir()) and not list((root / "Assets").iterdir()),
         "Unresolved operation or asset change")
    (out / "verified.json").write_text(json.dumps(dict(issued=issued, restored=True,
                                                  source="native GPUI with synthetic peer")))
    print("PASS native review, cancel, two confirmed swaps, two rechecks, no build or publish")


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("out", type=Path)
    p.add_argument("--binary", required=True, type=Path)
    p.add_argument("--capture", type=Path)
    modes = p.add_mutually_exclusive_group()
    modes.add_argument("--inclusion", dest="case", action="store_const", const="inclusion")
    modes.add_argument("--inclusion-stale", dest="case", action="store_const", const="inclusion-stale")
    modes.add_argument("--locate-active", dest="case", action="store_const", const="locate-active")
    args = p.parse_args()
    args.out.mkdir()
    run(args.out.resolve(), args.binary.resolve(strict=True), args.capture, args.case or "")
