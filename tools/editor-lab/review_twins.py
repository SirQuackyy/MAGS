"""Replay a two-owner North Pier merge in a new offline desktop lab.

Supply the menu save directory, the compound gesture directory and a previous
independent Unity import directory. The two scene files are copied verbatim.
--verify-only reads the existing lab without dispatching a second merge.
"""
import argparse
import json
import os
from pathlib import Path
import re
import subprocess

from compound_review import AFTER, BASE, FIXED, OTHER, SCENE, TARGET, VERSION, read, sha, validated_pair, vector
from recheck_review import compound_review, compound_values
from review_inputs import need

# Content pins for the actual menu save and the later Unity import. In particular,
# the intermediate scene is the separately saved light on the second lantern.
MENU_INITIAL = "5c9b225abad1f202709e7f727c03d0a4fc50e1930d27342d4bba08bd599adb12"
MENU_SAVE = "0f33fef1bc6e894ea0acb511fbb0b69ec46ab8853e18930b02359fc56750a633"
FINAL = "c198ffcd487b2e741ea36d53f8fce1a6f8640b011e37777ac012d8e13a4a3ca8"
IMPORT_RECEIPT = "e12b7843d0eb2349bd192dc5cba19627ec3e7be0b085c79c60ff983e1b522aa7"
META = SCENE + ".meta"
SPIN = "Pier Lantern (prefab instance #167173607)"
LIGHT = "Pier Lantern (prefab instance #996887595)"
ADDED = "prefab object 996887597 (GameObject) with MonoBehaviour"
PREFIX = "m_Modification.m_AddedComponents"
REFERENCE = "{fileID: 3520547042628550760, guid: 09122e1349d26439bb5cd24d8cb5eae6, type: 3}"
LIGHT_EDITS = {
    PREFIX: ("[]", None),
    PREFIX + "[0].addedObject": (None, "{fileID: 996887598} (prefab object 996887597 › MonoBehaviour)"),
    PREFIX + "[0].insertIndex": (None, "-1"),
    PREFIX + "[0].targetCorrespondingSourceObject": (None, REFERENCE),
}


def evidence(menu, pair, prior):
    first = json.loads(read(menu / "verified.json"))
    history = first["records"]
    need(first["observer"] is True and first["other"] == OTHER and
         [r["step"] for r in history] == ["scene", "e", "rotate", "menu-undo", "menu-redo", "ctrl-s", "finish"]
         and all(r["id"] == TARGET for r in history)
         and [r["angle"] for r in history] == [0, 0, 0, 25, 0, 25, 25]
         and [r["dirty"] for r in history] == [False, False, False, True, False, True, False],
         "Missing original two-lantern Undo, Redo and save")
    pins = {"before.unity": MENU_INITIAL, "after.unity": MENU_SAVE, "scene.meta": FIXED[META]}
    saved = {name: read(menu / name) for name in pins}
    need(first["hashes"] == pins == {name: sha(data) for name, data in saved.items()},
         "The menu scene or its identity changed")
    candidate = read(pair / "after.unity")
    gesture = validated_pair(pair, candidate)
    need(sha(candidate) == FINAL and gesture["hashes"]["before.unity"] == BASE
         and read(pair / "scene.meta") == saved["scene.meta"] and gesture["unityVersion"] == VERSION
         and gesture["sibling"] == [0, 0, 0, 1], "Unexpected gesture, scene or sibling")
    receipt = read(prior / "verified.json")
    imported = json.loads(receipt)
    need(sha(receipt) == IMPORT_RECEIPT and imported["imported"] is True
         and imported["hashes"] == gesture["hashes"] and imported["unityVersion"] == VERSION
         and imported["id"] == TARGET and imported["other"] == OTHER and imported["rotation"] == AFTER
         and imported["commands"] == ["ping", "snapshot", "scene_graph", "status", "ping"]
         and all(imported[k] != gesture[k] for k in ("project", "epoch", "pid")),
         "Expected the independent Unity receipt for these exact saved bytes")
    vector(imported["quaternion"], gesture["quaternionAfter"])
    return {"before.unity": saved["after.unity"], "after.unity": candidate,
            "scene.meta": saved["scene.meta"]}, gesture


