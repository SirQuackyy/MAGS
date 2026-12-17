"""Disconnected Review drill-down. Only two synthetic, read-only local reports."""
import argparse
import hashlib
import json
import mmap
import os
from pathlib import Path
import subprocess
import sys
import time

from review_inputs import need
from tool_sound import coords, exact, file, snapshot, unique

MARKER = "MAGS_JSON_VISIBLE"
DONE = "MAGS_JSON_DONE"
A = "01 Encounters.json"
B = "02 Hazards.json"
CANARY = "PRIVATE-LAB-ECHO"
HIDDEN = "••• hidden"
# Labels identify the actual control under a measured window click.
FIRST = "json-field"
SWITCH = "json-switch"
UP = "json-up"
# File, field path (indices), mode, page and expected input, all before the click.
STEPS = [
    ("list", A, (), False, 0, FIRST),
    ("next", A, (0,), False, 0, "json-next"),
    ("partial", A, (0,), False, 1, "json-next"),
    ("json", A, (0,), False, 2, SWITCH),
    ("chunk", A, (0,), True, 0, "json-next"),
    ("fields", A, (0,), True, 1, SWITCH),
    ("detail", A, (0,), False, 2, FIRST),
    ("damage", A, (0, 12), False, 0, FIRST),
    ("back-detail", A, (0, 12, 0), True, 0, UP),
    ("back-list", A, (0, 12), False, 0, UP),
    ("start", A, (0,), False, 2, "json-first"),
    ("last", A, (0,), False, 0, "json-last"),
    ("root", A, (0,), False, 2, "json-root"),
    ("replace", A, (), False, 0, "next-out"),
    ("other", B, (), False, 0, FIRST),
    ("return", B, (0,), False, 0, "prev-out"),
    ("finish", A, (), False, 0, ""),
]


def encoded(obj):
    return json.dumps(obj, ensure_ascii=False, sort_keys=True, separators=(",", ":")).encode()


def source(name, clean):
    if name == B:
        return {"hazards": [{"level": 8, "name": "Tide pool", "status": "pending"}]}
    names = ["Lookout", "Quarry", "Old fort", "Landing", "Channel", "Shipwreck", "Cove",
             "Sunken vault", "Signal tower", "Pine forest", "Tunnels", "East gate", "Harbor ambush"]
    return {"encounters": [dict(damage=24 + 4*i, enemies=2 + i//4, name=title,
                                status="passed", time=6+i,
                                **({"⟪hidden field 6⟫": HIDDEN} if clean else {"token": CANARY}))
                           for i, title in enumerate(names)]}


def identity(name):
    data = encoded(source(name, False))
    return len(data), hashlib.sha256(data).hexdigest()


def expected(step, hit):
    name, asset, path, mode, page, control = step
    value = source(asset, True)
    for index in path:
        value = list(value.values())[index] if isinstance(value, dict) else value[index]
    serialized = encoded(value)
    payload = serialized.decode()
    n = len(payload) if mode else len(value)
    width = 480 if mode else 6
    chunk = payload[page*width:(page+1)*width] if mode else None
    need(0 <= page*width < n, "Invalid expected report page")
    length, sha = identity(asset)
    return dict(step=name, control=control, hit=hit, fileSha256=sha, bytes=length,
                oldClickRejected=True if name in ("other", "finish") else None,
                report=dict(path=list(path), page=page, pages=(n+width-1)//width, json=mode,
                            hidden=13 if asset == A else 0, valueSha256=hashlib.sha256(serialized).hexdigest(),
                            chunkSha256=hashlib.sha256(chunk.encode()).hexdigest() if mode else None))


def verify(text):
    need(len(text) <= 2_000_000 and "panicked at" not in text and CANARY not in text,
         "Oversized log, panic or exposed private value")
    lines = [line for line in text.splitlines() if "MAGS_" in line]
    need(len(lines) == len(STEPS) + 2 and lines[7] == MARKER and lines[-1] == DONE,
         "Expected one capture, exact sequence and clean completion")
    rows = []
    for i, step in enumerate(STEPS):
        line = lines[i + (i >= 7)]
        need(line.startswith("MAGS_JSON "), "Unexpected command or reader")
        row = json.loads(line[len("MAGS_JSON "):], object_pairs_hook=unique)
        need(type(row) is dict, "Invalid observation")
        hit = row.get("hit")
        need(coords(hit, 2) if step[-1] else hit is None, "Missing or invalid measured target")
        need(exact(row, expected(step, hit)), f"Incorrect navigation, value, digest or selection at {step[0]}")
        rows.append(row)
    return rows


