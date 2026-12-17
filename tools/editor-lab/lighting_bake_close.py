"""One graceful, scoped exit after the exact disposable lighting review. No OS quit or process signals.
Use --reconcile to verify an earlier timeout without submitting another request.
"""
import argparse
import json
import os
from pathlib import Path
import subprocess
import sys
import time

if __name__ == "__main__" and "--reconcile" in sys.argv:
    sys.dont_write_bytecode = True

import lighting_bake_scene as study

from lighting_bake import need


def gone(pid):
    result = subprocess.run(["/bin/ps", "-p", str(pid), "-o", "stat="], timeout=3, capture_output=True, text=True)
    return ((result.returncode == 1 and not result.stdout.strip())
            or (result.returncode == 0 and result.stdout.strip().startswith("Z")))


def released(root):
    folder = root / "Temp"
    return not os.path.lexists(folder) or (
        folder.is_dir() and folder.resolve(strict=True) == folder and not os.path.lexists(folder / "UnityLockfile"))


def unchanged(root, pid):
    """Require the same active owner, serialized files, selection and revision as the six reviews."""
    lease = study.identity(root, pid)
    proof = study.read(root, study.VERIFIED)
    files = study.assets(root)
    ready = study.read(root, study.READY)
    study.witness(ready, pid, lease["nonce"], files)
    study.witness(study.read(root, study.FINAL), pid, lease["nonce"], files, ready)
    need(study.checked(root, study.STOP, 32).read_text() == lease["nonce"]
         and proof["pid"] == pid and proof["nonce"] == lease["nonce"]
         and proof["scene"] == ready["sceneHash"] and study.valid_hex(proof["epoch"])
         and study.valid_hex(proof["scope"]) and type(proof["revision"]) is int, "Wrong original review")
    epoch = proof["epoch"]
    need(study.call(root, study.STATUS, dict(editorEpoch=epoch), timeout=8)["running"] is False,
         "Bake in progress")
    need(study.identity(root, pid) == lease, "Owner changed before snapshot")
    state = study.scene_state(study.call(root, "editor_objects", dict(action="snapshot", editorEpoch=epoch),
                                         timeout=10), epoch)
    need(study.revision(epoch, state, ready, files) == proof and study.assets(root) == files
         and study.identity(root, pid) == lease, "Stale review revision, source, selection or Editor")
    return lease, proof, ready, files


def optional_native(root, proof, ready, files):
    markers = (study.NATIVE, study.NATIVE_READ, study.NATIVE_FINAL, study.NATIVE_PROOF)
    if not any(os.path.lexists(root / p) for p in markers):
        return False
    need(all(os.path.lexists(root / p) for p in markers), "Unfinished native review")
    lease = study.read(root, study.NATIVE)
    observed = study.read(root, study.NATIVE_PROOF)
    need(lease["owner"] == proof and study.valid_hex(lease["token"])
         and study.checked(root, study.NATIVE_READ, 32).read_text() == ready["nonce"]
         and observed["owner"] == proof and observed["token"] == lease["token"]
         and type(observed["desktopPid"]) is int and observed["desktopPid"] > 0
         and observed["desktopExited"] is True and observed["writes"] == 0 and observed["reviewReads"] == 2,
         "Unconfirmed native ownership or incomplete shutdown")
    study.witness(study.read(root, study.NATIVE_FINAL), ready["pid"], ready["nonce"], files, ready)
    return True


def intent(ready):
    return f'{ready["nonce"]}:{ready["pid"]}:{ready["sceneHash"]}'


def reconcile(root, pid):
    lease = study.launch(root, pid, active=False)
    ready = study.read(root, study.READY)
    proof = study.read(root, study.VERIFIED)
    files = study.assets(root)
    study.witness(ready, pid, lease["nonce"], files)
    study.witness(study.read(root, study.FINAL), pid, lease["nonce"], files, ready)
    closing = study.read(root, study.CLOSING)
    study.witness(closing, pid, lease["nonce"], files, ready)
    need(study.checked(root, study.STOP, 32).read_text() == lease["nonce"]
         and proof["pid"] == pid and proof["nonce"] == lease["nonce"] and proof["scene"] == ready["sceneHash"]
         and study.checked(root, study.CLOSE, 128).read_text() == intent(ready)
         and not os.path.lexists(root / (study.CLOSE + ".tmp")), "Wrong exit request or launch")
    native = optional_native(root, proof, ready, files)
    need(released(root) and gone(pid), "Exit or lock release unconfirmed. Do not resubmit.")
    return dict(pid=pid, scene=ready["scene"], sceneSha256=ready["sceneHash"], exited=True,
                lockReleased=True, nativeVerified=native, sceneClean=True, closingObservations=closing["observations"])


def close(root, pid):
    need(__debug__, "Run with normal Python checks")
    need(not any(os.path.lexists(root / name) for name in (study.CLOSE, study.CLOSE + ".tmp", study.CLOSING)),
         "A close was already requested. Inspect the existing result with --reconcile.")
    _, proof, ready, files = unchanged(root, pid)
    optional_native(root, proof, ready, files)
    for folder in ("inbox", "jobs"):
        path = root / "Library/AgentBridge" / folder
        need(path.resolve(strict=True) == path and path.is_dir() and not any(path.iterdir()), "Pending Editor work")
    study.publish(root, study.CLOSE, intent(ready))
    end = time.monotonic() + 70
    while time.monotonic() < end:
        if (root / study.CLOSING).is_file() and released(root) and gone(pid):
            return reconcile(root, pid)
        time.sleep(.25)
    raise RuntimeError("Exit unconfirmed. Preserve the session and use --reconcile without a second request.")


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("root", type=Path)
    cli.add_argument("--pid", type=int, required=True)
    cli.add_argument("--reconcile", action="store_true", help="Check the existing exit only")
    args = cli.parse_args()
    print(json.dumps((reconcile if args.reconcile else close)(args.root.absolute(), args.pid)))
