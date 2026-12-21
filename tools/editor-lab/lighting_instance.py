"""Compare and edit a single linked sun in an isolated, freshly seeded North Pier Lab."""
import argparse
import json
import math
import os
from pathlib import Path
import re

from lighting_sun import BUNDLE, NORTH, SUN, call, checked, compare, digest, fingerprint, guard, need

PREFAB = "Assets/Evening sun.prefab"
BRIDGE = "Packages/com.studio.agentbridge/Editor/Commands/LightingStudyInstance.cs"
ASSETS = (NORTH, PREFAB, PREFAB+".meta", "Assets/Lantern.prefab", "Assets/PierPipeline.asset")


def instance(result,identity):
    link = result["instance"]
    need(set(link)=={"id","asset","count","overrides"} and link["asset"]=="Evening sun.prefab"
         and link["id"]==identity and identity.startswith("GlobalObjectId_")
         and type(link["count"]) is int and link["count"]==2
         and type(link["overrides"]) is int and 2<=link["overrides"]<=128,
         "Missing linked sun, shared instance or pre-existing overrides")


def light_fields(state,identity):
    def read(**fields):
        s=state()
        need(s["selection"]["id"]==identity and s["selection"]["prefab"] is True,
             "Expected the linked instance")
        return state("inspect",op="read",revision=s["revision"],id=identity,**fields)["inspector"]
    row,=[r for r in read()["components"] if r["type"]=="UnityEngine.Light"]
    need(row["prefabOrigin"]=="source" and row["enabled"] is True,"Unexpected inherited light")
    found={}
    for index in range(16):
        detail=read(key=row["key"],propertyPage=index)["detail"]
        need(detail["page"]==index and detail["key"]==row["key"],"Property identity changed")
        for field in detail["properties"]:
            if field["path"] in ("m_Intensity","m_BounceIntensity"):
                need(field["path"] not in found and field["override"] is True and field["kind"]=="float",
                     "Missing original prefab override")
                found[field["path"]]=field["value"]
        if len(found)==2 or index+1==detail["pages"]:
            break
    need(len(found)==2 and found["m_BounceIntensity"]==.4375,"Unrelated indirect lighting override changed")
    return found["m_Intensity"]


def observed(row,epoch,pid,index):
    label = ("Restore reviewed sun", "Apply reviewed sun")[index-1]
    need(row.get("epoch")==epoch and row.get("pid")==pid and type(row.get("group")) is int
         and row.get("redo") is False and row.get("siblingUnchanged") is True
         and type(row.get("samples")) is int and row["samples"]>0,
         "Wrong Undo session, event or observed sibling mutation")
    need(row.get("name")==label,"Undo did not reverse "+label)
    need(type(row.get("intensity")) in (float,int) and math.isclose(
        row["intensity"],3.5 if index==1 else 1.7,abs_tol=1e-5), "Wrong sun intensity inside Undo")