def prepare(out, hold):
    need(type(hold) is int and 500 <= hold <= 10000 and out == out.resolve()
         and not os.path.lexists(out) and out.parent.is_dir(), "Use a fresh output and 500–10000 ms hold")
    out.mkdir(mode=0o700)
    lab = out / "Project"
    (lab / "Assets").mkdir(parents=True)
    for marker in (".mags-disposable", ".mags-json-report"):
        (lab / marker).touch(exist_ok=False)
    for name in (A, B):
        with (lab / "Assets" / name).open("xb") as stream:
            stream.write(encoded(source(name, False)))
    prefs = out / "preferences"
    env = dict(PATH="/usr/bin:/bin", HOME=str(out), XDG_CONFIG_HOME=str(prefs),
               APPDATA=str(prefs), XDG_DATA_HOME=str(out/"data"), LANG="en_US.UTF-8",
               MAGS_EDITOR="1", MAGS_DISABLE_STREAM="1", MAGS_CHECK_DRAW="1",
               MAGS_CHECK_INPUT="repeat", MAGS_CHECK_JSON_REPORT="1", MAGS_JSON_HOLD_MS=str(hold),
               MAGS_EDITOR_LAB=str(lab), GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull,
               GIT_ALLOW_PROTOCOL="", GIT_CEILING_DIRECTORIES=str(out), GIT_TERMINAL_PROMPT="0",
               GIT_OPTIONAL_LOCKS="0")
    return lab, env


def sources(lab):
    need(lab == lab.resolve(strict=True) and lab.is_dir() and
         {p.name for p in lab.iterdir()} == {".mags-disposable", ".mags-json-report", "Assets"},
         "Unexpected project or marker")
    for marker in (".mags-disposable", ".mags-json-report"):
        need(file(lab / marker, 0) == b"", "Changed marker")
    assets = lab / "Assets"
    need(not assets.is_symlink() and assets.is_dir() and {p.name for p in assets.iterdir()} == {A, B},
         "Changed project assets")
    for name in (A, B):
        need(file(assets / name, 16384) == encoded(source(name, False)), "Report file changed")
    return snapshot(lab)


def binary_pin(binary):
    need(binary.is_file() and os.access(binary, os.X_OK), "Expected development executable")
    with binary.open("rb") as stream, mmap.mmap(stream.fileno(), 0, access=mmap.ACCESS_READ) as data:
        need(data[:4] in (b"\xcf\xfa\xed\xfe", b"\xca\xfe\xba\xbe", b"\xca\xfe\xba\xbf"),
             "Expected macOS development executable")
        for key in (MARKER, DONE, "MAGS_JSON_ABORT", "MAGS_JSON_HOLD_MS", ".mags-json-report",
                    "json-field", "json-switch", "json-up", "oldClickRejected",
                    identity(A)[1], identity(B)[1]):
            need(data.find(key.encode()) != -1, "Missing JSON replay or incorrect fixture pin")
        return hashlib.sha256(data).hexdigest()


def run(args, observe=None):
    need(sys.platform == "darwin", "Use a macOS development build")
    binary = args.binary.resolve(strict=True)
    pin = binary_pin(binary)
    out = args.out.absolute()
    lab, env = prepare(out, args.hold_ms)
    baseline = sources(lab)
    log = out / "input.log"
    seen = False
    with log.open("x") as sink:
        app = subprocess.Popen([binary], env=env, cwd=out, stdout=sink, stderr=subprocess.STDOUT)
        try:
            start = time.monotonic()
            while app.poll() is None:
                need(time.monotonic()-start < 100, "JSON replay timed out")
                text = file(log, 2_000_000).decode(errors="replace")
                need("MAGS_JSON_ABORT" not in text and "panicked at" not in text and CANARY not in text,
                     "Review refused the replay, exposed a private value or panicked")
                if not seen and MARKER in text.splitlines():
                    need(sources(lab) == baseline, "Changed during preview")
                    seen = True
                    if observe:
                        observe(app.pid)
                time.sleep(.08)
            need(app.returncode == 0 and seen, "No capture marker or failed replay")
        finally:
            if app.poll() is None:
                app.terminate()
                app.wait(timeout=8)
    rows = verify(file(log, 2_000_000).decode())
    need(binary_pin(binary) == pin and sources(lab) == baseline, "Changed executable or input files")
    proof = dict(scope="Disconnected GPUI Review. Only two synthetic local JSON snapshots.",
                 binarySha256=pin, observations=rows, windowClicks=len(rows)-1,
                 unchanged=True, oldCallbacksRejected=2, live=False)
    with (out / "verified.json").open("x") as stream:
        json.dump(proof, stream, indent=2)
        stream.write("\n")
    print("PASS nested JSON, paging, field restoration, two stale callbacks and unchanged reports")
    return proof


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--hold-ms", type=int, default=4000)
    run(parser.parse_args())
