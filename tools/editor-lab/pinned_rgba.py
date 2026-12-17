"""Create a tiny, disconnected color lab and verify its GPUI receipts.

Run create with a new directory, then the debug-assertions desktop with
MAGS_EDITOR=1 MAGS_EDITOR_LAB=<lab> MAGS_DISABLE_STREAM=1 MAGS_CHECK_DRAW=1
MAGS_CHECK_INPUT=repeat MAGS_CHECK_PINNED_RGBA=1 and an isolated HOME.
Use check <lab> <input.log> on combined stdout and stderr. For the native
Pixels button and paint counts add MAGS_CHECK_TEXELS=1 and check --pixels
in the default 1180 × 740 desktop layout.
"""
import argparse
import hashlib
import json
from pathlib import Path
import struct
import zlib


STEPS = ("pin-a next-b shift-left copy-a copy-b pan shift-right unpin repin "
         "next-c capture-c guard copy-c clear-a finish").split()
SIZES = [(16, 8), (32, 16), (32, 16)]
NAMES = ("01 A.png", "02 B.png", "03 C.png")
GUARDS = ("changed", "clickIgnored", "copyIgnored", "clearIgnored")


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


def rgba(source, x, y):
    # A fully transparent pixel with intentional nonzero RGB detects
    # premultiplication, hidden-color loss and accidental backdrop sampling.
    alpha = 0 if (source, x, y) == (0, 3, 3) else 61 + x * 3 + y * 2 + source * 5
    return bytes((11 + source * 47 + x * 3, 70 + y * 7 + source, 199 - x * 4 + source, alpha))


