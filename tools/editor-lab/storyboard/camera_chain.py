"""Link the saved native keyframe replay to one disposable Unity EditMode run."""
import argparse
import json
from pathlib import Path
from roundtrip import (HERE, MEDIA, PLAN_DIGEST, SCENE, STAMP, TIMELINE, checked,
                       need, session, sha, snapshot, verify_sources)

CANONICAL_PLAN = "513d24647ca3a00971e0ac965bfdd121f3354e24ec8517bc80289ad833c578a7"
# Four first-trim cases join the 121 earlier Timeline cases. A historical
# receipt may be inspected offline but can never satisfy the current run.
CURRENT_CASES = 125
HISTORICAL_OWNERSHIP = "16a7f35502888ad32e234910933cc60a63aec0e52490381d59a23a2b917062ad"
SCRIPT = "Project/Design/cutscenes/pier-lights.toml"
PLAN = "Library/MagsCameraPlan.json"
TESTS = ("readback/TimelineKeyframeTests.cs", "readback/TimelineOwnershipTests.cs",
         "readback/TimelineTriggerBindingTests.cs", "chain/TimelineAuthoredInputTests.cs")


def validate_input(native, plan):
    receipt = json.loads(checked(native, "result.json").read_text())
    script = checked(native, SCRIPT)
    need(receipt.get("scope") == "native disconnected GPUI" and receipt.get("observations") == 19
         and receipt.get("observedSaves") == 1 and receipt.get("sourcesUnchanged") is True
         and receipt.get("savedShot") == "approach" and receipt.get("scriptSha256") == sha(script.read_bytes()),
         "Use a verified camera replay with its original saved script")
    need(plan.is_file() and not plan.is_symlink() and plan.stat().st_size <= 65536,
         "Expected a small, local plan file")
    content = plan.read_bytes()
    need(sha(json.dumps(json.loads(content), sort_keys=True).encode()) == CANONICAL_PLAN,
         "The plan differs from the reviewed North Pier camera request")
    return content


def sources(root, content):
    need(root.name == "Lab" and checked(root, ".mags-disposable").is_file()
         and checked(root, STAMP).read_text() == PLAN_DIGEST
         and checked(root, "Assets/Editor/PierLab.cs").is_file()
         and checked(root, SCENE).is_file() and checked(root, TIMELINE).is_file()
         and not (root / ".git").exists(), "Expected a closed copy of the built Timeline fixture")
    verify_sources(root)
    for name in ("CutsceneCommands.cs", "CutsceneCueRead.cs"):
        bridge = f"Packages/com.studio.agentbridge/Editor/Commands/{name}"
        need(checked(root, bridge).read_bytes() ==
             (HERE.parents[2] / "crates/studio-templates/bundle" / bridge).read_bytes(),
             "Use the matching bridge in the disposable clone")
    files = {checked(root, PLAN): content}
    for rel in TESTS:
        path = checked(root, f"{MEDIA}/Editor/{Path(rel).name}")
        files[path] = (HERE / rel).read_bytes()
    return files


def install(root, files):
    need(not checked(root, "Temp/UnityLockfile").exists(), "Close the lab before installing tests")
    for path in files:
        need(path.resolve() == path and path.is_relative_to(root) and not path.exists()
             and not Path(str(path) + ".meta").exists(), "Use a fresh, unlinked clone")
    for path, data in files.items():
        path.parent.mkdir(exist_ok=True)
        with path.open("xb") as stream:
            stream.write(data)


def run(root, files, pid):
    def fingerprint():
        need(all(path.resolve() == path and path.read_bytes() == data for path, data in files.items()),
             "The test assembly or plan changed")
        verify_sources(root)
        return [sha(checked(root, rel).read_bytes()) for rel in (SCENE, TIMELINE)]

    before = fingerprint()
    send, epoch = session(root, pid)
    snapshot(send, epoch, True)
    # Never silently repeat an uncertain test submission.
    with checked(root, "Library/MagsCameraTestIssued").open("x") as intent:
        intent.write(CANONICAL_PLAN)
    result = send("run_tests", {"mode": "EditMode", "assemblies": ["Pier.Timeline.Tests"]})
    print(json.dumps({k: result[k] for k in ("mode", "passed", "failed", "skipped", "inconclusive")}))
    send, epoch = session(root, pid)
    snapshot(send, epoch, True)
    need(fingerprint() == before, "The original scene or Timeline changed")
    verify_result(result, CURRENT_CASES)


def verify_result(result, expected):
    need(result["mode"] == "EditMode" and result["passed"] == expected
         and result["failed"] == result["skipped"] == result["inconclusive"] == 0
         and not result.get("failures"),
         "Inspect the Timeline test results in the attached disposable Editor")


def archive(root):
    """Read only the old attached fixture, never dispatch to an Editor."""
    need(root.name == "Lab" and checked(root, ".mags-disposable").is_file()
         and checked(root, STAMP).read_text() == PLAN_DIGEST
         and not checked(root, "Temp/UnityLockfile").exists(), "Expected a closed historical lab")
    code = checked(root, f"{MEDIA}/Editor/TimelineOwnershipTests.cs")
    need(sha(code.read_bytes()) == HISTORICAL_OWNERSHIP, "Not the archived 121-case Timeline fixture")
    folder = checked(root.parent, "test100")
    need(checked(folder, "verified.exit").read_text().strip() == "0", "Not a verified archive")
    result = json.loads(checked(folder, "EditMode.json").read_text())
    verify_result(result, 121)
    return {"scope": "historical Timeline EditMode receipt only", "passed": 121,
            "sourceTrimCases": "not present"}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=["prepare", "run", "archive"])
    parser.add_argument("root", type=Path)
    for key in ("native", "plan"):
        parser.add_argument(key, type=Path, nargs="?")
    parser.add_argument("--pid", type=int)
    args = parser.parse_args()
    root = args.root.resolve(strict=True)
    if args.action == "archive":
        need(args.native is None and args.plan is None and args.pid is None, "Archive requires only a Lab path")
        print(json.dumps(archive(root)))
        raise SystemExit(0)
    need(args.native and args.plan, "Prepare and run require the native replay and plan")
    files = sources(root, validate_input(args.native.resolve(strict=True), args.plan))
    if args.action == "prepare":
        install(root, files)
    else:
        need(args.pid and args.pid > 0, "Supply the exact attached Editor PID")
        run(root, files, args.pid)
