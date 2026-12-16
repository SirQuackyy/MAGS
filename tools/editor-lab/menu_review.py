"""Rotate through GPUI, call Unity's menu once in each direction, save and reopen."""
from pathlib import Path
import argparse
import hashlib
import json
import shutil
import subprocess
import time

from probe import call
from review_inputs import need


def run(args):
    lab = args.lab.resolve(strict=True)
    binary = args.binary.resolve(strict=True)
    helper = Path(__file__).with_name("ReviewEvidence.cs")
    need((lab / ".mags-disposable").is_file() and not (lab / ".git").exists()
         and (lab / "Assets/Editor/ReviewEvidence.cs").read_bytes() == helper.read_bytes(),
         "Requires an isolated unversioned North Pier lab with the test-only observer")
    out = args.out.resolve()
    out.mkdir()
    library = lab / "Library"
    source = lab / "Assets/North Pier.unity"
    meta = lab / "Assets/North Pier.unity.meta"
    prefab = lab / "Assets/Lantern.prefab"
    before = [f.read_bytes() for f in (meta, prefab)]
    ping = call(lab, "ping", {})
    need(ping["pid"] == args.pid and Path(ping["projectPath"]).resolve() == lab
         and ping["unityVersion"] == "6000.5.10f1", "Wrong attached editor")

    def obj(action, **kw):
        return call(lab, "editor_objects", dict(editorEpoch=ping["epoch"], action=action, **kw))

    def menu(command):
        request, result = library / "check-scene-menu", library / "scene-menu-result"
        need(not request.exists() and not result.exists(), "Reconcile previous menu action first")
        state = obj("status")
        need(not state["playing"] and state["activeScene"] == "Assets/North Pier.unity"
             and state["selection"]["id"] == target, "Scene, selection or mode changed")
        temporary = library / "menu-request-new"
        with temporary.open("x") as file:
            file.write(command)
        temporary.rename(request)
        for _ in range(160):
            if result.exists() and result.stat().st_size:
                reply = result.read_text()
                result.unlink()
                print("Unity menu", reply, flush=True)
                need(reply == command + ":True", "Unity refused the menu command")
                return
            time.sleep(.05)
        raise TimeoutError("Unknown menu outcome. Reconcile before another action")

    snap = obj("snapshot")
    need(not snap["playing"] and not snap["dirty"] and snap["activeScene"] == "Assets/North Pier.unity",
         "Expected clean Edit mode in North Pier")
    ids = [row["id"] for row in snap["rows"] if row["name"] == "Pier Lantern"]
    need(len(set(ids)) == 2 and ids[0] == snap["rows"][3]["id"]
         and all(x.startswith("GlobalObjectId_V1-") for x in ids), "Unexpected fixture identity")
    target, other = ids

    def inspect(identity, angle):
        state = obj("status")
        obj("select", id=identity, revision=state["revision"])
        selection = obj("status")["selection"]
        need(selection["id"] == identity and selection["prefab"] and abs(selection["rotation"][1]-angle) < .01,
             "Wrong object, prefab or rotation")

    inspect(other, 0)
    inspect(target, 0)
    shutil.copyfile(source, out / "before.unity")
    shutil.copyfile(meta, out / "scene.meta")
    env = dict(HOME=str(out), XDG_CONFIG_HOME=str(out / "preferences"),
               PATH="/usr/bin:/bin:/usr/sbin:/sbin", LANG="en_US.UTF-8",
               MAGS_EDITOR="1", MAGS_EDITOR_LAB=str(lab), MAGS_CHECK_DRAW="1",
               MAGS_CHECK_INPUT="observe-menu" if args.observe else "unity-menu", MAGS_DISABLE_STREAM="1")
    records = []
    log = out / "input.log"
    with log.open("x") as output, log.open() as stream:
        proc = subprocess.Popen([binary], cwd=out, env=env, stdout=output, stderr=subprocess.STDOUT)
        try:
            end = time.monotonic() + 90
            while time.monotonic() < end:
                line = stream.readline()
                if not line:
                    if proc.poll() is not None:
                        break
                    time.sleep(.05)
                    continue
                if not line.startswith("MAGS_MENU "):
                    continue
                record = json.loads(line.split(" ", 1)[1])
                need(record["id"] == target, "Selection changed")
                records.append(record)
                command = {"menu-undo": "Undo", "menu-redo": "Redo"}.get(record["step"])
                if command:
                    menu(command)
                elif args.observe and record["step"] in ("rotate", "ctrl-s"):
                    state = obj("status")
                    need(state["revision"] == record["revision"] and state["selection"]["id"] == target
                         and not state["playing"] and state["activeScene"] == "Assets/North Pier.unity",
                         "State changed after the desktop observation")
                    if record["step"] == "rotate":
                        need(not state["dirty"], "Scene changed before rotation")
                        gesture = obj("begin", id=target, revision=state["revision"])
                        obj("commit", id=target, revision=gesture["revision"], gesture=gesture["gesture"],
                            field="rotation", axis=1, value=25)
                    else:
                        need(state["dirty"] and abs(state["selection"]["rotation"][1] - 25) < .01,
                             "Expected the restored edit before save")
                        obj("save", id=target, revision=state["revision"])
            need(proc.wait(timeout=2) == 0, "GPUI exit failure")
        finally:
            if proc.poll() is None:
                proc.terminate()
                proc.wait(timeout=10)
    need([r["step"] for r in records] == ["scene", "e", "rotate", "menu-undo", "menu-redo", "ctrl-s", "finish"],
         "Incomplete native run. Inspect input.log")
    need([round(r["angle"]) for r in records] == [0, 0, 0, 25, 0, 25, 25]
         and [r["dirty"] for r in records] == [False, False, False, True, False, True, False],
         "Unexpected Undo, Redo or save")
    need(not obj("status")["dirty"], "Scene is still dirty")
    shutil.copyfile(source, out / "after.unity")
    menu("Reopen")
    time.sleep(.7)
    fresh = obj("snapshot")
    need(not fresh["dirty"] and [r["id"] for r in fresh["rows"] if r["name"]=="Pier Lantern"] == ids,
         "Saved identities changed on reopen")
    inspect(target, 25)
    inspect(other, 0)
    need(before == [f.read_bytes() for f in (meta, prefab)], "Scene identity or source prefab changed")
    hashes = {f: hashlib.sha256((out / f).read_bytes()).hexdigest()
              for f in ("before.unity", "after.unity", "scene.meta")}
    need(hashes["before.unity"] != hashes["after.unity"], "No persisted change")
    (out / "verified.json").write_text(json.dumps(dict(records=records, hashes=hashes, other=other, observer=args.observe), indent=2))
    source_label = "one bridge commit observed by GPUI" if args.observe else "one GPUI drag"
    print("PASS", source_label, "Unity menu Undo and Redo with no reselection, save, reopen, sibling and prefab")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("lab", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("--observe", action="store_true",
                        help="Use a separate bridge transaction and verify the inactive desktop receives each update")
    parser.add_argument("--pid", type=int, required=True)
    parser.add_argument("--binary", type=Path, default=Path("target/release/gamedev-studio"))
    run(parser.parse_args())