def png(source):
    def chunk(name, data):
        return (struct.pack(">I", len(data)) + name + data
                + struct.pack(">I", zlib.crc32(name + data)))

    w, h = SIZES[source]
    raw = b"".join(b"\0" + b"".join(rgba(source, x, y) for x in range(w)) for y in range(h))
    return (b"\x89PNG\r\n\x1a\n"
            + chunk(b"IHDR", struct.pack(">2I5B", w, h, 8, 6, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(raw, 0)) + chunk(b"IEND", b""))


def create(lab):
    lab.mkdir(exist_ok=False)
    (lab / "Assets").mkdir()
    for name in (".mags-disposable", ".mags-pinned-rgba"):
        (lab / name).touch(exist_ok=False)
    for i, name in enumerate(NAMES):
        with (lab / "Assets" / name).open("xb") as target:
            target.write(png(i))


def manifest(lab):
    assets = lab / "Assets"
    require(not lab.is_symlink() and not (lab / "ProjectSettings").exists()
            and all((lab / name).is_file() and not (lab / name).is_symlink()
                    for name in (".mags-disposable", ".mags-pinned-rgba")), "Expected the offline color lab")
    require(assets.is_dir() and not assets.is_symlink()
            and sorted(p.name for p in assets.iterdir()) == list(NAMES), "Asset inventory changed")
    hashes = []
    for i, name in enumerate(NAMES):
        path = assets / name
        data = png(i)
        require(not path.is_symlink() and path.is_file() and path.stat().st_size == len(data)
                and path.read_bytes() == data, f"{name} is missing or changed")
        hashes.append(hashlib.sha256(data).hexdigest())
    return hashes


def sample(source, x, y):
    color = rgba(source, x, y)
    # A and B are wipe positions. Changing the selected file from B.png to
    # C.png keeps the B label and must change the source hash and RGBA bytes.
    side = "A" if source == 0 else "B"
    label = f"{side}  ·  {x}, {y}  ·  #{color[:3].hex().upper()}  ·  A {color[3]}"
    return label, "#" + color.hex().upper()


def check(lab, log, *, pixels=False):
    hashes = manifest(lab)
    left_a, left_b = sample(0, 3, 3), sample(1, 6, 6)
    right_a, right_b, right_c = sample(0, 12, 4), sample(1, 24, 9), sample(2, 24, 9)
    left = [left_a[0], left_b[0]]
    right = [right_b[0], right_a[0]]
    changed = [right_c[0], right_a[0]]
    colors = [None, None, None, left, left, left, left, right, None, left, None,
              changed, changed, changed, None]
    copies = {"copy-a": left_a[1], "copy-b": left_b[1], "copy-c": right_c[1]}
    copied = {"copy-b": 0, "pan": 1, "shift-right": 1, "clear-a": 0}
    events = []
    for line in log.splitlines():
        require(not line.startswith(("MAGS_PIN_BLOCKED", "MAGS_INPUT_TIMEOUT", "MAGS_REPEAT_BLOCKED",
                                     "MAGS_INPUT_GUARD", "MAGS_RECEIPT ")), "Blocked or nonlocal input")
        require("panicked at" not in line, "Desktop panicked")
        if line.startswith("MAGS_PIN_"):
            name, value = line.split(" ", 1)
            events.append((name, value))

    def consume(tag):
        require(events and events[0][0] == tag, f"Missing or reordered {tag} receipt")
        return events.pop(0)[1]

    area = None
    for i, step in enumerate(STEPS):
        if pixels:
            # This 2:1 image fills the default canvas horizontally. After the
            # pan, one extra 32px source column crosses the B half of the wipe.
            # Transparent texel (3, 3) on A must never emit a colored quad.
            for name in (["pixels", step] if step == "shift-left" else [step]):
                event = json.loads(consume("MAGS_PIN_TEXELS"))
                w, h = event["area"]
                need_view = all(type(n) in (int, float) for n in (w, h)) and 620 <= w <= 1400 and h >= w / 2 + 24
                require(need_view and (area is None or area == (w, h)), "Unexpected pixel lab viewport")
                area = (w, h)
                on = name != "pixels" and i >= 2
                count = [63, 272 if 6 <= i < 10 else 256] if on else [0, 0]
                if name == "finish":
                    count = [0, 512]
                require(event["before"] == name and event["enabled"] is on
                        and all(type(n) is int for n in event["painted"]) and event["painted"] == count,
                        f"Incorrect visible texels before {name}")
        if step == "guard":
            guards = json.loads(consume("MAGS_PIN_GUARDS"))
            require(all(guards.get(key) is True for key in GUARDS), "Old image or color ticket survived")
        row = json.loads(consume("MAGS_PIN_RGBA"))
        source = 0 if i < 2 else 1 if i < 10 else 2
        require(row["before"] == step, f"Expected {step}")
        require(row["file"] == source and row["sha"] == hashes[source]
                and row["dimensions"] == list(SIZES[source]), f"{step} used the wrong source")
        require(row["reference"] is (0 < i < 14) and row["wipe"] is (2 <= i < 14)
                and row["split"] == 0.5 and row["zoom"] == 1, f"{step} changed the comparison")
        require(row["pan"] == ([18, -11] if 6 <= i < 10 else [0, 0])
                and row["drag"] is False, f"{step} lost the pan or the pointer release")
        require(row["colors"] == colors[i], f"{step} has a stale or incorrect color pair")
        require(row["copied"] == copied.get(step)
                and not isinstance(row["copied"], bool), f"{step} selected the wrong copy button")
        if step in copies:
            require(consume("MAGS_PIN_SINK") == copies[step], f"{step} copied the wrong RGBA bytes")
    require(not events, "Unexpected extra color receipts")
    return {"observations": len(STEPS), "pixelPaintChecks": 16 if pixels else 0,
            "privateCopies": copies, "unchangedPNGs": hashes,
            "native": ["Shift-click", "A/B", "pan", "unpin", "copy buttons", "replace source", "clear A"],
            "injectedGuards": list(GUARDS), "systemClipboard": "unused"}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("create").add_argument("lab", type=Path)
    verify = commands.add_parser("check")
    verify.add_argument("lab", type=Path)
    verify.add_argument("log", type=Path)
    verify.add_argument("--pixels", action="store_true", help="Require the Pixels toggle and visible cell counts")
    args = parser.parse_args()
    if args.command == "create":
        create(args.lab)
        print(json.dumps(manifest(args.lab), indent=2))
    else:
        print(json.dumps(check(args.lab, args.log.read_text(), pixels=args.pixels), indent=2))
