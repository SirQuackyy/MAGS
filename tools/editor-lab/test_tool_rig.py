import json
import unittest
from tool_rig import verify_rig, STEPS


def sample(change=None):
    rows = []
    for i,step in enumerate(STEPS):
        nav = dict(step=step,first="camera_rig",palette=i in (1,2),still=True,tab="Cameras",detail="camera_rig")
        trace = dict(step=step,empty=True,click=3 <= i < 11,report=None)
        if i>=4:
            a,b,t,h=[("explore","combat",.6,3.64396935),("explore","aim",.15,1.31029284),
                     ("explore","aim",.15,1.31029284),("aim","explore",.25,5.19615242),
                     ("run","arena",.4,17.)][min(i-4,4)]
            aspect={9:3,10:2,11:1}.get(i,0)
            ratio={3:9/16,2:1.}.get(aspect,16/9)
            trace["report"]=dict(source=a,target=b,preset=2 if i>=8 else 0,time=2 if i==6 else 4,
                weight=.75 if i==6 else 1.,style="ease-out" if b=="aim" else "ease-in-out",
                aspect=aspect,ratio=ratio,view=[ratio*h,h],intact=True,seconds=t)
        if change and i==change[0]:
            (nav,trace,trace["report"])[change[1]][change[2]]=change[3]
        rows.extend(("MAGS_FAVORITE "+json.dumps(nav),"MAGS_RIG "+json.dumps(trace)))
    return "\n".join(rows)


class RigTests(unittest.TestCase):
    def test_precise_timing_and_framing(self):
        self.assertEqual(len(verify_rig(sample())),12)

    def test_rejects_loss_of_context_unexpected_write_or_wrong_projection(self):
        for mutation in [(4,0,"still",False),(3,0,"tab","Scene"),(4,1,"empty",False),
                         (9,2,"view",[17,17]),(6,2,"weight",.5),(6,2,"intact",False),
                         (7,2,"seconds",.15),(4,1,"click",False),(8,2,"ratio",True)]:
            with self.assertRaises(ValueError):
                verify_rig(sample(mutation))
        for bad in ("MAGS_RECEIPT","MAGS_CHECK_FAILED","panicked at"):
            with self.assertRaises(ValueError):
                verify_rig(sample()+"\n"+bad)
