"""Synthetic paint/input evidence only. Never start the desktop."""
import json
from copy import deepcopy
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
import tool_drag as lab


def rows():
    tools = [dict(below=False, side_fraction=.5, lower_fraction=.48) for _ in range(3)]
    state = dict(active="Studio", version=1, presetRevision=2, ratios=[{"left":.19}]*3, tools=tools)
    side = "right"
    stamp = None
    trace = []
    boxes = {
        "left": ([245, 80, 633, 800], [638, 135, 1020, 773]),
        "right": ([638, 80, 1020, 800], [245, 135, 633, 773]),
        "top": ([245, 80, 1020, 402], [245, 470, 1020, 773]),
        "bottom": ([245, 457, 1020, 800], [245, 135, 1020, 429]),
    }
    for i,(edge,step) in enumerate(lab.STEPS):
        if step == "placed" and edge != "cancel":
            side = edge
            tools[0]["below"] = side in ("top", "bottom")
            if side in ("top", "left"):
                tools[0]["leading"] = True
            else:
                tools[0].pop("leading", None)
            stamp = str(i)
        panel, scene = boxes[side]
        x, y = panel[:2]
        title = [x+6, y+3, x+84, y+25]
        a, b, c, d = scene
        edges = [[a, b+20, a+86, d-91], [c-86, b+20, c, d-91],
                 [a, b-60, c, b+15], [a, d-86, c, d+18]]
        hit = lab.center(title) if edge == "cancel" else lab.center(edges[lab.ORDERS.index(edge)])
        point = dict(down=lab.center(title), grip=[x+53, y+14], activate=lab.center(scene),
                     hover=hit, release=hit).get(step)
        trace.append(deepcopy(dict(edge=edge, step=step, tool="Lighting", active=True,
            still="Saved capture   ·   1 min ago   ·   Offline   ·   Read-only",
            viewport=[1310, 860], title=title, scene=scene, panel=panel, position=point,
            overlay=edges if step in ("activate", "hover", "release") else [None]*4,
            layout=state, saved=deepcopy(state) if stamp else None, modified=stamp)))
    return trace


def event(trace, edge, step):
    return next(r for r in trace if (r["edge"], r["step"]) == (edge, step))


class DockDrag(unittest.TestCase):
    def test_all_edges_and_saved_restore(self):
        trace = rows()
        self.assertEqual(len(trace),31)
        saved = lab.verify(trace)
        self.assertTrue(saved["tools"][0]["below"])
        self.assertNotIn("leading", saved["tools"][0])
        restored = dict(trace[-1], step="reopened")
        self.assertEqual(lab.verify([restored], resumed=True), saved)

    def test_missing_paint_or_wrong_edge(self):
        for edge, step, key, value in [
            ("right","start","active",False), ("left","placed","still","Scene live"),
            ("top","hover","overlay",[None]*4), ("right","down","title",None),
            ("bottom","release","position",[40,20]), ("left","placed","panel",[650,90,940,760]),
            ("cancel","release","position",[438,410]), ("right","hover","scene",[10,10,11,11]),
            ("top","placed","tool","Review"), ("right","grip","position",[640,720]),
        ]:
            with self.subTest(edge=edge, step=step), self.assertRaises(ValueError):
                trace=rows()
                event(trace,edge,step)[key] = value
                lab.verify(trace)

    def test_overlay_hit_and_label_must_agree(self):
        for step in ["activate","hover","release"]:
            trace=rows()
            zones=event(trace,"left",step)["overlay"]
            zones[0],zones[1]=zones[1],zones[0]
            with self.assertRaises(ValueError):
                lab.verify(trace)

    def test_storage_transition_and_other_profiles_protected(self):
        for action in ("premature", "none", "wrong-side", "lost-title", "unrelated", "drop-failed", "extra"):
            with self.subTest(action=action), self.assertRaises(ValueError):
                trace=rows()
                r=event(trace,"top","placed")
                if action=="premature":
                    c=event(trace,"cancel","placed")
                    c.update(saved=c["layout"],modified="1")
                elif action=="none":
                    r.update(saved=None, modified=None)
                elif action=="wrong-side":
                    r["saved"]["tools"][0]["leading"]=False
                elif action=="lost-title":
                    r["title"]=[700,600,778,627]
                elif action=="unrelated":
                    r["layout"]["tools"][2]["below"]=r["saved"]["tools"][2]["below"]=True
                elif action=="drop-failed":
                    r["layout"]["tools"][0]["below"]=r["saved"]["tools"][0]["below"]=False
                else:
                    event(trace,"right","grip")["modified"]="995"
                lab.verify(trace)

    def test_restart_without_the_bottom_placement_is_not_a_pass(self):
        old = dict(event(rows(),"left","placed"), step="reopened", edge="bottom")
        with self.assertRaises(ValueError):
            lab.verify([old], resumed=True)

    def test_abort_and_repeated_moves_are_not_reusable_receipts(self):
        with TemporaryDirectory() as folder:
            log = Path(folder)/"move.log"
            trace=rows()
            raw=["MAGS_TOOL_DRAG "+json.dumps(r) for r in trace]+["MAGS_TOOL_DRAG_DONE"]
            for lines in (raw[:-1],raw*2,raw[1:],raw+["MAGS_TOOL_DRAG_ABORT"]):
                log.write_text("\n".join(lines))
                with self.assertRaises(ValueError):
                    lab.verify(lab.parse(log))



class FocusLoss(unittest.TestCase):
    def test_focus_probe_needs_the_exact_hit_and_a_fresh_successful_drop(self):
        trace = rows()
        probe = deepcopy(trace[7:12] + [trace[6]] * 3)
        for i, step in enumerate(("down", "grip", "activate", "hover", "blur", "return", "late-up", "unchanged")):
            if i >= 5:
                probe[i] = deepcopy(trace[6])
            probe[i].update(focusStep=step, focused=i != 5, edge="left")
        probe[6]["lateAt"] = probe[3]["position"].copy()
        lab.verify_focus(trace, probe)
        for index, key, value in [(5, "focused", True), (7, "modified", "3"), (6, "lateAt", [0., 0.]),
                                  (4, "position", [1., 2.]), (7, "edge", "right"),
                                  (5, "overlay", probe[4]["overlay"]), (3, "focusStep", "return")]:
            with self.subTest(index=index, key=key), self.assertRaises(ValueError):
                bad = deepcopy(probe)
                bad[index][key] = value
                lab.verify_focus(trace, bad)
        with self.assertRaises(ValueError):
            lab.verify_focus(trace[:-1], probe)


if __name__ == "__main__":
    unittest.main()
