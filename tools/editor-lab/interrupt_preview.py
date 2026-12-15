"""Pause only a desktop child owned by this diagnostic. Never stop Unity."""
from pathlib import Path
import argparse
import os
import signal
import subprocess
import time
from probe import call


def require(ok, why):
    if not ok:
        raise RuntimeError(why)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("project", type=Path)
    parser.add_argument("binary", type=Path)
    parser.add_argument("trace", type=Path)
    parser.add_argument("--cycles", type=int, default=1, choices=(1, 2, 3))
    args = parser.parse_args()
    root = args.project.resolve(strict=True)
    desktop = args.binary.resolve(strict=True)
    require(desktop.name == "gamedev-studio" and (root / ".mags-disposable").is_file(),
            "expected a marked desktop test")
    ping = call(root, "ping", {})
    epoch = ping["epoch"]

    def snapshot():
        return call(root, "editor_objects", {"action": "status", "editorEpoch": epoch})

    before = snapshot()
    require(before["activeScene"] == "Assets/North Pier.unity" and
            not before["dirty"] and not before["playing"], "expected clean North Pier")
    profile = root.parent / "interrupt-home"
    profile.mkdir(mode=0o700, exist_ok=True)
    env = {k: v for k, v in os.environ.items() if not k.startswith("MAGS_")}
    env.update(HOME=str(profile), XDG_CONFIG_HOME=str(profile / "config"), MAGS_EDITOR="1",
               MAGS_EDITOR_LAB=str(root), MAGS_TRACE_STREAM="1")
    with args.trace.open("x") as stream:
        child = subprocess.Popen([str(desktop)], env=env, stdout=stream, stderr=subprocess.STDOUT)
        try:
            for cycle in range(args.cycles + 1):
                marker = f"MAGS_CAMERA stream={cycle} connected"
                deadline = time.monotonic() + 20
                while time.monotonic() < deadline:
                    require(child.poll() is None, "desktop terminated")
                    data = args.trace.read_text()
                    tail = data.partition(marker)[2]
                    fresh = {line.split()[1] for line in tail.splitlines()
                             if line.startswith("MAGS_FRAME ") and len(line.split()) == 4
                             and int(line.split()[2]) < 1000}
                    if len(fresh) >= 4:
                        break
                    time.sleep(.15)
                else:
                    raise RuntimeError(f"no fresh painted frames for connection {cycle}")
                print(f"stream {cycle} has fresh GPUI paints", flush=True)
                if cycle == args.cycles:
                    break
                child.send_signal(signal.SIGSTOP)
                try:
                    time.sleep(6)
                    require(call(root, "ping", {})["epoch"] == epoch, "Unity changed session")
                finally:
                    child.send_signal(signal.SIGCONT)
            require("MAGS_RECEIPT " not in data, "unexpected editor command")
        finally:
            if child.poll() is None:
                child.send_signal(signal.SIGCONT)
                child.terminate()
                child.wait(timeout=10)
    after = snapshot()
    for key in ("activeScene", "selection", "dirty", "playing"):
        require(before[key] == after[key], f"unexpected change to {key}")
    print("Camera recovered without a gesture or Play command. Editor state preserved.")


if __name__ == "__main__":
    main()
