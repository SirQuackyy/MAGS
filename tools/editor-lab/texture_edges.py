"""Exercise four jump buttons on paired PNGs in an offline disposable Review window."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import struct
import subprocess
import zlib

from check_repeat import check

SIZE = (160, 96)
NAMES = {"A": "01  Pier before.png", "B": "02  Beacon lit.png"}
# Independent, asymmetric discontinuities distinguish axes, side, orientation and row.
PAIRS = {
    "ax": [(159, 63, "F59D49"), (0, 63, "17283C")],
    "by": [(31, 95, "2FDAC4"), (31, 0, "152442")],
    "ay": [(103, 95, "17283C"), (103, 0, "FFBD77")],
    "bx": [(159, 11, "152442"), (0, 11, "34FAE2")],
}


def require(ok, message):
    if not ok:
        raise ValueError(message)


def png(side):
    def chunk(name, body):
        return (struct.pack(">I", len(body)) + name + body +
                struct.pack(">I", zlib.crc32(name + body)))

    overrides = {(x, y): bytes.fromhex(rgb) for k, pair in PAIRS.items()
                 if k[0] == side.lower() for x, y, rgb in pair}
    ink = ("17283C", "234362", "346889", "DB965A") if side == "A" else (
        "152442", "1F425F", "23656F", "38A595")
    colors = [bytes.fromhex(c) for c in ink]
    width, height = SIZE
    raw = bytearray()
    for y in range(height):
        raw.append(0)
        for x in range(width):
            dx, dy = abs((x % 32) - 15.5), abs((y % 32) - 15.5)
            d = dx + dy
            index = 3 if d in (5, 14) else 2 if d < 5 else 1 if d < 14 else 0
            raw.extend(overrides.get((x, y), colors[index]))
    header = struct.pack(">2I5B", width, height, 8, 2, 0, 0, 0)
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header)
            + chunk(b"IDAT", zlib.compress(raw)) + chunk(b"IEND", b""))


def verify(text, sources):
    rows = []
    for line in text.splitlines():
        require(not line.startswith(("MAGS_REPEAT_BLOCKED", "MAGS_INPUT_TIMEOUT")), "Blocked")
        if line.startswith("MAGS_REPEAT "):
            rows.append(json.loads(line.split(" ", 1)[1]))
    steps = ["pin", "open-b", "repeat-2"]
    positions = {}
    for n, codes in [(2, ("ax", "by")), (3, ("ay", "bx"))]:
        for code in codes:
            positions[code] = (len(steps), n)
            steps.extend([f"seam-{code[0]}-{code[1]}", f"hover-{code}-", f"hover-{code}+"])
        steps.extend(["fit-pair", "hover-a", "hover-b"])
        if n == 2:
            steps.append("repeat-3")
    steps.extend(["actual", "fit", "repeat-1", "clear", "finish"])
    require([r["before"] for r in rows] == steps, "Missing or reordered input")
    for i, row in enumerate(rows):
        require(row["sha"] == sources["A" if i < 2 else "B"], "Unexpected image")
        require(row["decoded"] == list(SIZE), "Scaled fixture")
        if 2 <= i < len(rows) - 1:
            require(row["pinned"] and row["wipe"] and row["split"] == .5, "Comparison changed")
    observed = {}
    for code, (i, count) in positions.items():
        samples = []
        for j, (x, y, rgb) in enumerate(PAIRS[code]):
            state = rows[i + 2 + j]
            require(state["count"] == count and state["crisp"] and state["zoom"] > 1,
                    "Magnification or repeat failed")
            expected = f"{code[0].upper()}  ·  {x}, {y}  ·  #{rgb}  ·  A 255"
            require(state["pixel"] == expected, f"{code} expected {expected}, got {state['pixel']}")
            samples.append(expected)
        observed[code] = samples
    normal = [r for r in rows if not r["before"].startswith(("seam-", "hover-ax", "hover-ay",
                                                             "hover-bx", "hover-by", "fit-pair"))]
    baseline = check("\n".join("MAGS_REPEAT " + json.dumps(r) for r in normal))
    return dict(states=len(rows), samples=observed, baseline=baseline, sources=sources)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--binary", type=Path, required=True)
    args = parser.parse_args()
    binary = args.binary.resolve(strict=True)
    require(binary.is_file() and os.access(binary, os.X_OK), "Expected an executable")
    out = args.out.absolute()
    out.mkdir(mode=0o700)
    lab, home = out/"Project", out/"home"
    home.mkdir()
    (lab/"Assets").mkdir(parents=True)
    (lab/".mags-disposable").touch()
    paths = {side: lab/"Assets"/name for side, name in NAMES.items()}
    for side, path in paths.items():
        path.write_bytes(png(side))

    def hashes():
        return {s: hashlib.sha256(p.read_bytes()).hexdigest() for s, p in paths.items()}

    before = hashes()
    env = dict(PATH="/usr/bin:/bin:/usr/sbin:/sbin", LANG="en_US.UTF-8",
               HOME=str(home), XDG_CONFIG_HOME=str(home/"preferences"),
               GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull, MAGS_EDITOR="1",
               MAGS_EDITOR_LAB=str(lab), MAGS_CHECK_DRAW="1", MAGS_DISABLE_STREAM="1",
               MAGS_CHECK_INPUT="repeat", MAGS_SEAM_CHECK="1")
    log = out/"input.log"
    with log.open("x") as f:
        subprocess.run([str(binary)], cwd=lab, env=env, stdout=f,
                       stderr=subprocess.STDOUT, check=True, timeout=75)
    require(hashes() == before and set((lab/"Assets").iterdir()) == set(paths.values()),
            "Source files changed")
    result = verify(log.read_text(), before)
    (out/"verified.json").write_text(json.dumps(result, indent=2, ensure_ascii=False) + "\n")
    print(f"Passed {result['states']} states, four jumps and eight source texels")


if __name__ == "__main__":
    main()
