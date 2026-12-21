"""Exercise the attached Unity Undo stack without touching files outside the marked lab."""
from probe import call
from pathlib import Path
import sys, time
root = Path(sys.argv[1])
epoch = call(root, 'ping', {})['epoch']
def act(action, **kw):
    return call(root, "editor_objects", dict(editorEpoch=epoch, action=action, **kw))

snap = act("snapshot")
assert not snap["playing"] and snap["activeScene"] == "Assets/North Pier.unity" and not snap["dirty"]
ids = [v["id"] for v in snap["rows"] if v["name"]=="Pier Lantern"]
assert len(set(ids))==2
target = ids[0]
act("select", id=target, revision=snap["revision"])
time.sleep(.4)
times = []
for i in range(100):
    state = act("status")
    obj = state["selection"]
    assert not state["dirty"] and obj["id"] == target and obj["prefab"]
    assert abs(obj["rotation"][1]) < .01
    gesture = act("begin", id=target, revision=state["revision"])
    angle = i % 80 + 1
    start = time.monotonic()
    written = act("commit", id=target, revision=gesture["revision"], gesture=gesture["gesture"],
                  field="rotation", axis=1, value=angle)
    times.append((time.monotonic()-start)*1000)
    assert written["selection"]["id"] == target and written["dirty"]
    assert abs(written["selection"]["rotation"][1]-angle)<.01
    undo = act("undo", revision=act("status")["revision"])
    assert abs(undo["selection"]["rotation"][1])<.01 and not undo["dirty"]
    print("cycle", i+1, "restored", flush=True)
    time.sleep(.3)  # Allow delayed hierarchy notifications before resolving the next revision.
print("100 cycles verified, direct commit p95 ms",round(sorted(times)[94],1))
