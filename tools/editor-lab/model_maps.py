"""Local derivative and transcript verifier for model_uv.py --maps.

The two same-named materials split the original triangle list. Every inspected
channel has a distinct pattern. Packed source alpha is deliberately unrelated.
"""
import copy
import hashlib
import json
import math
import struct
import zlib

from review_inputs import need

SIZE = 64
GLB_BYTES = 78288
HASH = "12b988764c1d5fb16f8b36133f9a11e77f96be2a9a77a146e3e5d8ed4d247fbf"
FRAMES = ["normal", "metallic", "roughness", "second", "occlusion", "uv1", "model"]
STEPS = ["orbit", "maps", "metal", "rough", "next", "prev", "occlusion", "restore", "uv", "back", "return", "finish"]
MODES = ["model", "model", "normal0", "metallic0", "roughness0", "roughness1",
         "roughness0", "occlusion0", "roughness0", "uv1", "roughness0", "model"]


def texel(image, x, y):
    # A field of rounded studs and two deliberately distinct linear masks.
    dx, dy = 2*(x % 16) - 15, 2*(y % 16) - 15
    radius = dx*dx + dy*dy
    if image == 1:
        if radius >= 225:
            return (128, 128, 255, 0)
        return (128+8*dx, 128-8*dy, 128+math.isqrt(127*127-64*radius), 0)
    if image == 2:
        return (max(20, 250 - 2 * abs(150 - radius)), x*4, 220 if radius < 160 else 30, y*4)
    return (30, 220 if (x//8+y//8) % 2 else 45, x*4, 255-y*4)


def png(image):
    def chunk(tag, data):
        return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", zlib.crc32(tag+data))

    raw = b"".join(b"\0" + bytes(v for x in range(SIZE) for v in texel(image, x, y)) for y in range(SIZE))
    # A single uncompressed deflate block keeps the pin independent of zlib version.
    stream = b"\x78\x01\x01" + struct.pack("<HH", len(raw), 65535-len(raw)) + raw + struct.pack(">I", zlib.adler32(raw))
    header = struct.pack(">2I5B", SIZE, SIZE, 8, 6, 0, 0, 0)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header) + chunk(b"IDAT", stream) + chunk(b"IEND", b"")


def derivative(blob):
    n = struct.unpack_from("<I", blob, 12)[0]
    doc = json.loads(blob[20:20+n])
    data = bytearray(blob[28+n:])

    def view(raw):
        data.extend(bytes(-len(data) % 4))
        doc["bufferViews"].append(dict(buffer=0, byteOffset=len(data), byteLength=len(raw)))
        data.extend(raw)
        return len(doc["bufferViews"]) - 1

    for i in (1, 2, 3):
        doc["images"].append(dict(mimeType="image/png", bufferView=view(png(i))))
        doc["textures"].append(dict(source=i))
    first, = doc["materials"]
    first["normalTexture"] = dict(index=1, scale=.75)
    first["pbrMetallicRoughness"].update(metallicFactor=.5, roughnessFactor=.25,
                                         metallicRoughnessTexture=dict(index=2))
    second = copy.deepcopy(first)
    del second["normalTexture"]
    second["pbrMetallicRoughness"]["metallicRoughnessTexture"] = dict(index=3)
    first["occlusionTexture"] = dict(index=2, texCoord=1, strength=.625)
    doc["materials"].append(second)
    original, = doc["meshes"][0]["primitives"]
    parts = []
    for i in range(2):
        indices = struct.pack("<336H", *range(i*336, (i+1)*336))
        parts.append(dict(original, material=i, indices=len(doc["accessors"])))
        doc["accessors"].append(dict(bufferView=view(indices), type="SCALAR", componentType=5123, count=336))
    doc["meshes"][0]["primitives"] = parts
    doc["buffers"][0]["byteLength"] = len(data)
    manifest = json.dumps(doc, sort_keys=True, separators=(",", ":"), allow_nan=False).encode()
    manifest += b" " * (-len(manifest) % 4)
    return (struct.pack("<4sIII4s", b"glTF", 2, 28+len(manifest)+len(data), len(manifest), b"JSON")
            + manifest + struct.pack("<I4s", len(data), b"BIN\0") + data)


def expected(mode):
    source, plane, factor = {"normal0": (1, None, .75), "metallic0": (2, 2, .5),
                             "roughness0": (2, 1, .25), "roughness1": (3, 1, .25), "occlusion0": (2, 0, .625)}[mode]
    pixels = bytearray()
    for y in range(SIZE):
        for x in range(SIZE):
            rgb = texel(source, x, y)[:3]
            pixels.extend((*rgb[::-1], 255) if plane is None else (*([rgb[plane]]*3), 255))
    return dict(uv=1 if mode == "occlusion0" else 0, material=int(mode[-1]), name="Ceramic", source=source, factor=factor,
                original=[SIZE, SIZE], bgra=hashlib.sha256(pixels).hexdigest(), partial=False)


def verify(log, vector):
    need(not any(s in log for s in ("MAGS_UV_BLOCKED", "MAGS_INPUT_", "MAGS_RECEIPT ",
                                    "MAGS_OUTPUT ", "panicked at")), "Blocked or unrelated input")
    lines = [s for s in log.splitlines() if s.startswith("MAGS_UV")]
    rows = []
    frames = {2: "normal", 3: "metallic", 4: "roughness", 5: "second", 7: "occlusion", 9: "uv1", 11: "model"}
    for i, (step, mode) in enumerate(zip(STEPS, MODES)):
        if i in frames:
            need(lines and lines.pop(0) == "MAGS_UV_CAPTURE " + frames[i], "Missing or late channel capture")
        need(lines and lines[0].startswith("MAGS_UV "), "Missing map input")
        row = json.loads(lines.pop(0)[8:])
        sample = row["sample"]
        rows.append(row)
        need(row["before"] == step and row["sameLoad"] is True and row["sha"] == HASH and
             vector(row["window"], 2) and row["window"] == rows[0]["window"] and vector(sample["orbit"], 3)
             and sample["flagged"] is False and sample["mode"] == mode and sample["skipped"] is False,
             f"Wrong owner, panel, orbit or source at {step}")
        hits = sample["hits"]
        required = ["model", "uv0", "uv1", "material-maps"]
        if mode in ("model", "uv1"):
            need(sample.get("map") is None, "Old map reported in model or UV view")
            if mode == "model":
                required.append("canvas")
            else:
                need(sample["faces"] == sample["mapped"] == 224 and sample["partial"] is False and
                     sample["collapsed"] == sample["tiled"] == 0, "Lost UV1")
        else:
            need(json.dumps(sample["map"], sort_keys=True) == json.dumps(expected(mode), sort_keys=True),
                 "Wrong material, factor, source image or actual GPUI pixel buffer")
            required += ["map-metallic", "map-roughness", "material-image"]
            if mode == "roughness1":
                need("map-normal" not in hits and "map-occlusion" not in hits and "material-next" not in hits, "Unavailable channel was actionable")
                required.append("material-prev")
            else:
                need("material-prev" not in hits, "Unexpected earlier material")
                required += ["map-normal", "map-occlusion", "material-next"]
        for name in required:
            rect = hits.get(name)
            need(vector(rect, 4), f"Missing {name} before {step}")
            x, y, w, h = rect
            need(min(x, y) >= 0 and min(w, h) >= 10 and x+w <= row["window"][0]+1 and
                 y+h <= row["window"][1]+1, f"Clipped {name}")
        need(len({tuple(hits[name]) for name in required}) == len(required), "Aliased material controls")
    need(lines == ["MAGS_UV_DONE"], "Incomplete material input")
    initial, moved = (r["sample"]["orbit"] for r in rows[:2])
    need(abs(moved[0]-initial[0]-24) < .001 and abs(moved[1]-initial[1]-6) < .001 and
         moved[2] == initial[2] > 0 and all(r["sample"]["orbit"] == moved for r in rows[2:]),
         "Lost original orbit")
    return rows
