"""Exercise native Hierarchy input with a private, two-scene protocol fixture.

This is a GPUI replay, not evidence of a Unity Editor run. The process can
only select fixture objects. No scene assets or external inputs are needed.
"""
import argparse
import json
import os
from pathlib import Path
import subprocess
import time

from review_inputs import need


def publish(path, payload):
    temporary = path.with_suffix(".tmp")
    temporary.write_text(json.dumps(payload))
    temporary.replace(path)


def run(out, binary):
    out = out.resolve()
    out.mkdir()
    project = out / "Hierarchy Fixture"
    mailbox = project / "Library/AgentBridge"
    for path in (mailbox / "inbox", mailbox / "outbox", project / "Assets"):
        path.mkdir(parents=True)
    for marker in (".mags-disposable", ".mags-hierarchy-fixture"):
        (project / marker).touch()
    scene = "Assets/North Pier.unity"
    epoch = "hierarchy-fixture"
    identity = dict(projectPath=str(project), pid=os.getpid(), unityVersion="Hierarchy fixture")
    names = ["Wharf", "Planks", "Rail", "Pier Lantern", "Pier Lantern", "Harbour", "Pier Lantern"]
    rows = [dict(name=name, id=f"fixture-{i}", scene=scene if i < 5 else "Assets/Harbour.unity",
                 depth=0 if i in (0, 5) else 1, prefab="Lantern" in name)
            for i, name in enumerate(names)]
    state = dict(epoch=epoch, activeScene=scene, dirty=False, playing=False, paused=False,
                 treeRevision=1, revision=1, selection=None)
    selected = []

    def respond(request):
        need(request["protocol"] == 1, "Wrong protocol")
        if request["command"] == "ping":
            return dict(**identity, epoch=epoch, commands=["ping", "editor_objects"])
        args = request["args"]
        need(request["command"] == "editor_objects" and args["editorEpoch"] == epoch,
             "Unexpected command or session")
        if args["action"] == "snapshot":
            return dict(**state, rows=rows, limited=False)
        if args["action"] == "select":
            need(args["revision"] == state["revision"], "Stale selection")
            i = next(i for i, row in enumerate(rows) if row["id"] == args["id"])
            parent = rows[0 if i < 5 else 5]["id"] if rows[i]["depth"] else ""
            state["selection"] = dict(**rows[i], parent=parent, dirty=False, position=[0, 0, 0],
                                      rotation=[0, 0, 0], scale=[1, 1, 1])
            state["revision"] += 1
            selected.append(i)
        else:
            need(args["action"] == "status", "Unexpected side effect")
        return state

    def heartbeat():
        publish(mailbox / "heartbeat.json", dict(**identity, protocol=1, utcMs=time.time_ns() // 1000000))

    prefs = str(project / "Library/Preferences")
    env = dict(PATH="/usr/bin:/bin", HOME=str(out), XDG_CONFIG_HOME=prefs, APPDATA=prefs,
               LANG="en_US.UTF-8", MAGS_EDITOR="1", MAGS_EDITOR_LAB=str(project),
               MAGS_CHECK_INPUT="hierarchy-groups", MAGS_DISABLE_STREAM="1", MAGS_CHECK_DRAW="1",
               GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull)
    log = out / "input.log"
    heartbeat()
    with log.open("x") as output, subprocess.Popen([binary.resolve(strict=True)], env=env, cwd=out,
                                                    stdout=output, stderr=subprocess.STDOUT) as proc:
        try:
            start = last = time.monotonic()
            while proc.poll() is None:
                now = time.monotonic()
                need(now - start < 65, "GPUI replay timeout")
                if now - last > .25:
                    heartbeat()
                    last = now
                for path in (mailbox / "inbox").glob("*.json"):
                    request = json.loads(path.read_text())
                    need(path.stem == request["id"], "Envelope mismatch")
                    path.unlink()
                    publish(mailbox / "outbox" / path.name,
                            dict(protocol=1, id=path.stem, ok=True, result=respond(request)))
                time.sleep(.01)
        finally:
            if proc.poll() is None:
                proc.kill()
    need(proc.returncode == 0, "MAGS failed")
    seen = [json.loads(s.removeprefix("MAGS_SCENE_GROUP ")) for s in log.read_text().splitlines()
            if s.startswith("MAGS_SCENE_GROUP ")]
    (out / "observations.json").write_text(json.dumps(dict(steps=seen, selected=selected), indent=2))
    need(len(seen) == 25 and seen[-1]["step"] == "finish", "Incomplete input replay")
    need(seen[2]["closed"] == [0] and seen[2]["rows"] == [5, 6]
         and seen[3]["closed"] == [0, 1] and not seen[3]["rows"], "Scene collapse failed")
    need(seen[5]["rows"] == [3, 4] and seen[6]["match"] == 4 and seen[7]["active"] == 4
         and seen[7]["closed"] == [1], "Folded sibling search or ID mismatch")
    need(seen[8]["closed"] == [0, 1] and seen[9]["closed"] == [1]
         and seen[9]["active"] == 4 and seen[10]["active"] == 0, "Reveal or parent failed")
    need(seen[11]["rows"] == [0] and seen[12]["cursor"] == 0 and seen[13]["closed"] == [0, 1]
         and seen[14]["closed"] == [1] and seen[16]["rows"] == list(range(5))
         and seen[17]["active"] == 1 and seen[18]["active"] == 2, "Arrow navigation failed")
    need(seen[20]["rows"] == [3, 4, 6] and seen[21]["closed"] == [1]
         and seen[23]["search"] and not seen[24]["search"], "Search scope or cancellation failed")
    need(selected == [4, 0, 1, 2] and not list((project / "Assets").iterdir()), "Unexpected project change")
    print("PASS native GPUI hierarchy fixture", len(seen), "observations, selection order", selected)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    parser.add_argument("--binary", required=True, type=Path)
    args = parser.parse_args()
    run(args.out, args.binary)
