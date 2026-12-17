"""Offline receipt tests for the disposable full-preset workflow."""
from pathlib import Path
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

    def test_verified_apply_is_bound_to_the_actual_assets_settings_and_editor(self):
        def check(**updates):
            lab.verify_apply(self.staged, dict(self.applied,**updates),"editor")
        check()
        for key, value in [("epoch","changed"),("ticket","b"*32),("restoreTicket","a"*32),
                           ("saved",False),("assets",[lab.NORTH]),("volume",dict(self.applied["volume"],cameraPostProcessing=False)),
                           ("settings",dict(self.applied["settings"],reflectionIntensity=.438))]:
            with self.subTest(key=key), self.assertRaises(RuntimeError):
                check(**{key:value})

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
