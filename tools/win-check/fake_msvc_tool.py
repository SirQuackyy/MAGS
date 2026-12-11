#!/usr/bin/env python3
# Check-only stand-in for clang-cl / llvm-lib / llvm-rc: creates the requested
# output file so build scripts succeed; `cargo check` never links.
import sys, os
args = sys.argv[1:]
out = None
for i, a in enumerate(args):
    for p in ("/Fo", "-Fo", "/OUT:", "-out:", "/out:", "/fo", "-fo"):
        if a.startswith(p) and len(a) > len(p):
            out = a[len(p):]
    if a in ("-o", "/fo", "-fo", "/Fo") and i + 1 < len(args):
        out = args[i + 1]
if "-E" in args or "/E" in args or "/EP" in args:
    sys.exit(0)
if out:
    if out.endswith(("\\", "/")) or os.path.isdir(out):
        src = [a for a in args if a.endswith((".c", ".cc", ".cpp"))]
        for s in src:
            open(os.path.join(out, os.path.splitext(os.path.basename(s))[0] + ".o"), "wb").close()
    else:
        os.makedirs(os.path.dirname(out) or ".", exist_ok=True)
        open(out, "wb").close()
sys.exit(0)
