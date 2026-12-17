"""Exercise saved and draft Android Build Profiles in a fresh, offline GPUI lab."""
import argparse
import hashlib
import json
import mmap
import os
from pathlib import Path
import struct
import subprocess
import sys
import threading

MARKER = ".mags-build-settings-lab"
PROFILE = b"[build.android]\napp_bundle = true\n"
PREFIX = "MAGS_BUILD_SETTINGS "
DONE = "MAGS_BUILD_SETTINGS_DONE"
STEPS = ["read-build-settings", "settings-draft", "build-summary", "build-signing",
         "settings-draft", "read-build-settings", "settings-draft", "finish"]


def need(ok, why):
    if not ok:
        raise ValueError(why)


def expected(index):
    checked = index != 0
    draft = index in (2, 3, 4, 7)
    different = checked and not draft
    return dict(before=STEPS[index], target="android", checked=checked,
                detail="Summary" if index in (0, 3) else "Signing",
                draftBundle=draft, bundle=checked, output="aab" if checked else "apk",
                changed=different, warning="Signing" if different else None,
                fresh=index in (1, 6), pending=False, remote=False, keystore=False,
                alias=False, studio=False, connected=False)


def validate(line, index):
    if index == len(STEPS):
        need(line == DONE, "Expected exactly one completion receipt")
        return
    need(index < len(STEPS) and line.startswith(PREFIX), "Interrupted or extra activity")
    item = json.loads(line[len(PREFIX):])
    # Strict JSON comparison rejects numeric stand-ins for booleans.
    need(json.dumps(item, sort_keys=True) == json.dumps(expected(index), sort_keys=True),
         f"Unexpected card state before step {index}")


def verify(text):
    lines = text.splitlines()
    need(len(lines) == len(STEPS) + 1, "Incomplete or repeated receipt")
    for i, line in enumerate(lines):
        validate(line, i)
    return dict(states=len(STEPS), clicks=len(STEPS) - 1, savedReads=2,
                scope="GPUI Build Profiles and local TOML. Simulated draft toggle. "
                      "No Studio, signing, runner, Unity, build, install or publish.")


def prepare(out):
    out.mkdir(mode=0o700)
    root = out / "Lab"
    prefs = root / "Library/Preferences"
    prefs.mkdir(parents=True)
    (root / "Assets").mkdir()
    for name in (".mags-disposable", MARKER):
        (root / name).touch(exist_ok=False)
    config = root / ".gamedev-agent/project.toml"
    config.parent.mkdir()
    with config.open("xb") as f:
        f.write(PROFILE)
    env = dict(HOME=str(out), XDG_CONFIG_HOME=str(prefs), XDG_DATA_HOME=str(out / "data"),
               APPDATA=str(prefs), PATH="/usr/bin:/bin:/usr/sbin:/sbin", LANG="en_US.UTF-8",
               MAGS_EDITOR="1", MAGS_EDITOR_LAB=str(root), MAGS_CHECK_DRAW="1",
               MAGS_DISABLE_STREAM="1", MAGS_CHECK_INPUT="build-settings",
               GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull,
               GIT_ALLOW_PROTOCOL="", GIT_TERMINAL_PROMPT="0")
    return env, snapshot(root)


def snapshot(root):
    root = Path(root)
    need(root.resolve(strict=True) == root, "Expected the original Lab folder")
    allowed = {"Assets", "Library", ".mags-disposable", MARKER, ".gamedev-agent"}
    need({p.name for p in root.iterdir()} == allowed, "Unexpected lab files")
    need(all(not p.is_symlink() for p in root.iterdir()), "Linked lab path")
    need(not any((root / "Assets").iterdir()), "Assets changed")
    config = root / ".gamedev-agent/project.toml"
    need(list(config.parent.iterdir()) == [config], "Unexpected project settings")
    records = []
    for item, content in [(config, PROFILE), (root / MARKER, b""), (root / ".mags-disposable", b"")]:
        need(item.is_file() and not item.is_symlink() and item.read_bytes() == content,
             "Changed input or lab marker")
        st = item.stat()
        records.append((st.st_dev, st.st_ino, st.st_mtime_ns, st.st_ctime_ns, st.st_size))
    return records


def desktop(path):
    need(path.is_file() and os.access(path, os.X_OK), "Expected an executable development desktop")
    with path.open("rb") as f:
        need(f.read(4) in (b"\xcf\xfa\xed\xfe", b"\xca\xfe\xba\xbe", b"\xca\xfe\xba\xbf"),
             "Expected a macOS desktop")
        with mmap.mmap(f.fileno(), 0, access=mmap.ACCESS_READ) as data:
            for marker in (DONE, MARKER, "MAGS_BUILD_SETTINGS_FAILED"):
                need(data.find(marker.encode()) >= 0, "Missing guarded Build Profiles replay")
            return hashlib.sha256(data).hexdigest()


def capture(helper, child, out, env):
    dst = out / "draft.png"
    need(child.poll() is None and not dst.exists() and not dst.is_symlink(), "Stale capture target")
    subprocess.run([helper, str(child.pid), dst], env={k: env[k] for k in ("PATH", "HOME", "LANG")},
                   cwd=out, timeout=1.55, check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    need(not dst.is_symlink() and dst.is_file(), "Missing capture")
    with dst.open("rb") as f:
        head = f.read(24)
    need(head.startswith(b"\x89PNG\r\n\x1a\n") and head[12:16] == b"IHDR"
         and min(struct.unpack(">II", head[16:24])) >= 100, "Invalid capture")


def run(binary, out, helper=None):
    need(sys.platform == "darwin", "macOS development desktop required")
    binary = binary.resolve(strict=True)
    digest = desktop(binary)
    if helper:
        helper = helper.resolve(strict=True)
        need(helper.is_file() and os.access(helper, os.X_OK), "Expected an executable PID capture helper")
    out = out.absolute()
    need(not out.is_symlink(), "Refusing linked output")
    out = out.resolve()
    env, before = prepare(out)
    root = out / "Lab"
    log = out / "input.log"
    with log.open("x") as stream, subprocess.Popen(
            [binary], cwd=out, env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
            text=True, errors="replace") as child:
        timer = threading.Timer(70, child.kill)
        timer.start()
        try:
            count = 0
            for line in child.stdout:
                if line.startswith("MAGS_BUILD_SETTINGS"):
                    validate(line.rstrip("\n"), count)
                    stream.write(line)
                    stream.flush()
                    need(snapshot(root) == before, "Input rewritten during replay")
                    if helper and count == 6:
                        capture(helper, child, out, env)
                    count += 1
                elif line.startswith(("MAGS_RECEIPT", "MAGS_BUILD_KEY_DISPATCH", "MAGS_RUN_OBSERVER")):
                    raise ValueError("Unexpected command during profile review")
            need(child.wait() == 0, "Desktop failed")
        finally:
            timer.cancel()
            if child.poll() is None:
                child.kill()
    result = verify(log.read_text())
    need(snapshot(root) == before, "Fixture changed")
    result.update(binarySha256=digest, inputSha256=hashlib.sha256(PROFILE).hexdigest(),
                  logSha256=hashlib.sha256(log.read_bytes()).hexdigest(), unchanged=True)
    if helper:
        result["captureSha256"] = hashlib.sha256((out / "draft.png").read_bytes()).hexdigest()
    with (out / "verified.json").open("x") as f:
        json.dump(result, f, indent=2)
    print(json.dumps(result))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True, help="Fresh evidence directory")
    parser.add_argument("--capture-helper", type=Path, help="Optional PID + PNG helper")
    args = parser.parse_args()
    run(args.binary, args.out, args.capture_helper)
