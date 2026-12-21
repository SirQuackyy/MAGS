"""Attach the native MAGS Inspector to a real Unity Editor peer in a disposable lab."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import secrets
import subprocess
import time

from probe import call
from review_inputs import need


def sha(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def files(root):
    return {p.relative_to(root).as_posix(): sha(p) for d in ("Assets", "Packages", "ProjectSettings")
            for p in (root/d).rglob("*") if p.is_file()}


def alive_ready(root, process, nonce):
    ready = root/"Library/MagsGroupReady"
    path = root/"Library/AgentBridge/heartbeat.json"
    deadline = time.monotonic()+165
    while time.monotonic() < deadline:
        need(process.poll() is None, "Unity exited before confirming fixture and heartbeat")
        if ready.is_file() and path.is_file():
            try:
                info = json.loads(path.read_text())
            except json.JSONDecodeError:
                time.sleep(.1)
                continue
            if (ready.read_text() == f"{nonce}:{process.pid}" and info["pid"] == process.pid
                    and Path(info["projectPath"]).resolve() == root and info["protocol"] == 1
                    and info["unityVersion"] == "6000.5.10f1" and not info["isCompiling"]
                    and not info["isUpdating"] and not info["isPlaying"]):
                return info
        time.sleep(.2)
    raise TimeoutError("The marked Unity process did not report readiness")


def check(data):
    need(data["playing"] is False and data["dirty"] is False and data["selection"] is None,
         "Unity selection or scene state changed")
    group = data["selectionGroup"]
    need(group["count"] == 2 and {m["name"] for m in group["members"]} == {"Lantern A", "Lantern B"},
         "Wrong comparison selection")
    comp = group["componentComparison"]
    need(comp["limited"] is False and comp["missingSlots"] == 0, "Unexpected comparison status")
    rows = {r["name"]: r for r in comp["types"]}
    need(set(rows) == {"AudioSource","BoxCollider","Transform"}, "Unexpected component types")
    box = rows["BoxCollider"]
    need([box[k] for k in ("objects","min","max","total","enabled","disabled")] == [2,1,2,3,2,1],
         "Unity collider comparison disagreed")
    need([rows["AudioSource"][k] for k in ("objects","min","max")] == [1,0,1],
         "Unity partial comparison disagreed")
    return group


def run(root, unity, binary, capture, out, reopen=False):
    root, unity, binary, capture = [p.resolve(strict=True) for p in (root, unity, binary, capture)]
    out = out.resolve()
    need(root.name == "Lab" and (root/".mags-disposable").is_file()
         and not (root/".git").exists() and not (root/"Temp/UnityLockfile").exists()
         and not (root/"Library/AgentBridge/heartbeat.json").exists(),
         "Use the marked disposable live fixture")
    scene=root/"Assets/Group Inspector.unity"
    marker=root/".mags-group-component-live"
    start_args = []
    if reopen:
        need(out == root.parent/"reopen" and scene.is_file() and marker.is_file()
             and (root.parent/"driver.exit").read_text().strip() != "0", "Expected the prepared fixture")
    else:
        need(root.parent==out and not scene.exists(), "Expected a fresh fixture")
        start_args = ["-batchmode", "-nographics", "-agentbridgeServe"]
    nonce=secrets.token_hex(16)
    with marker.open("w" if reopen else "x") as f:
        f.write(nonce)
    stop=root/"Library/MagsGroupStop"
    env=dict(PATH="/usr/bin:/bin", XDG_CONFIG_HOME=str(out/"prefs"), APPDATA=str(out/"prefs"),
             LANG="en_US.UTF-8", MAGS_EDITOR="1", MAGS_EDITOR_LAB=str(root),
             MAGS_DISABLE_STREAM="1",
             GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull)
    with (out/"unity-launch.log").open("x") as editor_log, subprocess.Popen(
        [unity, *start_args, "-projectPath",root,
         "-executeMethod","GroupComponentBridgeLab.Reopen" if reopen else "GroupComponentBridgeLab.Open",
         "-logFile",out/"Editor.log"],
        stdout=editor_log,stderr=subprocess.STDOUT) as editor:
        try:
            h=alive_ready(root,editor,nonce)
            ping=call(root,"ping",{},timeout=8)
            need(ping["pid"]==editor.pid and ping["epoch"], "Editor identity changed")
            state_args=dict(action="status",editorEpoch=ping["epoch"])
            before=call(root,"editor_objects",state_args,timeout=8)
            group=check(before)
            sources=files(root)
            with (out/"mags.log").open("x") as log, subprocess.Popen(
                [binary],cwd=out,env=env,stdout=log,stderr=subprocess.STDOUT) as app:
                try:
                    time.sleep(5)
                    need(app.poll() is None and editor.poll() is None,"A fixture process exited before capture")
                    subprocess.run([capture,str(app.pid),out/"live-inspector.png"],check=True,timeout=6)
                    after=call(root,"editor_objects",state_args,timeout=8)
                    need(check(after)==group and before["revision"]==after["revision"] and files(root)==sources,
                         "Inspection changed the selected objects or project sources")
                finally:
                    if app.poll() is None:
                        app.terminate()
                        try:
                            app.wait(timeout=5)
                        except subprocess.TimeoutExpired:
                            app.kill()
                            app.wait(timeout=4)
            with stop.open("x") as f:
                f.write(nonce)
            need(editor.wait(timeout=20)==0,"Unity did not close cleanly")
            need(files(root)==sources,"Unity source changed on shutdown")
        finally:
            if editor.poll() is None:
                editor.terminate()
                try:
                    editor.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    editor.kill()
                    editor.wait(timeout=5)
    with (out/"verified.json").open("x") as f:
        json.dump(dict(scope="Native macOS GPUI with a real interactive Unity Editor peer" if reopen else "Native macOS GPUI with a real Unity batch Editor peer",
                       editor=h["unityVersion"],group=group,revision=before["revision"],
                       dirty=False,sourceFilesUnchanged=len(sources),
                       screenshotSha256=sha(out/"live-inspector.png-small.png")),f,indent=2)
    print("PASS real Unity bridge component comparison, native Inspector capture, unchanged selection and sources")


if __name__ == "__main__":
    cli=argparse.ArgumentParser(description=__doc__)
    for name in ("root","unity","binary","capture","out"):
        cli.add_argument("--"+name,type=Path,required=True)
    cli.add_argument("--reopen", action="store_true")
    run(**vars(cli.parse_args()))
