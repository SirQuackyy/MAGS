"""Exercise a buffer-only GLB change in an offline, disposable GPUI window."""
import argparse
import json
import math
import os
from pathlib import Path
import re
import struct
import subprocess
import time

from clip_grid import lift
from dependency_order import sha
from model_uv import screenshot
from review_inputs import need

STAGE = "_Staging/pier/models/"
CURRENT = "Assets/_Project/Art/Models/pier/"
STEPS = "open orbit zoom current proposed linked-return finish".split()


def inputs():
    raw = lift()
    end = 20 + struct.unpack_from("<I", raw, 12)[0]
    doc = json.loads(raw[20:end])
    doc["buffers"][0]["uri"] = "Lantern.bin"
    proposed = raw[end+8:]
    current = bytearray(proposed)
    for mesh in doc["meshes"]:
        pos = mesh["primitives"][0]["attributes"]["POSITION"]
        a = doc["accessors"][pos]
        offset = doc["bufferViews"][a["bufferView"]]["byteOffset"]
        for n in range(a["count"]):
            pos = offset + 12*n
            struct.pack_into("<f", current, pos, struct.unpack_from("<f", proposed, pos)[0] * .5)
    body = json.dumps(doc, sort_keys=True, separators=(",", ":")).encode()
    body += b" " * (-len(body) % 4)
    model = struct.pack("<4sIII4s", b"glTF", 2, 20 + len(body), len(body), b"JSON") + body
    return {folder+"Lantern."+ext: content
            for folder, data in ((STAGE, proposed), (CURRENT, bytes(current)))
            for ext, content in (("glb", model), ("bin", data))}


def expected_impact(files):
    data = files[STAGE+"Lantern.glb"]
    length = struct.unpack_from("<I", data, 12)[0]
    manifest = json.loads(data[20:20+length])
    primitives = [p for mesh in manifest["meshes"] for p in mesh["primitives"]]
    accessors = manifest["accessors"]
    triangles = sum(accessors[p.get("indices", p["attributes"]["POSITION"])]["count"] // 3
                    for p in primitives)
    vertices = sum(accessors[p["attributes"]["POSITION"]]["count"] for p in primitives)
    impact = json.dumps([f"Triangles · {triangles} → {triangles}",
                         f"Source vertices · {vertices} → {vertices}",
                         f"Meshes · {len(primitives)} → {len(primitives)}"], ensure_ascii=False)
    link = 'Some("Linked by both versions")'
    budget = f'Some("Triangle limit 3000 · {3000-triangles} under → {3000-triangles} under")'
    return [f"MAGS_MODEL_IMPACT {step} {link} {data}"
            for step, data in zip(STEPS[1:-1], ["None None"]*3 + [f"Some({impact}) {budget}"]*2)]


