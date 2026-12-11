#!/usr/bin/env python3
"""csharp_todo_scan — plugin tool for GameDev Agent Studio.

Protocol: JSON arguments on stdin, exactly one JSON result on stdout, exit code 0.
Errors: a message on stderr and a non-zero exit code. The working directory is the calling
agent's worktree; STUDIO_* environment variables describe the call (see docs/plugins.md).
"""
import json
import os
import re
import sys

COMMENT = re.compile(r"//\s*(TODO|FIXME|HACK)\b[:\s]*(.*)")
DEBUG_LOG = re.compile(r"\bDebug\.Log(Warning|Error)?\s*\(")


def inside(root, path):
    full = os.path.realpath(os.path.join(root, path))
    return full if full == root or full.startswith(root + os.sep) else None


def cs_files(target):
    if os.path.isfile(target):
        if target.endswith(".cs"):
            yield target
        return
    for d, _, files in os.walk(target):
        for f in sorted(files):
            if f.endswith(".cs"):
                yield os.path.join(d, f)


def main():
    raw = sys.stdin.read()
    args = json.loads(raw) if raw.strip() else {}
    paths = args.get("paths") or ["Assets/_Project/Scripts"]
    limit = int(args.get("limit") or 200)
    root = os.path.realpath(os.getcwd())
    hits = []
    total = 0
    for p in paths:
        target = inside(root, p)
        if target is None:
            sys.stderr.write("path outside the worktree: %s\n" % p)
            return 2
        for f in cs_files(target):
            rel = os.path.relpath(f, root).replace(os.sep, "/")
            with open(f, encoding="utf-8", errors="replace") as fh:
                for n, line in enumerate(fh, 1):
                    m = COMMENT.search(line)
                    kind = m.group(1) if m else ("Debug.Log" if DEBUG_LOG.search(line) else None)
                    if kind is None:
                        continue
                    total += 1
                    if len(hits) < limit:
                        hits.append({"file": rel, "line": n, "kind": kind, "text": line.strip()[:200]})
    print(json.dumps({"count": total, "hits": hits, "truncated": total > len(hits)}))
    return 0


if __name__ == "__main__":
    sys.exit(main())
