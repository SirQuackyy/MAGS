"""Produce a local comparison GLB from the hash-checked UV fixture. No import or writes."""
import hashlib
import json
import struct
from review_inputs import need

SOURCE = "6946f3d61f5f7380afb82656309f1b211e26ece2e36a3705de0db0a699591597"
HASH = "fd9f00b8cdee1bb7d0d20d360f95d92a68b80512b8bb23cc425e082b9324bcac"
SIZE = 27004
FRAMES = ["fine", "coarse", "all"]


def derivative(blob):
    need(hashlib.sha256(blob).hexdigest() == SOURCE, "Expected the exact lantern fixture")
    n = struct.unpack_from("<I", blob, 12)[0]
    doc = json.loads(blob[20:20+n])
    raw = bytearray(blob[28+n:])
    # A closed 12-triangle test proxy. Share the source origin and camera bounds.
    corners = [(x, y, z) for x in (-.41, .41) for y in (-.86, .86) for z in (-.41, .41)]
    indices = (0, 1, 3, 0, 3, 2, 4, 6, 7, 4, 7, 5, 0, 4, 5, 0, 5, 1,
               2, 3, 7, 2, 7, 6, 0, 2, 6, 0, 6, 4, 1, 5, 7, 1, 7, 3)
    positions = b"".join(struct.pack("<fff", *corners[i]) for i in indices)
    doc["bufferViews"].append(dict(buffer=0, byteOffset=len(raw), byteLength=len(positions)))
    raw.extend(positions)
    doc["buffers"][0]["byteLength"] = len(raw)
    doc["accessors"].append(dict(bufferView=len(doc["bufferViews"])-1, componentType=5126, type="VEC3",
                                 count=36, min=list(corners[0]), max=list(corners[-1])))
    doc["nodes"][0]["name"] = "Pier Lantern_LOD0"
    doc["nodes"].append(dict(name="Pier Lantern_LOD1", mesh=1))
    doc["scenes"][0]["nodes"].append(1)
    doc["meshes"].append(dict(primitives=[dict(attributes=dict(POSITION=len(doc["accessors"])-1))]))
    body = json.dumps(doc, separators=(",", ":")).encode()
    body += b" " * (-len(body) % 4)
    return (struct.pack("<4sIII4s", b"glTF", 2, 28+len(body)+len(raw), len(body), b"JSON") + body
            + struct.pack("<I4s", len(raw), b"BIN\0") + raw)


def verify(log, vector):
    lines = [s for s in log.splitlines() if s.startswith("MAGS_")]
    rows = [json.loads(s[8:]) for s in lines if s.startswith("MAGS_UV ")]
    need(len(rows) == 5 and len(lines) == 9 and lines[-1] == "MAGS_UV_DONE" and
         [s.split(" ", 1)[1] for s in lines if s.startswith("MAGS_UV_CAPTURE ")] == FRAMES,
         "Incomplete detail review")
    orbit = rows[1]["sample"]["orbit"]
    need(vector(orbit, 3) and orbit != rows[0]["sample"]["orbit"], "Orbit did not move")
    for i, (step, level, faces) in enumerate((("orbit", None, 236), ("first", None, 236),
                                              ("second", 0, 224), ("all", 1, 12), ("finish", None, 236))):
        row = rows[i]
        sm = row["sample"]
        need(row["before"] == step and row["sameLoad"] is True and row["sha"] == HASH
             and sm["mode"] == "model" and sm["level"] == level and sm["visibleFaces"] == faces
             and (i == 0 or sm["orbit"] == orbit), "Changed source, camera or level")
    return rows