def verify(log, files):
    need(not any(t in log for t in ("MAGS_AUDIO_BLUR", "MAGS_VARIANT_GUARD", "panicked at", "MAGS_RECEIPT",
                                     "MAGS_CHECK_FAILED", "can_decide=true")), "Interrupted or unsafe review")
    def events(prefix):
        rows = [dict(re.findall(r"([a-z]+)=([^ ]+)", line)) for line in log.splitlines()
                if line.startswith("MAGS_" + prefix + " before=")]
        need([v["before"] for v in rows] == STEPS, "Incomplete "+prefix)
        return rows
    sizes, views, pages = map(events, ("SIZE", "VARIANT", "OUTPUT"))
    old, new = (sha(files[k+"Lantern.bin"]) for k in (CURRENT, STAGE))
    doc = sha(files[STAGE+"Lantern.glb"])
    need(old != new and doc == sha(files[CURRENT+"Lantern.glb"]), "Expected a buffer-only change")
    held = ["orbit", "zoom", "current", "proposed", "proposed", "linked-return", "linked-return"]
    need([s for s in log.splitlines() if s.startswith("MAGS_LINKED ")]
         == [f"MAGS_LINKED {step} {old} {new}" for step in held], "Wrong reviewed resource identity")
    owners = ["MAGS_VARIANT_OWNER open home"] + [f"MAGS_VARIANT_OWNER {s} mesh {doc} {doc}" for s in held]
    need([s for s in log.splitlines() if s.startswith("MAGS_VARIANT_OWNER ")]
         == owners + ["MAGS_VARIANT_OWNER finish home"], "Owner or document changed")
    need([s for s in log.splitlines() if s.startswith("MAGS_MODEL_IMPACT ")]
         == expected_impact(files), "Wrong dependency relationship or source geometry")
    for i, (view, page) in enumerate(zip(views, pages)):
        need(view["offline"] == "true", "Unexpected connection")
        if i in (0, 6):
            need(page["tab"] == "Home" and view["kind"] == "none", "Scene failed to return")
        else:
            need(page["tab"] == "Review" and page["review"] == "Some(1)" and page["ready"] == "true"
                 and view["kind"] == "mesh" and view["pair"] == "true"
                 and view["current"] == ("true" if i == 4 else "false"), "Wrong model side")
    need(views[1]["value"] != views[2]["value"] and views[2]["setting"] != views[3]["setting"],
         "Orbit or zoom missed")
    for k in ("value", "setting"):
        need(len({v[k] for v in views[3:6]}) == 1, "Camera reset on comparison")
    for axis in "xyz":
        a, b, c = (float(v[axis]) for v in sizes[3:6])
        need(a > 0 and a == c and math.isclose(b, a*(.5 if axis == "x" else 1), abs_tol=.0002),
             "Stale geometry on "+axis)
    return dict(sameDocument=doc, bufferHashes=[old, new], observations=len(views),
                measuredWidths=[float(sizes[i]["x"]) for i in (3,4,5)], unchangedFiles=len(files))


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--binary", required=True, type=Path)
    cli.add_argument("--out", required=True, type=Path)
    cli.add_argument("--capture", required=True, type=Path)
    args = cli.parse_args()
    exe = args.binary.resolve(strict=True)
    cap = args.capture.resolve(strict=True)
    out = args.out.resolve()
    out.mkdir(mode=0o700)
    root, home = out/"Project", out/"home"
    home.mkdir()
    files = inputs()
    for name, data in files.items():
        path = root/name
        path.parent.mkdir(parents=True, exist_ok=True)
        with path.open("xb") as stream:
            stream.write(data)
    for marker in (".mags-linked-model", ".mags-disposable"):
        (root/marker).touch(exist_ok=False)
    env = dict(HOME=str(home), XDG_CONFIG_HOME=str(home/"preferences"), LANG="en_US.UTF-8",
               PATH=os.defpath, GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1",
               MAGS_EDITOR="1", MAGS_EDITOR_LAB=str(root), MAGS_DISABLE_STREAM="1", MAGS_CHECK_DRAW="1",
               MAGS_CHECK_INPUT="outputs", MAGS_REVIEW_FIXTURE="1", MAGS_CHECK_VARIANTS="1",
               MAGS_CHECK_LINKED_MODEL="1")
    log = out/"input.log"
    photos = {}
    with log.open("x") as stream, subprocess.Popen([exe], cwd=root, env=env, stdout=stream,
            stderr=subprocess.STDOUT) as app:
        try:
            deadline = time.monotonic()+50
            for step, side in (("proposed", "current"), ("linked-return", "proposed")):
                while f"MAGS_VARIANT before={step} " not in log.read_text():
                    need(app.poll() is None and time.monotonic() < deadline, "Missing view "+side)
                    time.sleep(.15)
                need(app.poll() is None, "Lost local window")
                path = out/(side+".png")
                subprocess.run([cap, str(app.pid), path], check=True, timeout=5, stdout=subprocess.DEVNULL)
                photos[side] = screenshot(path)
            need(app.wait(timeout=15) == 0, "Abnormal editor exit")
        finally:
            if app.poll() is None:
                app.terminate()
                try:
                    app.wait(timeout=4)
                except subprocess.TimeoutExpired:
                    app.kill()
    report = verify(log.read_text(), files)
    observed = {}
    for name in ("Assets", "_Staging"):
        for p in (root/name).rglob("*"):
            need(not p.is_symlink(), "Unexpected link")
            if p.is_file():
                observed[str(p.relative_to(root))] = sha(p.read_bytes())
    need(observed == {k:sha(v) for k,v in files.items()}, "Review changed the input files")
    need(photos["current"]["sha256"] != photos["proposed"]["sha256"], "Repeated screenshot")
    report.update(photos=photos, scope="Offline GPUI with generated model and one external buffer. No import.")
    (out/"verified.json").write_text(json.dumps(report, indent=2)+"\n")
    print("PASS linked model", report["measuredWidths"], "orbit, zoom, both versions, Scene return")


if __name__ == "__main__":
    main()
