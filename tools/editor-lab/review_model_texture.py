"""Compare two saved Forge Lantern GLBs in an isolated native Merge review.

    python3 -B review_model_texture.py inputs EVIDENCE
    python3 -B review_model_texture.py replay EVIDENCE NEW_OUT --binary DEBUG_MAGS
    python3 -B review_model_texture.py verify EVIDENCE EXISTING_OUT

EVIDENCE contains pass100 and pages62. Only replay starts MAGS. The native
driver owns a new disconnected local Git fixture, never either source Lab.
The earlier Unity import is provenance only. This does not reimport in Unity.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import struct
import subprocess

from review_inputs import need

SOURCE = "Assets/_Project/Art/Models/forge/03Lantern-4c3703b37aa0.glb"
MODEL = "Assets/Lantern.glb"  # Rust's merge-recheck model fixture name
OLD = "1a8dd03938578319c7bac0a3ba924f2245760cd7fe77e39449779af6b2bc52c7"
NEW = "6946f3d61f5f7380afb82656309f1b211e26ece2e36a3705de0db0a699591597"
META = "8d46a47bd5ca4c70679db1e1a01927533e4354ce4a042620c16ec46e9d23b717"
GUID = "20f37d5222b1b92fec7b37de06ae12ca"
PRIOR = "a71ca8c6f4445a7b5577cbd51c219fea959460d3"
PNG = "94b709de9b0d9f676a358ab2212b663ca005e2a66256689304d02115ae7b3140"
STATS = "224 tris · 1 meshes · 1 materials · 0 clips · 0 joints · rest XYZ 1.080 × 1.860 × 1.080 m"
YAW = [30, 120, 210, 300]
STEPS = ["rv-model-prev", "rv-model-next", "rv-model-next", "rv-model-before", "rv-model-after",
         "rv-model-compare", "rv-model-next", "rv-model-all", "rv-merge", "finish"]
ANGLES = [None, 300, 30, 120, 120, 120, 120, 210, None]
SIDES = ["Compare"] * 4 + ["Before", "After"] + ["Compare"] * 3


def sha(data):
    return hashlib.sha256(data).hexdigest()


def read(path, limit=1024 * 1024):
    need(path.resolve(strict=True) == path and path.is_file() and path.stat().st_nlink == 1
         and path.stat().st_size <= limit, "Expected a bounded, unlinked fixture file")
    with path.open("rb") as f:
        data = f.read(limit + 1)
    need(len(data) <= limit, "Fixture grew during read")
    return data


def model(data):
    need(data[:8] == b"glTF\2\0\0\0" and len(data) == int.from_bytes(data[8:12], "little")
         and data[16:20] == b"JSON", "Invalid GLB 2 container")
    end = 20 + int.from_bytes(data[12:16], "little")
    doc = json.loads(data[20:end])
    need(data[end+4:end+8] == b"BIN\0" and doc["nodes"] == [{"name": "Pier Lantern", "mesh": 0}]
         and not any("uri" in v for field in ("images", "buffers") for v in doc.get(field, [])),
         "Expected one embedded Lantern mesh")
    return doc, data[end+8:]


def check_models(old, new):
    a, original = model(old)
    b, updated = model(new)
    need(a["accessors"] == b["accessors"][:2] and a["accessors"][0]["count"] == 672
         and original == updated[:len(original)] and not a.get("textures")
         and a["materials"][0]["name"] == "Forge Tint" and b["materials"][0]["name"] == "Ceramic"
         and b["materials"][0]["pbrMetallicRoughness"]["baseColorTexture"] == {"index": 0, "texCoord": 1}
         and b["meshes"][0]["primitives"][0]["attributes"]["TEXCOORD_1"] == 3
         and b["textures"][0]["source"] == 0 and b["images"][0]["mimeType"] == "image/png",
         "Unexpected geometry, UV set or material binding")
    view = b["bufferViews"][b["images"][0]["bufferView"]]
    start = view["byteOffset"]
    image = updated[start:start+view["byteLength"]]
    need(sha(image) == PNG and struct.unpack_from(">II", image, 16) == (256, 224),
         "Wrong embedded base-color image")


def inputs(evidence):
    previous = evidence / "pass100/compound2-import"
    approved = evidence / "pages62/mesh/unity"
    pair = []
    meta = read(approved / "original.meta")
    need(sha(meta) == META and meta == f"fileFormatVersion: 2\nguid: {GUID}\n".encode(),
         "Wrong retained importer or GUID")
    for source, digest, proof in ((previous, OLD, "original.glb"), (approved, NEW, "proof.glb")):
        lab = source / "Lab"
        need(read(source / "closed.exit").strip() == b"0" and read(lab / ".mags-disposable") == b""
             and not os.path.lexists(lab / "Temp/UnityLockfile") and not os.path.lexists(lab / ".git"),
             "Expected closed disposable source labs")
        data = read(lab / SOURCE)
        need(sha(data) == digest and read(approved / proof) == data and read(lab / (SOURCE + ".meta")) == meta,
             "Saved GLB, proof copy or retained importer changed")
        pair.append(data)
    need(pair[0] != pair[1], "Expected a changed model")
    approval = json.loads(read(approved / "approval.json"))
    attached = json.loads(read(approved / "attached-model.json"))
    need(approval == dict(path=SOURCE, sha256=NEW, commit=PRIOR) and attached["path"] == SOURCE
         and attached["sha256"] == NEW and attached["guid"] == GUID and attached["type"] == "GameObject"
         and attached["usable"] is True and type(attached["meshes"]) is int and attached["meshes"] == 1
         and attached["epoch"] == "42038227cf334cc7b83a0243b251a053", "Wrong prior approval or attached import")
    delta = read(approved / "approved-delta.txt").decode().splitlines()
    need([s for s in delta if ".glb" in s] == [f"< {OLD} Lab/{SOURCE}", f"> {NEW} Lab/{SOURCE}"],
         "Expected the approved GLB change with no importer delta")
    check_models(*pair)
    return tuple(pair)


def provenance():
    return dict(sourcePath=SOURCE, beforeSha256=OLD, afterSha256=NEW, metadataSha256=META, guid=GUID,
                previousApprovalCommit=PRIOR, previousAttachedImport="GameObject, 1 mesh",
                currentUnityImport=False, embeddedImageSha256=PNG, texCoord=1)


def digest(value, length=40):
    return isinstance(value, str) and bool(re.fullmatch(r"[0-9a-f]{%d}" % length, value))


def transcript(lines):
    events = []
    for line in lines:
        name, _, value = line.partition(" ")
        if name.startswith(("MAGS_CHECK_", "MAGS_MODEL_")):
            need(name in ("MAGS_CHECK_PROOF", "MAGS_MODEL_PIXELS", "MAGS_CHECK_REVIEW", "MAGS_CHECK_RESULT"),
                 "Interrupted or unexpected replay")
            events.append((name, json.loads(value)))
    need([name for name, _ in events] == ["MAGS_CHECK_PROOF", "MAGS_MODEL_PIXELS"]
         + ["MAGS_CHECK_REVIEW"] * 9 + ["MAGS_CHECK_PROOF", "MAGS_CHECK_REVIEW", "MAGS_CHECK_RESULT"],
         "Incomplete, duplicate or out-of-order review proofs")
    proof, frames = events[0][1], events[1][1]
    result = events[-1][1]
    need(set(result) == {"base", "candidate", "merge"} and set(frames) == {"before", "after"}
         and set(proof) == {"base", "head", "tree", "checked"}, "Unexpected review receipt")
    base, proposed, merged = (result[k] for k in ("base", "candidate", "merge"))
    need(all(digest(k) for k in (base, proposed, merged, proof["tree"])) and len({base, proposed, merged}) == 3
         and events[-3][1] == proof and proof["base"] == base and proof["head"] == proposed
         and type(proof["checked"]) is int and proof["checked"] > 0, "Missing or changed checked candidate")
    seen = set()
    for side in ("before", "after"):
        need(len(frames[side]) == 4, "Missing render angle")
        for frame in frames[side]:
            need(frame and set(frame) == {"size", "different", "hash"}
                 and frame["size"] == [360, 286] and type(frame["different"]) is int
                 and 0 < frame["different"] < 360 * 286 and digest(frame["hash"], 64)
                 and frame["hash"] not in seen, "Missing, empty or repeated render proof")
            seen.add(frame["hash"])
    rows = [row for name, row in events if name == "MAGS_CHECK_REVIEW"]
    first = rows[0]["review"]
    need(isinstance(first["id"], str) and first["id"] and type(first["generation"]) is int
         and first["generation"] > 0, "Missing review owner")
    for i, step in enumerate(STEPS):
        row = rows[i]
        need(type(row["index"]) is int and row["index"] == i and row["step"] == step, "Incorrect control order")
        review = row["review"]
        if step == "finish":
            need(review is None, "Review did not close after merge")
            continue
        need(review["id"] == first["id"] and review["generation"] == first["generation"]
             and review["head"] == proposed and review["files"] == [MODEL] and review["quick"] is False
             and review["busy"] is False and review["discard"] is False and review["confirm"] is None
             and (step != "rv-merge" or review["available"] is True), "Wrong displayed candidate or Merge gate")
        current = review["model"]
        view = current["view"]
        need(current["old"] == current["new"] == STATS and view["angle"] == ANGLES[i] and view["side"] == SIDES[i]
             and all(len(view[k]) == 4 and all(v is True for v in view[k]) for k in ("before", "after")),
             "Expected equal model geometry and matched four-camera controls")
    return result, proof, frames


def environment(out):
    lab = out / "Lab"
    prefs = str(lab / "Library/Preferences")
    return dict(HOME=str(out), XDG_CONFIG_HOME=prefs, APPDATA=prefs, PATH="/usr/bin:/bin:/usr/sbin:/sbin",
                LANG="en_US.UTF-8", MAGS_EDITOR="1", MAGS_EDITOR_LAB=str(lab), MAGS_CHECK_DRAW="1",
                MAGS_DISABLE_STREAM="1", MAGS_CHECK_INPUT="merge-recheck", MAGS_REVIEW_SCENARIO="model",
                GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull, GIT_ALLOW_PROTOCOL="",
                GIT_CONFIG_COUNT="1", GIT_CONFIG_KEY_0="core.hooksPath", GIT_CONFIG_VALUE_0=os.devnull,
                GIT_TERMINAL_PROMPT="0", GIT_NO_REPLACE_OBJECTS="1", GIT_AUTHOR_NAME="Review lab",
                GIT_AUTHOR_EMAIL="review@example.invalid", GIT_COMMITTER_NAME="Review lab",
                GIT_COMMITTER_EMAIL="review@example.invalid")


def verify(out, pair):
    need(tuple(map(sha, pair)) == (OLD, NEW), "Wrong source digests")
    lab = out / "Lab"
    need(read(lab / ".mags-disposable") == b"" and not (lab / "ProjectSettings").exists()
         and not (lab / ".git").exists(), "Expected a disconnected fixture")
    result, proof, frames = transcript(read(out / "input.log", 8 * 1024 * 1024).decode().splitlines())
    roots = list(lab.glob("review-*"))
    need(len(roots) == 1 and read(roots[0] / ".mags-disposable") == b"", "Expected exactly one marked checkout")
    root = roots[0]
    db = root / ".git"
    need(db.is_dir() and db.resolve(strict=True) == db and not (db / "objects/info/alternates").exists(),
         "Expected a private Git object store")

    def raw(*args):
        return subprocess.check_output(["git", "--no-optional-locks", *args], env=environment(out),
                                       cwd=root, timeout=10)

    def git(*args):
        return raw(*args).strip().decode()

    a, b, m = (result[k] for k in ("base", "candidate", "merge"))
    need(not git("remote") and not git("status", "--porcelain", "--untracked-files=no")
         and git("rev-parse", "HEAD") == m and git("show", "-s", "--format=%P", m) == f"{a} {b}"
         and git("rev-parse", b+"^{tree}") == git("rev-parse", m+"^{tree}") == proof["tree"]
         and git("diff", "--name-only", a, m) == MODEL, "Wrong checkout, tree, parents or merged path")
    for name, data in zip(("before", "after"), pair):
        need(read(lab / "Library/ModelPair" / (name+".glb")) == data, "Staged input changed")
    for revision, expected in ((a, pair[0]), (b, pair[1]), (m, pair[1]), ("HEAD", pair[1])):
        ref = f"{revision}:{MODEL}"
        need(git("cat-file", "-s", ref) == str(len(expected)) and raw("cat-file", "blob", ref) == expected,
             "Wrong Git model blob")
    need(read(root / MODEL) == pair[1], "Working model changed")
    return dict(provenance(), replayPath=MODEL, scope="Disconnected GPUI Merge review",
                replayCommits=result, checkedTree=proof["tree"], yawDegrees=YAW, rendered=frames)


def replay(evidence, out, binary):
    out = out.resolve()
    pair = inputs(evidence)
    binary = binary.resolve(strict=True)
    need(binary.is_file() and os.access(binary, os.X_OK), "Expected a debug MAGS executable")
    need(not any(out.is_relative_to(evidence / name) for name in ("pass100/compound2-import", "pages62/mesh/unity")),
         "Output must be separate from both sources")
    out.mkdir(mode=0o700)
    lab = out / "Lab"
    (lab / "Library/Preferences").mkdir(parents=True)
    (lab / "Assets").mkdir()
    (lab / ".mags-disposable").touch(exist_ok=False)
    models = lab / "Library/ModelPair"
    models.mkdir()
    for name, data in zip(("before", "after"), pair):
        with (models / (name+".glb")).open("xb") as f:
            f.write(data)
    with (out / "input.log").open("xb") as log:
        subprocess.run([binary], cwd=out, env=environment(out), stdout=log, stderr=subprocess.STDOUT,
                       timeout=75, check=True)
    result = verify(out, pair)
    need(inputs(evidence) == pair, "Source evidence changed during replay")
    with (out / "verified.json").open("x") as f:
        json.dump(result, f, indent=2, sort_keys=True)
    return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="action", required=True)
    for name in ("inputs", "verify", "replay"):
        action = commands.add_parser(name)
        action.add_argument("evidence", type=Path)
        if name != "inputs":
            action.add_argument("out", type=Path)
        if name == "replay":
            action.add_argument("--binary", required=True, type=Path)
    args = parser.parse_args()
    source = args.evidence.resolve(strict=True)
    if args.action == "replay":
        receipt = replay(source, args.out.resolve(), args.binary)
    elif args.action == "verify":
        receipt = verify(args.out.resolve(strict=True), inputs(source))
    else:
        inputs(source)
        receipt = provenance()
    print(json.dumps(receipt, sort_keys=True))
