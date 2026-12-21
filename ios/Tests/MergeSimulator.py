"""Run the isolated SwiftUI merge simulator. No real workspace or accounts.

Build the checked-in MAGSCompanion scheme for a generic arm64 iOS Simulator
with Debug, CODE_SIGNING_ALLOWED=NO, and these two build overrides.
    SWIFT_ACTIVE_COMPILATION_CONDITIONS="DEBUG MAGS_MERGE_FIXTURE"
    PRODUCT_BUNDLE_IDENTIFIER=studio.mags.companion.mergefixture

Pass --app <path to MAGSCompanion.app> and a new --out directory. This
exercises the actual screen handlers, not human taps or the live relay.
"""

import argparse
import hashlib
import json
import pathlib
import plistlib
import re
import shutil
import subprocess
import tempfile
import time
import uuid

Path = pathlib.Path
BUNDLE = "studio.mags.companion.mergefixture"
# Stage, action enabled, on hold, reason, GET count, simulated Apply count.
STAGES = (
    ("ready", True, False, "", 1, 0),
    ("changed", False, False, "integrationHead", 1, 0),
    ("lfs", False, False, "lfsHash", 3, 0),
    ("review", True, False, "", 4, 0),
    ("lost", False, True, "", 4, 1),
    ("away", False, True, "", 4, 1),
    ("held", False, True, "wrongOperation", 5, 1),
    ("rejected", True, False, "exactStale", 5, 1),
)


def require(condition, reason):
    if not condition:
        raise RuntimeError(reason)


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def verify(stage, row, ticket):
    name, enabled, held, reason, reads, posts = stage
    actual = row.get("ticketHash")
    if ticket is None and posts:
        require(isinstance(actual, str) and re.fullmatch("[a-f0-9]{64}", actual), "Missing Apply identity")
        ticket = actual
    expected = dict(stage=name, enabled=enabled, held=held, reason=reason,
                    reads=reads, posts=posts, ticketHash=ticket or "")
    require(row == expected and row["enabled"] is enabled and row["held"] is held
            and type(row["reads"]) is int and type(row["posts"]) is int, "Unexpected evidence at " + name)
    return ticket


def wait(path, seconds):
    deadline = time.monotonic() + seconds
    while not path.exists() and time.monotonic() < deadline:
        time.sleep(0.15)
    require(not path.is_symlink() and path.is_file() and path.stat().st_size <= 2048,
            "No bounded receipt for " + path.name)
    return path.read_bytes()


