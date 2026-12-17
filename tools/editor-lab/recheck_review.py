"""Drive Merge review in a freshly created, disconnected Git fixture."""
import argparse
import hashlib
import json
import math
import os
from pathlib import Path
import subprocess
import shutil

from review_inputs import need


def compound_values():
    """Independent qY * qX oracle for the lab's saved local rotations."""
    x, y = math.radians(10), math.radians(12.5)
    before = (0., math.sin(y), 0., math.cos(y))
    after = (math.cos(y)*math.sin(x), math.sin(y)*math.cos(x),
             -math.sin(y)*math.sin(x), math.cos(y)*math.cos(x))
    return before, after


def compound_review(scene, manifest, instance):
    need(manifest["before"] == [0, 25, 0] and manifest["after"] == [20, 25, 0],
         "Unexpected compound transform fixture")
    expected = f"Pier Lantern (prefab instance #{instance})"
    angle, = scene["rotations"]
    before, after = compound_values()
    axis = [v/math.sqrt(1-after[3]**2) for v in after[:3]]
    label = ", ".join(f"{round(v,3):g}" for v in axis)
    degrees = round(2*math.degrees(math.acos(after[3])),3)
    need(angle["object"] == expected and angle["property"] == "Local rotation · axis XYZ"
         and angle["old"] == "25° around (0, 1, 0)"
         and angle["new"] == f"{degrees:g}° around ({label})",
         "Wrong before or after compound rotation")
    need(len(scene["changed"]) == 4 and not scene["added"] and not scene["removed"]
         and not scene["truncated"], "Expected exactly four quaternion changes")
    target = ("m_Modification.m_Modifications[7813200689646720730"
              "@09122e1349d26439bb5cd24d8cb5eae6:m_LocalRotation.")
    by_path = {c["property"]: c for c in scene["changed"]}
    for axis, a, b in zip("xyzw", before, after):
        row = by_path.get(target + axis + "].value")
        need(row and row["object"] == expected and abs(float(row["old"])-a) < 2e-6
             and abs(float(row["new"])-b) < 2e-6, "Incorrect target or raw quaternion component")