def owners(scene, gesture):
    need(scene["added"] == [ADDED] and not scene["removed"] and scene["truncated"] is False,
         "Unexpected additions, removals or clipped scene review")
    spin = [row for row in scene["changed"] if row["object"] == SPIN]
    light = [row for row in scene["changed"] if row["object"] == LIGHT]
    need(len(scene["changed"]) == 8 and len(spin) == len(light) == 4 and
         {r["property"]: (r["old"], r["new"]) for r in light} == LIGHT_EDITS,
         "The light component must be added only to the second lantern")
    # Preserve the four-property oracle for the independently recorded gesture.
    compound_review(dict(scene, changed=spin, added=[]), gesture, "167173607")
    pair, = scene["rotationPairs"]
    need(len(pair) == 2, "Incomplete rotation pair")
    for actual, saved, want in zip(pair, (gesture["quaternionBefore"], gesture["quaternionAfter"]), compound_values()):
        vector(actual, saved, 1e-9)
        vector(actual, want, 1e-6)


STEPS = ("rv-axes", "rv-axis-before", "rv-axis-after", "rv-axis-overlay", "rv-axis-right",
         "rv-axis-left", "rv-axis-left", "rv-axis-reset", "rv-axes", "rv-raw", "rv-raw",
         "rv-size", "rv-size", "rv-merge", "finish")
CLOSED = (None, "Overlay", 0)
VIEWS = [CLOSED, (0, "Overlay", 0), (0, "Before", 0), (0, "After", 0), (0, "Overlay", 0),
         (0, "Overlay", 1), (0, "Overlay", 0), (0, "Overlay", 11), (0, "Overlay", 0)] + [CLOSED] * 5


def trace(lines, gesture):
    def events(tag):
        return [json.loads(line[len(tag)+1:]) for line in lines if line.startswith(tag + " ")]
    need(not any(line.startswith("MAGS_CHECK_FAILED") for line in lines), "Native replay failed")
    steps = events("MAGS_CHECK_REVIEW")
    result, = events("MAGS_CHECK_RESULT")
    proofs = events("MAGS_CHECK_PROOF")
    need([(s["index"], s["step"]) for s in steps] == list(enumerate(STEPS))
         and steps[-1]["review"] is None, "Missing, repeated or reordered input")
    need(all(re.fullmatch("[a-f0-9]{40}", result[k]) for k in ("base", "candidate", "merge"))
         and len(proofs) == 2 and proofs[0] == proofs[1] and proofs[0]["checked"] > 0
         and proofs[0]["base"] == result["base"] and proofs[0]["head"] == result["candidate"],
         "Candidate proof changed during review")
    first = steps[0]["review"]
    need(first["id"] and first["generation"] > 0, "Missing review identity")
    owners(first["scene"], gesture)
    need(len(steps) == len(VIEWS) + 1, "Unexpected number of axis states")
    for i, (entry, expected) in enumerate(zip(steps[:-1], VIEWS)):
        row = entry["review"]
        v = row["axes"]
        need((v["index"], v["mode"], v["turns"]) == expected
             and row["raw"] is (i == 10) and row["wide"] is (i == 12), "Incorrect axis or dock state")
        need(row["files"] == [SCENE] and row["head"] == result["candidate"]
             and all(row[k] == first[k] for k in ("id", "generation", "scene"))
             and row["busy"] is False and row["quick"] is False
             and row["discard"] is False and row["confirm"] is None, "Review changed during input")
    need(steps[-2]["review"]["available"] is True, "No verified merge action")
    return result, proofs[0]["tree"]


def environment(out):
    lab = out / "Lab"
    prefs = lab / "Library/Preferences"
    return dict(HOME=str(out), XDG_CONFIG_HOME=str(prefs), APPDATA=str(prefs),
                PATH="/usr/bin:/bin:/usr/sbin:/sbin", LANG="en_US.UTF-8", MAGS_EDITOR="1",
                MAGS_EDITOR_LAB=str(lab), MAGS_CHECK_DRAW="1", MAGS_DISABLE_STREAM="1",
                MAGS_CHECK_INPUT="merge-recheck", MAGS_REVIEW_SCENARIO="scene", MAGS_REVIEW_AXES="1",
                GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_COUNT="1",
                GIT_CONFIG_KEY_0="core.hooksPath", GIT_CONFIG_VALUE_0=os.devnull,
                GIT_ALLOW_PROTOCOL="", GIT_TERMINAL_PROMPT="0", GIT_NO_REPLACE_OBJECTS="1",
                GIT_AUTHOR_NAME="Review lab", GIT_AUTHOR_EMAIL="review@example.invalid",
                GIT_COMMITTER_NAME="Review lab", GIT_COMMITTER_EMAIL="review@example.invalid")