def run(root,pid,out):
    guard(root,pid)
    need(not os.path.lexists(out) and not out.resolve().is_relative_to(root), "Choose a fresh output folder outside Lab")
    need(checked(root,".mags-sun-instance").read_text()=="linked-instance-v1"
         and digest(checked(root,BRIDGE))==digest(BUNDLE/BRIDGE)
         and digest(checked(root,"Assets/Editor/PierSunLab.cs"))==digest(Path(__file__).parent/"Editor/PierSunLab.cs"),
         "Use a new, explicitly marked linked instance fixture")
    out.mkdir(mode=0o700)
    def sources():
        return {name:digest(checked(root,name)) for name in ASSETS}
    initial=sources()
    ping=call(root,"ping",{})
    epoch=ping["epoch"]
    need(epoch and {"lighting_study","editor_objects"}<=set(ping["commands"]), "Current attached commands required")

    def send(command,**args):
        guard(root,pid)
        return call(root,command,dict(editorEpoch=epoch,**args))
    def state(action="status", **args):
        s=send("editor_objects",action=action,**args)
        need(s["epoch"]==epoch and s["activeScene"]==NORTH and not s["playing"], "Active fixture changed")
        return s
    def select(identity):
        s=state("select",revision=state()["revision"],id=identity)
        need(s["selection"]["id"]==identity and s["selection"]["prefab"] is True, "Wrong selected instance")
        return s
    def read(name):
        row,=[r for r in first["rows"] if r["name"]==name and r["scene"]==NORTH and r["depth"]==0]
        need(row["prefab"] is True and row["id"].startswith("GlobalObjectId_"), "Expected a saved prefab root")
        return row["id"]

    first=state("snapshot")
    need(first["dirty"] is False and sum(r["name"]=="Pier Lantern" for r in first["rows"])==2,"Expected clean Pier fixture")
    active=read("Evening sun")
    twin=read("Reserve sun")
    need(active!=twin,"Ambiguous prefab identities")
    stamp=root/"Library/MagsSunInstanceIssued"
    need(not os.path.lexists(stamp),"This clone already ran the linked study")
    select(twin)
    sibling=fingerprint(state,twin)
    select(active)
    with stamp.open("x") as f:
        f.write(epoch)
    baseline=fingerprint(state,active)
    need(math.isclose(light_fields(state,active),1.7,abs_tol=1e-5),"Wrong initial intensity override")
    row=send("lighting_study",op="compare",sun=SUN)
    instance(row,active)
    proof=compare(root,row,epoch,out)
    need(state()["dirty"] is False and fingerprint(state,active)==baseline and sources()==initial,
         "Comparing touched a prefab or its instance")

    def refuse(op,ticket,identity):
        try:
            send("lighting_study",op=op,ticket=ticket,instanceId=identity)
        except RuntimeError as e:
            need("review changed" in str(e),"Unexpected refusal")
            return
        raise RuntimeError("Accepted the sibling identity or a missing binding")
    def change(op,ticket):
        value=send("lighting_study",op=op,ticket=ticket,instanceId=active)
        need(value["op"]==op and value["ticket"]==ticket and value["instanceId"]==active
             and value["epoch"]==epoch and value["scene"]==NORTH and value["saved"] is False,
             "Change receipt differs from the displayed instance")
        return value["restore"]
    def inspect(intensity,dirty):
        # Keep selection fixed. PierSunLab observes the sibling every frame
        # and on both Undo callbacks. Reinspect both components at the end.
        fields=fingerprint(state,active)
        need(state()["dirty"] is dirty and math.isclose(light_fields(state,active),intensity,abs_tol=.0001)
             and sources()==initial,"Dirty state, original overrides or source assets changed unexpectedly")
        return fields
    events=[]
    def undo():
        index=len(events)+1
        path=f"Library/MagsSunUndo{index}.json"
        need(not os.path.lexists(root/path),"Unexpected prior Undo event")
        result=state("undo",revision=state()["revision"])
        data=checked(root,path)
        need(data.is_file() and data.stat().st_size<=4096 and data.stat().st_nlink==1,"Invalid Undo observer file")
        row=json.loads(data.read_text())
        with (out/f"undo{index}.json").open("x") as f:
            json.dump(dict(row,returned=result["selection"]["light"],dirty=result["dirty"]),f)
        observed(row,epoch,pid,index)
        need(result["selection"]["id"]==active and math.isclose(
            result["selection"]["light"],row["intensity"],abs_tol=.0001),"Wrong target after Undo")
        events.append(row)

    refuse("apply",row["ticket"],"")
    refuse("apply",row["ticket"],twin)
    need(inspect(1.7,False)==baseline,"Rejected target changed the instance")
    ticket=change("apply",row["ticket"])
    changed=inspect(3.5,True)
    need(re.fullmatch("[0-9a-f]{32}",ticket) and ticket!=row["ticket"] and all(changed[k]!=baseline[k] for k in baseline),
         "The sun light and rotation were not both applied")
    refuse("restore",ticket,twin)
    need(inspect(3.5,True)==changed, "Wrong-target restore had an effect")
    need(change("restore",ticket)=="" and inspect(1.7,True)==baseline,"Original fields or overrides not restored")
    undo()
    need(inspect(3.5,True)==changed,"One Undo did not reverse only Restore")
    undo()
    need(inspect(1.7,False)==baseline,"One Undo did not reverse only Apply")
    need(events[0]["group"]!=events[1]["group"] and events[1]["samples"]>events[0]["samples"],
         "Expected separate Unity Undo groups with continued sibling observations")
    need(select(twin)["selection"]["light"]==1.125 and fingerprint(state,twin)==sibling,
         "A sibling component changed")
    select(active)
    final=state("snapshot")
    need(final["rows"]==first["rows"] and final["dirty"] is False and initial==sources(),
         "Hierarchy, asset or final clean state changed")
    proof.update(instances=2,otherInstanceUnchanged=True,preexistingOverrides=row["instance"]["overrides"],
                 prefabHash=initial[PREFAB],prefabMetaHash=initial[PREFAB+".meta"],sceneHash=initial[NORTH],
                 exactRestore=True,wrongIdentityRejected=True,indirectOverride=.4375,undos=2,undoEvents=events,finalDirty=False)
    with (out/"verified.json").open("x") as f:
        json.dump(proof,f,indent=2)
    return proof


if __name__=="__main__":
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("root",type=Path)
    p.add_argument("--pid",type=int,required=True)
    p.add_argument("--out",type=Path,required=True)
    args=p.parse_args()
    print(json.dumps(run(args.root.absolute(),args.pid,args.out)))
