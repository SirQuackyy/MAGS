"""Correlate pointer events, Unity camera receipts, changed pixels and GPUI paint."""
import json
import math
import re
import sys
from pathlib import Path


def require(value, why):
    if not value:
        raise ValueError(why)


def check(log):
    states = re.findall(r'^MAGS_CAMERA_TEST before=([\w-]+) tab=(\w+) dirty=false game=false selection=(\w+) enabled=(\w+)$',log,re.M)
    actions = ["orbit-view","pan-view","zoom-view","home-view"]
    expected = ["ctrl-1"] + actions*6 + ["browse-tools","world","lighting"] + actions[:3] + ["ctrl-1","home-view","finish"]
    require([s[0] for s in states]==expected, "Missing input or changed project/Play state")
    require(all(s[1]=="Lighting" for s in states[-6:-3]), "Tool did not stay open")
    require(len({s[2] for s in states})==1, "Gesture changed the selected object")
    require(all(s[3]=="true" for s in states if s[0] in actions), "Preview lost navigation")
    require("MAGS_RECEIPT" not in log and "interruption=" not in log, "Unexpected command or reconnect")
    inputs = [(kind,int(stamp)) for kind,stamp in re.findall(r'^MAGS_MOTION (\w+) 0 (\d+)$', log,re.M)]
    require([kind for kind,_ in inputs]==["Orbit","Pan","Zoom","Reset"]*7, "Wrong motion sequence")
    receipts = [(int(seq),int(sent),int(painted)) for seq,sent,painted in
                re.findall(r'^MAGS_VIEW 0 (\d+) (\d+) (\d+)$',log,re.M)]
    require([stamp for _,stamp in inputs]==[stamp for _,stamp,_ in receipts], "Receipt is missing, repeated or stale")
    pixels = {int(seq):(int(sent),int(fingerprint)) for seq,sent,fingerprint in
              re.findall(r'^MAGS_PIXELS 0 (\d+) (\d+) (\d+)$',log,re.M)}
    paint = {(int(seq),int(stamp)) for seq,stamp in re.findall(r'^MAGS_FRAME (\d+) \d+ (\d+)$',log,re.M)}
    before = [h for s,h in pixels.values() if not s]
    require(before, "No initial pixels")
    previous=before[-1]
    latencies=[]
    for i,(seq,sent,shown) in enumerate(receipts):
        require((seq,shown) in paint and shown>=sent, "This receipt was not painted")
        actual,h=pixels[seq]
        require(actual==sent and h!=previous,"Gesture was acknowledged without changing the sampled camera image")
        if inputs[i][0]=="Reset":
            require(h in before, "Reset did not restore the starting view")
        previous=h
        latencies.append(shown-sent)
    return dict(events=len(receipts),changed_frames=len(latencies),resets=7,
                p95_input_to_paint_ms=sorted(latencies)[math.ceil(len(latencies)*.95)-1],
                worst_ms=max(latencies),latencies_ms=latencies)


if __name__=="__main__":
    report=check(Path(sys.argv[1]).read_text())
    print(json.dumps(report,indent=2))
    if report["p95_input_to_paint_ms"]>=100:
        raise SystemExit("Camera response exceeded the 100 ms target")