def prepare(out, files, still):
    need(not any((p / ".git").exists() or (p / "ProjectSettings").exists() for p in out.parents),
         "Choose an isolated output outside all checkouts and projects")
    out.mkdir(mode=0o700)
    lab = out / "Lab"
    (lab / "Library/Preferences").mkdir(parents=True)
    (lab / "Assets").mkdir()
    (lab / ".mags-disposable").touch(exist_ok=False)
    pair = lab / "Library/ScenePair"
    pair.mkdir()
    for name, data in files.items():
        with (pair / name).open("xb") as handle:
            handle.write(data)
    if still:
        png = read(still, 16 * 1024 * 1024)
        need(png.startswith(b"\x89PNG\r\n\x1a\n"), "An offline PNG still is required")
        shots = lab / "Library/AgentBridge/shots"
        shots.mkdir(parents=True)
        (shots / "snapshot.png").write_bytes(png)


def verify(out, files, gesture):
    lab = out / "Lab"
    root, = lab.glob("review-*")
    for folder in (lab, root):
        need(folder.resolve() == folder and read(folder / ".mags-disposable") == b""
             and not (folder / "ProjectSettings").exists(), "Unexpected lab checkout")
    need((root / ".git").is_dir() and not (root / ".git").is_symlink(), "Invalid fixture repository")
    for name, data in files.items():
        need(read(lab / "Library/ScenePair" / name) == data, "Fixture inputs changed")
    result, tree = trace(read(out / "input.log", 8 * 1024 * 1024).decode().splitlines(), gesture)

    def git(*args):
        return subprocess.check_output(["git", "--no-optional-locks", *args], cwd=root, env=environment(out),
                                       timeout=10).decode().strip()

    a, b, m = (result[k] for k in ("base", "candidate", "merge"))
    need(not git("remote") and not git("status", "--porcelain", "--untracked-files=no")
         and git("symbolic-ref", "--short", "HEAD") == "main" and git("rev-parse", "HEAD") == m
         and git("show", "-s", "--format=%P", m) == f"{a} {b}"
         and git("rev-parse", b+"^{tree}") == tree == git("rev-parse", m+"^{tree}")
         and git("diff", "--name-only", a, m) == SCENE, "Wrong checked-out branch, parents or merge tree")
    for rev, scene in ((a, "before.unity"), (b, "after.unity"), (m, "after.unity")):
        for path, name in ((SCENE, scene), (META, "scene.meta")):
            source = lab / "Library/ScenePair" / name
            need(git("ls-tree", rev, "--", path).split()[:3] ==
                 ["100644", "blob", git("hash-object", "--no-filters", str(source))],
                 "Git scene or metadata differs from the recorded Unity bytes")
    need(read(root / SCENE) == files["after.unity"] and read(root / META) == files["scene.meta"],
         "Merged working file changed")
    return dict(result, tree=tree, rotationOwner=TARGET, lightOwner=OTHER, steps=len(STEPS),
                hashes={name: sha(data) for name, data in files.items()}, priorImport=IMPORT_RECEIPT,
                freshUnityImport=False, unityEvidence="Earlier independent import of identical final scene bytes")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    for name in ("menu-pair", "scene-pair", "prior-import"):
        parser.add_argument("--"+name, type=Path, required=True)
    parser.add_argument("--still", type=Path)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--binary", type=Path)
    mode.add_argument("--verify-only", action="store_true")
    args = parser.parse_args()
    need(not args.out.is_symlink(), "Linked output directory")
    out = args.out.resolve()
    dirs = tuple(p.resolve(strict=True) for p in (args.menu_pair, args.scene_pair, args.prior_import))
    files, gesture = evidence(*dirs)
    if not args.verify_only:
        binary = args.binary.resolve(strict=True)
        need(binary.is_file() and os.access(binary, os.X_OK), "Missing desktop binary")
        prepare(out, files, args.still.resolve(strict=True) if args.still else None)
        with (out / "input.log").open("x") as handle:
            subprocess.run([binary], cwd=out, env=environment(out), check=True, stdout=handle,
                           stderr=subprocess.STDOUT, timeout=75)
        need(evidence(*dirs) == (files, gesture), "Saved inputs changed during replay")
    receipt = verify(out, files, gesture)
    if not args.verify_only:
        with (out / "verified.json").open("x") as handle:
            json.dump(receipt, handle, indent=2)
    print("PASS native two-owner merge", receipt["merge"], "·", receipt["unityEvidence"])


if __name__ == "__main__":
    main()
