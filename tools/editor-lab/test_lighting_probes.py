"""Offline probe workflow checks. No Editor or command publication."""
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch
import lighting_probes as lab


class ProbeLab(unittest.TestCase):
    def test_requires_unsaved_opt_in_before_any_dispatch(self):
        with patch.object(lab,"call",side_effect=AssertionError):
            with self.assertRaisesRegex(RuntimeError,"allow-unsaved-placement"):
                lab.run(Path("/absent"),87,Path("/absent"))

    def test_fresh_marker_is_written_before_the_first_review_and_survives_timeout(self):
        with TemporaryDirectory() as tmp:
            base = Path(tmp).resolve()
            root = base / "Lab"
            (root / "Library/AgentBridge").mkdir(parents=True)
            scene = root / lab.NORTH
            scene.parent.mkdir(parents=True)
            scene.write_bytes(b"offline fixture")
            marker = root / "Library/MagsProbesIssued"
            epoch = "a"*32
            ping = dict(epoch=epoch, commands=[lab.COMMAND,"editor_objects"])
            def request(project, command, args, **kwargs):
                if command == "ping":
                    self.assertFalse(marker.exists())
                    return ping
                if command == "editor_objects":
                    self.assertFalse(marker.exists())
                    return dict(sceneSet="b"*32)
                self.assertEqual((command, args["action"]), (lab.COMMAND, "reviewPlace"))
                self.assertEqual(json.loads(marker.read_text()),
                                 dict(pid=87, epoch=epoch, scene=lab.digest(scene)))
                raise TimeoutError("uncertain review")
            with patch.object(lab,"guard"), patch.object(lab,"BRIDGE",()), \
                    patch.object(lab,"snapshot",return_value=[]), patch.object(lab,"call",side_effect=request) as dispatch:
                with self.assertRaisesRegex(TimeoutError,"uncertain review"):
                    lab.run(root,87,base/"first",True)
                issued = marker.read_bytes()
                with self.assertRaisesRegex(RuntimeError,"already requested"):
                    lab.run(root,87,base/"retry",True)
                self.assertEqual(dispatch.call_count,3)
                self.assertEqual(marker.read_bytes(),issued)
                self.assertFalse((base/"retry").exists())

    def test_broken_marker_link_refuses_dispatch_and_never_creates_its_target(self):
        with TemporaryDirectory() as tmp:
            base = Path(tmp).resolve()
            root = base / "Lab"
            (root / "Library").mkdir(parents=True)
            marker = root / "Library/MagsProbesIssued"
            marker.symlink_to(base/"absent")
            with patch.object(lab,"guard"), patch.object(lab,"call") as dispatch:
                with self.assertRaisesRegex(RuntimeError,"already requested"):
                    lab.run(root,87,base/"retry",True)
                dispatch.assert_not_called()
            self.assertTrue(marker.is_symlink())
            self.assertFalse((base/"absent").exists())
            self.assertFalse((base/"retry").exists())

    def test_exact_base_and_only_the_expected_three_new_objects(self):
        names = ["Main Camera","Evening sun","Pier","Planks","Player","Bell","Sea"]
        names += ["Pier Lantern"]*2+["Board"]*24+["Post"]*14
        initial = [dict(name=name,scene=lab.NORTH,depth=0,id=f"GlobalObjectId_{i}",prefab=name=="Pier Lantern")
                   for i,name in enumerate(names)]
        value = dict(rows=initial,epoch="a",activeScene=lab.NORTH,playing=False,limited=False,dirty=False,
                     sceneSet="b"*32,revision=1)
        self.assertEqual(lab.snapshot(value,"a",False),initial)
        added = [dict(name=name,scene=lab.NORTH,depth=int(i==2),id=f"session-{i}",prefab=False)
                 for i,name in enumerate(lab.NAMES)]
        changed = dict(value,rows=initial+added,dirty=True)
        self.assertEqual(lab.snapshot(changed,"a",True),initial)
        for key,bad in [("dirty",False),("epoch","other"),("limited",True),("rows",initial),
                        ("rows",initial+added[:2]+[dict(added[2],name="Unrelated")])]:
            with self.subTest(key=key), self.assertRaises(RuntimeError):
                lab.snapshot(dict(changed,**{key:bad}),"a",True)

    def test_requires_matching_receipts_and_no_save(self):
        review=dict(scene=lab.NORTH,scope="a"*32,ticket="b"*32,guid="c"*32,dependency="d"*32,
                    file="1"*64,owned="",op="place",save=False)
        info=dict(scene=lab.NORTH,review=review)
        self.assertEqual(lab.review(info,"a"*32,"1"*64),review)
        with self.assertRaises(RuntimeError):
            lab.review(info,"a"*32,"2"*64)
        reply=dict(review=review,objects=list(lab.NAMES[:2]),assets=[],saved=False,
                   columns=2,lightProbes=4,reflectionProbes=1)
        lab.verify_place(reply,review)
        for key,bad in [("saved",True),("assets",[lab.NORTH]),("review",dict(review,ticket="x"*32)),
                        ("lightProbes",0),("reflectionProbes",0)]:
            with self.subTest(key=key), self.assertRaises(RuntimeError):
                lab.verify_place(dict(reply,**{key:bad}),review)


if __name__ == "__main__":
    unittest.main()
