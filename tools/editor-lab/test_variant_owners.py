"""The asset comparison must never continue after blur, a changed pair or a lost shortcut."""
import unittest

from check_variants import check


def fixture():
    files = []
    rows = []
    for name, old, new in [("Lantern.glb", "a", "b"), ("Lantern_sound.wav", "c", "d")]:
        files += [old * 64 + "  Assets/_Project/Art/Models/pier/" + name, new * 64 + "  _Staging/pier/models/" + name]
    for step in "open orbit zoom current proposed sound oldwave newwave return finish".split():
        home = step in ("open", "finish")
        audio = step in ("oldwave", "newwave", "return")
        current = step in ("proposed", "newwave")
        kind = "none" if home else "audio" if audio else "mesh"
        ids = ("c" * 64 + " " + "d" * 64) if audio else ("a" * 64 + " " + "b" * 64)
        rows.append(f"MAGS_VARIANT_OWNER {step} " + ("home" if home else kind + " " + ids))
        dimensions = "x=1.45 y=.68 z=1.45" if current else "x=1 y=1 z=1"
        rows.append(f"MAGS_SIZE before={step} {dimensions}")
        value = (.7 if current else 3) if audio else (30 if step == "orbit" else 72)
        setting = 0 if audio else (1 if step == "zoom" else 1.15)
        rows.append(f"MAGS_VARIANT before={step} pair={str(not home).lower()} current={str(current).lower()} "
                    f"kind={kind} value={value} setting={setting} offline=true")
        rows.append(f"MAGS_OUTPUT before={step} tab={'Home' if home else 'Review'} ready=true review=Some(1)")
    return "\n".join(rows), "\n".join(files)


class VariantOwners(unittest.TestCase):
    def test_both_media_and_sides(self):
        check(*fixture())

    def test_blur_unhandled_shortcut_stale_pair_or_duplicate(self):
        trace, files = fixture()
        for altered in [trace.replace("tab=Review", "tab=Home", 1),
                        trace.replace("MAGS_VARIANT_OWNER zoom", "MAGS_AUDIO_BLUR\nMAGS_VARIANT_OWNER zoom"),
                        trace.replace("a" * 64, "b" * 64, 1),
                        trace.replace("MAGS_VARIANT_OWNER orbit", "MAGS_VARIANT_OWNER zoom"),
                        trace + "\nMAGS_VARIANT_OWNER finish home", trace + "\nMAGS_RECEIPT",
                        trace + "\nMAGS_VARIANT_GUARD step=open reason=unavailable-owner"]:
            with self.assertRaises(ValueError):
                check(altered, files)

    def test_changed_or_duplicate_manifest(self):
        trace, files = fixture()
        for bad in [files.replace("a" * 64, "e" * 64), files + "\n" + files, files.replace("b" * 64, "a" * 64)]:
            with self.assertRaises(ValueError):
                check(trace, bad)