def run(args):
    binary = args.binary.resolve(strict=True)
    out = args.out.resolve()
    out.mkdir()
    lab = out / "Lab"
    prefs = lab / "Library/Preferences"
    prefs.mkdir(parents=True)
    (lab / "Assets").mkdir()
    (lab / ".mags-disposable").touch()
    if args.scenario == "model":
        from review_model import prepare
        model_hashes = prepare(args.model_sample, lab)
    if args.scenario == "scene":
        need(args.scene_pair is not None, "Supply the verified menu_review.py output with --scene-pair")
        evidence = args.scene_pair.resolve(strict=True)
        manifest = json.loads((evidence / "verified.json").read_text())
        pair = lab / "Library/ScenePair"
        pair.mkdir()
        for filename in ("before.unity", "after.unity", "scene.meta"):
            src = evidence / filename
            need(src.is_file() and not src.is_symlink() and src.stat().st_size < 1024 * 1024,
                 "Invalid scene fixture")
            data = src.read_bytes()
            need(hashlib.sha256(data).hexdigest() == manifest["hashes"][filename], "Scene fixture changed")
            (pair / filename).write_bytes(data)
        if manifest.get("compound") is True:
            # Pin both complete object IDs and the reviewed gesture before
            # starting the local merge fixture. A matching suffix is insufficient.
            from compound_review import validated_pair
            need(validated_pair(evidence, (pair / "after.unity").read_bytes()) == manifest,
                 "Compound evidence changed before launch")
    if args.still:
        shots = lab / "Library/AgentBridge/shots"
        shots.mkdir(parents=True)
        shutil.copyfile(args.still.resolve(strict=True), shots / "snapshot.png")
    env = dict(HOME=str(out), XDG_CONFIG_HOME=str(prefs), APPDATA=str(prefs),
               PATH="/usr/bin:/bin:/usr/sbin:/sbin", LANG="en_US.UTF-8", MAGS_EDITOR="1",
               MAGS_EDITOR_LAB=str(lab), MAGS_CHECK_DRAW="1", MAGS_DISABLE_STREAM="1",
               MAGS_CHECK_INPUT="merge-recheck", MAGS_REVIEW_SCENARIO=args.scenario, GIT_CONFIG_NOSYSTEM="1",
               GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_COUNT="1", GIT_CONFIG_KEY_0="core.hooksPath",
               GIT_CONFIG_VALUE_0=os.devnull, GIT_ALLOW_PROTOCOL="", GIT_TERMINAL_PROMPT="0",
               GIT_AUTHOR_NAME="Review lab", GIT_AUTHOR_EMAIL="review@example.invalid",
               GIT_COMMITTER_NAME="Review lab", GIT_COMMITTER_EMAIL="review@example.invalid")
    if args.axes:
        need(args.scenario == "scene" and manifest.get("compound") is True,
             "Axis comparison requires a verified compound scene pair")
        env["MAGS_REVIEW_AXES"] = "1"
    log = out / "input.log"
    with log.open("x") as handle:
        subprocess.run([binary], cwd=out, env=env, check=True, stdout=handle, stderr=subprocess.STDOUT, timeout=75)
    lines = log.read_text().splitlines()
    steps = [json.loads(line.split(" ", 1)[1]) for line in lines if line.startswith("MAGS_CHECK_REVIEW ")]
    result, = [json.loads(l.split(" ", 1)[1]) for l in lines if l.startswith("MAGS_CHECK_RESULT ")]
    root, = lab.glob("review-*")
    need(root.resolve() == root and (root / ".mags-disposable").is_file(), "Unexpected fixture")

    def git(*args):
        return subprocess.check_output(["git", *args], cwd=root, env=env, text=True, timeout=10).strip()

    need(not git("remote") and not git("status", "--porcelain", "--untracked-files=no"), "Unexpected checkout")
    proofs = [json.loads(line.split(" ", 1)[1]) for line in lines if line.startswith("MAGS_CHECK_PROOF ")]
    if args.scenario == "apply":
        preview, = [json.loads(line.split(" ", 1)[1]) for line in lines if line.startswith("MAGS_REVIEW_PREVIEW ")]
        initial = steps[0]["review"]
        need(preview == {k: initial[k] for k in ("generation", "head", "base", "files")}
             and initial["available"] is True and initial["previewing"] is False,
             "Unverified preview and actionable diff did not agree")
    if args.scenario == "receipt":
        from review_receipt import verify
        evidence = verify(root, git, lines)
        (out / "verified.json").write_text(json.dumps(evidence, indent=2) + "\n")
        print("PASS native receipt presentation with simulated compile rows on a local Git diff")
        print("No Unity run, recheck or merge. Stale callback refused.", evidence["candidate"])
        return
    if args.scenario == "branch-recovery":
        from review_recovery import verify
        receipt = verify(root, git, lines)
        (out / "verified.json").write_text(json.dumps(receipt, indent=2) + "\n")
        print("PASS native stale Merge, project conflict, dirty private checkout, recheck and local Merge")
        print("Checked parents and tree", result["base"], result["candidate"], result["merge"])
        return
    need(len(proofs) == (1 if args.scenario == "discard" else 2), "Missing candidate proof")
    bursts = [line for line in lines if line.startswith("MAGS_REVIEW_BURST ")]
    submissions = [line for line in lines if line.startswith("MAGS_REVIEW_SUBMITTED ")]
    if args.scenario == "discard":
        need(not bursts and not submissions, "Discard unexpectedly submitted a merge")
    else:
        expected = next(step["review"]["generation"] for step in steps if step["step"] == "rv-merge")
        need(bursts == ["MAGS_REVIEW_BURST 1 2 1"] and
             submissions == [f"MAGS_REVIEW_SUBMITTED {expected}"],
             "Repeated input did not submit exactly one painted review")
    for proof in proofs:
        need(proof["checked"] > 0 and proof["base"] == result["base"] and
             proof["tree"] == git("rev-parse", proof["head"] + "^{tree}"), "Wrong proof revision")
    if args.scenario != "discard":
        need(proofs[-1]["head"] == result["candidate"], "Applied an unchecked revision")
    if args.scenario == "scene":
        if args.axes:
            prefix = ["rv-axes", "rv-axis-before", "rv-axis-after", "rv-axis-overlay", "rv-axis-right",
                      "rv-axis-left", "rv-axis-left", "rv-axis-reset", "rv-axes"]
            need([s["step"] for s in steps[:len(prefix)]] == prefix, "Incomplete rotation controls")
            states = [s["review"]["axes"] for s in steps[:len(prefix)+1]]
            need([(v["index"], v["mode"], v["turns"]) for v in states] == [
                 (None,"Overlay",0), (0,"Overlay",0), (0,"Before",0), (0,"After",0),
                 (0,"Overlay",0), (0,"Overlay",1), (0,"Overlay",0), (0,"Overlay",11),
                 (0,"Overlay",0), (None,"Overlay",0)], "Axis controls missed input")
            original = steps[0]["review"]
            before, after = compound_values()
            pair, = original["scene"]["rotationPairs"]
            need(len(pair) == 2 and all(len(q) == 4 and all(abs(a-b) < 1e-6 for a,b in zip(q,want))
                 for q,want in zip(pair,(before,after))), "Diagram differs from the saved local rotations")
            for s in steps[:-1]:
                row = s["review"]
                need(row["head"] == result["candidate"] and
                     all(row[k] == original[k] for k in ("id","generation","scene","files")),
                     "Comparing axes changed the review target")
            steps = steps[len(prefix):]
        need([s["step"] for s in steps] == ["rv-raw", "rv-raw", "rv-size", "rv-size", "rv-merge", "finish"],
             "Incomplete scene review")
        rows = [s["review"] for s in steps[:-1]]
        need([r["raw"] for r in rows] == [False, True, False, False, False]
             and [r["wide"] for r in rows] == [False, False, False, True, False],
             "Raw or full-width state did not follow input")
        instance = manifest["records"][0]["id"].split("-")[-1]
        for row in rows:
            scene = row["scene"]
            if manifest.get("compound") is True:
                compound_review(scene, manifest, instance)
                continue
            angle, = scene["rotations"]
            need(angle["object"] == f"Pier Lantern (prefab instance #{instance})"
                 and angle["property"] == "Local Y rotation" and (angle["old"],angle["new"]) == ("0°","25°"),
                 "Change was attributed to the wrong instance or angle")
            need(len(scene["changed"]) == 2 and not scene["added"] and not scene["removed"]
                 and not scene["truncated"] and all(c["object"] == angle["object"] for c in scene["changed"]),
                 "Unexpected additional scene changes")
        a,b,merged = [result[key] for key in ("base","candidate","merge")]
        need(git("rev-parse","HEAD") == merged and rows[-1]["head"] == b and git("show","-s","--format=%P",merged) == f"{a} {b}" and
             git("rev-parse", b+"^{tree}") == git("rev-parse", merged+"^{tree}") and
             git("diff","--name-only",a,merged) == "Assets/North Pier.unity", "Wrong scene merge")
        for rev, source in [(a, "before.unity"), (b, "after.unity"), (merged, "after.unity")]:
            for path, expected in [("Assets/North Pier.unity", source),
                                   ("Assets/North Pier.unity.meta", "scene.meta")]:
                blob = subprocess.check_output(["git", "cat-file", "blob", f"{rev}:{path}"],
                                               cwd=root, env=env, timeout=10)
                need(hashlib.sha256(blob).hexdigest() == manifest["hashes"][expected],
                     "Git blob differs from the reviewed Unity source")
        for path, source in [("Assets/North Pier.unity","after.unity"),("Assets/North Pier.unity.meta","scene.meta")]:
            need(hashlib.sha256((root / path).read_bytes()).hexdigest() == manifest["hashes"][source],
                 "Unity saved file changed")
        print("PASS isolated Unity scene revision and instance", instance, a, b, merged)
        return
    if args.scenario == "model":
        from review_model import verify
        frames, = [json.loads(l.split(" ",1)[1]) for l in lines if l.startswith("MAGS_MODEL_PIXELS ")]
        verify(root, steps, result, git, model_hashes, frames)
        return
    if args.scenario == "image":
        need([s["step"] for s in steps] == ["rv-before", "rv-after", "rv-heat", "rv-pair",
                                            "rv-reload", "rv-heat", "rv-merge", "finish"], "Incomplete image review")
        rows = [s["review"] for s in steps[:-1]]
        need([r["mode"] for r in rows] == ["Compare", "Before", "After", "Changed", "Compare", "Compare", "Changed"],
             "Wrong comparison view")
        need(rows[4]["generation"] != rows[5]["generation"] and
             all("9.4%" in r["image"] and "48×72" in r["image"] for r in rows),
             "Comparison does not match the committed 48 by 72 patch")
        a, b, merged = [result[key] for key in ("base", "candidate", "merge")]
        need(rows[-1]["head"] == b and git("show", "-s", "--format=%P", merged) == f"{a} {b}" and
             git("rev-parse", b + "^{tree}") == git("rev-parse", merged + "^{tree}") and
             git("diff", "--name-only", a, merged) == "Assets/Beacon.png" and
             git("rev-parse", "HEAD:Assets/Beacon.png") == git("rev-parse", b + ":Assets/Beacon.png"),
             "Wrong merged image")
        if git("rev-parse", "HEAD") != merged:
            need(git("show", "-s", "--format=%P", "HEAD") == merged
                 and git("diff", "--name-only", merged, "HEAD") == "Docs/decisions/0001-light-the-beacon-icon.md",
                 "Unexpected post-merge edits")
            print("Separate decision record", git("rev-parse", "HEAD"))
        print("PASS committed image pair, before, after, heat map, changed working file and merge", a, b, merged)
        return
    if args.scenario != "merge":
        apply = args.scenario == "apply"
        sequence = (["rv-discard", "rv-discard-no", "rv-merge", "finish"] if apply else
                    ["rv-discard-no", "rv-discard", "rv-discard-yes", "rv-reload", "rv-discard",
                     "rv-discard-yes", "finish"])
        need([s["step"] for s in steps] == sequence, "Incomplete Quick Edit. Inspect input.log")
        path = "Assets/_Project/Scripts/Limit.cs"
        rows = [s["review"] for s in steps[:-1]]
        need(all(row["quick"] and row["files"] == [path] for row in rows), "Wrong Quick Edit")
        need(all(row["runChecks"] == ([] if row["available"] else None) for row in rows),
             "Non-Unity Quick Edit displayed an executable check or reused a stale receipt")
        need(all(row["discard"] == (step in ("rv-discard-yes", "rv-discard-no"))
                 for row, step in zip(rows, sequence)), "Missing discard confirmation")
        if apply:
            a, b, merged = [result[key] for key in ("base", "candidate", "merge")]
            need(rows[-1]["head"] == b and git("show", "-s", "--format=%P", merged) == f"{a} {b}",
                 "Apply changed either parent")
            need(git("rev-parse", b + "^{tree}") == git("rev-parse", "HEAD^{tree}")
                 and git("diff", "--name-only", a, "HEAD") == path
                 and "Goal = 10" in git("show", "HEAD:" + path), "Wrong Quick Edit applied")
            print("PASS Quick Edit cancel discard and Apply", a, b, merged)
        else:
            need(result["discarded"] and git("rev-parse", "HEAD") == result["base"]
                 and not git("branch", "--list", "studio/*") and "Goal = 3" in git("show", "HEAD:" + path),
                 "Discard affected the project or kept the candidate")
            need("local changes" in rows[3]["discard_error"]
                 and (root / "Library/outside-preserved.cs").read_text() == "class Outside {}",
                 "Discard removed unrelated work")
            print("PASS Quick Edit cancel, refuse dirty worktree, refresh, discard", result["base"])
        return

    need([s["step"] for s in steps[:2]] == ["rv-size", "rv-size"]
         and [s["review"]["wide"] for s in steps[:3]] == [False, True, False]
         and len({s["review"]["head"] for s in steps[:3]}) == 1, "Sizing changed the review")
    steps = steps[2:]
    revert = ["rv-revert", "rv-revert-yes", "rv-recheck"]
    need([s["step"] for s in steps] == revert + ["rv-revert", "rv-close", "reopen"]
         + revert + ["rv-merge", "finish"], "Incomplete review. Inspect input.log")
    closing, reopening = steps[4]["review"], steps[6]["review"]
    need(closing["confirm"] and steps[5]["review"] is None and reopening["confirm"] is None
         and closing["generation"] != reopening["generation"], "Confirmation survived close")
    old, refreshed, final = [steps[i]["review"] for i in (0, 6, 9)]
    path = "Assets/_Project/Scripts/"
    need(old["files"] == refreshed["files"] == [path + "Limit.cs", path + "Tally.cs"], "Wrong input")
    need("Goal = 10" in git("show", old["head"] + ":" + path + "Limit.cs")
         and "Goal = 14" in git("show", refreshed["head"] + ":" + path + "Limit.cs"),
         "Stale click lost the external update")
    need(final["files"] == [path + "Tally.cs"] and final["available"]
         and final["head"] == result["candidate"], "Wrong displayed merge target")
    a, b, merged = [result[key] for key in ("base", "candidate", "merge")]
    need(git("show", "-s", "--format=%P", merged) == f"{a} {b}", "Unexpected merge parents")
    need(git("diff", "--name-only", a, merged).splitlines() == final["files"], "Unexpected merged path")
    need(git("rev-parse", b + "^{tree}") == git("rev-parse", merged + "^{tree}"), "Changed candidate")
    need("Goal = 3" in git("show", merged + ":" + path + "Limit.cs"), "File revert did not survive")
    need(not git("remote") and not git("status", "--porcelain", "--untracked-files=no"), "Unexpected checkout")
    print("PASS native stale revert, recheck, confirmed revert, recheck and merge")
    print("Exact displayed candidate and both parents verified", a, b, merged)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    parser.add_argument("--scenario", choices=("merge", "apply", "discard", "image", "scene", "model", "branch-recovery", "receipt"), default="merge")
    parser.add_argument("--model-sample", type=Path, help="Marked, disconnected North Pier preview sample")
    parser.add_argument("--axes", action="store_true", help="Exercise local axes in compound scene review")
    parser.add_argument("--scene-pair", type=Path, help="Verified menu_review.py directory")
    parser.add_argument("--still", type=Path, help="Optional previously captured offline Scene PNG")
    parser.add_argument("--binary", type=Path, default=Path("target/release/gamedev-studio"))
    run(parser.parse_args())
