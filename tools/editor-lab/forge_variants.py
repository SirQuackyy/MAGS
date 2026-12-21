"""Native offline Forge approvals on macOS. Every write stays in a fresh Git fixture."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import sqlite3
import time
import zlib
from contextlib import closing
import struct
import subprocess
import sys

from review_inputs import need, sample_file


def sha(data):
    return hashlib.sha256(data).hexdigest()


def glb_payload(data):
    return data[20 + int.from_bytes(data[12:16], "little"):]


def mapped_lantern(original):
    """Add two different UV sets to the unindexed disposable pier model."""
    body = glb_payload(original)
    header = json.loads(original[20:len(original) - len(body)])
    primitive = header["meshes"][0]["primitives"][0]
    attrs = primitive["attributes"]
    need("TEXCOORD_0" not in attrs and "indices" not in primitive and body[4:8] == b"BIN\0"
         and header["accessors"][attrs["POSITION"]]["count"] == 672, "Expected original pier geometry")
    pixels = bytearray()
    for face in range(224):
        x, y = (face // 2) % 12, (face // 2) // 12
        points = [(0, 0), (1, 0), (0, 1)] if face % 2 == 0 else [(1, 0), (0, 1), (1, 1)]
        if face in (4, 10, 18):
            points[2] = points[0]
        if 36 <= face < 40:
            x += 8
        for u, v in points:
            pixels.extend(struct.pack("<ff", (x + 0.08 + u * 0.84) / 12, (y + 0.08 + v * 0.84) / 10))
    attrs["TEXCOORD_0"] = len(header["accessors"])
    header["accessors"].append(dict(bufferView=len(header["bufferViews"]), componentType=5126,
                                    count=672, type="VEC2", byteOffset=0))
    header["bufferViews"].append(dict(buffer=0, byteLength=len(pixels), byteOffset=len(body) - 8))
    payload = body[8:] + pixels
    # A second, clean set of islands. Normalized shorts exercise a different
    # glTF attribute encoding and must not inherit the primary set's flags.
    atlas = bytearray()
    for face in range(224):
        x, y = face % 16, face // 16
        for u, v in [(0, 0), (1, 0), (.5, 1)]:
            atlas.extend(struct.pack("<HH", round(65535 * (x + .1 + .8 * u) / 16),
                                     round(65535 * (y + .1 + .8 * v) / 14)))
    attrs["TEXCOORD_1"] = len(header["accessors"])
    header["accessors"].append(dict(bufferView=len(header["bufferViews"]), componentType=5123,
                                    normalized=True, count=672, type="VEC2", byteOffset=0))
    header["bufferViews"].append(dict(buffer=0, byteLength=len(atlas), byteOffset=len(payload)))
    payload += atlas
    header["buffers"][0]["byteLength"] = len(payload)
    doc = json.dumps(header, separators=(",", ":")).encode()
    doc += b" " * (-len(doc) % 4)
    return (struct.pack("<4sIII4s", b"glTF", 2, 28 + len(doc) + len(payload), len(doc), b"JSON")
            + doc + struct.pack("<I4s", len(payload), b"BIN\0") + payload)


def textured_lantern(original, cutout=False, blend=False):
    """An opaque, cutout or translucent weave on the disposable lantern's second UV set."""
    data = mapped_lantern(original)
    body = glb_payload(data)
    header = json.loads(data[20:len(data) - len(body)])
    primitive = header["meshes"][0]["primitives"][0]
    primitive["material"] = 0
    header["materials"] = [{"name": "Ceramic", "pbrMetallicRoughness":
                           {"baseColorTexture": {"index": 0, "texCoord": 1}}}]
    if blend:
        header["materials"][0].update(alphaMode="BLEND", doubleSided=True)
        header["materials"][0]["pbrMetallicRoughness"]["baseColorFactor"] = [1, 1, 1, 0.8]
    elif cutout:
        header["materials"][0].update(alphaMode="MASK", alphaCutoff=0.5)
    header["textures"] = [{"source": 0, "sampler": 0}]
    header["samplers"] = [{"magFilter": 9728}]

    def chunk(kind, payload):
        return (struct.pack(">I", len(payload)) + kind + payload
                + struct.pack(">I", zlib.crc32(kind + payload)))

    raw = bytearray()
    for y in range(224):
        raw.append(0)
        for x in range(256):
            raw.extend((255, 231, 174) if ((x // 4) ^ (y // 4)) & 1 else (46, 127, 201))
            if blend:
                raw.append(60 + 160 * (x % 64) // 63)
            elif cutout:
                raw.append(0 if 2 <= x % 16 <= 8 and 2 <= y % 16 <= 8 else 255)
    png = (bytes.fromhex("89504e470d0a1a0a") + chunk(b"IHDR", struct.pack(">IIBBBBB", 256, 224, 8, 6 if cutout or blend else 2, 0, 0, 0))
           + chunk(b"IDAT", zlib.compress(raw)) + chunk(b"IEND", b""))
    header["images"] = [{"mimeType": "image/png", "bufferView": len(header["bufferViews"])}]
    header["bufferViews"].append(dict(buffer=0, byteLength=len(png), byteOffset=len(body) - 8))
    payload = body[8:] + png
    header["buffers"][0]["byteLength"] = len(payload)
    payload += bytes(-len(payload) % 4)
    doc = json.dumps(header, separators=(",", ":")).encode()
    doc += b" " * (-len(doc) % 4)
    return (struct.pack("<4sIII4s", b"glTF", 2, 28 + len(doc) + len(payload), len(doc), b"JSON")
            + doc + struct.pack("<I4s", len(payload), b"BIN" + bytes(1)) + payload)


def run(args):
    binary = args.binary.resolve(strict=True)
    sample = args.sample.resolve(strict=True)
    out = args.out.resolve()
    need(sys.platform == "darwin" and binary.is_file(), "Use the Mac development build")
    need((sample / ".mags-disposable").is_file() and not (sample / "ProjectSettings").exists(),
         "Use the offline pier media sample")
    need(not out.is_relative_to(sample), "Choose a new output outside the sample")
    out.mkdir()
    root = out / "Project"
    assets = root / "Assets"
    shots = root / "Library/AgentBridge/shots"
    assets.mkdir(parents=True)
    shots.mkdir(parents=True)
    (root / ".mags-disposable").touch()
    shutil.copyfile(args.capture, shots / "snapshot.png")
    names = ("01  Pier before.png", "02  Beacon lit.png", "03  Lantern.glb",
             "04  Pier chime.wav", "05  Lantern notes.md", "06  Pier playtest.mp4")
    for name in names:
        shutil.copyfile(sample_file(sample / "Assets", name), assets / name)
    if args.texture_only or args.cutout_only or args.blend_only:
        model = assets / names[2]
        model.write_bytes(textured_lantern(model.read_bytes(), args.cutout_only, args.blend_only))
    if args.tile_only:
        # Opaque asymmetric gradient. A doubled preview must never be committed.
        def chunk(kind, body):
            return (struct.pack(">I", len(body)) + kind + body
                    + struct.pack(">I", zlib.crc32(kind + body)))
        pixels = bytearray()
        for y in range(128):
            pixels.append(0)
            for x in range(192):
                panel = (x // 24 + y // 16) % 2
                pixels.extend((36 + x, 65 + y, 114 + 80 * panel))
        (assets / names[0]).write_bytes(bytes.fromhex("89504e470d0a1a0a")
            + chunk(b"IHDR", struct.pack(">IIBBBBB", 192, 128, 8, 2, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(pixels)) + chunk(b"IEND", b""))
    originals = {name: sha((assets / name).read_bytes()) for name in names}
    sources = {"west": "West/Lantern.glb", "tower": "Tower/Signal.glb",
               "port": "Port/Beacon.glb", "east": "East/Lantern.glb"}
    if args.restore_only:
        sources = {"west": sources["west"], "east": sources["east"],
                   **{i: f"District-{i:02}/Lantern.glb" for i in range(26)}}
    if args.catalog_only or args.rapid_only or args.restore_only:
        for name in sources.values():
            path = assets / name
            path.parent.mkdir()
            shutil.copyfile(assets / names[2], path)
            originals[name] = sha(path.read_bytes())
    env = dict(PATH="/usr/bin:/bin:/usr/sbin:/sbin", HOME=str(out), LANG="en_US.UTF-8",
               XDG_CONFIG_HOME=str(out / "prefs"), GIT_ALLOW_PROTOCOL="", GIT_TERMINAL_PROMPT="0",
               GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_COUNT="1",
               GIT_CONFIG_KEY_0="core.hooksPath", GIT_CONFIG_VALUE_0=os.devnull,
               GIT_AUTHOR_NAME="Forge Lab", GIT_AUTHOR_EMAIL="lab@example.invalid",
               GIT_COMMITTER_NAME="Forge Lab", GIT_COMMITTER_EMAIL="lab@example.invalid",
               MAGS_EDITOR="1", MAGS_EDITOR_LAB=str(root), MAGS_DISABLE_STREAM="1",
               MAGS_EDITOR_START="project", MAGS_CHECK_INPUT="forge-variants", MAGS_FORGE_LAB="1")

    if os.environ.get("MAGS_CHECK_DRAW") == "1":
        env["MAGS_CHECK_DRAW"] = "1"

    def git(*argv):
        return subprocess.check_output(["git", *argv], cwd=root, env=env, timeout=15)

    def head():
        return git("rev-parse", "HEAD").decode().strip()

    git("init", "-q", "--template=", "-b", "art/forge")
    (root / ".git/mags-allow-forge").touch()
    if args.catalog_only or args.rapid_only or args.restore_only:
        (root / ".git/mags-catalog-fixture").touch()
    if args.restore_only:
        (root / ".git/mags-restore-fixture").touch()
    if args.rapid_only:
        (root / ".git/mags-rapid-fixture").touch()
    (root / ".gitignore").write_text("/_Staging/\n/Library/\n/.mags-*\n")
    git("add", ".gitignore", "Assets")
    git("commit", "-qm", "Disposable pier media")
    (root / "Unrelated.txt").write_text("unrelated")
    git("add", "Unrelated.txt")
    base = head()

    def replay(task, count, name=None, on_retry=None):
        log = out / ((name or task) + ".log")
        with log.open("x") as stream:
            command = dict(cwd=out, env=dict(env, MAGS_FORGE_TEST=task),
                           stdout=stream, stderr=subprocess.STDOUT)
            if task == "catalog-replace" or task.startswith("catalog-restore-"):
                command["env"]["XDG_CONFIG_HOME"] = str(out / "prefs-second")
            if task == "audio-cue":
                command["env"]["MAGS_CHECK_AUDIO_CUE"] = "1"
            capture = {"mip-preview": args.mip_capture, "audio-cue": args.audio_cue_capture}.get(task)
            if capture:
                capture = capture.resolve(strict=True)
                step = {"mip-preview": "mip-coarser", "audio-cue": "compare"}[task]
                artifact = out / f"{task}.png"
                with subprocess.Popen([binary], **command) as app:
                    try:
                        deadline = time.monotonic() + 30
                        while app.poll() is None and time.monotonic() < deadline:
                            if f'"step":"{step}"' in log.read_text(errors="replace"):
                                subprocess.run([capture, str(app.pid), artifact],
                                               check=True, timeout=5, stdout=subprocess.DEVNULL)
                                break
                            time.sleep(.08)
                        need(app.wait(timeout=18) == 0 and artifact.is_file(),
                             f"Native {task} capture did not complete")
                    finally:
                        if app.poll() is None:
                            app.kill()
                            app.wait(timeout=5)
            elif on_retry is None:
                subprocess.run([binary], **command, timeout=35, check=True)
            elif task == "catalog-restore":
                from forge_restore import coordinate
                coordinate(binary, command, log, out, on_retry)
            else:
                marker, signal = (("MAGS_WAIT_FOR_SECOND_EDITOR", "second-editor-ready")
                                  if task == "catalog-stale" else
                                  ("MAGS_WAIT_FOR_LOCAL_OBJECT", "local-object-ready"))
                with subprocess.Popen([binary], **command) as app:
                    try:
                        deadline = time.monotonic() + 24
                        while app.poll() is None and time.monotonic() < deadline:
                            if marker in log.read_text(errors="replace"):
                                on_retry()
                                (out / signal).touch(exist_ok=False)
                                break
                            time.sleep(.05)
                        need(app.wait(timeout=24) == 0, "Preview retry process failed")
                    finally:
                        if app.poll() is None:
                            app.kill()
        trace = [json.loads(line.removeprefix("MAGS_FORGE ")) for line in log.read_text().splitlines()
                 if line.startswith("MAGS_FORGE ")]
        need(len(trace) == count and trace[-1]["step"] == "finish", "Incomplete trace in " + log.name)
        need(all(t["scene"] and not t["busy"] and not t["error"] for t in trace), log.name)
        need(all(t["ready"] for t in trace if t["take"] is not None), "Unrendered take in " + log.name)
        need(all(sha((assets / n).read_bytes()) == h for n, h in originals.items()), "Source edited")
        need(git("diff", "--cached", "--name-only") == b"Unrelated.txt\n"
             and git("show", ":Unrelated.txt") == b"unrelated", "Unrelated staging changed")
        print(log.name, len(trace), "observations", trace[-1]["take"], head(), flush=True)
        return trace

    def verify_commit(trace, parent, ext, remaining=()):
        item = trace[-1]
        need(item["receipt"] == head() and git("rev-parse", "HEAD^").decode().strip() == parent
             and not item["pending"] and item["current"] == item["sha"], "Commit mismatch")
        paths = git("diff", "--name-only", parent, head()).decode().splitlines()
        target, = [p for p in paths if p.endswith(ext)]
        need(target.startswith("Assets/_Project/") and "/forge/" in target, "Wrong destination")
        allowed = {target} | {str(p) + ".meta" for p in (Path(target), *Path(target).parents)
                              if str(p).startswith("Assets/")}
        need(set(paths) <= allowed, "Unexpected commit scope")
        data = (root / target).read_bytes()
        need(sha(data) == item["sha"] and git("show", "HEAD:" + target) == data, "Changed bytes")
        need({p.relative_to(root).as_posix() for p in (root / "_Staging").rglob("*") if p.is_file()}
             == set(remaining), "Unexpected staging files")
        return root / target

    if args.restore_only:
        from forge_restore import verify
        verify(root, replay, head, git)
        return

    if args.rapid_only:
        releases = []
        reviews = {}
        started = time.monotonic()

        def rapid(key, steps):
            task = "catalog-rapid-" + key
            rows = replay(task, len(steps))
            need([row["step"] for row in rows] == steps and all(not row["live"] for row in rows),
                 "Wrong rapid input sequence or active service")
            clicks = [json.loads(line.removeprefix("MAGS_FORGE_RAPID "))
                      for line in (out / (task + ".log")).read_text().splitlines()
                      if line.startswith("MAGS_FORGE_RAPID ")]
            paired = {"variant-approve": "Approve", "variant-discard": "Discard",
                      "next-staged": None, "prev-staged": None}
            expected = [(i, step, click) for i, step in enumerate(steps)
                        if step in paired for click in (1, 2)]
            need([(r["index"], r["step"], r["click"]) for r in clicks] == expected,
                 "Missing or duplicate rapid release in " + task)
            for i in range(0, len(clicks), 2):
                first, second = clicks[i:i+2]
                step, n = first["step"], first["index"]
                before, after = rows[n:n+2]
                need(first["center"] == second["center"]
                     and 0 <= first["elapsed_us"] <= second["elapsed_us"],
                     "Rapid clicks did not reuse the painted center")
                need(not before["confirm"] and after["prompt"] == paired[step],
                     "Prompt changed before the new controls were painted")
                for observation in (first, second):
                    need(not any(observation[k] for k in ("live", "busy", "error", "repainted"))
                         and observation["prompt"] == paired[step]
                         and observation["staged_list"] == after["staged_list"]
                         and all(observation[k] == before[k] == after[k]
                                 for k in ("origin", "pending", "pending_id")),
                         "A repeated click dispatched work or changed its target at " + step)
                if paired[step]:
                    need(before["pending"] == before["sha"] and before["pending_id"]
                         and after["confirm"] and after["confirm_bottom"] is not None,
                         "The initial press bypassed or lost the confirmation")
                releases.extend([dict(run=key, **r) for r in (first, second)])
            return rows

        def queue(discard=False, imported=False):
            db = root / ".git/mags-forge-v1.sqlite"
            need(db.is_file() and db.resolve() == db, "Expected a private Forge queue")
            with closing(sqlite3.connect(db.as_uri() + "?mode=ro", uri=True)) as conn:
                rows = conn.execute("SELECT id,status,revision,path,sha256,auto_report "
                                    "FROM review_items ORDER BY id").fetchall()
            need(len(rows) == len(reviews), "Unexpected submission count")
            remaining = {}
            for key, (ident, status, rev, path, digest, report) in zip(reviews, rows):
                source, expected_id, expected_sha = reviews[key]
                expected = ("rejected" if discard and key == "west" else
                            "imported" if imported and key == "tower" else "pending")
                need((ident, rev, digest, status) == (expected_id, 1, expected_sha, expected)
                     and json.loads(report)["manualVariant"]["source"] == source,
                     "Wrong receipt, decision or source for " + key)
                if status == "pending":
                    remaining[path] = digest
            actual = {p.relative_to(root).as_posix(): sha(p.read_bytes())
                      for p in (root / "_Staging").rglob("*") if p.is_file()}
            need(actual == remaining, "A staged file changed or disappeared")
            return remaining

        for key, take in zip(sources, ("first", "second", "third", "first")):
            extra = ["variant-approve", "cancel", "variant-discard", "cancel"] if key == "west" else []
            rows = rapid(key, [take, "variant-stage", *extra, "finish"])
            row = rows[-1]
            source = "Assets/" + sources[key]
            need(row["origin"] == source and row["sha"] == row["pending"] and row["pending_id"]
                 and not row["confirm"] and not row["receipt"] and head() == base,
                 "Stage or cancel mutated the project")
            reviews[key] = (source, row["pending_id"], row["sha"])
            queue()

        pages = rapid("pages", ["forge", "next-staged", "prev-staged", "next-staged",
                                 "reload-staging", "resume", "finish"])
        for row, page in zip(pages[1:6], (1, 2, 1, 2, 2)):
            keys = ["east", "port", "tower"] if page == 1 else ["west"]
            need(row["staged_list"] == {"page": page, "total": 4,
                                        "paths": [reviews[k][0] for k in keys]}
                 and row["prev_staged"] == (page == 2) and row["next_staged"] == (page == 1),
                 "Repeated navigation skipped a page or refresh lost the staged selection")
        last = pages[-1]
        need((last["origin"], last["pending_id"], last["sha"]) == reviews["west"]
             and head() == base, "Resume lost the page-two revision")
        queue()
        discard = rapid("discard", ["variant-discard", "variant-confirm", "finish"])
        need(not discard[-1]["pending"] and not discard[-1]["confirm"] and head() == base,
             "Discard wrote a commit or kept the draft")
        queue(discard=True)
        imported = rapid("import", ["variant-approve", "variant-confirm", "finish"])
        remaining = queue(discard=True, imported=True)
        verify_commit(imported, base, ".glb", remaining)
        need(git("rev-list", "--count", base + "..HEAD") == b"1\n" and len(remaining) == 2,
             "Duplicate import or lost siblings")
        summary = {"elapsed_seconds": round(time.monotonic() - started, 3),
                   "releases": releases, "commit": head(), "still_staged": len(remaining)}
        (out / "rapid-summary.json").write_text(json.dumps(summary, indent=2) + "\n")
        print("PASS", len(releases), "same-frame releases, one discard, one import, two staged")
        return

    if args.audio_cue_only:
        rows = replay("audio-cue", 6)
        cue, compare, other, back = rows[2:]
        need([r["step"] for r in rows] == ["audio", "open", "cue", "compare", "compare", "finish"],
             "Unexpected audio cue steps")
        need(cue["cue"] == 0 and cue["take"] == compare["take"] == back["take"] == "Soft"
             and other["take"] == "Original" and other["sha"] != back["sha"]
             and cue["sha"] == back["sha"], "Wrong audio versions")
        expected = cue["view"][1] * 0.4
        for row in (compare, other, back):
            expected = min(expected, row["view"][1])
            need(row["view"][0] == "audio" and row["view"][2] == 0
                 and abs(row["cue"] - expected) < 0.03 and not row["pending"],
                 "Cue reset, unexpected playback or preview staged")
        need(head() == base, "Preview changed the branch")
        (out / "audio-cue-result.json").write_text(json.dumps(rows, indent=2) + "\n")
        print("PASS native Forge waveform cue across two variant switches with no device or writes")
        return

    if args.mip_only:
        rows = replay("mip-preview", 13)
        views = rows[2:]
        need([r["mip"][0] for r in views] == [0, 0, 0, 1, 1, 2, 2, 2, 1, 0, 0],
             "Mip steps, bounds or A/B state changed")
        need([r["plane"] for r in views] == ["Color"] * 4 + ["Alpha"] * 7,
             "Mip selection changed the inspected channel")
        w, h = views[0]["mip"][1]
        for row in views:
            level, size = row["mip"]
            need(size == [max(1, w >> level), max(1, h >> level)] and not row["pending"],
                 "Incorrect texture dimensions or preview staged")
        need(all(r["enlarged"] and r["height"] > views[0]["height"] for r in views[2:-1])
             and not views[-1]["enlarged"]
             and all(0 < r["stage_bottom"] <= r["window_height"] for r in views
                     if r["take"] != "Original"),
             "Enlarged mip view hid the Stage action or changed framing")
        need(views[4]["sha"] == views[7]["sha"] == views[-1]["sha"]
             and views[6]["sha"] != views[7]["sha"] and head() == base,
             "Mip preview changed asset bytes or did not switch variants")
        (out / "mip-result.json").write_text(json.dumps(dict(
            observations=[{k: r[k] for k in ("step", "take", "mip", "plane", "enlarged",
                                                 "stage_bottom", "window_height")} for r in views],
            sourceUnchanged=True, unrelatedStagingPreserved=True, head=head(),
        ), indent=2)+"\n")
        print("PASS native Forge mip bounds, alpha, A/B, enlarged Stage and unchanged source files")
        return

    if args.tile_only:
        planes = replay("channel-preview", 10)
        need([t["plane"] for t in planes[2:]] == [
            "Color", "Red", "Green", "Blue", "Alpha", "Alpha", "Alpha", "Color"],
            "Channel selection failed to follow comparison")
        need(all(t["planes_ready"] and not t["pending"] for t in planes[2:])
             and planes[6]["sha"] != planes[7]["sha"]
             and planes[6]["sha"] == planes[8]["sha"] == planes[9]["sha"]
             and head() == base, "Channel view changed the asset or staged a preview")
        stage = replay("tile-preview", 11)
        need([t["take"] for t in stage[2:]] == [
             "Copper", "Blend 8%", "Original", "Blend 20%", "Mirror", "Copper",
             "Blend 8%", "Mirror", "Mirror"], "Recipe switch or comparison lost its place")
        need("Inspect seams" in stage[4]["caption"] and "RGB edges pass" in stage[6]["caption"]
             and stage[6]["tile"] and not stage[7]["tile"], "Wrap checks or mode stale")
        need(stage[10]["pending"] == stage[9]["sha"] and not stage[10]["tile_toggle"]
             and head() == base, "Staging changed project history or allowed recipe changes")
        decision = replay("tile-resume", 7)
        need(decision[2]["take"] == "Mirror" and decision[2]["tile"]
             and decision[2]["sha"] == stage[-1]["sha"] and decision[3]["take"] == "Original"
             and decision[4]["take"] == "Mirror", "Staged repeat lost on restart")
        for step, action in ((4, "approve"), (5, "confirm")):
            at = decision[step]
            bottom = at[action + "_bottom"]
            need(bottom is not None and 0 < bottom <= at["window_height"],
                 f"Tile {action} falls outside window ({bottom} / {at['window_height']})")
        need(decision[5]["confirm"] and not decision[6]["confirm"], "Tile confirmation did not close")
        applied = verify_commit(decision, base, ".png")
        need(struct.unpack(">II", applied.read_bytes()[16:24]) == (192, 128),
             "A tiled contact sheet leaked into the game")
        receipt = replay("tile-receipt", 4)
        need(receipt[2]["take"] == "Mirror" and receipt[2]["current"] == sha(applied.read_bytes())
             and not receipt[3]["tile"] and receipt[3]["current"] == receipt[2]["current"],
             "Saved approval or tint comparison lost")
        print("PASS seam inspection, three repairs, staged restart, approval and original resolution")
        return

    def expanded(row):
        height = min(304, max(206, row["window_height"] - 494))
        return row["enlarged"] and abs(row["height"] - height) < 1

    if args.texture_only or args.cutout_only or args.blend_only:
        enlarged = replay("mesh-texture", 14)
        need(all(expanded(r) and r["pixels"] == [672, 436]
                 for r in enlarged[2:10]), "Enlarged model target or dock did not follow the variant")
        need(enlarged[9]["stage_bottom"] is not None
             and enlarged[9]["stage_bottom"] <= enlarged[9]["window_height"] - 24,
             "Expanded preview clipped the staging action")
        for before, after in [(1, 2), (9, 10)]:
            need(enlarged[before]["view"] == enlarged[after]["view"]
                 and enlarged[before]["sha"] == enlarged[after]["sha"], "Resize changed model or camera")
        need(all(not r["enlarged"] and r["pixels"] == [336, 218] and r["height"] == 174
                 for r in (enlarged[1], enlarged[10])), "Compact model did not recover")
        rows = [r for r in enlarged if r["step"] != "resize-preview"]
        need(all((r["blends"] > 0) == args.blend_only for r in enlarged[1:]),
             "Transparency did not follow the selected variant")
        need(all((r["cutouts"] > 0) == args.cutout_only for r in enlarged[1:]),
             "Cutout state did not follow the selected variant")
        need([r["maps"] for r in rows[1:]] == [True, False, False, False, True, False, True,
                                               True, True, True, True], "Map state across orbit and wireframe")
        need(rows[2]["view"] != rows[3]["view"] == rows[4]["view"] == rows[8]["view"],
             "Switching maps or material lost the camera")
        need(rows[6]["wire"] and not rows[7]["wire"] and rows[8]["take"] == "Jade",
             "Incorrect wireframe or material")
        target = verify_commit(rows, base, ".glb")
        need(glb_payload(target.read_bytes()) == glb_payload((assets / names[2]).read_bytes()),
             "Applying the tint rewrote geometry or embedded image bytes")
        if args.blend_only:
            data = target.read_bytes()
            material = json.loads(data[20:len(data) - len(glb_payload(data))])["materials"][0]
            need(material["alphaMode"] == "BLEND" and material["doubleSided"]
                 and abs(material["pbrMetallicRoughness"]["baseColorFactor"][3] - 0.8) < 1e-6,
                 "Variant tint lost the material alpha or changed visible faces")
        print("PASS embedded texture, solid view, matched orbit, wireframe and exact approved bytes")
        return

    if args.catalog_only:
        receipts = {}
        destinations = {}

        def approve(key, source):
            parent = head()
            rows = replay("catalog-" + key, 5)
            need(rows[-1]["origin"] == "Assets/" + sources[source], "Wrong approval source")
            destinations[key] = verify_commit(rows, parent, ".glb")
            receipts[key] = (head(), rows[-1]["sha"])

        def page(row, number, keys):
            shelf = row["catalog"]
            need(shelf and shelf["open"] and shelf["page"] == number and shelf["total"] == 4
                 and shelf["paths"] == ["Assets/" + sources[k] for k in keys]
                 and shelf["commits"] == [receipts[k][0] for k in keys]
                 and row["previous_page"] == (number > 1) and row["next_page"] == (number == 1),
                 "Incorrect approved page at " + row["step"])

        def preview(row, key):
            source = "west" if key == "replace" else key
            need(row["archived"] and row["standalone"] and row["origin"] == "Assets/" + sources[source]
                 and row["sha"] == receipts[key][1] and not row["archive_error"]
                 and not any(row[k] for k in ("stage", "approve", "confirm", "verify")),
                 "Unsafe or incorrect preview of " + key)

        for key in sources:
            approve(key, key)
        need(len(set(destinations.values())) == 4, "Same-name sources collided")
        before = head()
        status = git("status", "--porcelain")
        west = destinations["west"]
        meta = Path(str(west) + ".meta").read_bytes()
        pages = replay("catalog-pages", 14)
        first = ["east", "port", "tower"]
        for i in (2, 4, 9, 11, 13):
            page(pages[i], 1, first)
        for i in (5, 7, 8):
            page(pages[i], 2, ["west"])
        for i, key in ((3, "east"), (6, "west"), (10, "port"), (12, "tower")):
            preview(pages[i], key)
        need(head() == before and git("status", "--porcelain") == status, "Browsing wrote changes")

        def replace():
            need(head() == before, "Unexpected edit before replacement")
            approve("replace", "west")
            need(destinations["replace"] == west and receipts["replace"][1] != receipts["west"][1],
                 "Expected a different revision of the same destination")

        race = replay("catalog-stale", 10, on_retry=replace)
        page(race[3], 2, ["west"])
        need("approval changed" in (race[4]["archive_error"] or "").lower()
             and not race[4]["take"] and not race[4]["approve"], "Stale click opened a preview")
        preview(race[6], "replace")
        preview(race[7], "west")
        preview(race[8], "replace")
        receipts["west"] = receipts["replace"]
        for i in (5, 9):
            page(race[i], 1, ["west", "east", "port"])
        need(head() == receipts["replace"][0] and git("rev-list", "--count", base + "..HEAD") == b"5\n"
             and Path(str(west) + ".meta").read_bytes() == meta and git("status", "--porcelain") == status,
             "Duplicate write, changed Unity identity or unrelated changes")
        print("PASS pagination, source identity, two-editor replacement, stale refusal and recovery")
        return

    model = assets / names[2]
    audit = replay("mesh-audit", 9)
    for i, tier in [(2, "Prop"), (3, "Hero"), (4, "Character"), (6, "Prop"), (7, "Environment")]:
        r = audit[i]["audit"]
        need(r and r["tier"] == tier and r["sha"] == audit[i]["sha"]
             and {"missing_uv0", "pivot_not_bottom_center"}.issubset(r["findings"]),
             "Wrong tier, findings or preview digest")
    need(audit[4]["sha"] != audit[5]["sha"] and not audit[5]["audit"]
         and not audit[-1]["audit"] and not audit[-1]["pending"] and head() == base,
         "Audit leaked across variants or mutated the project")
    unmapped = replay("mesh-original", 5)
    need(unmapped[2]["geometry"]["open"] and unmapped[2]["geometry"]["mapped"] == 0
         and not unmapped[-1]["geometry"]["open"] and unmapped[2]["view"] != unmapped[3]["view"],
         "Missing-data explanation or model interaction")
    original = model.read_bytes()
    try:
        model.write_bytes(mapped_lantern(original))
        originals[names[2]] = sha(model.read_bytes())
        mapped = replay("mesh-layout", 11)
        views = [t["geometry"] for t in mapped]
        need(all(g["sets"] == 2 and g["mapped"] == g["faces"] == 224 and not g["partial"]
                 for g in views[1:]), "Missing UV sets or partial diagnostics")
        need(all(g["channel"] == 0 and g["collapsed"] == 3 and g["tiled"] == 4
                 for g in views[1:6] + views[9:]), "Incorrect UV 0 diagnostics")
        need(all(g["channel"] == 1 and not g["flags"] and g["tiled"] == g["collapsed"] == 0
                 for g in views[6:9]), "UV 1 inherited incorrect flags")
        need(views[2]["open"] and views[3]["flags"] and views[4]["large"] and not views[5]["large"]
             and mapped[5]["view"] == mapped[6]["view"] and mapped[7]["take"] == "Glacier"
             and views[7]["open"] and mapped[7]["view"] != mapped[8]["view"]
             and mapped[8]["view"] == mapped[9]["view"] and not views[10]["open"] and head() == base,
             "UV controls, orbit or selection changed unexpectedly")
    finally:
        model.write_bytes(original)
        originals[names[2]] = sha(original)
    if args.geometry_only:
        return
    a = replay("stage", 12)
    need(a[1]["take"] == "Copper" and a[2]["take"] == "Glacier"
         and a[3]["view"][1] != a[2]["view"][1] and a[4]["view"][2] > a[3]["view"][2]
         and not a[4]["grid"] and all(e["grid"] for e in a[5:])
         and a[6]["wire"] and a[7]["wire"] and not a[8]["wire"]
         and a[8]["view"] == a[4]["view"] and a[8]["take"] == "Jade", "Camera or wireframe lost")
    staged, = (root / "_Staging").rglob("*.glb")
    need(head() == base and a[-2]["confirm"] and not a[-1]["confirm"]
         and a[-1]["pending"] == a[-1]["sha"] == sha(staged.read_bytes()), "Cancel mutated review")
    git("checkout", "-qb", "different-branch")
    stale = replay("stale", 5)
    need(stale[2]["pending"] == a[-1]["pending"] and not stale[2]["approve"] and not stale[-1]["pending"] and head() == base, "Stale branch")
    git("checkout", "-q", "art/forge")
    a = replay("stage", 12, "restage")
    b = replay("approve", 6)
    need(b[1]["sha"] == a[-1]["pending"] == b[-1]["sha"] and b[1]["approve"]
         and b[2]["take"] == "Original" and not b[2]["approve"] and b[3]["approve"]
         and b[-2]["confirm"], "Lost decision identity across restart or A/B")
    target = verify_commit(b, base, ".glb")
    need(glb_payload(target.read_bytes()) == glb_payload((assets / names[2]).read_bytes()), "Changed geometry")
    meta = target.with_suffix(".glb.meta").read_bytes()
    prev = head()
    receipt = replay("receipt", 2)[-1]
    need(receipt["receipt"] == prev and receipt["take"] == "Jade" and head() == prev, "Restart replay")
    c = replay("replace", 9)
    need(c[4]["approve"] and not c[5]["approve"] and c[6]["approve"]
         and c[4]["sha"] == c[6]["sha"] == c[4]["pending"]
         and c[5]["sha"] == c[5]["current"] == receipt["sha"]
         and c[4]["view"] == c[5]["view"] == c[6]["view"], "Replacement comparison lost its target")
    need(verify_commit(c, prev, ".glb") == target and target.with_suffix(".glb.meta").read_bytes() == meta
         and c[-1]["take"] == "Copper" and c[-1]["history"] == 2, "Replacement or identity lost")
    # An art revision can make the imported take impossible to regenerate.
    # Only replace the source inside this disposable fixture, then restore it.
    source = assets / names[2]
    original = source.read_bytes()
    changed = git("show", prev + ":" + target.relative_to(root).as_posix())
    need(changed != original and changed != target.read_bytes(), "Need three distinct versions")
    prev = head()
    try:
        source.write_bytes(mapped_lantern(original))
        originals[names[2]] = sha(source.read_bytes())
        review = replay("archive", 9)
        need(all(not r["archive_error"] and not r["pending"] for r in review), "History changed the queue")
        need([r["archived"] for r in review[3:]] == [True, True, True, False, True, False]
             and all(not r["approve"] and not r["stage"] and not r["verify"] for r in review if r["archived"]),
             "Historical bytes were actionable")
        need([r["sha"] for r in review[3:8]] ==
             [sha(changed), c[-1]["sha"], sha(changed), c[-1]["sha"], sha(changed)]
             and all(r["geometry"]["mapped"] == 0 for r in review[3:8])
             and review[2]["sha"] == review[-1]["sha"]
             and review[-1]["geometry"]["mapped"] == 224
             and all(r["view"] == review[2]["view"] for r in review[3:])
             and sha(target.read_bytes()) == c[-1]["sha"] and head() == prev
             and target.with_suffix(".glb.meta").read_bytes() == meta,
             "Approval or project bytes, geometry, camera or return target changed")
        source.write_bytes(changed)
        originals[names[2]] = sha(changed)
        edited = replay("new-source", 8)
        need(edited[3]["approve"] and not edited[4]["approve"] and edited[5]["approve"]
             and edited[4]["take"] == "In project" and edited[4]["sha"] == sha(target.read_bytes())
             and edited[3]["sha"] == edited[5]["sha"] == edited[4]["pending"]
             and not edited[-1]["pending"] and head() == prev
             and sha(target.read_bytes()) == c[-1]["sha"], "Changed source confused the project copy")
    finally:
        source.write_bytes(original)
        originals[names[2]] = sha(original)
    pending_review = replay("archive-pending", 9)
    active, old, returned = pending_review[4:7]
    need(active["confirm"] and old["archived"] and not old["confirm"] and not old["approve"]
         and not old["stage"] and not old["verify"] and old["pending"] == old["sha"] == sha(changed)
         and returned["approve"] and not returned["confirm"] and returned["sha"] == old["sha"]
         and not pending_review[-1]["pending"] and head() == prev and sha(target.read_bytes()) == c[-1]["sha"],
         "Archived copy gained authority over matching staged bytes")
    # Preserve artist deletions. Both files are under this isolated fixture.
    payload = target.read_bytes()
    moved = out / "renamed-lantern.glb"
    original_sha = originals.pop(names[2])
    source.rename(moved)
    try:
        target.unlink()
        before = git("status", "--porcelain")
        missing = replay("missing-original", 8)
        seen = missing[3:7]
        need([r["sha"] for r in seen] == [sha(payload), sha(payload), sha(changed), sha(payload)]
             and all(r["standalone"] and r["archived"] and r["source"] == names[2]
                     and not any(r[k] for k in ("archive_error", "approve", "verify", "stage", "confirm"))
                     for r in seen)
             and seen[0]["view"] != seen[1]["view"] == seen[2]["view"] == seen[3]["view"]
             and not missing[-1]["standalone"] and missing[-1]["take"] is None,
             "Missing original lost history identity, read-only mode, orbit or exit")
        need(not source.exists() and not target.exists() and sha(moved.read_bytes()) == original_sha
             and git("status", "--porcelain") == before and head() == prev, "History restored an artist deletion")

        # Model an LFS-backed approval entirely inside the fresh test repository.
        # A separate index and unreferenced commit keep the actual HEAD and
        # artist staging intact. Only the generated fixture receipt is redirected.
        db = root / ".git/mags-forge-v1.sqlite"
        need(db.is_file() and db.resolve() == db and (root / ".mags-disposable").exists(),
             "Expected a private Forge fixture")
        payload_hash = sha(payload)
        pointer = (f"version https://git-lfs.github.com/spec/v1\noid sha256:{payload_hash}\n"
                   f"size {len(payload)}\n").encode()
        def scratch_git(*argv, stdin=None):
            return subprocess.check_output(["git", *argv], cwd=root, timeout=15, input=stdin,
                                           env=dict(env, GIT_INDEX_FILE=str(out / "pointer-index"))).decode().strip()

        relative = target.relative_to(root).as_posix()
        blob = scratch_git("hash-object", "-w", "--stdin", stdin=pointer)
        scratch_git("read-tree", prev)
        scratch_git("update-index", "--cacheinfo", f"100644,{blob},{relative}")
        linked = scratch_git("commit-tree", scratch_git("write-tree"), "-p", prev+"^", "-m", "Offline LFS fixture")
        with closing(sqlite3.connect(db)) as conn:
            key, value = next((k, v) for k, v in conn.execute(
                "SELECT key, value FROM meta WHERE key LIKE 'review-import-v1:%'")
                if json.loads(v)["commit"] == prev)
            record = json.loads(value)
            need(record["sha256"] == payload_hash and record["destination"] == relative
                 and record["parent"] == git("rev-parse", "HEAD^").decode().strip(), "Unexpected approval")
            with conn:
                conn.execute("UPDATE meta SET value=? WHERE key=?", (json.dumps(dict(record, commit=linked)), key))
            try:
                absent = replay("missing-payload", 5)
                blocked = absent[3]
                need("Git LFS object is missing" in (blocked["archive_error"] or "")
                     and blocked["standalone"] and not any(blocked[k] for k in
                         ("archived", "take", "approve", "stage", "verify", "ready")),
                     "An unavailable payload must show a read-only recovery message")
                local = root / ".git/lfs/objects" / payload_hash[:2] / payload_hash[2:4] / payload_hash
                local.parent.mkdir(parents=True, exist_ok=True)
                def supply():
                    with local.open("xb") as file:
                        file.write(payload)
                retry = replay("retry-payload", 6, on_retry=supply)
                need(retry[3]["archive_error"] == blocked["archive_error"] and not retry[3]["take"]
                     and retry[4]["archived"] and retry[4]["sha"] == payload_hash
                     and not retry[4]["archive_error"] and retry[4]["ready"]
                     and not any(retry[4][k] for k in ("approve", "verify", "stage", "confirm"))
                     and not source.exists() and not target.exists() and head() == prev,
                     "Retry failed to recover the pinned approval in place")
                restored = replay("missing-original", 8, "restored-payload")
                need(restored[3]["sha"] == payload_hash and restored[3]["archived"]
                     and restored[5]["sha"] == sha(changed) and restored[6]["sha"] == payload_hash
                     and not source.exists() and not target.exists() and head() == prev
                     and git("status", "--porcelain") == before,
                     "LFS recovery changed the project or displayed the wrong file")
            finally:
                with conn:
                    conn.execute("UPDATE meta SET value=? WHERE key=?", (value, key))
    finally:
        if not target.exists():
            target.write_bytes(payload)
        if not source.exists():
            moved.rename(source)
        originals[names[2]] = original_sha
    image = replay("image", 11)
    need(all(expanded(r) and r["height"] > image[2]["height"]
             and 0 < r["stage_bottom"] <= r["window_height"] for r in image[3:7])
         and not image[7]["enlarged"] and image[7]["height"] == 174, "Image frame size lost")
    need(image[4]["fill"] and image[5]["fill"] and not image[6]["fill"]
         and not image[-1]["pending"] and not image[-1]["receipt"] and head() == prev, "Image discard")
    verify_commit(replay("approve-image", 7), prev, ".png")
    prev = head()
    archived_image = replay("archive-image", 6)
    need(archived_image[3]["archived"] and not archived_image[3]["fill"] and archived_image[4]["fill"]
         and archived_image[3]["sha"] == archived_image[5]["sha"] == archived_image[5]["current"]
         and not archived_image[5]["archived"] and head() == prev, "Archived image or zoom changed")
    audio = replay("audio", 8)
    need(audio[3]["view"][2] == 1 and audio[4]["view"][2] == 0, "Audio switch did not stop")
    verify_commit(audio, prev, ".wav")
    prev = head()
    archived_audio = replay("archive-audio", 6)
    need(archived_audio[3]["archived"] and archived_audio[4]["view"][2] == 1
         and archived_audio[5]["view"][2] == 0 and not archived_audio[5]["archived"]
         and archived_audio[3]["sha"] == archived_audio[5]["sha"] == archived_audio[5]["current"]
         and head() == prev, "Historical recording did not stop on return")
    print("PASS native previews, branch switch, staging, cancellation, restart, A/B, approval and replacement")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("sample", type=Path)
    parser.add_argument("capture", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("--binary", type=Path, default=Path("target/debug/gamedev-studio"))
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--geometry-only", action="store_true")
    mode.add_argument("--catalog-only", action="store_true")
    mode.add_argument("--restore-only", action="store_true",
                      help="Follow a staged take through ten pages and three offline peer changes")
    mode.add_argument("--rapid-only", action="store_true",
                      help="Repeat original confirmation and staging page clicks before repaint")
    mode.add_argument("--texture-only", action="store_true")
    mode.add_argument("--tile-only", action="store_true")
    mode.add_argument("--mip-only", action="store_true")
    mode.add_argument("--audio-cue-only", action="store_true")
    parser.add_argument("--mip-capture", type=Path, help="Capture the enlarged mip preview")
    parser.add_argument("--audio-cue-capture", type=Path, help="Capture the selected Forge waveform cue")
    mode.add_argument("--blend-only", action="store_true")
    mode.add_argument("--cutout-only", action="store_true")
    args = parser.parse_args()
    if args.mip_capture and not args.mip_only:
        parser.error("--mip-capture needs --mip-only")
    if args.audio_cue_capture and not args.audio_cue_only:
        parser.error("--audio-cue-capture needs --audio-cue-only")
    run(args)
