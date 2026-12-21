"""Add a transient renderer load to the marked Pier lab for a docked GPUI sweep."""

import argparse
from contextlib import contextmanager
import hashlib
import json
import os
from pathlib import Path
import subprocess
import threading
import time
import uuid

from check_motion import measure
from probe import call


def require(condition, description):
    if not condition:
        raise RuntimeError(description)


# Render-only geometry behind the editing target. Deliberately excluded from the
# hierarchy and serialization. No scripts, asset creation, colliders or Undo.
GUARD = """
var scene = SceneManager.GetActiveScene();
var project = System.IO.Path.GetDirectoryName(Application.dataPath);
if (EditorApplication.isPlayingOrWillChangePlaymode || scene.path != "Assets/North Pier.unity"
    || SceneManager.sceneCount != 2
    || !System.IO.File.Exists(System.IO.Path.Combine(project, ".mags-disposable")))
    throw new InvalidOperationException("Requires Pier in Edit Mode");
string tagName = "MAGS lab load __OWNER__";
// HideAndDontSave objects can be outside all loaded scenes. Match the random
// owner first, then require the expected flags and structure before cleanup.
var root = Resources.FindObjectsOfTypeAll<GameObject>().SingleOrDefault(x => x.name == tagName);
"""
CREATE = (
    GUARD
    + """
if (root || scene.isDirty || SceneManager.GetSceneAt(1).isDirty || !Camera.main)
    throw new InvalidOperationException("Expected clean scenes and camera");
var board = GameObject.Find("Planks/Board");
var mesh = board.GetComponent<MeshFilter>().sharedMesh;
var wood = board.GetComponent<MeshRenderer>().sharedMaterial;
var iron = AssetDatabase.LoadAssetAtPath<Material>("Assets/Iron.mat");
var camera = Camera.main;
var forward = Vector3.ProjectOnPlane(camera.transform.forward, Vector3.up).normalized;
var right = Vector3.Cross(Vector3.up, forward);
var planes = GeometryUtility.CalculateFrustumPlanes(camera);
var start = Vector3.ProjectOnPlane(camera.transform.position, Vector3.up);
int inside = 0;
if (!mesh || !wood || !iron) throw new InvalidOperationException("Missing lab assets");
root = EditorUtility.CreateGameObjectWithHideFlags(tagName, HideFlags.HideAndDontSave);
try {
    for (int z = 0; z < 24; z++) {
        for (int x = 0; x < 32; x++) {
            var go = EditorUtility.CreateGameObjectWithHideFlags("Column", HideFlags.HideAndDontSave,
                typeof(MeshFilter), typeof(MeshRenderer));
            go.transform.SetParent(root.transform, false);
            go.GetComponent<MeshFilter>().sharedMesh = mesh;
            var renderer = go.GetComponent<MeshRenderer>();
            renderer.sharedMaterial = (x + z) % 3 == 0 ? iron : wood;
            float height = 1f + (x*7 + z*13) % 11 * .16f + z*.2f;
            go.transform.position = start + forward * (15f + z*.85f)
                + right * ((x - 15.5f)*.85f) + Vector3.up*(height*.5f-.67f);
            go.transform.rotation = Quaternion.LookRotation(forward);
            go.transform.localScale = new Vector3(.72f, height, .72f);
            if (GeometryUtility.TestPlanesAABB(planes, renderer.bounds)) inside++;
        }
    }
    return inside;
} catch {
    UnityEngine.Object.DestroyImmediate(root);
    throw;
}
"""
)
REMOVE = (
    GUARD
    + """
if (!root) return 0;
if (root.transform.parent != null || root.hideFlags != HideFlags.HideAndDontSave ||
    root.transform.childCount != 768 || root.GetComponentsInChildren<MeshRenderer>(true).Length != 768 ||
    root.GetComponentsInChildren<Transform>(true).Skip(1).Any(t => t.parent != root.transform || t.name != "Column") ||
    root.GetComponentsInChildren<Transform>(true).Any(t => t.gameObject.hideFlags != HideFlags.HideAndDontSave))
    throw new InvalidOperationException("Transient load ownership changed");
int count = root.transform.childCount;
UnityEngine.Object.DestroyImmediate(root);
return count;
"""
)


@contextmanager
def traced_desktop(desktop, env, trace, buffered):
    # Keep direct file capture as the comparable baseline. The buffered mode
    # drains the child immediately and writes the trace only after it stops.
    if not buffered:
        with trace.open("xb") as log:
            with subprocess.Popen([desktop], env=env, stdout=log, stderr=subprocess.STDOUT) as child:
                yield child
        return

    limit = 32 * 1024 * 1024
    data = bytearray()
    discarded = 0
    with subprocess.Popen([desktop], env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT) as child:
        def drain():
            nonlocal discarded
            for chunk in iter(lambda: child.stdout.read1(65536), b""):
                room = limit - len(data)
                data.extend(chunk[:room])
                discarded += max(0, len(chunk) - room)

        reader = threading.Thread(target=drain, name="scene-trace", daemon=True)
        reader.start()
        try:
            yield child
        finally:
            reader.join(timeout=6)
            require(not reader.is_alive(), "trace pipe did not close")
            with trace.open("xb") as log:
                log.write(data)
    require(discarded == 0, "buffered trace exceeded 32 MiB")


