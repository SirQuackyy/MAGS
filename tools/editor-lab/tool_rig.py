"""Check exact camera projections and transition samples from a disconnected desktop."""
import json
import math
from review_inputs import need

STEPS = "ctrl-k type enter rig-example rig-aim rig-half rig-reverse rig-platform rig-tall rig-square rig-wide finish".split()


def verify_rig(log):
    need(not any(s in log for s in ("MAGS_RECEIPT", "panicked at", "MAGS_CHECK_FAILED")), "Unexpected camera execution or focus loss")
    nav, inputs = [[json.loads(line[len(k):]) for line in log.splitlines() if line.startswith(k)]
                   for k in ("MAGS_FAVORITE ", "MAGS_RIG ")]
    need([row["step"] for row in nav] == [row["step"] for row in inputs] == STEPS, "Missing camera observation")
    for i, (screen, row) in enumerate(zip(nav, inputs)):
        need(screen["still"] is True and screen["palette"] is (i in (1, 2)), "Lost the Scene still or palette")
        if i == 2:
            need(screen["first"] == "camera_rig", "Wrong camera result")
        if i >= 3:
            need(screen["tab"] == "Cameras" and screen["detail"] == "camera_rig", "Wrong camera dock")
        need(row["empty"] is True and row["click"] is (3 <= i < 11), "Unexpected input or changed draft")
        r = row["report"]
        if i < 4:
            need(r is None, "Early camera report")
            continue
        need(isinstance(r, dict) and r["intact"] is True, "Camera inputs changed")
        aspect = [0, 0, 0, 0, 0, 3, 2, 1][i-4]
        ratio = [16/9, 16/9, 1., 9/16][aspect]
        source = "explore" if i <= 6 else "aim" if i == 7 else "run"
        target = "combat" if i == 4 else "aim" if i <= 6 else "explore" if i == 7 else "arena"
        seconds = {"combat":.6, "aim":.15, "explore":.25, "arena":.4}[target]
        if target == "arena":
            height = 17.
        else:
            distance, fov = {"combat":(3.5,55), "aim":(1.8,40), "explore":(4.5,60)}[target]
            height = 2 * distance * math.tan(math.radians(fov)/2)
        need(r["source"] == source and r["target"] == target and r["time"] == (2 if i == 6 else 4)
             and r["preset"] == (2 if i >= 8 else 0) and r["aspect"] == aspect, "Wrong selected camera state")
        need(r["style"] == ("ease-out" if target == "aim" else "ease-in-out"), "Wrong director blend")
        need(isinstance(r["view"], list) and len(r["view"]) == 2, "Missing camera frame")
        for actual, want in zip([r["weight"],r["seconds"],r["ratio"],*r["view"]],
                                [.75 if i == 6 else 1.,seconds,ratio,height*ratio,height]):
            need(type(actual) in (int,float) and math.isclose(actual, want, rel_tol=2e-6), "Camera measurement changed")
    return inputs
