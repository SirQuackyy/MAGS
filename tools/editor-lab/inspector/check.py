"""Install the optional custom Inspector probe or run its 31 attached EditMode tests.

Use prepare on a closed, fresh North Pier clone. Install the matching bridge
separately. For the optional 33-case run, also install the current lab's
Tests/PreviewInspectorReadTests.cs, Pier.Tests.asmdef and PierWalk.cs. Use
run LAB --pid PID --scripts instead of the 31-case run. The two modes share
one receipt and can never run twice. This helper never launches Unity.
"""
import argparse
import hashlib
import json
from pathlib import Path
import sys
import time
import uuid

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
from probe import call

SCENE = "Assets/North Pier.unity"
MARKER = ".mags-inspector-probe"
RECORD = ".mags-inspector-results"
PROBE = ("Assets/MagsInspectorProbeFields.cs", "Assets/Tests/MagsInspectorProbeTests.cs")
COMMANDS = "Packages/com.studio.agentbridge/Editor/Commands/"
BRIDGE = tuple(COMMANDS + name for name in (
    "EditorInspector.cs", "EditorInspectorEdit.cs", "EditorInspectorDrawers.cs",
    "EditorInspectorLayers.cs", "EditorInspectorNested.cs", "InspectorCatalog.cs", "EditorObjects.cs", "RunTestsCommand.cs",
))
ASSEMBLY = "Pier.Tests"
REQUEST = {"mode": "EditMode", "assemblies": [ASSEMBLY], "filter": "MagsInspectorProbeTests"}
COUNTS = dict(passed=31, failed=0, skipped=0, inconclusive=0)
# The bridge maps semicolon-separated groups to a single OR filter. Anchor
# both extra method names so future cases in the class cannot enter this run.
SCRIPT_FILTER = ";".join((
    r"^MagsInspectorProbeTests\.",
    r"^PreviewInspectorReadTests\.ScriptFilterUsesLiveTypesAndPreservesExactSlotsAcrossMissingAndHiddenTwins$",
    r"^PreviewInspectorReadTests\.InstalledSearchFindsClassAndAssemblyWithoutAcceptingAnAlternateAddIdentity$",
))
SCRIPT_FILES = ("Assets/PierWalk.cs", "Assets/Tests/Pier.Tests.asmdef", "Assets/Tests/PreviewInspectorReadTests.cs")
SCRIPT_BRIDGE = "Packages/com.studio.agentbridge/Editor/Core/Bridge.cs"


def need(ok, why):
    if not ok:
        raise RuntimeError(why)


def local(root, relative):
    path = root / relative
    need(path.is_relative_to(root) and not path.is_symlink() and path.resolve() == path, "Linked or nonlocal path")
    return path


def fresh(root, relative):
    path = local(root, relative)
    need(not path.exists(), "Use a fresh lab without an existing probe or prior dispatch")
    return path


def check_lab(root):
    need(root.is_absolute() and root.resolve(strict=True) == root and root.name == "Lab"
         and not local(root, ".git").exists(), "Expected a disposable Lab outside a Git repository")
    for name in (".mags-disposable", SCENE, "Assets/Lantern.prefab", "Assets/Editor/PierLab.cs",
                 "Assets/PierWalk.cs", "Assets/Tests/Pier.Tests.asmdef", "ProjectSettings/ProjectVersion.txt"):
        need(local(root, name).is_file(), "Missing North Pier lab input")
    need("public static class PierLab" in (root / "Assets/Editor/PierLab.cs").read_text()
         and json.loads((root / "Assets/Tests/Pier.Tests.asmdef").read_text())["name"] == ASSEMBLY
         and "m_EditorVersion: 6000.5.10f1" in (root / "ProjectSettings/ProjectVersion.txt").read_text().splitlines(),
         "Wrong North Pier fixture or Unity version")
    need(not list((root / "Assets").glob("MagsInspectorProbe_*.prefab*")), "Probe scratch assets remain")


def prepare(root):
    check_lab(root)
    need(not local(root, "Temp/UnityLockfile").exists(), "Close the disposable clone before installing")
    for relative in (*PROBE, *(p + ".meta" for p in PROBE), MARKER, RECORD):
        fresh(root, relative)
    inputs = {name: (HERE / Path(name).name).read_bytes() for name in PROBE}
    for name, data in inputs.items():
        with local(root, name).open("xb") as stream:
            stream.write(data)
    with local(root, MARKER).open("xb"):
        pass


def verify_inputs(root, *, scripts=False):
    check_lab(root)
    need(local(root, MARKER).read_bytes() == b"", "Missing or changed probe marker")
    files = {name: HERE / Path(name).name for name in PROBE}
    files.update({name: HERE.parents[2] / "crates/studio-templates/bundle" / name for name in BRIDGE})
    if scripts:
        files.update({name: HERE.parent / name.removeprefix("Assets/") for name in SCRIPT_FILES})
        files[SCRIPT_BRIDGE] = HERE.parents[2] / "crates/studio-templates/bundle" / SCRIPT_BRIDGE
    for name, source in files.items():
        installed = local(root, name)
        need(installed.is_file() and installed.read_bytes() == source.read_bytes(),
             "Use the matching probe and embedded bridge")
    digest = hashlib.sha256()
    for path in sorted((root / "Assets").rglob("*")):
        name = path.relative_to(root).as_posix()
        if local(root, name).is_dir():
            continue
        need(path.is_file(), "Unexpected entry in Assets")
        digest.update(name.encode("utf-8") + b"\0")
        h = hashlib.sha256()
        with path.open("rb") as stream:
            for part in iter(lambda: stream.read(1024 * 1024), b""):
                h.update(part)
        digest.update(h.digest())
    return digest.hexdigest()


