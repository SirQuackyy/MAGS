"""One unsaved probe placement in a clean, marked 47-row North Pier lab. Never open or save a scene."""
import argparse
import json
import os
from pathlib import Path
import re
import time

from lighting_sun import BUNDLE, NORTH, call, checked, digest, guard, need

COMMAND = "lighting_probes"
PREFIX = "Packages/com.studio.agentbridge/Editor/Commands/"
BRIDGE = tuple(PREFIX + n + ".cs" for n in ("LightingCommands", "LightingReview", "LightingProbes"))
NAMES = ("Studio Light Probes", "Studio Reflection Probes", "Reflection Probe 1")
PLAN = dict(columns=[[-.2,-2.0],[.2,-2.0]], heights=[1.0,2.5], maxProbes=4,
            reflection=[dict(center=[0,2,-2],size=[6,6,6])])


def snapshot(value, epoch, dirty):
    rows = value["rows"]
    need(value["epoch"] == epoch and value["activeScene"] == NORTH and not value["playing"]
         and value["dirty"] is dirty and value["limited"] is False
         and re.fullmatch("[0-9a-f]{32}",value["sceneSet"]) and type(value["revision"]) is int
         and len(rows) == (50 if dirty else 47) and len({r["id"] for r in rows}) == len(rows)
         and all(r["id"] and r["scene"] == NORTH for r in rows), "Changed Editor or unexpected probe hierarchy")
    by_name = {r["name"] for r in rows if r["depth"]==0}
    need({"Main Camera","Evening sun","Pier","Planks","Player","Bell","Sea"} <= by_name
         and sum(r["name"]=="Pier Lantern" and r["prefab"] for r in rows) == 2
         and sum(r["name"]=="Board" for r in rows) == 24, "Use the complete original North Pier fixture")
    base = [r for r in rows if r["name"] not in NAMES]
    need(len(base)==47 and all(r["id"].startswith("GlobalObjectId_") for r in base), "Unidentified original object")
    if dirty:
        added = [(r["name"],r["depth"],r["prefab"]) for r in rows if r["name"] in NAMES]
        need(added == [(NAMES[0],0,False),(NAMES[1],0,False),(NAMES[2],1,False)],
             "Unexpected probe roots or reflection child")
    return base


def review(info, scope, scene_hash):
    v = info["review"]
    need(v["scene"] == info["scene"] == NORTH and v["file"] == scene_hash and v["scope"] == scope
         and v["owned"] == "" and v["op"] == "place" and v["save"] is False
         and all(re.fullmatch("[0-9a-f]{32}",v[k]) for k in ("ticket","guid","dependency")),
         "Invalid or stale probe plan")
    return v


def verify_place(reply, expected):
    need(reply["saved"] is False and reply["assets"] == [] and reply["review"] == expected
         and reply["objects"] == list(NAMES[:2]) and reply["reflectionProbes"] == 1
         and 1 <= reply["lightProbes"] <= 4 and reply["columns"] == 2,
         "Unconfirmed or saved probe change")


def run(root, pid, out, allow_unsaved=False):
    need(allow_unsaved is True, "Requires --allow-unsaved-placement")
    guard(root,pid)
    need(not os.path.lexists(out) and not out.resolve().is_relative_to(root)
         and not os.path.lexists(root/"Assets/_Project") and not os.path.lexists(root/"Assets/_Project.meta"),
         "Choose a fresh results folder and unmodified North Pier project")
    marker = checked(root,"Library") / "MagsProbesIssued"
    need(not os.path.lexists(marker), "Probe test already requested. Do not retry.")
    def files():
        paths = list(checked(root,"Assets").rglob("*"))
        need(len(paths) < 2048 and not any(p.is_symlink() for p in paths)
             and sum(p.stat().st_size for p in paths if p.is_file()) < 256*1024*1024,
             "Unexpected lab files")
        return {p.relative_to(root).as_posix():digest(p) for p in paths if p.is_file()}
    original = files()
    def validate():
        guard(root,pid)
        need(all(digest(checked(root,rel))==digest(BUNDLE/rel) for rel in BRIDGE)
             and not list(checked(root,"Library/AgentBridge").glob("owned-probes-*"))
             and digest(checked(root,NORTH))==original[NORTH],"Bridge, probe ownership or scene changed")
    validate()
    ping=call(root,"ping",{})
    epoch=ping["epoch"]
    need(re.fullmatch("[0-9a-f]{32}",epoch) and {COMMAND,"editor_objects"} <= set(ping["commands"]),
         "Current attached Editor required")
    def send(command, action, **args):
        validate()
        return call(root,command,dict(editorEpoch=epoch,action=action,**args),timeout=60)
    def probe(action, **args):
        return send(COMMAND,action,save=False,**args)
    def state():
        return send("editor_objects","snapshot")
    initial=state()
    initial_rows=snapshot(initial,epoch,False)
    out.mkdir(mode=0o700)
    with marker.open("x") as f:
        json.dump(dict(pid=pid, epoch=epoch, scene=original[NORTH]),f)
    old=review(probe("reviewPlace"),initial["sceneSet"],original[NORTH])
    current=review(probe("reviewPlace"),initial["sceneSet"],original[NORTH])
    need(old["ticket"]!=current["ticket"] and dict(old,ticket=current["ticket"])==current,
         "Probe plan was reused or scene changed")
    # No grid on the negative request. Even a buggy stale guard must not
    # have a valid placement to execute. Require the actual stale rejection.
    try:
        probe("placeReviewed",review=old)
    except RuntimeError as error:
        need("probe review changed" in str(error), "Unexpected stale probe refusal")
    else:
        raise RuntimeError("Accepted superseded probe plan")
    untouched=state()
    need(snapshot(untouched,epoch,False)==initial_rows and untouched["revision"]==initial["revision"]
         and untouched["selection"]==initial["selection"] and files()==original,
         "Probe review changed the scene")
    result=probe("placeReviewed",review=current,plan=PLAN)
    verify_place(result,current)
    changed=state()
    need(snapshot(changed,epoch,True)==initial_rows and changed["revision"]>initial["revision"]
         and changed["selection"]==initial["selection"] and files()==original, "Unsafe to Undo")
    # No selection changes, second placement, clear or synthetic undo.
    undone=send("editor_objects","undo",revision=changed["revision"])
    need(undone["epoch"]==epoch and undone["activeScene"]==NORTH and undone["revision"]>changed["revision"],
         "Unexpected Undo result")
    time.sleep(.45)
    final=state()
    need(snapshot(final,epoch,False)==initial_rows and final["selection"]==initial["selection"]
         and files()==original, "Undo did not restore the exact clean fixture")
    validate()
    proof=dict(initialRows=47,placedRows=50,finalRows=47,sceneSha256=original[NORTH],
               assetsVerified=len(original),staleReviewRejected=True,lightProbes=result["lightProbes"],
               reflectionProbes=1,save=False,undoCount=1,finalDirty=False,ownershipFileCreated=False)
    with (out/"verified.json").open("x") as f:
        json.dump(proof,f,indent=2)
    return proof


if __name__ == "__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root",type=Path)
    parser.add_argument("--pid",type=int,required=True)
    parser.add_argument("--out",type=Path,required=True)
    parser.add_argument("--allow-unsaved-placement",action="store_true",required=True)
    args=parser.parse_args()
    print(json.dumps(run(args.root.absolute(),args.pid,args.out,args.allow_unsaved_placement)))
