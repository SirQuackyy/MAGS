"""Verify the GPUI inspection of a synthetic WebGL build, replacement and recovery."""
import argparse
import hashlib
import json
import mmap
import os
from pathlib import Path
import re
import struct
import subprocess
import sys
import threading

from build_settings import need

MARK = ".mags-build-log-lab"
PREFIX = "MAGS_LOG_REPLAY "
DONE = "MAGS_LOG_REPLAY_DONE"
GOOD = b"unloaded web fixture A"
OTHER = b"unloaded web fixture B"
PHASES = ("ready", "Matched", "Changed", "Matched")
PRIOR_BYTES = len(b"previous web fixture, never executed") + len(b"data")


def digest(data):
    return hashlib.sha256(data).hexdigest()


def manifest():
    name = b"index.html"
    return digest(struct.pack("<Q", len(name)) + name + struct.pack("<Q", len(GOOD)) + GOOD)


def validate(line, index, revision, footprint=False):
    if index == 4:
        need(line == DONE, "Missing completion receipt")
        return revision
    need(index < 4 and line.startswith(PREFIX), "Unexpected replay activity")
    def unique(pairs):
        need(len(pairs) == len(dict(pairs)), "Duplicate receipt fields")
        return dict(pairs)
    data = json.loads(line[len(PREFIX):], object_pairs_hook=unique)
    phase = PHASES[index]
    expected = dict(phase=phase, target="webgl", step=index,
                    observed=digest(OTHER if index == 2 else GOOD))
    if index:
        if index == 1:
            revision = data.get("head")
            need(isinstance(revision, str) and re.fullmatch("[a-f0-9]{40}", revision)
                 and revision != "0" * 40, "Missing fixture commit")
        expected.update(head=revision, status="Unity succeeded", duration=1350, warnings=2,
                        errors=0, files=1, bytes=len(GOOD), manifest=manifest(),
                        development=True, runner=False,
                        notice="Output bytes or file list changed after the build." if index == 2
                        else "Git head and output contents matched at this check. Signing is separate.")
        if footprint:
            if index == 2:
                expected.update(outputLabel="Output check", outputValue=expected["notice"], inView=True)
            else:
                expected.update(outputLabel="vs prior build", inView=True,
                                outputValue=f"{len(GOOD)-PRIOR_BYTES:+} B · -1 file · from {PRIOR_BYTES} B in 2 files · {revision}")
    need(json.dumps(data, sort_keys=True) == json.dumps(expected, sort_keys=True),
         f"Unexpected painted state for step {index}")
    return revision


def verify(log, footprint=False):
    lines = log.splitlines()
    need(len(lines) == 5, "Missing or repeated observations")
    revision = None
    for index, line in enumerate(lines):
        revision = validate(line, index, revision, footprint)
    report = dict(head=revision, clicks=3, painted=list(PHASES), manifest=manifest(),
                scope="GPUI read-only checks against a synthetic historical receipt, "
                      "local Git and SQLite. No Unity build, player, signing, runner or publish.")
    if footprint:
        report.update(previousRecordedBytes=PRIOR_BYTES, bytesChanged=len(GOOD)-PRIOR_BYTES,
                      filesChanged=-1, visibleOnExactMatch=True, replacedByWarningOnDrift=True)
    return report


def prepare(out):
    out.mkdir(mode=0o700)
    root = out / "Lab"
    prefs = root / "Library/Preferences"
    prefs.mkdir(parents=True)
    (root / "Assets").mkdir()
    for name in (".mags-disposable", MARK):
        (root / name).touch(exist_ok=False)
    return dict(HOME=str(out), XDG_CONFIG_HOME=str(prefs), XDG_DATA_HOME=str(out / "data"),
                APPDATA=str(prefs), PATH="/usr/bin:/bin:/usr/sbin:/sbin", LANG="en_US.UTF-8",
                MAGS_EDITOR="1", MAGS_EDITOR_LAB=str(root), MAGS_CHECK_DRAW="1",
                MAGS_DISABLE_STREAM="1", MAGS_CHECK_INPUT="build-log",
                GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull, GIT_ALLOW_PROTOCOL="",
                GIT_TERMINAL_PROMPT="0", GIT_CONFIG_COUNT="1", GIT_CONFIG_KEY_0="core.hooksPath",
                GIT_CONFIG_VALUE_0=os.devnull, GIT_AUTHOR_NAME="Receipt lab",
                GIT_AUTHOR_EMAIL="fixture@example.invalid", GIT_COMMITTER_NAME="Receipt lab",
                GIT_COMMITTER_EMAIL="fixture@example.invalid")


