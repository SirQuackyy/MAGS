#!/usr/bin/env python3
"""no-debug-log — merge gate for GameDev Agent Studio.

Runs in a role worktree before the merge queue merges a feature. stdin carries
{"role", "idea", "worktree", "project"}; exit 0 passes, anything else blocks the merge and the
output is shown on the feature card.
"""
import json
import os
import re
import sys

DEBUG_LOG = re.compile(r"\bDebug\.Log(Warning|Error)?\s*\(")
ALLOW = "lint-allow: debug-log"


def main():
    raw = sys.stdin.read()
    info = json.loads(raw) if raw.strip() else {}
    root = os.getcwd()
    scripts = os.path.join(root, "Assets", "_Project", "Scripts")
    found = []
    checked = 0
    for d, dirs, files in os.walk(scripts):
        dirs[:] = [x for x in dirs if x != "Editor"]  # editor tooling may log
        for f in sorted(files):
            if not f.endswith(".cs"):
                continue
            checked += 1
            path = os.path.join(d, f)
            with open(path, encoding="utf-8", errors="replace") as fh:
                for n, line in enumerate(fh, 1):
                    code = line.split("//", 1)[0]
                    if DEBUG_LOG.search(code) and ALLOW not in line:
                        found.append("%s:%d: %s" % (os.path.relpath(path, root).replace(os.sep, "/"), n, line.strip()))
    if found:
        print("Debug.Log in runtime scripts (%s, %s) — remove it, move it under Editor/, or add `// %s`:" % (info.get("role", "?"), info.get("idea", "?"), ALLOW))
        for x in found[:50]:
            print("  " + x)
        return 1
    print("ok: %d C# file(s) checked, no Debug.Log in runtime scripts" % checked)
    return 0


if __name__ == "__main__":
    sys.exit(main())
