"""Replay group Inspector input with a disposable simulated bridge peer."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import secrets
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


def run(binary, output, capture, edit=False):
    binary = binary.resolve(strict=True)
    capture = capture.resolve(strict=True)
    output = output.resolve()
    output.mkdir(mode=0o700)
    root = output / "Project"
    mailbox = root / "Library/AgentBridge"
    for path in (mailbox/"inbox", mailbox/"outbox", root/"Assets"):
        path.mkdir(parents=True)
    mode = "group-boolean" if edit else "group-components"
    epoch = "group-boolean-fixture" if edit else EPOCH
    marker = ".mags-group-boolean-fixture" if edit else ".mags-group-component-fixture"
    for marker in (".mags-disposable", marker):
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
    if edit:
        summary.update(missingSlots=0, objectsWithMissing=0)
        summary["types"] = [dict(summary["types"][0], max=1, total=2,
                                 enabled=2, disabled=0)]
    state = dict(epoch=epoch, activeScene=scene, dirty=False, playing=False, paused=False,
                 treeRevision=1, revision=1, selection=None, groupSelection=1,
                 selectionGroup=dict(count=2, primary=members[0]["id"], members=members, componentComparison=summary))
    if edit:
        state["editGroupBoolean"] = 1
    identity = dict(projectPath=str(root), pid=os.getpid(), unityVersion="Inspector fixture")
    prefs = str(root/"Library/Preferences")
    env = dict(PATH="/usr/bin:/bin", XDG_CONFIG_HOME=prefs, APPDATA=prefs, LANG="en_US.UTF-8",
               MAGS_EDITOR="1", MAGS_EDITOR_LAB=str(root), MAGS_CHECK_INPUT=mode,
               MAGS_DISABLE_STREAM="1", MAGS_CHECK_DRAW="1", GIT_CONFIG_NOSYSTEM="1",
               GIT_CONFIG_GLOBAL=os.devnull)

    def heartbeat():
        publish(mailbox/"heartbeat.json", dict(**identity, protocol=1, utcMs=time.time_ns()//1000000))

    seen = []
    writes = []
    pending = None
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
                        result = dict(**identity, epoch=epoch, commands=["ping", "editor_objects"])
                    else:
                        args = request["args"]
                        need(request["command"] == "editor_objects" and args["editorEpoch"] == epoch,
                             "Unexpected command or foreign request")
                        action = args["action"]
                        if action in ("snapshot", "status"):
                            seen.append(action)
                            result = dict(**state, rows=members, limited=False) if action == "snapshot" else state
                        else:
                            expected = [member["id"] for member in members]
                            need(edit and action == "editGroupBoolean" and len(writes) < 4
                                 and args["stage"] == ("review", "cancel", "review", "apply")[len(writes)]
                                 and args["type"] == "UnityEngine.BoxCollider" and args["field"] == "isTrigger"
                                 and args["value"] is True and args["expected"] == expected
                                 and args["expectedEpoch"] == epoch and args["revision"] == 1
                                 and args["treeRevision"] == 1, "Wrong group edit")
                            stage = args["stage"]
                            if stage == "review":
                                pending = dict(token=secrets.token_hex(16), field="isTrigger", value=True,
                                    targets=[dict(id=item, key=f"component:{i}", slot=2, before=i==1)
                                             for i, item in enumerate(expected)])
                                result = dict(state, groupBooleanResult=pending)
                            else:
                                need(pending is not None and args["token"] == pending["token"]
                                     and args["targets"] == pending["targets"], "Review receipt changed")
                                if stage == "apply":
                                    state.update(revision=2, dirty=True)
                                    result = dict(state, groupBooleanResult=dict(pending, applied=True, changed=1))
                                else:
                                    result = dict(state, groupBooleanResult=dict(cancelled=True))
                                pending = None
                            writes.append(stage)
                    path.unlink()
                    publish(mailbox/"outbox"/path.name,
                            dict(protocol=1, id=path.stem, ok=True, result=result))
                capture_mark = "MAGS_GROUP_BOOLEAN_REVIEW_PAINTED" if edit else "MAGS_COMPONENT_COMPARISON "
                if not shot.exists() and capture_mark in log.read_text():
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
    if edit:
        need(writes == ["review", "cancel", "review", "apply"] and "snapshot" in seen
             and shot.is_file() and "MAGS_GROUP_BOOLEAN_INPUT_PASS" in log.read_text(),
             "Group edit did not complete native review and input")
    else:
        need(data == [EXPECTED] and "snapshot" in seen and shot.is_file(),
             "Component comparison did not paint correctly")
    need(not any((root/"Assets").iterdir()), "Fixture project changed")
    scope = "Native GPUI, simulated Unity review and Apply" if edit else "Native GPUI, simulated Unity, read only"
    (output/"verified.json").write_text(json.dumps(
        dict(scope=scope, painted=data or shot.name, requests=seen, edits=writes), indent=2)+"\n")
    if edit:
        print("PASS native Inspector Review, Cancel, Review and Apply with exact mixed group receipt")
    else:
        print("PASS native Inspector component counts, partial types, mixed enabled state and missing scripts")


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("output",type=Path)
    cli.add_argument("--binary",type=Path,required=True)
    cli.add_argument("--capture",type=Path,required=True)
    cli.add_argument("--edit", action="store_true")
    args=cli.parse_args()
    run(args.binary,args.output,args.capture,args.edit)
