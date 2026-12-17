"""Nine GPUI actions, each released only after observing the actual attached disposable Pier Editor."""
import argparse
import hashlib
import json
import math
import mmap
import os
from pathlib import Path
import re
import secrets
import subprocess
import sys
import threading
import time

from PIL import Image, ImageChops
from lighting_sun import NORTH, call, checked, digest, fingerprint, guard, need

STEPS = (("compare",0,.5), ("a",1,1.), ("b",3,0.), ("wipe",2,.5), ("drag",7,.72),
         ("center",2,.5), ("apply",4,.5), ("restore",4,.5), ("close",5,None))
INTENT = "Library/MagsSunInput.json"


def finite(value):
    return type(value) in (int,float) and math.isfinite(value)


def unique(pairs):
    need(len(dict(pairs))==len(pairs), "Repeated input receipt field")
    return dict(pairs)


def verify(lines,log,process,hold,observe,preview):
    events = (s.rstrip("\r\n") for s in lines if s.startswith("MAGS_SUN_"))
    def event(name,step):
        line = next(events,"")
        kind, _, raw = line.partition(" ")
        need(kind=="MAGS_SUN_"+name, f"Missing {name} at {step} ({kind})")
        data=json.loads(raw,object_pairs_hook=unique)
        need(type(data) is dict, "Expected a receipt")
        print(line,file=log,flush=True)
        return data
    pair = None
    for step,slot,split in STEPS:
        e=event("INPUT",step)
        need(set(e)=={"step","slot","x","to","y","mask"} and e["step"]==step and type(e["slot"]) is int
             and e["slot"]==slot and isinstance(e["mask"],list) and len(e["mask"])==4, f"Wrong input at {step}")
        left,top,right,bottom=e["mask"]
        x,y,end=e["x"],e["y"],e["to"]
        need(all(finite(v) for v in [x,y,end,left,top,right,bottom]) and x>0 and y>0
             and left+4<x<=end<right-4 and top+4<y<bottom-4
             and (end-x>20 if slot==7 else x==end), f"Missed GPUI control at {step}")
        s=event("STATE",step)
        phase = {"apply":"applied","restore":"restored","close":"closed"}.get(step,"reviewed")
        need(s.get("step")==step and s.get("phase")==phase, f"Wrong sun review state at {step}")
        if split is None:
            need(set(s)=={"step","phase"}, "Close retained images")
        else:
            need(set(s)=={"step","phase","split","a","b","meshes","camera","sun","from","to","fixed","preset","different"}
                 and finite(s["split"]) and abs(s["split"]-split)<.001 and s["camera"]=="Main Camera"
                 and s["sun"]=="Evening sun" and type(s["meshes"]) is int and 20<s["meshes"]<=2048
                 and finite(s["from"]) and math.isclose(s["from"],1.7,abs_tol=.0001) and s["to"]==3.5
                 and s["preset"]=="Pier sunset" and s["fixed"] is True and s["different"] is True
                 and all(re.fullmatch("[0-9a-f]{64}",s[k]) for k in ("a","b")) and s["a"]!=s["b"],
                 f"Incorrect matched pair at {step}")
            current = {k:s[k] for k in ("a","b","meshes")}
            if pair is None:
                pair = current
            need(pair==current, f"Changed image identity at {step}")
        if step=="center":
            p=event("PREVIEW",step)
            need(p=={"pid":process,"seconds":hold} and all(type(n) is int for n in p.values()),
                 "Preview PID or hold changed")
            preview(p)
        observe(step,pair)
    need(next(events,"")=="MAGS_SUN_DONE" and next(events,None) is None,"Unexpected dispatch or missing shutdown")
    print("MAGS_SUN_DONE", file=log)
    return dict(**pair, clicks=8, drags=1, verifiedSteps=9)


