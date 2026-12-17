"""Verify shared scene order on the private MagsOrderLab.Prepare fixture only."""
import argparse
import hashlib
import json
from pathlib import Path
import sys

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
from probe import call
from review_inputs import need


def run(root, pid):
    need(root.resolve(strict=True) == root and root.name == "Lab" and not (root / ".git").exists(),
         "Use a standalone disposable North Pier lab")
    for rel in (".mags-disposable", ".mags-build-order", "Assets/Editor/MagsOrderLab.cs",
                "Assets/North Pier.unity", "Assets/Harbour.unity", "Assets/MagsDisabled.unity",
                "Library/MagsOrderReady", "Library/AgentBridge/heartbeat.json"):
        path = root / rel
        need(path.is_file() and path.resolve(strict=True) == path, "Missing or linked lab file")
    need((root / "Assets/Editor/MagsOrderLab.cs").read_bytes() == (HERE / "MagsOrderLab.cs").read_bytes()
         and (root / "Library/MagsOrderReady").read_text() == str(pid), "Unexpected fixture or process")
    result = root.parent / "order-proof"
    result.mkdir(exist_ok=False)
    epoch = call(root, "ping", {})
    need(epoch.get("pid") == pid and Path(epoch["projectPath"]).resolve() == root and epoch.get("epoch")
         and epoch["unityVersion"] == "6000.5.10f1", "Wrong Editor")
    identity = dict(target="macos", editorEpoch=epoch["epoch"])

    def checked(command, **args):
        beat = json.loads((root / "Library/AgentBridge/heartbeat.json").read_bytes())
        need(beat["pid"] == pid and not beat["isPlaying"], "Changed Editor")
        value = call(root, command, args)
        need(value["epoch"] == identity["editorEpoch"], "Reloaded")
        return value

    def inspect(expected):
        data = checked("build_preflight", **identity)
        need([s["path"] for s in data["scenes"]] == expected and data["disabled"] == 1
             and all(s["found"] and not s["dirty"] for s in data["scenes"])
             and len(data["orderStamp"]) == 64, "Unexpected profile")
        return data

    def sources():
        return {p.name: hashlib.sha256(p.read_bytes()).hexdigest() for p in (root / "Assets").glob("*.unity*")}

    before = sources()
    original = ["Assets/North Pier.unity", "Assets/Harbour.unity"]
    first = inspect(original)
    previous = first
    for step, expected in enumerate((original[::-1], original)):
        state = checked("editor_objects", editorEpoch=identity["editorEpoch"], action="status")
        need(state["activeScene"] == original[0] and not state["playing"] and not state["dirty"],
             "The active scene must be clean and unchanged")
        args = dict(identity, stamp=previous["orderStamp"], **{"from": 0, "to": 1})
        (result / f"issued-{step}.json").write_text(json.dumps(args))
        receipt = checked("build_scene_order", **args)
        current = inspect(expected)
        need(receipt == current and current["orderStamp"] != previous["orderStamp"], "No exact fresh readback")
        (result / f"readback-{step}.json").write_text(json.dumps(current, indent=2))
        if step == 0:
            try:
                checked("build_scene_order", **args)
            except RuntimeError as error:
                need("list changed" in str(error), "Wrong failure")
            else:
                raise ValueError("Old review was accepted")
            need(inspect(expected) == current, "Stale operation changed the list")
        previous = current
    need(first == previous and sources() == before, "Settings or source files were not restored")
    (result / "passed.json").write_text(json.dumps(dict(verified=True, writes=2, refused=1,
                                         sameStamp=True, sourceFilesUnchanged=True)))
    print("PASS Unity swapped two enabled scenes, rejected stale review and restored every original slot")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path)
    parser.add_argument("--pid", type=int, required=True)
    parser.add_argument("--write", action="store_true", required=True)
    parser.add_argument("--inclusion", action="store_true",
                        help="Only test slot inclusion on a new prepare_inclusion.py fixture")
    args = parser.parse_args()
    if args.inclusion:
        sys.path.insert(0, str(HERE))
        from attached_inclusion import run_inclusion
        run_inclusion(args.root, args.pid, call)
    else:
        run(args.root, args.pid)
