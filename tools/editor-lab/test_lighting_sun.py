"""Synthetic evidence tests. No Unity process or production project."""
import json
from pathlib import Path
import shutil
from tempfile import TemporaryDirectory
import time
import unittest

from PIL import Image
import lighting_sun as lab


class SunStudy(unittest.TestCase):
    def setUp(self):
        tmp = TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()/"Lab"
        for name in [lab.NORTH, ".mags-disposable", "Assets/Editor/PierLab.cs", lab.COMMAND]:
            p = self.root/name
            p.parent.mkdir(parents=True, exist_ok=True)
            if name == lab.COMMAND:
                shutil.copyfile(lab.BUNDLE/name,p)
            else:
                p.touch()
        self.mb = self.root/"Library/AgentBridge"
        for name in ("shots", "inbox", "outbox"):
            (self.mb/name).mkdir(parents=True)
        self.h = dict(pid=117,protocol=1,projectPath=str(self.root),unityVersion="6000.5.10f1",
                      isPlaying=False,isUpdating=False,isCompiling=False,busyJobId=None,utcMs=time.time_ns()//1_000_000)

    def test_fingerprint_binds_the_actual_light_and_transform(self):
        rows = [dict(type="UnityEngine."+name, hidden=False, key=key)
                for name,key in (("Light","a"),("Transform","b"))]
        def state(action="status", **fields):
            if action=="status":
                return {"revision":7,"selection":{"id":"sun"}}
            self.assertEqual((action,fields["op"],fields["revision"],fields["id"]),
                             ("inspect","read",7,"sun"))
            key=fields.get("key","")
            return {"inspector":{"components":rows, "signature":key*64,"detail":{"key":key}}}
        self.assertEqual(lab.fingerprint(state, "sun"), {"UnityEngine.Light":"a"*64,"UnityEngine.Transform":"b"*64})
        with self.assertRaises(RuntimeError):
            lab.fingerprint(state, "other")
        rows[0]["key"]="bad key"
        with self.assertRaises(RuntimeError):
            lab.fingerprint(state, "sun")

    def test_identity_and_marked_lab_required(self):
        path = self.mb/"heartbeat.json"
        path.write_text(json.dumps(self.h))
        lab.guard(self.root,117)
        for name,value in [("pid",118),("isPlaying",True),("busyJobId","other"),("projectPath",str(self.root.parent)),
                           ("unityVersion","6000.0"),("utcMs",0)]:
            path.write_text(json.dumps(dict(self.h,**{name:value})))
            with self.subTest(name=name), self.assertRaises(RuntimeError):
                lab.guard(self.root,117)
        path.write_text(json.dumps(self.h))
        (self.root/lab.COMMAND).write_text("wrong")
        with self.assertRaises(RuntimeError):
            lab.guard(self.root,117)

    def test_matched_pair_requires_real_visible_delta_unlinked_paths_and_digests(self):
        ticket = "a"*32
        a = self.mb/"shots"/(ticket+"-a.png")
        b = self.mb/"shots"/(ticket+"-b.png")
        Image.new("RGB",(960,540),"black").save(a)
        Image.new("RGB",(960,540),"orange").save(b)
        response = {"epoch":"studio","ticket":ticket,"scene":lab.NORTH,"camera":"Main Camera",
            "sun":"Evening sun","fixedExposure":True,"from":1.7,"to":3.5,"meshes":41,"skipped":0,
            "reason":"","before":lab.digest(a),"after":lab.digest(b)}
        def compare(**updates):
            out = Path(self.enterContext(TemporaryDirectory()))
            return lab.compare(self.root, dict(response, **updates),"studio",out)
        self.assertEqual(compare()["changedPixels"], 960*540)
        for name,value in [("camera","Other"),("ticket","../escape"),("after",response["before"]),
                           ("scene","Assets/Other.unity"),("fixedExposure",False),("reason","Locked")]:
            with self.subTest(name=name), self.assertRaises(RuntimeError):
                compare(**{name:value})
        shutil.copyfile(a,b)
        with self.assertRaisesRegex(RuntimeError,"visible change"):
            compare(after=lab.digest(b))
        b.unlink()
        b.symlink_to(a)
        with self.assertRaises(RuntimeError):
            compare(after=lab.digest(a))


if __name__=="__main__":
    unittest.main()
