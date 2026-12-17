"""Render a group component comparison with a disposable read-only bridge peer."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import time

from hierarchy_groups import publish
from review_inputs import need

EPOCH = "group-component-fixture"
EXPECTED = {
    "names": ["BoxCollider", "Light"],
    "counts": ["1–2 per object", "1/2 objects"],
    "enabled": ["2 enabled · 1 disabled", "Enabled"],
    "missing": 1,
    "memberCount": 2,
}


def run(binary, output, capture):
    binary = binary.resolve(strict=True)
    capture = capture.resolve(strict=True)
    output = output.resolve()
    output.mkdir(mode=0o700)
    root = output / "Project"
    mailbox = root / "Library/AgentBridge"
    for path in (mailbox/"inbox", mailbox/"outbox", root/"Assets"):
        path.mkdir(parents=True)
    for marker in (".mags-disposable", ".mags-group-component-fixture"):
        (root/marker).touch(exist_ok=False)
    scene = "Assets/Inspector Lab.unity"
    members = [dict(id=f"fixture:{i}", name=f"Lantern {i}", scene=scene, depth=0, parent="",
                    position=[i, 0, 0], rotation=[0, 0, 0], scale=[1, 1, 1], dirty=False,
                    activeSelf=True, prefab=False, overrides=False) for i in (1, 2)]
    summary = dict(limited=False, missingSlots=1, objectsWithMissing=1, types=[
        dict(name="BoxCollider", type="UnityEngine.BoxCollider", assembly="UnityEngine.PhysicsModule",
             objects=2, min=1, max=2, total=3, enabled=2, disabled=1, withoutToggle=0),
        dict(name="Light", type="UnityEngine.Light", assembly="UnityEngine.CoreModule",
             objects=1, min=0, max=1, total=1, enabled=1, disabled=0, withoutToggle=0),
    ])
    state = dict(epoch=EPOCH, activeScene=scene, dirty=False, playing=False, paused=False,
                 treeRevision=1, revision=1, selection=None, groupSelection=1,
                 selectionGroup=dict(count=2, primary=members[0]["id"], members=members, componentComparison=summary))
    identity = dict(projectPath=str(root), pid=os.getpid(), unityVersion="Inspector fixture")
    prefs = str(root/"Library/Preferences")
    env = dict(PATH="/usr/bin:/bin", XDG_CONFIG_HOME=prefs, APPDATA=prefs, LANG="en_US.UTF-8",
               MAGS_EDITOR="1", MAGS_EDITOR_LAB=str(root), MAGS_CHECK_INPUT="group-components",
               MAGS_DISABLE_STREAM="1", MAGS_CHECK_DRAW="1", GIT_CONFIG_NOSYSTEM="1",
               GIT_CONFIG_GLOBAL=os.devnull)

    def heartbeat():
        publish(mailbox/"heartbeat.json", dict(**identity, protocol=1, utcMs=time.time_ns()//1000000))

    seen = []
    log = output/"input.log"
    shot = output/"comparison.png"
    heartbeat()
    with log.open("x") as stream, subprocess.Popen([binary], cwd=output, stdout=stream,
            stderr=subprocess.STDOUT, env=env) as process:
        try:
            deadline = time.monotonic()+35
            last = 0
            while process.poll() is None:
                now = time.monotonic()
                need(now < deadline, "Inspector fixture timed out")
                if now-last > .25:
                    heartbeat()
                    last = now
                for path in (mailbox/"inbox").glob("*.json"):
                    request = json.loads(path.read_text())
                    need(request["protocol"] == 1 and request["id"] == path.stem, "Invalid envelope")
                    if request["command"] == "ping":
                        result = dict(**identity, epoch=EPOCH, commands=["ping", "editor_objects"])
                    else:
                        args = request["args"]
                        need(request["command"] == "editor_objects" and args["editorEpoch"] == EPOCH
                             and args["action"] in ("snapshot", "status"), "Unexpected write or foreign request")
                        seen.append(args["action"])
                        result = dict(**state, rows=members, limited=False) if args["action"]=="snapshot" else state
                    path.unlink()
                    publish(mailbox/"outbox"/path.name,
                            dict(protocol=1, id=path.stem, ok=True, result=result))
                if not shot.exists() and "MAGS_COMPONENT_COMPARISON " in log.read_text():
                    subprocess.run([capture,str(process.pid),shot],check=True,timeout=5,stdout=subprocess.DEVNULL)
                time.sleep(.03)
            need(process.returncode == 0, "Abnormal fixture exit")
        finally:
            if process.poll() is None:
                process.terminate()
                try:
                    process.wait(timeout=3)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait(timeout=3)
    data = [json.loads(line.split(" ",1)[1]) for line in log.read_text().splitlines()
            if line.startswith("MAGS_COMPONENT_COMPARISON ")]
    need(data == [EXPECTED] and "snapshot" in seen and shot.is_file(), "Component comparison did not paint correctly")
    need(not any((root/"Assets").iterdir()), "Fixture project changed")
    (output/"verified.json").write_text(json.dumps(dict(scope="Native GPUI, simulated Unity, read only",
                painted=data[0], requests=seen),indent=2)+"\n")
    print("PASS native Inspector component counts, partial types, mixed enabled state and missing scripts")


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("output",type=Path)
    cli.add_argument("--binary",type=Path,required=True)
    cli.add_argument("--capture",type=Path,required=True)
    args=cli.parse_args()
    run(args.binary,args.output,args.capture)
