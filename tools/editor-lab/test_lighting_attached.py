"""Synthetic replay receipts only. No application, Unity or OS input."""
import io
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from PIL import Image
import lighting_attached as lab


class LightingAttached(unittest.TestCase):
    def receipts(self, edit=lambda k, step, data: None):
        lines=[]
        def send(kind,step,data):
            edit(kind,step,data)
            lines.append("MAGS_SUN_"+kind+" "+json.dumps(data))
        for step,slot,split in lab.STEPS:
            send("INPUT",step,dict(step=step,slot=slot,x=80,to=250 if slot==7 else 80,y=90,mask=[10,10,400,200]))
            state=dict(step=step,phase={"apply":"applied","restore":"restored","close":"closed"}.get(step,"reviewed"))
            if step!="close":
                state.update(split=split,a="a"*64,b="b"*64,meshes=42,camera="Main Camera",sun="Evening sun",
                             to=3.5,fixed=True,preset="Pier sunset",different=True)
                state["from"]=1.7
            send("STATE",step,state)
            if step=="center":
                send("PREVIEW",step,dict(pid=209,seconds=5))
        return lines+["MAGS_SUN_DONE"]

    def verify(self,lines):
        steps=[]
        proof=lab.verify(lines,io.StringIO(),209,5,lambda step,pair:steps.append(step),lambda p:None)
        self.assertEqual(steps,[step for step,_,_ in lab.STEPS])
        return proof

    def test_each_real_control_and_one_held_drag(self):
        self.assertEqual(self.verify(self.receipts())["verifiedSteps"],9)

    def test_reject_wrong_click_focus_pair_hold_and_unacknowledged_edit(self):
        for k, step, updates in [("INPUT","apply",dict(slot=0)),("INPUT","drag",dict(to=80)),
                                ("INPUT","restore",dict(y=999)),("STATE","center",dict(split=.1)),
                                ("STATE","restore",dict(phase="unconfirmed")),("PREVIEW","center",dict(pid=210)),
                                ("STATE","apply",dict(camera="Other")),("STATE","b",dict(b="f"*64)),
                                ("STATE","close",dict(a="d"*64)),("STATE","drag",dict(fixed=False))]:
            def change(kind,name,data):
                if (kind,name)==(k,step):
                    data.update(updates)
            with self.subTest(k=k,step=step),self.assertRaises(RuntimeError):
                self.verify(self.receipts(change))
        with self.assertRaises(RuntimeError):
            self.verify(self.receipts()[:-1])
        with self.assertRaises(RuntimeError):
            self.verify(self.receipts()+["MAGS_SUN_DONE"])

    def test_frame_proof_rejects_old_or_corrupt_images(self):
        with TemporaryDirectory() as base:
            root=Path(base).resolve()
            shots=root/"Library/AgentBridge/shots"
            shots.mkdir(parents=True)
            pair={}
            for side,color in [("a","black"),("b","orange")]:
                path=shots/("a"*32+"-"+side+".png")
                Image.new("RGB",(960,540),color).save(path)
                pair[side]=lab.digest(path)
            def run(existing):
                with TemporaryDirectory() as directory:
                    return lab.evidence(root,Path(directory),existing,pair)
            self.assertEqual(run(set()),960*540)
            with self.assertRaises(RuntimeError):
                run({path.name})
            path.write_bytes(b"corrupt")
            with self.assertRaises(RuntimeError):
                run(set())


if __name__=="__main__":
    unittest.main()
