"""Validate in-window Scene camera input and release boundaries in the pier lab."""
import re
import sys
from pathlib import Path


def check(log):
    def require(value, why):
        if not value:
            raise ValueError(why)
    events = re.findall(r'^MAGS_FLY_TEST before=([\w-]+) tab=Home drag=(\w+) tool=(\d+) dirty=false game=false ack=(\d+)$',log,re.M)
    steps = ("ctrl-1 alt-pan-view dolly-view fly-down w r t y shift-d up release-d a release-a s release-s q release-q "
             "e release-e zoom-view w fly-up wait up fly-down w escape fly-up up fly-down w prompt fly-up up ctrl-1 finish")
    require([e[0] for e in events]==steps.split(), "Missing event, scene write or unexpected Play transition")
    require(len({e[2] for e in events})==1, "A fly key changed the transform tool")
    require(all(e[1] == 'true' for e in events if e[0] in ('r', 't', 'y', 'shift-d')),
            "A tool shortcut ended the fly gesture")
    keys=re.findall(r'^MAGS_FLY (\w) (\w+) (\d+) (\w+)$',log,re.M)
    require([int(k[2]) for k in keys]==[1,9,8,0,2,0,4,0,16,0,32,0,1,1,1], "Movement state did not match key down and up")
    require(keys[1][3]=='true' and keys[2][3]=='false',"Boost did not clear")
    require([e[1] for e in events if e[0]=="fly-up"]==['true','false','false'], "Escape or focus loss failed to release")
    for a,b in [(22,23),(27,28),(32,35)]:
        require(all(e[1]=='false' and e[3]==events[a][3] for e in events[a:b+1]), "Motion continued after release")
    require(len({e[3] for e in events})>=14, "Missing camera responses")
    require("MAGS_RECEIPT" not in log, "Unexpected non-camera mutation")
    require(re.findall(r'^MAGS_MOTION (\w+)',log,re.M)[:3]==['Pan','Zoom','Look'], "Incorrect alternate gestures")
    print("Pan, dolly, look, six fly keys, tool lock, boost, mouse up, Escape and text focus passed")


if __name__=='__main__':
    check(Path(sys.argv[1]).read_text())