def evidence(root, out, existing, pair):
    shots=checked(root,"Library/AgentBridge/shots")
    names={file.name for file in shots.iterdir()} - existing
    ids={name[:-6] for name in names if re.fullmatch("[0-9a-f]{32}-[ab]\\.png",name)}
    need(len(ids)==1, "No unique matched pair in Library")
    ticket=ids.pop()
    images=[]
    for side in ("a","b"):
        name=f"{ticket}-{side}.png"
        need(name in names, "Reused old study image")
        p=checked(root, "Library/AgentBridge/shots/"+name)
        need(p.stat().st_size<=3_000_000 and digest(p)==pair[side],"Study PNG did not match the panel")
        data=p.read_bytes()
        need(hashlib.sha256(data).hexdigest()==pair[side], "Frame replaced during review")
        with Image.open(p) as im:
            need(im.format=="PNG" and im.size==(960,540), "Unexpected matched frame size")
            images.append(im.convert("RGB"))
        with (out/f"{side}.png").open("xb") as stream:
            stream.write(data)
    delta=sum(ImageChops.difference(*images).convert("L").histogram()[9:])
    need(delta>2500,"No visible change")
    return delta


def run(lab,binary,pid,out,preview_seconds):
    need(sys.platform=="darwin" and lab.is_absolute() and not lab.is_symlink() and not os.path.lexists(out)
         and type(preview_seconds) is int and 0<=preview_seconds<=15, "Use a fresh isolated Mac run")
    guard(lab,pid)
    binary=binary.resolve(strict=True)
    out=out.parent.resolve(strict=True)/out.name
    need(binary.is_file() and os.access(binary, os.X_OK) and not out.is_relative_to(lab)
         and not binary.is_relative_to(lab), "Keep binary and evidence outside the lab")
    with binary.open("rb") as f:
        need(f.read(4) in (b"\xcf\xfa\xed\xfe",b"\xca\xfe\xba\xbe",b"\xca\xfe\xba\xbf"),"Mac development binary required")
        with mmap.mmap(f.fileno(),0,access=mmap.ACCESS_READ) as data:
            for marker in (b"MAGS_SUN_INPUT_NONCE",b"MAGS_SUN_DONE",b"MAGS_SUN_PREVIEW",b"MAGS_SUN_STATE",b"lighting-sun"):
                need(data.find(marker)>=0,"Use a development app with the guarded sun replay")
            binary_sha=hashlib.sha256(data).hexdigest()
    need(not any(os.path.lexists(lab/name) for name in (INTENT,".mags-workspace.json","Design/lighting")),
         "Unexpected project settings or reused lease")
    folder=lab/".gamedev-studio"
    if os.path.lexists(folder):
        need(checked(lab,".gamedev-studio").is_dir(),"Invalid Studio folder")
        for file in folder.rglob("*"):
            need(not file.is_symlink() and (file.is_dir() or (file.is_file() and file.stat().st_nlink==1)),
                 "Linked Studio data")
    out.mkdir(mode=0o700)
    initial_files={n:digest(checked(lab,n)) for n in (NORTH, "Assets/Lantern.prefab","Assets/PierPipeline.asset")}
    existing={p.name for p in checked(lab,"Library/AgentBridge/shots").iterdir()}
    ping=call(lab,"ping",{})
    epoch=ping["epoch"]
    need(re.fullmatch("[0-9a-f]{32}",epoch) and {"editor_objects","lighting_study"}<=set(ping["commands"]),
         "No attached sun study")

    def state(action="status",**args):
        guard(lab,pid)
        current=call(lab,"editor_objects",dict(action=action,editorEpoch=epoch,**args))
        need(current["epoch"]==epoch and current["activeScene"]==NORTH and current["playing"] is False,
             "Editor changed during sun replay")
        return current

    scene=state("snapshot")
    need(not scene["dirty"] and sum(r["name"]=="Pier Lantern" for r in scene["rows"])==2
         and sum(r["name"]=="Main Camera" and r["depth"]==0 for r in scene["rows"])==1,"Expected clean North Pier")
    sun,=[r for r in scene["rows"] if r["name"]=="Evening sun" and r["depth"]==0 and r["scene"]==NORTH]
    selected=state("select",id=sun["id"],revision=scene["revision"])
    need(selected["dirty"] is False and math.isclose(selected["selection"]["light"],1.7,abs_tol=.0001),
         "Unexpected sun or Inspector state")
    clean=fingerprint(state,sun["id"])
    nonce=secrets.token_hex(16)
    lease=dict(pid=pid,epoch=epoch,scene=initial_files[NORTH],sun=sun["id"],nonce=nonce,
               expires=time.time_ns()//1_000_000+165000,hold=preview_seconds)
    with (lab/INTENT).open("x") as f:
        json.dump(lease,f)
    env=dict(PATH="/usr/bin:/bin:/usr/sbin:/sbin",LANG="en_US.UTF-8",HOME=str(out),
             XDG_CONFIG_HOME=str(out/"prefs"),XDG_DATA_HOME=str(out/"data"),
             GIT_CONFIG_NOSYSTEM="1",GIT_CONFIG_GLOBAL=os.devnull,GIT_ALLOW_PROTOCOL="",
             GIT_CEILING_DIRECTORIES=str(out),GIT_TERMINAL_PROMPT="0",
             MAGS_EDITOR="1",MAGS_EDITOR_LAB=str(lab),MAGS_EDITOR_START="lighting",
             MAGS_CHECK_INPUT="lighting-sun",MAGS_CHECK_DRAW="1",MAGS_DISABLE_STREAM="1",
             MAGS_SUN_INPUT_PID=str(pid),MAGS_SUN_INPUT_NONCE=nonce)
    measurements={}
    def preview(p):
        with (out/"preview.ready").open("x") as f:
            json.dump(p,f)
        print("MAGS_SUN_PREVIEW",json.dumps(p),flush=True)

    def observe(step,pair):
        s=state()
        intensity=3.5 if step=="apply" else 1.7
        dirty=step in ("apply","restore","close")
        need(s["dirty"] is dirty and s["selection"]["id"]==sun["id"]
             and math.isclose(s["selection"]["light"],intensity,abs_tol=.0001)
             and digest(checked(lab,NORTH))==initial_files[NORTH], f"Unexpected Editor result at {step}")
        if step=="compare":
            measurements["changedPixels"]=evidence(lab,out,existing,pair)
        if step in ("compare","center","apply","restore","close"):
            contents=fingerprint(state,sun["id"])
            if step=="apply":
                need(all(contents[key]!=clean[key] for key in clean), "Expected an edit to Light and Transform")
            else:
                need(contents==clean, f"Unexpected serialized sun at {step}")
        measurements[step]=dict(light=s["selection"]["light"],dirty=s["dirty"])
        with (out/f"observed-{step}").open("x") as f:
            f.write(nonce)

    with (out/"input.log").open("x") as log, subprocess.Popen([binary],cwd=out,env=env,
            stdout=subprocess.PIPE,stderr=subprocess.STDOUT,encoding="utf-8",errors="replace") as child:
        (out/"desktop.pid").write_text(str(child.pid))
        print("MAGS_SUN_DESKTOP_PID",child.pid,flush=True)
        timer=threading.Timer(145,child.kill)
        timer.start()
        try:
            result=verify(child.stdout,log,child.pid,preview_seconds,observe,preview)
            need(child.wait()==0,"Desktop exit failed")
        finally:
            timer.cancel()
            if child.poll() is None:
                child.kill()
    need(initial_files=={n:digest(checked(lab,n)) for n in initial_files} and
         checked(lab,".gamedev-studio/studio.db").is_file(), "The lab saved an asset or never opened Studio")
    result.update(editorPid=pid,desktopPid=child.pid,binary=binary_sha,measurements=measurements,
                  verifiedRestoredFields=True, assetsUnchanged=True, finalDirty=True)
    with (out/"verified.json").open("x") as f:
        json.dump(result,f,indent=2)
    return result


if __name__=="__main__":
    p=argparse.ArgumentParser(description=__doc__)
    for name in ("lab","binary","out"):
        p.add_argument("--"+name,type=Path,required=True)
    p.add_argument("--pid",type=int,required=True)
    p.add_argument("--preview-seconds",type=int,choices=range(16),default=0)
    print(json.dumps(run(**vars(p.parse_args()))))