def closed(root):
    need({p.name for p in root.iterdir()} == {"Library", "Assets", ".mags-disposable", MARK}
         and not any((root / "Assets").iterdir())
         and not any(p.is_symlink() for p in root.iterdir())
         and all((root / name).read_bytes() == b"" for name in (".mags-disposable", MARK)),
         "Fixture not closed or unexpected project outputs")


def capture(helper, child, env, out, label):
    dst = out / f"{label}.png"
    need(child.poll() is None and not dst.exists() and not dst.is_symlink(), "Invalid capture target")
    subprocess.run([helper, str(child.pid), dst], env={key: env[key] for key in ("HOME", "PATH", "LANG")},
                   cwd=out, timeout=8, check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    need(not dst.is_symlink() and dst.is_file(), "Missing frame")
    data = dst.read_bytes()
    need(data.startswith(b"\x89PNG\r\n\x1a\n") and data[12:16] == b"IHDR"
         and min(struct.unpack(">II", data[16:24])) >= 100, "Invalid frame")
    return digest(data)


def acknowledge(root, step, line):
    need(step in (1, 2) and line.endswith("\n") and line.startswith(PREFIX), "Invalid capture step")
    folder = root / "Library"
    need(folder.resolve(strict=True) == folder, "Linked acknowledgement directory")
    dst = folder / f"receipt-{step}.ack"
    tmp = dst.with_suffix(".tmp")
    with tmp.open("xb") as stream:
        stream.write(digest(line[:-1].encode()).encode("ascii"))
    os.link(tmp, dst)  # atomic and refuses an existing acknowledgement
    tmp.unlink()


def desktop(binary, footprint=False):
    need(binary.is_file() and os.access(binary, os.X_OK), "Expected executable desktop")
    with binary.open("rb") as f:
        need(f.read(4) in (b"\xcf\xfa\xed\xfe", b"\xca\xfe\xba\xbe", b"\xca\xfe\xba\xbf"),
             "Expected macOS desktop")
        with mmap.mmap(f.fileno(), 0, access=mmap.ACCESS_READ) as data:
            for marker in (MARK, DONE, "MAGS_LOG_REPLAY_FAILED"):
                need(data.find(marker.encode()) >= 0, "Expected a guarded Build Log development desktop")
            if footprint:
                need(data.find(b"MAGS_RECEIPT_FOOTPRINT") >= 0, "Expected Build Profiles footprint replay")
            return digest(data)


def run(binary, out, helper, footprint=False):
    need(sys.platform == "darwin", "This replay uses the macOS development desktop")
    binary = binary.resolve(strict=True)
    binary_hash = desktop(binary, footprint)
    if helper:
        helper = helper.resolve(strict=True)
        need(helper.is_file() and os.access(helper, os.X_OK), "Expected a PID capture helper")
    need(not out.is_symlink(), "Refusing a linked output directory")
    out = out.resolve()
    env = prepare(out)
    if footprint:
        env["MAGS_RECEIPT_FOOTPRINT"] = "1"
    if helper:
        env["MAGS_RECEIPT_CAPTURE"] = "1"
    log = out / "input.log"
    count, revision, frames = 0, None, {}
    with log.open("x") as stream, subprocess.Popen(
            [binary], cwd=out, env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
            text=True, errors="replace") as child:
        timer = threading.Timer(70, child.kill)
        timer.start()
        try:
            for line in child.stdout:
                if line.startswith("MAGS_LOG_REPLAY"):
                    revision = validate(line.rstrip("\n"), count, revision, footprint)
                    stream.write(line)
                    stream.flush()
                    if helper and count in (1, 2):
                        label = "matched" if count == 1 else "replaced"
                        frames[label] = capture(helper, child, env, out, label)
                        acknowledge(out / "Lab", count, line)
                    count += 1
                elif line.startswith(("MAGS_RECEIPT", "MAGS_BUILD_KEY_DISPATCH", "MAGS_RUN_OBSERVER")):
                    raise ValueError("Unexpected operation while checking a receipt")
            need(child.wait() == 0, "Desktop failed")
        finally:
            timer.cancel()
            if child.poll() is None:
                child.kill()
    if helper:
        need(len(frames) == 2 and len(set(frames.values())) == 2, "Missing or repeated frame")
    result = verify(log.read_text(), footprint)
    closed(out / "Lab")
    result.update(captures=frames, binarySha256=binary_hash, logSha256=digest(log.read_bytes()))
    with (out / "verified.json").open("x") as f:
        json.dump(result, f, indent=2)
    print(json.dumps(result))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True, help="Fresh evidence folder")
    parser.add_argument("--capture-helper", type=Path, help="Optional PID + PNG helper")
    parser.add_argument("--footprint", action="store_true", help="Check the in-view size delta and replaced-output warning")
    args = parser.parse_args()
    run(args.binary, args.out, args.capture_helper, args.footprint)