def session(root, pid):
    for entry in ("inbox", "outbox", "jobs"):
        local(root, "Library/AgentBridge/" + entry)

    def send(command, args, until=None):
        # The first heartbeat after an acknowledged run can still name that
        # job. Only observe the heartbeat while it clears. Never resend.
        deadline = until if until is not None else time.monotonic() + 8
        while True:
            heartbeat = json.loads(local(root, "Library/AgentBridge/heartbeat.json").read_text())
            need(heartbeat["pid"] == pid and heartbeat["protocol"] == 1
                 and heartbeat["isPlaying"] is False and Path(heartbeat["projectPath"]).resolve() == root
                 and -1000 <= time.time_ns() // 1_000_000 - heartbeat["utcMs"] < 5000,
                 "Wrong, stale or playing Unity Editor")
            if not any(heartbeat.get(key) for key in ("isCompiling", "isUpdating", "busyJobId")):
                break
            need(command == "ping" and time.monotonic() < deadline, "Unity is busy")
            time.sleep(.1)
        timeout = 160 if until is None else int(until - time.monotonic())
        need(timeout >= 1, "Inspector readback did not settle in time")
        return call(root, command, args, timeout=timeout)

    def snapshot(expected=None, until=None):
        ping = send("ping", {}, until)
        need(ping["pid"] == pid and Path(ping["projectPath"]).resolve() == root
             and ping["unityVersion"] == "6000.5.10f1" and ping["epoch"] and not ping["isPlaying"]
             and {"editor_objects", "run_tests"} <= set(ping["commands"]), "Unexpected Unity session")
        if expected is not None:
            need(ping["epoch"] == expected["epoch"], "Editor changed after Inspector tests")
        state = send("editor_objects", {"action": "snapshot", "editorEpoch": ping["epoch"]}, until)
        need(state["epoch"] == ping["epoch"] and type(state["dirty"]) is bool and state["playing"] is False
             and state["activeScene"] == SCENE and state["componentInspector"] == 1
             and state["limited"] is False and "selection" in state
             and sum(r["name"] == "Pier Lantern" for r in state["rows"]) == 2,
             "Open a clean North Pier scene in the attached Editor")
        if expected is None:
            need(state["dirty"] is False, "Open a clean North Pier scene in the attached Editor")
        else:
            need(all(expected.get(k) == state.get(k) for k in ("epoch", "rows", "selection", "selectionGroup")),
                 "Editor, selection or hierarchy changed")
        return state

    return send, snapshot


def write(path, row):
    with path.open("x") as stream:
        json.dump(row, stream, sort_keys=True, indent=2)


def run(root, pid, *, scripts=False):
    need(type(pid) is int and pid > 0, "Explicit Editor PID required")
    directory = fresh(root, RECORD)
    before = verify_inputs(root, scripts=scripts)
    send, snapshot = session(root, pid)
    initial = snapshot()
    request = REQUEST.copy()
    counts = COUNTS
    if scripts:
        request.update(filter=SCRIPT_FILTER, editorEpoch=initial["epoch"])
        counts = dict(COUNTS, passed=COUNTS["passed"] + 2)
    directory.mkdir()
    ticket = uuid.uuid4().hex
    write(directory / "issued.json", dict(ticket=ticket, pid=pid, request=request, assetsSha256=before))
    tests = send("run_tests", request)
    # Never copy Unity failure stacks, machine paths or arbitrary messages.
    receipt = dict(ticket=ticket, mode="EditMode" if tests.get("mode") == "EditMode" else "unexpected",
                   **{k: tests[k] if type(tests.get(k)) is int else None for k in counts})
    write(directory / "tests.json", receipt)
    need(tests.get("mode") == "EditMode" and all(type(tests.get(k)) is int and tests[k] == v
         for k, v in counts.items()) and tests.get("failures") == [],
         f"Expected exactly {counts['passed']} clean Inspector cases")
    # The runner acknowledges before Unity finishes restoring the scene.
    # Only a dirty bit on the identical scene/selection can settle. Never
    # retry a failed read, identity mismatch, missing receipt or test command.
    deadline = time.monotonic() + 10
    for attempt, pause in enumerate((.75, .25, .5, 1.), start=1):
        time.sleep(pause)
        final = snapshot(initial, deadline)
        if final["dirty"] is False:
            break
    else:
        raise RuntimeError("North Pier remained dirty after Inspector tests")
    need(verify_inputs(root, scripts=scripts) == before, "Scene, prefab, probe, bridge or other lab assets changed")
    result = dict(receipt, finalSnapshotAttempts=attempt, assetsSha256=before, assetsUnchanged=True, selectionUnchanged=True,
                  hierarchyUnchanged=True, scope="attached Unity EditMode")
    write(directory / "result.json", result)
    return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    actions = parser.add_subparsers(dest="action", required=True)
    for name in ("prepare", "run"):
        action = actions.add_parser(name)
        action.add_argument("lab", type=Path)
        if name == "run":
            action.add_argument("--pid", type=int, required=True)
            action.add_argument("--scripts", action="store_true", help="Include the two script navigation tests")
    args = parser.parse_args()
    if args.action == "prepare":
        prepare(args.lab.absolute())
        print("Inspector probe installed. No Editor launch or test dispatch.")
    else:
        print(json.dumps(run(args.lab.absolute(), args.pid, scripts=args.scripts), sort_keys=True))
