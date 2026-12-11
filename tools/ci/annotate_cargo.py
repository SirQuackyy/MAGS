#!/usr/bin/env python3
"""Turn `cargo build/test` output into GitHub annotations (readable without a login).

    cargo test --workspace --no-fail-fast 2>&1 | tee test.log || python3 tools/ci/annotate_cargo.py test.log

One annotation per compile error and per failed test binary (its failed tests, panic
messages and output tail — also covers crashes such as stack overflows that print no
`---- test stdout ----` block). GitHub keeps at most 10 error annotations per step.
"""
import re
import sys


def esc(t: str) -> str:
    return t.replace("%", "%25").replace("\r", "%0D").replace("\n", "%0A")


def prop(t: str) -> str:
    return esc(t).replace(":", "%3A").replace(",", "%2C")


def compile_errors(lines):
    out, i = [], 0
    while i < len(lines):
        l = lines[i]
        if re.match(r"^error(\[E\d+\])?: ", l) and not re.match(r"^error: (test failed|could not compile|\d+ targets? failed)", l):
            block = [l]
            i += 1
            while i < len(lines) and lines[i].strip() and not re.match(r"^(error|warning)(\[|:)", lines[i]):
                block.append(lines[i])
                i += 1
            out.append((l[:150], "\n".join(block[:30])))
            continue
        i += 1
    return out


def failed_binaries(lines):
    """Split at cargo's `Running <binary>` lines; keep sections that failed."""
    sections, cur = [], None
    for l in lines:
        m = re.match(r"^\s+Running (.+)$", l)
        if m:
            cur = [m.group(1), []]
            sections.append(cur)
        elif cur is not None:
            cur[1].append(l)
    out = []
    for name, body in sections:
        text = "\n".join(body)
        crashed = re.search(r"process didn't exit successfully|overflowed its stack|STATUS_[A-Z_]+|exit code: 0x", text)
        failed = [m.group(1) for m in re.finditer(r"^test (\S+) \.\.\. FAILED$", text, re.M)]
        if not (crashed or failed or "test result: FAILED" in text):
            continue
        panics = [l.strip() for l in body if re.search(r"panicked at|assertion|left:|right:|overflowed|Caused by|exit code|STATUS_|Error:", l)][:20]
        last_running = [l for l in body if re.match(r"^test \S+ \.\.\. ", l)][-3:]
        tail = [l for l in body if l.strip()][-12:]
        parts = []
        if failed:
            parts.append("failed: " + ", ".join(failed))
        if crashed and not failed:
            parts.append("crashed; last tests started:\n" + "\n".join(last_running))
        parts += panics
        parts.append("--- tail ---")
        parts += tail
        crate = re.search(r"deps[\\/]([A-Za-z0-9_]+?)-[0-9a-f]{6,}", name)
        short = (crate.group(1) + " " if crate else "") + re.sub(r"\s*\(.*\)$", "", name)
        out.append((f"{short}: {'crashed' if crashed and not failed else str(len(failed)) + ' failed test(s)'}", "\n".join(parts)))
    return out


def main(path: str) -> None:
    lines = open(path, encoding="utf-8", errors="replace").read().splitlines()
    notes = compile_errors(lines) + failed_binaries(lines)
    for title, body in notes[:9]:
        print(f"::error title={prop(title)}::{esc(body)}")
    summary = [l for l in lines if re.match(r"^(error: \d+ targets? failed|\s+`-p .*`$)", l)]
    if notes[9:] or not notes:
        extra = [f"... and {len(notes) - 9} more: " + ", ".join(t for t, _ in notes[9:])] if notes[9:] else ["no failures recognised (see the job log)"]
        print(f"::error title={prop('cargo summary')}::{esc(chr(10).join(extra + summary[-10:]))}")


if __name__ == "__main__":
    main(sys.argv[1])
