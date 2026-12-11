#!/usr/bin/env python3
"""Turn `cargo build/test` output into GitHub annotations (readable without a login).

    cargo test --workspace --no-fail-fast 2>&1 | tee test.log || python3 tools/ci/annotate_cargo.py test.log

GitHub shows at most 10 error annotations per step: compile errors first, then each failed
test with the tail of its output, then one summary annotation.
"""
import re
import sys


def esc(t: str) -> str:
    return t.replace("%", "%25").replace("\r", "%0D").replace("\n", "%0A")


def prop(t: str) -> str:
    return esc(t).replace(":", "%3A").replace(",", "%2C")


def main(path: str) -> None:
    lines = open(path, encoding="utf-8", errors="replace").read().splitlines()
    notes: list[tuple[str, str]] = []
    # compile errors: "error[E0425]: ..." / "error: ..." blocks up to the next blank line
    i = 0
    while i < len(lines):
        l = lines[i]
        if re.match(r"^error(\[E\d+\])?: ", l) and not l.startswith("error: test failed") and "could not compile" not in l:
            block = [l]
            i += 1
            while i < len(lines) and lines[i].strip() and not re.match(r"^(error|warning)(\[|:)", lines[i]):
                block.append(lines[i])
                i += 1
            notes.append((l[:120], "\n".join(block[:30])))
            continue
        i += 1
    # failed tests: "---- name stdout ----" sections
    for m in re.finditer(r"^---- (\S+) stdout ----$", "\n".join(lines), re.M):
        start = "\n".join(lines).count("\n", 0, m.start()) + 1
        body = []
        for l in lines[start:start + 80]:
            if l.startswith("---- ") or l == "failures:" or l.startswith("successes:"):
                break
            body.append(l)
        tail = [l for l in body if l.strip()][-25:]
        notes.append((f"test {m.group(1)} failed", "\n".join(tail)))
    summary = [l for l in lines if re.match(r"^(test result:|error: test failed|error: could not compile|\s+\S+::\S+$)", l)]
    for title, body in notes[:9]:
        print(f"::error title={prop(title)}::{esc(body)}")
    rest = notes[9:]
    extra = ([f"... and {len(rest)} more: " + ", ".join(t for t, _ in rest)] if rest else []) + summary[-15:]
    if extra or not notes:
        print(f"::error title={prop('cargo summary')}::{esc(chr(10).join(extra) or 'cargo failed; no error lines recognised (see the job log)')}")


if __name__ == "__main__":
    main(sys.argv[1])
