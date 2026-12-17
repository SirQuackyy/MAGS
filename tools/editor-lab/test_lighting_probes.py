"""Offline probe workflow checks. No Editor or command publication."""
from pathlib import Path
import unittest
from unittest.mock import patch
import lighting_probes as lab


class ProbeLab(unittest.TestCase):
    def test_requires_unsaved_opt_in_before_any_dispatch(self):
        with patch.object(lab,"call",side_effect=AssertionError):
            with self.assertRaisesRegex(RuntimeError,"allow-unsaved-placement"):
                lab.run(Path("/absent"),87,Path("/absent"))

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