def run(project, desktop, evidence, duration, buffered=False):
    project = project.resolve(strict=True)
    desktop = desktop.resolve(strict=True)
    evidence = evidence.resolve()
    require(
        (project / ".mags-disposable").is_file() and project not in evidence.parents,
        "use a marked lab and an external evidence directory",
    )
    require(8400 <= duration <= 120000, "outside sweep bounds")
    evidence.mkdir(mode=0o700)
    identity = call(project, "ping", {})
    epoch = identity["epoch"]
    owner = uuid.uuid4().hex
    (evidence / "owner").write_text(owner)

    def state():
        current = call(project, "ping", {})
        require((current["pid"], current["epoch"]) == (identity["pid"], epoch), "Editor changed")
        s = call(project, "editor_objects", dict(action="snapshot", editorEpoch=epoch))
        require(
            s["activeScene"] == "Assets/North Pier.unity"
            and not s["dirty"]
            and not s["playing"]
            and len(s["rows"]) == 47
            and s["rows"][3]["name"] == "Pier Lantern",
            "fixture changed",
        )
        return s

    def evaluate(source):
        return call(project, "eval", dict(code=source.replace("__OWNER__", owner), editorEpoch=epoch))[
            "value"
        ]

    def still(name):
        result = call(project, "screenshot", dict(view="camera", width=1280, height=720))
        path = Path(result["path"]).resolve(strict=True)
        require(
            (project / "Library/AgentBridge") in path.parents and path.suffix == ".png",
            "unexpected shot path",
        )
        data = path.read_bytes()
        require(data.startswith(b"\x89PNG\r\n\x1a\n"), "invalid image")
        (evidence / (name + ".png")).write_bytes(data)
        return hashlib.sha256(data).hexdigest()

    before = state()
    initial = still("before")
    made = False
    try:
        inside = evaluate(CREATE)
        made = True
        time.sleep(0.5)
        require(
            inside > 0 and state()["rows"] == before["rows"], "no visible load or hierarchy changed"
        )
        loaded = still("loaded")
        require(loaded != initial, "unchanged camera image")
        print("Extra renderers in camera frustum", inside, flush=True)
        env = dict(
            os.environ,
            HOME=str(evidence),
            XDG_CONFIG_HOME=str(evidence / "preferences"),
            MAGS_EDITOR="1",
            MAGS_EDITOR_LAB=str(project),
            MAGS_TRACE_STREAM="1",
            MAGS_CHECK_INPUT="sweep",
            MAGS_SWEEP_HANDLES="1",
            MAGS_SWEEP_LIGHTING="1",
            MAGS_SWEEP_IMMEDIATE="1",
            MAGS_SWEEP_MS=str(duration),
        )
        for key in (
            "MAGS_EDITOR_START",
            "MAGS_DISABLE_STREAM",
            "MAGS_CHECK_MODULES",
            "MAGS_CHECK_DRAW",
        ):
            env.pop(key, None)
        trace = evidence / "input.log"
        peak = dict(desktop_kib=0, unity_kib=0)

        def rss(pid):
            result = subprocess.run(
                ["ps", "-o", "rss=", "-p", str(pid)], capture_output=True, text=True
            )
            return int(result.stdout.strip() or "0")

        with (evidence / "memory.jsonl").open("x") as samples:
            with traced_desktop(desktop, env, trace, buffered) as child:
                started = time.monotonic()
                try:
                    while child.poll() is None:
                        elapsed = time.monotonic() - started
                        row = dict(desktop_kib=rss(child.pid), unity_kib=rss(identity["pid"]))
                        for which, value in row.items():
                            peak[which] = max(value, peak[which])
                        print(
                            json.dumps(dict(elapsed_s=round(elapsed, 1), **row)),
                            file=samples,
                            flush=True,
                        )
                        require(
                            elapsed <= 8 * duration / 1000 + 110 and peak["desktop_kib"] <= 768 * 1024,
                            "desktop time or memory bound exceeded",
                        )
                        try:
                            child.wait(timeout=3)
                        except subprocess.TimeoutExpired:
                            pass
                    require(child.returncode == 0, "desktop exited unsuccessfully")
                finally:
                    if child.poll() is None:
                        child.terminate()
                        try:
                            child.wait(timeout=6)
                        except subprocess.TimeoutExpired:
                            child.kill()
        report = measure(trace.read_text())
        report.update(
            trace_capture="buffered pipe" if buffered else "direct file",
            extra_renderers=768,
            in_initial_frustum=inside,
            peak_kib=peak,
            active_seconds=round(sum(v["seconds"] for v in report["phases"].values()), 3),
        )
        (evidence / "report.json").write_text(json.dumps(report, indent=2))
    finally:
        current = call(project, "ping", {})
        require(
            (current["pid"], current["epoch"]) == (identity["pid"], epoch), "Editor changed during load"
        )
        count = evaluate(REMOVE)
        print("Transient renderers removed", count, flush=True)
        require(not made or count == 768, "load changed during test")
    after = state()
    final = still("after")
    receipt = dict(
        before=initial,
        loaded=loaded,
        after=final,
        removed=count,
        same_rows=before["rows"] == after["rows"],
        same_selection=before["rows"][3]["id"] == after["selection"]["id"],
    )
    (evidence / "cleanup.json").write_text(json.dumps(receipt, indent=2))
    require(
        receipt["same_rows"] and receipt["same_selection"] and final == initial,
        "fixture or still changed",
    )
    require(
        report["restored"]
        and report["lighting"]
        and report["handles"]
        and report["from_press"]
        and report["exact_pixels"],
        "incomplete docked run",
    )
    return report["pass"]


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("project", type=Path)
    parser.add_argument("desktop", type=Path)
    parser.add_argument("evidence", type=Path)
    parser.add_argument("--phase-ms", type=int, default=15200)
    parser.add_argument("--buffered-trace", action="store_true",
                        help="Drain trace into memory and write it after the motion run")
    args = parser.parse_args()
    passed = run(args.project, args.desktop, args.evidence, args.phase_ms, args.buffered_trace)
    raise SystemExit(0 if passed else 1)
