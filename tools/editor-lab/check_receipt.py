"""Check offline GPUI Review inputs against the actual committed import."""
import hashlib
import json
from pathlib import Path
import re
import subprocess
import sys


def require(ok, message):
    if not ok:
        raise ValueError(message)


def read_steps(trace):
    steps = ("open", "receipt", "included", "back", "pending", "return", "finish")
    def group(prefix):
        rows = re.findall(r'^MAGS_' + prefix + r' before=(\w+) (.+)$', trace, re.M)
        require(tuple(k for k, _ in rows) == steps, f"Incomplete or duplicate {prefix} inputs")
        return dict(rows)

    receipts = group('RECEIPT')
    outputs = group('OUTPUT')
    require(all("offline=true" in step for step in receipts.values()), "Live backend in offline lab")
    require("pending=true" in receipts['receipt'], "Pending model did not open first")
    require("receipts=1 selected=2 matches=true pending=false" in receipts['pending'],
            "Receipt did not select the verified primary")
    for step in ("included", "pending"):
        require('selected=Some("Beacon.png") ready=true' in outputs[step], "Wrong image")
    require('selected=Some("Beacon_reference.png") ready=true' in outputs['back']
            and "selected=2 matches=false pending=false" in receipts['back'],
            "Missing imported companion or wrong receipt")
    require("pending=true" in receipts['return'] and 'selected=Some("Lantern.glb") ready=true'
            in outputs['return'], "Could not return to queued model")
    require("tab=Home" in outputs['finish'], "Scene did not reopen")


def check(lab):
    read_steps((lab / "input.log").read_text())
    require((lab / "before").read_bytes() == (lab / "after").read_bytes(), "Preview changed files")
    root = lab / "Project"
    require((root / ".mags-disposable").is_file() and not (root / "ProjectSettings").exists(),
            "Expected an isolated sample")
    row, receipt = json.loads((root / ".mags-receipt.json").read_text())
    def git(*args):
        return subprocess.check_output(["git", *args], cwd=root).strip()

    require(row["id"] == receipt["id"] == 2 and receipt["files"] == 2 and receipt["replaced"] == 1,
            "Unexpected receipt set")
    require(git("rev-parse", "HEAD").decode() == receipt["commit"]
            and git("rev-parse", "HEAD^").decode() == receipt["parent"], "Wrong Git commit")
    require(git("branch", "--show-current").decode() == receipt["branch"], "Wrong branch")
    require(not git("status", "--porcelain"), "Preview changed checkout")
    image = subprocess.check_output(["git", "show", "HEAD:" + receipt["destination"]], cwd=root)
    require(hashlib.sha256(image).hexdigest() == row["sha256"] == receipt["sha256"],
            "Receipt does not match the committed image")


if __name__ == "__main__":
    check(Path(sys.argv[1]))
    print("Offline GPUI switched model → saved import → included file → receipt → pending model → Scene. Git and SHA-256 match.")
