"""Frame a pending, synthetic sprite replacement. Check both samples and unchanged files."""
import argparse
import hashlib
import json
import math
import os
from pathlib import Path
import struct
import subprocess
import zlib

from review_inputs import need

STAGED = "_Staging/pier/sprites/Harbor.png"
CURRENT = "Assets/_Project/Art/Sprites/pier/Harbor.png"


def fixture(lit):
    def chunk(name, data):
        return struct.pack(">I", len(data)) + name + data + struct.pack(">I", zlib.crc32(name + data))

    def pixel(x, y):
        if 84 <= x < 116 and 40 <= y < 64:
            u, v = x - 84, y - 40
            if u in (0, 1, 15, 16, 30, 31) or v in (0, 1, 11, 12, 22, 23):
                return "845237ff" if lit else "263951ff"
            if not lit:
                return "315071ff"
            return "ffcf68c0" if v < 11 else "ff9e44ff"
        # Brick wall, raised frame and sill surrounding the two panes.
        if 78 <= x < 122 and 64 <= y < 68:
            return "668499ff"
        if 81 <= x < 119 and 37 <= y < 64:
            return "131c30ff"
        if y % 8 == 0 or (x + 8 * (y//8 % 2)) % 16 == 0:
            return "233246ff"
        return ("3e5572ff", "354961ff", "3f5167ff")[(x//16+y//8) % 3]

    body = b"".join(b"\0"+b"".join(bytes.fromhex(pixel(x,y)) for x in range(160)) for y in range(96))
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">2I5B", 160,96,8,6,0,0,0))
            + chunk(b"IDAT",zlib.compress(body)) + chunk(b"IEND", b""))


def verify(text, hashes):
    need("MAGS_TEXTURE_BLOCKED" not in text and "MAGS_INPUT_TIMEOUT" not in text, "Interrupted")
    rows = [json.loads(s.split(" ",1)[1]) for s in text.splitlines() if s.startswith("MAGS_TEXTURE ")]
    need([r["step"] for r in rows] == ["frame","before","after","fit","finish"], "Invalid input order")
    for i, r in enumerate(rows):
        need(r["current"] == hashes[CURRENT] and r["proposed"] == hashes[STAGED], "Digest changed")
        need(r["bounds"] == [84,40,116,64] and r["pixels"] == 768 and r["alpha"] == 234,
             "Wrong changed region")
        need(r["base"] == "60.0 KiB · unchanged" and r["mips"] == "80.0 KiB · unchanged",
             "Mipmap estimate changed")
        w,h = r["size"]
        need(w > 100 and h > 100 and r["split"] == .5, "Unexpected wipe")
        if i in (0,4):
            need(r["zoom"] == 1 and r["pan"] == [0,0], "Fit did not restore the original view")
        else:
            pitch = .8*min(w/32,h/24)
            need(math.isclose(r["zoom"],pitch/min(w/160,h/96),abs_tol=1e-4)
                 and abs(r["pan"][0]+20*pitch)<.002 and abs(r["pan"][1]+4*pitch)<.002,
                 "Change bounds are off center")
    for r, side, x, rgb in [(rows[2],"Current",99,"263951"), (rows[3],"Proposed",100,"845237")]:
        need(r["pixel"]==f"{side}  ·  {x}, 52  ·  #{rgb}  ·  A 255", f"Wrong {side} sample")
    return dict(scope="Pending synthetic sprite in isolated GPUI. No import or Unity connection.",
                observations=rows, sourceHashes=hashes)


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary",type=Path,required=True)
    parser.add_argument("--out",type=Path,required=True)
    args=parser.parse_args()
    exe=args.binary.resolve(strict=True)
    need(exe.is_file() and os.access(exe,os.X_OK), "Expected a debug desktop")
    out=args.out.absolute()
    out.mkdir(mode=0o700)
    root,home=out/"Project",out/"home"
    root.mkdir()
    home.mkdir()
    for name in (".mags-texture-review",".mags-disposable"):
        (root/name).touch()
    for name in (STAGED,CURRENT):
        target=root/name
        target.parent.mkdir(parents=True)
        target.write_bytes(fixture(name==STAGED))

    def snapshot():
        result={}
        for folder in ("Assets","_Staging"):
            for p in (root/folder).rglob("*"):
                need(not p.is_symlink(), "Unexpected link")
                if p.is_file():
                    result[str(p.relative_to(root))]=hashlib.sha256(p.read_bytes()).hexdigest()
        return result
    before=snapshot()
    env=dict(HOME=str(home),XDG_CONFIG_HOME=str(home/"preferences"),LANG="en_US.UTF-8",
             PATH="/usr/bin:/bin:/usr/sbin:/sbin",GIT_CONFIG_GLOBAL=os.devnull,GIT_CONFIG_NOSYSTEM="1",
             MAGS_EDITOR="1",MAGS_EDITOR_LAB=str(root),MAGS_DISABLE_STREAM="1",MAGS_CHECK_DRAW="1",
             MAGS_CHECK_INPUT="repeat",MAGS_REVIEW_FIXTURE="1",MAGS_TEXTURE_CHECK="1")
    log=out/"input.log"
    with log.open("x") as stream:
        subprocess.run([exe],cwd=root,env=env,check=True,stdout=stream,stderr=subprocess.STDOUT,timeout=60)
    need(before==snapshot(),"Files changed")
    report=verify(log.read_text(),before)
    (out/"result.json").write_text(json.dumps(report,indent=2,ensure_ascii=False)+"\n")
    print("PASS pending sprite · 5 observations · 768 changed, 234 opacity · 2 samples · Fit · unchanged inputs")


if __name__=="__main__":
    main()
