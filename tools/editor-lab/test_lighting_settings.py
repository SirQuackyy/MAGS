"""Offline receipt tests for the disposable full-preset workflow."""
from pathlib import Path
from tempfile import TemporaryDirectory
from PIL import Image
import unittest
import lighting_settings as lab


class LightingSettings(unittest.TestCase):
    def setUp(self):
        self.staged = dict(epoch="editor",scene=lab.NORTH,ticket="a"*32,settings={"reflectionIntensity":.1234567})
        self.applied = dict(self.staged,restoreTicket="b"*32,saved=True,assets=[lab.NORTH,lab.PROFILE],
                            name=lab.PLAN["name"],sun={"object":"Evening sun","created":False},warnings=[],
                            volume=dict(profile=lab.PROFILE,object=lab.VOLUME,cameraPostProcessing=True,
                                        overrides=["ColorAdjustments (1)"]),
                            settings=dict(ambientMode="Trilight",fog=True,fogMode="Linear",fogStart=6.125,fogEnd=90.25,
                                          reflectionIntensity=.438125,reflectionBounces=3,ambientSky=lab.PLAN["ambient"]["sky"]))

    def test_refuse_before_any_io_without_explicit_save_opt_in(self):
        with self.assertRaisesRegex(RuntimeError, "allow-disposable-save"):
            lab.run(Path("/missing"),123,Path("/missing"))

    def test_volume_ownership_requires_distinct_local_receipts_for_both_profile_revisions(self):
        with TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            folder = root/"Library/AgentBridge"
            folder.mkdir(parents=True)
            lab.volume_receipts(root, 0)
            target = folder/("owned-volume-" + "a"*64)
            target.write_bytes(b"a"*64)
            first = lab.volume_receipts(root, 1)
            with self.assertRaisesRegex(RuntimeError,"Missing"):
                lab.volume_receipts(root, 2, first)
            other = folder/("owned-volume-" + "b"*64)
            other.write_bytes(b"b"*64)
            self.assertEqual(lab.volume_receipts(root, 2, first), {"a"*64,"b"*64})
            target.write_bytes(b"c"*64)
            with self.assertRaisesRegex(RuntimeError,"Invalid"):
                lab.volume_receipts(root, 2, first)
            target.unlink()
            with self.assertRaisesRegex(RuntimeError,"Missing"):
                lab.volume_receipts(root, 1, first)
            target.symlink_to(root/"missing")
            with self.assertRaisesRegex(RuntimeError,"Invalid"):
                lab.volume_receipts(root, 2, first)

    def test_verified_apply_is_bound_to_the_actual_assets_settings_and_editor(self):
        def check(**updates):
            lab.verify_apply(self.staged, dict(self.applied,**updates),"editor")
        check()
        for key, value in [("epoch","changed"),("ticket","b"*32),("restoreTicket","a"*32),
                           ("saved",False),("assets",[lab.NORTH]),("volume",dict(self.applied["volume"],cameraPostProcessing=False)),
                           ("settings",dict(self.applied["settings"],reflectionIntensity=.438))]:
            with self.subTest(key=key), self.assertRaises(RuntimeError):
                check(**{key:value})

    def test_frames_require_one_exact_camera_ticket_digest_and_bounded_png(self):
        with TemporaryDirectory() as temporary:
            root = Path(temporary).resolve()
            directory = root/"Library/AgentBridge/shots"
            directory.mkdir(parents=True)
            path = directory/(self.applied["restoreTicket"] + "-after.png")
            Image.new("RGB",(960,540),(22,45,78)).save(path)
            camera = "a"*64
            frame = dict(ticket=self.applied["restoreTicket"],epoch="editor",camera=camera,
                         scene=lab.NORTH,side="after",sha256=lab.digest(path))
            def check(**updates):
                return lab.verify_frame(root,dict(frame,**updates),self.applied,"after",camera)
            self.assertEqual(check(),path.read_bytes())
            for key,value in [("ticket",self.applied["ticket"]),("scene","Another"),("epoch","old"),
                              ("camera","b"*64),("side","before"),("sha256","c"*64),("path",str(path))]:
                with self.subTest(key=key), self.assertRaises(RuntimeError):
                    check(**{key:value})
            Image.new("RGB",(96,54),(22,45,78)).save(path)
            with self.assertRaisesRegex(RuntimeError, "dimensions"):
                check(sha256=lab.digest(path))
            with path.open("wb") as f:
                f.truncate(3_000_001)
            with self.assertRaisesRegex(RuntimeError, "comparison file"):
                check()

    def test_fixed_exposure_requires_same_verified_camera_and_projection(self):
        with TemporaryDirectory() as temporary:
            root = Path(temporary).resolve()
            directory = root/"Library/AgentBridge/shots"
            directory.mkdir(parents=True)
            ticket = self.applied["restoreTicket"]
            path, fixed = (directory/(ticket + suffix) for suffix in ("-after.png", "-fixed-after.png"))
            Image.new("RGB",(960,540),(22,45,78)).save(path)
            Image.new("RGB",(960,540),(15,20,39)).save(fixed)
            camera, projection = "a"*64, "c"*64
            frame = dict(ticket=ticket,epoch="editor",camera=camera,scene=lab.NORTH,side="after",sha256=lab.digest(path))
            meta = dict(version=1,pipeline="URP",postProcessing=False,postExposure=0,view="Main Camera",
                        selected=True,sourcePost=True,camera=camera,projection=projection,sha256=lab.digest(fixed))
            def check(**updates):
                return lab.matched_frame(root,dict(frame,matched=dict(meta,**updates)),self.applied,"after",
                                         camera,projection)
            self.assertEqual(check(),fixed.read_bytes())
            for key, value in [("projection","b"*64),("postExposure",1),("postProcessing",True),("selected",False),
                               ("camera","d"*64),("sourcePost",False),("version",2),("pipeline","HDRP"),
                               ("path",str(fixed)),("view","Other"),("sha256",lab.digest(path))]:
                with self.subTest(key=key), self.assertRaises(RuntimeError):
                    check(**{key:value})
            Image.new("RGB",(2,2)).save(fixed)
            with self.assertRaisesRegex(RuntimeError, "Changed"):
                check()
            with self.assertRaisesRegex(RuntimeError, "dimensions"):
                check(sha256=lab.digest(fixed))
            self.assertEqual(lab.verify_frame(root,frame,self.applied,"after",camera),path.read_bytes())

    def test_fixed_exposure_requires_concordant_baseline_and_measurable_post_difference(self):
        import io
        def pixels(shade, flat=False):
            im = Image.new("L", (960,540), shade)
            if not flat:
                im.paste(shade+40, (0,0,450,540))
            stream = io.BytesIO()
            im.save(stream, format="PNG")
            return stream.getvalue()
        source, result, fixed = (pixels(i) for i in (70,150,100))
        measured = lab.exposure_evidence(source, result, source, fixed)
        self.assertEqual(measured["changedPixels"], 960*540)
        self.assertEqual(measured["brighterWithPost"], 50)
        for before, after in [(fixed,source),(source,source),(source,result),(source,pixels(30,True))]:
            with self.assertRaises(RuntimeError):
                lab.exposure_evidence(source,result,before,after)

    def test_repeated_apply_must_copy_the_existing_profile_and_change_the_settings(self):
        new = lab.PROFILE[:-6] + "_" + "3"*32 + ".asset"
        staged = dict(self.staged,ticket="5"*32,settings=self.applied["settings"],isolatedProfiles=True)
        def check(destination=new, **updates):
            result = dict(self.applied, ticket=staged["ticket"],restoreTicket="6"*32,assets=[lab.NORTH,destination],
                          volume=dict(self.applied["volume"],profile=destination),
                          settings=dict(staged["settings"],reflectionIntensity=.7625))
            return lab.verify_repeat(self.applied,staged,dict(result,**updates),"editor")
        self.assertEqual(check(),new)
        for target in [lab.PROFILE, "Assets/Other.asset", new.replace("PierReview", "Other")]:
            with self.subTest(target=target), self.assertRaises(RuntimeError):
                check(target)
        with self.assertRaises(RuntimeError):
            check(assets=[lab.NORTH,lab.PROFILE])
        with self.assertRaises(RuntimeError):
            check(settings=self.applied["settings"])

    def test_restore_must_be_exact_and_unsaved(self):
        def check(**updates):
            result = dict(self.staged,ticket=self.applied["restoreTicket"],restored=True,saved=False)
            lab.verify_restore(self.staged,self.applied,dict(result,**updates))
        check()
        for key,value in [("ticket","a"*32),("saved",True),("restored",False),("scene","Another"),
                          ("epoch","other"),("settings",{"reflectionIntensity":.1235})]:
            with self.subTest(key=key), self.assertRaises(RuntimeError):
                check(**{key:value})


if __name__=="__main__":
    unittest.main()
