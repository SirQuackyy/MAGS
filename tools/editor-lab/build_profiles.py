"""Native Build Profiles replay with an offline, read-only protocol peer.

Use a debug-assertion desktop binary. Only a fresh output directory is
accepted. The peer rejects all builds, installs, play and publish requests.
"""
import argparse
import json
import os
from pathlib import Path
import subprocess
import time

from hierarchy_groups import publish
from review_inputs import need


def run(out, binary):
    out = out.resolve()
    out.mkdir()
    root = out / "Profile Fixture"
    bridge = root / "Library/AgentBridge"
    for path in (bridge / "inbox", bridge / "outbox", root / "Assets"):
        path.mkdir(parents=True)
    for marker in (".mags-disposable", ".mags-profile-fixture"):
        (root / marker).touch()
    identity = dict(projectPath=str(root), pid=os.getpid(), unityVersion="Fixture")
    scene = "Assets/North Pier.unity"
    state = dict(epoch="profiles", activeScene=scene, playing=False, paused=False, dirty=False,
                 revision=1, treeRevision=1, assetRevision=37, selection=None)
    rows = [dict(name=n, id=f"item-{i}", depth=0, scene=scene)
            for i, n in enumerate(["Camera", "Light", "Wharf", "Pier Lantern"])]
    requests = []
    pings = 0
    late = []

    def respond(request):
        nonlocal pings
        need(request["protocol"] == 1, "Unexpected protocol")
        if request["command"] == "ping":
            pings += 1
            commands = ["ping", "editor_objects"]
            if pings != 4:  # The iOS check attaches to a legacy peer.
                commands.append("build_preflight")
            return dict(**identity, epoch=state["epoch"], commands=commands)
        args = request["args"]
        need(args["editorEpoch"] == state["epoch"], "Wrong session")
        if request["command"] == "editor_objects":
            need(args["action"] in ("snapshot", "status"), "Unexpected Unity operation")
            return dict(**state, rows=rows, limited=False) if args["action"] == "snapshot" else state
        need(request["command"] == "build_preflight" and set(args) == {"target", "editorEpoch"},
             "Build, signing or another side effect attempted")
        target = args["target"]
        requests.append(target)
        scenes = [dict(index=i, path=f"Assets/Scenes/Level-{i}.unity",
                       found=i != 5, dirty=i == 2) for i in range(7)]
        scenes[1]["path"] = scene
        if target == "macos":
            scenes = scenes[:2]
        return dict(schema=1, epoch=state["epoch"],
                    target="android" if target == "linux64" else target,
                    module=target != "android", host=True, disabled=3, scenes=scenes)

    def heartbeat():
        publish(bridge / "heartbeat.json", dict(**identity, protocol=1, utcMs=time.time_ns() // 1000000))

    prefs = str(root / "Library/Preferences")
    env = dict(PATH="/usr/bin:/bin", HOME=str(out), XDG_CONFIG_HOME=prefs, APPDATA=prefs,
               LANG="en_US.UTF-8", MAGS_EDITOR="1", MAGS_EDITOR_LAB=str(root),
               MAGS_CHECK_INPUT="build-profiles", MAGS_DISABLE_STREAM="1", MAGS_CHECK_DRAW="1",
               GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull)
    log = out / "input.log"
    heartbeat()
    with log.open("x") as output, subprocess.Popen([binary.resolve(strict=True)], env=env, cwd=out,
                                                    stdout=output, stderr=subprocess.STDOUT) as proc:
        try:
            start = last = time.monotonic()
            while proc.poll() is None:
                now = time.monotonic()
                need(now - start < 70, "Desktop replay timed out")
                if now - last > .25:
                    heartbeat()
                    last = now
                for path in (bridge / "inbox").glob("*.json"):
                    request = json.loads(path.read_text())
                    need(path.stem == request["id"], "Envelope mismatch")
                    path.unlink()
                    payload = dict(protocol=1, id=path.stem, ok=True, result=respond(request))
                    receipt = bridge / "outbox" / path.name
                    if request["args"].get("target") == "windows64":
                        late.append((receipt, payload))
                    else:
                        publish(receipt, payload)
                    if request["args"].get("target") == "macos" and late:
                        publish(*late.pop())
                time.sleep(.01)
        finally:
            if proc.poll() is None:
                proc.kill()
    need(proc.returncode == 0, "MAGS failed")
    seen = [json.loads(s.removeprefix("MAGS_BUILD_PROFILE ")) for s in log.read_text().splitlines()
            if s.startswith("MAGS_BUILD_PROFILE ")]
    (out / "observations.json").write_text(json.dumps(dict(steps=seen, checks=requests), indent=2))
    need(len(seen) == 24 and seen[-1]["step"] == "finish", "Incomplete replay")
    need(all(r["tab"] == "Ship" for r in seen[2:23]) and seen[-1]["tab"] == "Home", "Wrong route")
    need(seen[4]["target"] == "android" and seen[4]["blocker"] == "Support"
         and seen[5]["detail"] == "Support" and seen[6]["detail"] == "Signing", "Support or signing drill-in failed")
    need(seen[8]["target"] == "webgl" and seen[8]["blocker"] == "Scenes" and seen[8]["count"] == 7
         and seen[8]["disabled"] == 3 and seen[8]["missing"] == 5 and seen[8]["dirty"] == 2,
         "Enabled order, missing or unsaved state lost")
    need([s["page"] for s in seen[9:13]] == [1, 0, 1, 0] and seen[12]["detail"] == "Summary",
         "Could not jump to a missing scene then page through the list")
    need(seen[14]["issue"] == "Unsupported" and not seen[14]["checked"], "Legacy bridge misreported")
    need(seen[17]["issue"] == "Invalid" and not seen[17]["checked"], "Wrong target accepted")
    need(seen[19]["pending"] and not seen[20]["checked"] and seen[21]["target"] == "macos"
         and seen[21]["checked"] and seen[22]["count"] == 2 and not seen[22]["blocker"]
         and seen[22]["detail"] == "Scenes" and not late, "Late Windows result replaced macOS")
    need(requests == ["android", "webgl", "linux64", "windows64", "macos"], "Unexpected request count")
    need(not list((root / "Assets").iterdir()), "Project changed")
    print("PASS Build Profiles GPUI", len(seen), "observations, five read-only checks, no builds")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    parser.add_argument("--binary", type=Path, required=True)
    args = parser.parse_args()
    run(args.out, args.binary)
