"""Validate native shortcut routing in a marked lab without opening another Editor."""
import re
from pathlib import Path


def check(trace):
    rows = re.findall(r"^MAGS_BUILD_KEYS before=(\S+) tab=(\w+) clean=(\w+) blocked=(\w+)$", trace, re.M)
    steps = ("ctrl-1 ctrl-b ctrl-1 cmd-b cmd-1 ctrl-shift-u cmd-shift-u f5 "
             "prompt cmd-b ctrl-b cmd-shift-u f5 finish").split()
    if [row[0] for row in rows] != steps:
        raise ValueError("incomplete input sequence")
    if any(clean != "true" or tab != ("Ship" if i in (2, 4) else "Home")
           for i, (_, tab, clean, _) in enumerate(rows)):
        raise ValueError("wrong destination, focus leak or dirty scene")
    if any(rows[i][-1] != "true" for i in (6, 7, 8)):
        raise ValueError("interactive launch was not blocked")
    dispatches = re.findall(r"^MAGS_BUILD_KEY_DISPATCH (\w+)$", trace, re.M)
    if dispatches != ["BuildPreview", "BuildPreview", "OpenUnity", "OpenUnity", "RunBuild"]:
        raise ValueError("missing, duplicate or text-focused command")
    profiles = re.findall(r"^MAGS_PROFILE target-(\S+) (\S+)$", trace, re.M)
    targets = "windows64 android ios webgl linux64 macos".split()
    if profiles != [(target, target) for target in targets]:
        raise ValueError("target clicks did not select all six requested profiles")
    if any(key in trace for key in ("MAGS_INPUT_GUARD", "MAGS_INPUT_TIMEOUT", "panicked at")):
        raise ValueError("guard, timeout or panic")
    return "Both Build Profiles routes, disabled launch actions and composer focus passed"


if __name__ == "__main__":
    import sys
    print(check(Path(sys.argv[1]).read_text()))
