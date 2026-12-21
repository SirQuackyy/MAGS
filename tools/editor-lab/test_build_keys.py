import unittest
from check_build_keys import check


class BuildKeys(unittest.TestCase):
    def test_reject_dispatch_in_text_or_missing_block(self):
        keys = "ctrl-1 ctrl-b ctrl-1 cmd-b cmd-1 ctrl-shift-u cmd-shift-u f5 prompt cmd-b ctrl-b cmd-shift-u f5 finish".split()
        commands = {1: "BuildPreview", 3: "BuildPreview", 5: "OpenUnity", 6: "OpenUnity", 7: "RunBuild"}
        trace = []
        for i, key in enumerate(keys):
            tab = "Ship" if i in (2, 4) else "Home"
            trace.append(f"MAGS_BUILD_KEYS before={key} tab={tab} clean=true blocked={str(i >= 6).lower()}")
            if i in commands:
                trace.append(f"MAGS_BUILD_KEY_DISPATCH {commands[i]}")
        trace[0:0] = [f"MAGS_PROFILE target-{t} {t}" for t in
                      "windows64 android ios webgl linux64 macos".split()]
        text = "\n".join(trace)
        self.assertTrue(check(text))
        for bad in (text.replace("target-ios ios", "target-ios android"),
                    text.replace("blocked=true", "blocked=false", 1),
                    text.replace("tab=Ship", "tab=Home", 1),
                    text + "\nMAGS_BUILD_KEY_DISPATCH RunBuild",
                    text.replace("clean=true", "clean=false", 1),
                    text.rsplit("\n", 1)[0]):
            with self.assertRaises(ValueError):
                check(bad)
