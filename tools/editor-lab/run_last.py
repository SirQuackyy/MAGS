"""Replay F5 in a disposable development desktop, stopping before player launch."""
import argparse
import hashlib
import json
import mmap
import os
from pathlib import Path
import subprocess
import sys

from review_inputs import need


# A warning must be produced by the real event pump. No warning and no observer
# means the input was suppressed, not that the requested player was accepted.
STEPS = (
    ("none", "no-build"), ("verified", None), ("held", None), ("composer", None),
    ("replaced", "replaced"), ("missing", "missing"), ("wrong-kind", "wrong-kind"),
    ("foreign", "foreign"), ("building", "no-build"), ("failed", "no-build"),
    ("restored", None),
)


def verify(text):
    events = iter(line for line in text.splitlines() if line.startswith(("MAGS_RUN_", "MAGS_RECEIPT ")))

    def expect(tag, expected):
        line = next(events, "")
        subtype, _, payload = line.partition(" ")
        need(subtype == "MAGS_RUN_" + tag, f"Expected {tag} at {step}, got {subtype!r}")
        need(json.dumps(json.loads(payload), sort_keys=True) == json.dumps(expected, sort_keys=True),
             f"Unexpected {tag} at {step}")

    for step, warning in STEPS:
        expect("INPUT", dict(step=step, pane=step != "composer",
                             composer=step == "composer", held=step == "held"))
        if step in ("verified", "restored"):
            expect("OBSERVER", dict(target="macos", owner=True, exact=True, empty=True,
                                    lastSelection="webgl"))
        expect("RESULT", dict(step=step, warnings=[warning] if warning else [],
                              hasOutput=step not in ("none", "building", "failed"),
                              recordCurrent=step not in ("none", "replaced")))
    need(next(events, "") == "MAGS_RUN_LAST_DONE" and not next(events, None),
         "Missing completion or extra dispatch")
    return {"binding": "K69", "inputs": len(STEPS), "observed": ["verified", "restored"],
            "scope": "GPUI F5 with a disposable Studio and synthetic build events. "
                     "No player, OS launch, Unity build or server."}


def checked_desktop(binary):
    # A release binary would ignore the driver. Never run it or a shell wrapper.
    need(binary.is_file() and os.access(binary, os.X_OK), "Expected an executable development desktop")
    with binary.open("rb") as file:
        need(file.read(4) in (b"\xcf\xfa\xed\xfe", b"\xca\xfe\xba\xbe", b"\xca\xfe\xba\xbf"),
             "Expected a macOS desktop binary")
        with mmap.mmap(file.fileno(), 0, access=mmap.ACCESS_READ) as data:
            for marker in (b"MAGS_RUN_OBSERVER", b"MAGS_RUN_LAST_BLOCKED", b".mags-run-last-fixture"):
                need(data.find(marker) >= 0, "Expected a development desktop with the guarded F5 driver")
            return hashlib.sha256(data).hexdigest()


def run(binary, out):
    need(sys.platform == "darwin", "This replay uses the macOS GPUI development desktop")
    binary = binary.resolve(strict=True)
    digest = checked_desktop(binary)
    out = out.resolve()
    out.mkdir(mode=0o700)
    lab = out / "Lab"
    prefs = lab / "Library/Preferences"
    prefs.mkdir(parents=True)
    (lab / "Assets").mkdir()
    (lab / ".mags-disposable").touch()
    (lab / ".mags-run-last-fixture").touch()
    env = dict(HOME=str(out), XDG_CONFIG_HOME=str(prefs), XDG_DATA_HOME=str(out / "data"),
               APPDATA=str(prefs), PATH="/usr/bin:/bin:/usr/sbin:/sbin", LANG="en_US.UTF-8",
               MAGS_EDITOR="1", MAGS_EDITOR_LAB=str(lab), MAGS_CHECK_DRAW="1",
               MAGS_DISABLE_STREAM="1", MAGS_CHECK_INPUT="run-last", GIT_CONFIG_NOSYSTEM="1",
               GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_COUNT="1", GIT_CONFIG_KEY_0="core.hooksPath",
               GIT_CONFIG_VALUE_0=os.devnull, GIT_ALLOW_PROTOCOL="", GIT_TERMINAL_PROMPT="0",
               GIT_AUTHOR_NAME="Input lab", GIT_AUTHOR_EMAIL="input@example.invalid",
               GIT_COMMITTER_NAME="Input lab", GIT_COMMITTER_EMAIL="input@example.invalid")
    log = out / "input.log"
    with log.open("x") as stream:
        subprocess.run([binary], cwd=out, env=env, check=True, stdout=stream,
                       stderr=subprocess.STDOUT, timeout=50)
    result = verify(log.read_text())
    need(not list(lab.glob("run-last-*")) and not list(lab.rglob("*.app")),
         "Fixture did not fully close")
    result["binarySha256"] = digest
    result["logSha256"] = hashlib.sha256(log.read_bytes()).hexdigest()
    (out / "verified.json").write_text(json.dumps(result, indent=2) + "\n")
    print(json.dumps(result))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", required=True, type=Path)
    parser.add_argument("--out", required=True, type=Path, help="New evidence directory")
    args = parser.parse_args()
    run(args.binary, args.out)
