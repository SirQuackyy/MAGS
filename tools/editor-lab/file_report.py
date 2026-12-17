"""Synthetic, disconnected GPUI file report replay.

Run create <new-lab>, then a debug-assertions build with isolated HOME,
MAGS_EDITOR=1 MAGS_EDITOR_LAB=<lab> MAGS_DISABLE_STREAM=1 MAGS_CHECK_DRAW=1
MAGS_CHECK_INPUT=repeat MAGS_REVIEW_FIXTURE=1 MAGS_CHECK_FILE_REPORT=1.
MAGS_REPORT_HOLD_MS=8000 leaves the first report visible for capture after
MAGS_REPORT_CAPTURE. Check <lab> <input.log> on combined stdout and stderr.
"""
import argparse
import hashlib
import json
from pathlib import Path
import struct
import zlib

MODELS = Path("_Staging/pier/models")
PRIMARY = MODELS / "Harbor.blend"
PHOTO = MODELS / "Harbor_reference.png"
CHANGED = MODELS / "Replaced.blend"
UNKNOWN = Path("Assets/Reflections.bank")
MARKERS = (".mags-disposable", ".mags-file-report")
STEPS = ("report", "image", "restored", "changed", "missing", "unknown", "finish")
REASONS = {
    PRIMARY: "This format has no geometry viewer. Export GLB, glTF or FBX for orbit and wireframe controls.",
    UNKNOWN: "No preview decoder is available for this file type. Inspect it manually in a trusted application.",
}


def require(ok, message):
    if not ok:
        raise ValueError(message)


def photo():
    def chunk(tag, data):
        return (struct.pack(">I", len(data)) + tag + data
                + struct.pack(">I", zlib.crc32(tag + data)))

    def pixel(x, y):
        if (x - 91)**2 + (y - 20)**2 < 9**2:
            return bytes((255, 189, 95, 255))
        if (x < 62 and 36 <= y < 40) or (x in (8, 27, 46, 58) and 30 <= y < 56):
            return bytes((18, 28, 50, 255))
        if y >= 42:
            return bytes((21, 63 + (x // 8 + y * 7) % 24, 139, 255))
        return bytes((62 + 3 * y, 94 + 2 * y, 178 + y, 255))

    raw = b"".join(b"\0" + b"".join(pixel(x, y) for x in range(128)) for y in range(64))
    return (b"\x89PNG\r\n\x1a\n"
            + chunk(b"IHDR", struct.pack(">2I5B", 128, 64, 8, 6, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(raw, 0)) + chunk(b"IEND", b""))


def files():
    # Synthetic source bytes span two hash blocks. Only the last byte
    # differs on the stale submission. Neither is a real Blender scene.
    original = (b"MAGS lab source\0" + bytes(range(251)) * 280)[:70000]
    replaced = original[:-1] + bytes([original[-1] ^ 1])
    return {PRIMARY: original, PHOTO: photo(), CHANGED: replaced,
            UNKNOWN: b"MAGS lab bank\0" + bytes(range(251)) * 17}


def create(lab):
    lab.mkdir(exist_ok=False)
    for marker in MARKERS:
        (lab / marker).touch(exist_ok=False)
    (lab / MODELS).mkdir(parents=True)
    (lab / "Assets").mkdir()
    for rel, data in files().items():
        with (lab / rel).open("xb") as target:
            target.write(data)


def manifest(lab):
    expected = files()
    require(not lab.is_symlink() and lab.is_dir()
            and not (lab / "ProjectSettings").exists() and not (lab / "ProjectSettings").is_symlink()
            and all(not (lab / m).is_symlink() and (lab / m).is_file()
                    and (lab / m).stat().st_size == 0 for m in MARKERS), "Expected the file report lab")
    for rel in (Path("_Staging"), MODELS.parent, MODELS, UNKNOWN.parent):
        folder = lab / rel
        require(not folder.is_symlink() and folder.is_dir(), "Invalid fixture folder")
        names = {p.relative_to(rel).parts[0] for p in expected if rel in p.parents}
        require({p.name for p in folder.iterdir()} == names, "File inventory changed")
    for rel, data in expected.items():
        path = lab / rel
        require(not path.is_symlink() and path.is_file() and path.stat().st_size == len(data)
                and path.read_bytes() == data, f"{rel.name} is missing or changed")
    return {rel: (len(data), hashlib.sha256(data).hexdigest()) for rel, data in expected.items()}


def unique_fields(items):
    require(len(dict(items)) == len(items), "Duplicate receipt field")
    return dict(items)


def check(lab, log):
    stamps = manifest(lab)
    capture = None
    rows = []
    for line in log.splitlines():
        require("panicked at" not in line and not line.startswith((
            "MAGS_INPUT_TIMEOUT", "MAGS_INPUT_GUARD", "MAGS_REPEAT_BLOCKED",
            "MAGS_PIN_", "MAGS_RECEIPT", "MAGS_REPORT_BLOCKED")), "Unsafe or blocked replay")
        if not line.startswith("MAGS_REPORT_"):
            continue
        event, value = line.split(" ", 1)
        if event == "MAGS_REPORT_CAPTURE":
            require(capture is None and not rows and value.isascii() and value.isdecimal()
                    and int(value) <= 15000, "Invalid capture marker")
            capture = int(value)
        else:
            require(event == "MAGS_REPORT_ROW" and capture is not None, "Unexpected replay event")
            rows.append(json.loads(value, object_pairs_hook=unique_fields))
    require(capture is not None and len(rows) == len(STEPS), "Incomplete or repeated observations")
    for step, row in zip(STEPS, rows):
        image = step == "image"
        project = step == "unknown"
        error = step if step in ("changed", "missing") else None
        review = None if project else {"changed": 2, "missing": 3}.get(step, 1)
        path = PHOTO if image else UNKNOWN if project else PRIMARY
        size, digest = (None, None) if error else stamps[path]
        paint = None
        if not image and not error:
            paint = {
                "visible": True, "localActions": False,
                "kind": "File  ·  BANK" if project else "3D source  ·  BLEND",
                "size": f"{size} bytes", "reason": REASONS[path],
                "lines": [digest[:32], digest[32:]],
            }
        expected = {
            "before": step, "review": review, "pending": not project,
            "source": "Included file" if image else "Project" if project else "Review",
            "digest": digest, "bytes": size, "paint": paint, "blocked": error,
            "includedButton": paint is not None and not project,
            "rendered": [128, 64] if image else None, "verified": not project and not error,
            "message": error is not None, "canvas": image, "returnButton": image,
        }
        require(isinstance(row, dict) and row.keys() == expected.keys(), f"{step} has wrong fields")
        for field, wanted in expected.items():
            # JSON comparison also rejects bool substituted for numeric review IDs.
            require(json.dumps(row[field], sort_keys=True) == json.dumps(wanted, sort_keys=True),
                    f"{step} has incorrect {field}")
    return {"observations": len(rows), "captureHoldMs": capture, "pendingPreserved": True,
            "blocked": ["changed", "missing"], "included": [128, 64],
            "files": {p.name: {"bytes": size, "sha256": digest} for p, (size, digest) in stamps.items()},
            "localActions": "hidden"}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("create").add_argument("lab", type=Path)
    verify = commands.add_parser("check")
    verify.add_argument("lab", type=Path)
    verify.add_argument("log", type=Path)
    args = parser.parse_args()
    if args.command == "create":
        create(args.lab)
    else:
        print(json.dumps(check(args.lab, args.log.read_text()), indent=2))
