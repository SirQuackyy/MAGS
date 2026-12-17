"""Check native model A/B against two immutable Git blobs in a local merge fixture."""
import hashlib
import json
import struct
from review_inputs import need, sample_file

MODEL = "Assets/Lantern.glb"


def sha(data):
    return hashlib.sha256(data).hexdigest()


def prepare(sample, lab):
    need(sample is not None, "Supply --model-sample for the disconnected North Pier demo")
    src = sample.resolve(strict=True)
    need((src / ".mags-disposable").is_file() and not (src / "ProjectSettings").exists(),
         "Expected the marked offline media sample")
    data = sample_file(src, "Assets/03  Lantern.glb").read_bytes()
    need(data[:8] == b"glTF\x02\0\0\0" and data[16:20] == b"JSON" and
         len(data) == int.from_bytes(data[8:12], "little") < 1024*1024, "Expected a small GLB 2 file")
    size = int.from_bytes(data[12:16], "little")
    scene = json.loads(data[20:20+size])
    positions = scene["accessors"][0]
    need(scene["nodes"] == [{"name":"Pier Lantern","mesh":0}] and positions["count"] == 672 and
         positions["min"] == [-0.54,-0.9,-0.54] and positions["max"] == [0.54,0.96,0.54] and
         not any("uri" in row for name in ("images","buffers") for row in scene.get(name, [])),
         "Expected the self-contained 224 triangle demo")
    scene["nodes"][0]["scale"] = [1.45,0.68,1.45]
    body = json.dumps(scene, separators=(",",":")).encode()
    body += b" " * (-len(body) % 4)
    tail = data[20+size:]
    changed = data[:8] + struct.pack("<II", 20+len(body)+len(tail), len(body)) + b"JSON" + body + tail
    pair = lab / "Library/ModelPair"
    pair.mkdir()
    (pair / "before.glb").write_bytes(data)
    (pair / "after.glb").write_bytes(changed)
    return sha(data), sha(changed)


def verify(root, steps, result, git, hashes, frames):
    need(len(frames["before"]) == len(frames["after"]) == 4, "Missing camera proof")
    for old, new in zip(frames["before"], frames["after"]):
        need(all(f and f["size"] == [360,286] and 0 < f["different"] < 360*286 and
                 len(f["hash"]) == 64 and all(ch in "0123456789abcdef" for ch in f["hash"])
                 for f in (old,new)) and old["hash"] != new["hash"], "Missing, empty or identical resized render")
    need([s["step"] for s in steps] == ["rv-model-prev","rv-model-next","rv-model-next",
         "rv-model-before","rv-model-after","rv-model-compare","rv-model-next","rv-model-all",
         "rv-merge","finish"], "Incomplete model comparison")
    rows = [s["review"] for s in steps[:-1]]
    views = [r["model"]["view"] for r in rows]
    need([v["angle"] for v in views] == [None,300,30,120,120,120,120,210,None] and
         [v["side"] for v in views] == ["Compare"]*4 + ["Before","After"] + ["Compare"]*3,
         "Mismatched model camera or revision")
    a, b, merged = [result[key] for key in ("base","candidate","merge")]
    for r, v in zip(rows, views):
        need(r["head"] == b and r["files"] == [MODEL] and r["generation"] == rows[0]["generation"] and
             v["before"] == v["after"] == [True]*4, "Missing view or changed comparison target")
        need("1.080 × 1.860 × 1.080 m" in r["model"]["old"] and
             "1.566 × 1.265 × 1.566 m" in r["model"]["new"], "Model dimensions are incorrect")
    need(git("rev-parse","HEAD") == merged and git("show","-s","--format=%P",merged) == f"{a} {b}" and
         git("rev-parse",b+"^{tree}") == git("rev-parse",merged+"^{tree}") and
         git("diff","--name-only",a,merged) == MODEL, "Wrong model merge")
    for rev, name, digest in [(a,"before",hashes[0]),(b,"after",hashes[1]),
                              (merged,"after",hashes[1]),("HEAD","after",hashes[1])]:
        path = root.parent / "Library/ModelPair" / (name + ".glb")
        need(sha(path.read_bytes()) == digest and
             git("hash-object","--no-filters",str(path)) == git("rev-parse",rev+":"+MODEL),
             "Git blob differs from the reviewed model")
    need(sha((root / MODEL).read_bytes()) == hashes[1], "Changed working model")
    print("PASS matched model views, measured dimensions, both parents and exact GLB",a,b,merged)