def run(app, out, root, runtime, model):
    def sim(*args, timeout=60):
        return subprocess.check_output(["/usr/bin/xcrun", "simctl", "--set", root, *args],
                                       timeout=timeout, text=True).strip()

    def devices():
        return [row for group in json.loads(sim("list", "devices", "-j"))["devices"].values() for row in group]

    require(not devices(), "Simulator set must be private and empty")
    label = "MAGS-Merge-" + uuid.uuid4().hex[:12]
    device = sim("create", label, model, runtime)
    require(str(uuid.UUID(device)).upper() == device, "Invalid private device identifier")

    def status():
        rows = devices()
        require(len(rows) == 1 and rows[0]["name"] == label and rows[0]["udid"] == device
                and Path(rows[0]["dataPath"]).resolve() == root / device / "data", "Unexpected simulator owner")
        return rows[0]["state"]

    try:
        require(status() == "Shutdown", "Device already active")
        sim("bootstatus", device, "-b", timeout=240)
        require(status() == "Booted", "Could not boot new simulator")
        sim("install", device, app, timeout=120)
        data = Path(sim("get_app_container", device, BUNDLE, "data")).resolve()
        require(data.is_relative_to(root / device / "data"), "Unexpected app container")
        docs = data / "Documents"
        require(not docs.is_symlink() and (not docs.exists() or not any(docs.iterdir()))
                and not (data / "Library/Preferences" / (BUNDLE + ".plist")).exists(), "Non-empty fixture container")
        # Diagnostics are scoped to this synthetic app and only its Swift
        # source location is reported if an invariant stops the replay.
        diagnostics = data / "tmp" / "fixture.stderr"
        result = sim("launch", "--stderr=" + str(diagnostics), device, BUNDLE, "--verify-merge")
        require(re.fullmatch(re.escape(BUNDLE) + r": [1-9][0-9]*", result), "Failed to start the offline fixture")
        ticket = None
        receipts = []
        for stage in STAGES:
            name = stage[0]
            try:
                row = json.loads(wait(docs / (name + ".json"), 75 if name == "ready" else 40))
            except RuntimeError:
                if diagnostics.is_file() and not diagnostics.is_symlink():
                    with diagnostics.open("rb") as stream:
                        locations = re.findall(rb"(?:WorkflowBoard|MergeSimulator|Studio)\.swift:[0-9]+", stream.read(65536))
                    if locations:
                        print("Fixture stopped in", locations[-1].decode("ascii"))
                raise
            ticket = verify(stage, row, ticket)
            path = out / (name + ".png")
            require(not path.exists(), "Duplicate frame")
            sim("io", device, "screenshot", "--type=png", path)
            require(path.read_bytes().startswith(b"\x89PNG\r\n\x1a\n"), "Invalid simulator frame")
            row["frameSha256"] = digest(path)
            receipts.append(row)
            print("Verified", name, flush=True)
            with (docs / (name + ".ack")).open("xb") as ack:
                ack.write(name.encode("ascii"))
        require(wait(docs / "finished", 15) == b"complete", "Failed to finish fixture")
        return receipts
    finally:
        if status() != "Shutdown":
            sim("shutdown", device, timeout=120)
        require(status() == "Shutdown", "Unexpected shutdown state")
        sim("delete", device)
        require(not devices(), "Disposable simulator remained in its private set")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--app", required=True, type=Path)
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--runtime", default="com.apple.CoreSimulator.SimRuntime.iOS-26-5")
    parser.add_argument("--model", default="com.apple.CoreSimulator.SimDeviceType.iPhone-17-Pro")
    args = parser.parse_args()
    app = args.app.resolve(strict=True)
    info = plistlib.loads((app / "Info.plist").read_bytes())
    image = app / "MAGSCompanion.debug.dylib"
    require(app.name == "MAGSCompanion.app" and info["CFBundleIdentifier"] == BUNDLE
            and info["CFBundleSupportedPlatforms"] == ["iPhoneSimulator"]
            and not (app / "_CodeSignature").exists() and not (app / "embedded.mobileprovision").exists()
            and image.is_file() and not image.is_symlink(), "Expected unsigned fixture Simulator build")
    symbols = subprocess.check_output(["/usr/bin/xcrun", "nm", "-arch", "arm64", image])
    # Swift compresses repeated words in mangled symbols.
    symbols = subprocess.check_output(["/usr/bin/xcrun", "swift-demangle", "--compact"], input=symbols)
    require(all(k in symbols for k in [b".MergeSimulatorApp.body.getter", b".exerciseRepair()",
                                      b".exerciseMerge()", b".DecisionIdentity.reserveRepair("]),
            "Missing compile-time fixture or production handler")
    require(re.fullmatch(r"com\.apple\.CoreSimulator\.SimRuntime\.iOS-[0-9-]+", args.runtime)
            and re.fullmatch(r"com\.apple\.CoreSimulator\.SimDeviceType\.iPhone-[a-zA-Z0-9-]+", args.model),
            "Use an installed iPhone simulator runtime and device type")
    out = args.out.absolute()
    out.mkdir(mode=0o700)
    root = Path(tempfile.mkdtemp(dir="/private/tmp", prefix="mags-merge-sim-")).resolve()
    try:
        receipts = run(app, out, root, args.runtime, args.model)
    finally:
        # Do not remove an active device if the identity or shutdown checks failed.
        if not any(p.is_dir() for p in root.iterdir()):
            shutil.rmtree(root)
    evidence = dict(mode="Unpaired offline handler replay", appSha256=digest(image), model=args.model,
                    runtime=args.runtime, stages=receipts, privateDeviceRemoved=True)
    (out / "verified.json").write_text(json.dumps(evidence, indent=2) + "\n")


if __name__ == "__main__":
    main()
