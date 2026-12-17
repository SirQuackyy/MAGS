"""Verify the native Animator picker against an already attached Beacon lab.

Use --lab /.../Lab --pid PID --binary /.../desktop --out /.../new-evidence.
The only fixture writes are the initial, exclusive two-shot script and marker.
No Editor setup, command, activation or retry is issued by this launcher.
"""
import argparse
import hashlib
import json
import math
import mmap
import os
from pathlib import Path
import subprocess
import sys
import threading

from animator_input import SCRIPT, STEPS, fingerprint
from storyboard.actor_fixture import check as actor_fixture

MARK = ".mags-animator-test"
FILE = "Design/cutscenes/lookout.toml"
PICKER = ("lookup", "choice")


class Refusal(ValueError):
    """Messages are fixed labels only. Never echo a path or the child's stderr."""


def need(ok, issue):
    if not ok:
        raise Refusal(issue)


def development_binary(binary, blends=False):
    need(binary.is_file() and os.access(binary, os.X_OK), "Expected an executable development desktop")
    with binary.open("rb") as stream:
        need(stream.read(4) in (b"\xcf\xfa\xed\xfe", b"\xca\xfe\xba\xbe", b"\xca\xfe\xba\xbf"),
             "Expected a macOS executable")
        with mmap.mmap(stream.fileno(), 0, access=mmap.ACCESS_READ) as data:
            for marker in (b"MAGS_ANIMATOR_BLOCKED", b"MAGS_ANIMATOR_DONE", b".mags-animator-test",
                           b"MAGS_ANIMATOR_ATTACHED", b"MAGS_ANIMATOR_PICKER"):
                need(data.find(marker) >= 0, "Missing opt-in attached picker driver")
            if blends:
                need(data.find(b"MAGS_ANIMATOR_BLENDS") >= 0 and data.find(b"cs-trigger-expanded") >= 0,
                     "Missing opt-in blend disclosure driver")
            return hashlib.sha256(data).hexdigest()


def attached(lab, pid):
    try:
        proof = actor_fixture.verify(lab, pid)
    except (OSError, ValueError, RuntimeError, KeyError, TypeError, AttributeError):
        raise Refusal("Could not verify the clean Beacon fixture and attached Editor") from None
    need((lab / ".mags-disposable").stat().st_size == 0
         and not os.path.lexists(lab / ".mags-workspace.json"), "Unsafe Studio fixture")
    studio = lab / ".gamedev-studio"
    need(not studio.is_symlink() and (not studio.exists() or studio.is_dir()), "Unsafe Studio directory")
    for name in ("studio.db", "studio.db-wal", "studio.db-shm", "studio.db-journal"):
        path = studio / name
        need(not os.path.lexists(path) or (not path.is_symlink() and path.is_file()
             and path.stat().st_nlink == 1), "Unsafe Studio storage")
    return proof


def source_tree(root):
    """Hash names and contents. Also catch replacement or rewriting with identical bytes."""
    entries = []
    stamps = []

    def visit(directory):
        need(directory.is_dir() and not directory.is_symlink(), "Expected physical source directories")
        for child in sorted(directory.iterdir()):
            name = child.relative_to(root).as_posix()
            need(not child.is_symlink(), "Linked source entry")
            if child.is_dir():
                entries.append((name, None))
                visit(child)
            else:
                status = child.stat()
                need(child.is_file() and status.st_nlink == 1, "Non-independent source file")
                entries.append((name, actor_fixture.digest(child)))
                stamps.append((status.st_dev, status.st_ino, status.st_mtime_ns, status.st_ctime_ns))

    visit(root)
    return hashlib.sha256(json.dumps(entries).encode()).hexdigest(), stamps


def prepare(lab):
    paths = [(lab / FILE, SCRIPT), (lab / MARK, b"")]
    present = [os.path.lexists(path) for path, _ in paths]
    need(all(present) or not any(present), "Partial Animator fixture")
    for path, _ in paths:
        need(path.resolve() == path and not path.is_symlink(), "Linked Animator fixture")
    if not any(present):
        for path, data in paths:
            with path.open("xb") as stream:
                stream.write(data)
    for path, data in paths:
        need(path.is_file() and path.stat().st_nlink == 1 and path.stat().st_size == len(data)
             and path.read_bytes() == data, "Unexpected Animator fixture contents")
    return all(present)


def snapshot(lab):
    return (fingerprint(lab / MARK), fingerprint(lab / FILE),
            source_tree(lab / "Assets"), source_tree(lab / "Design"))


def unique_object(items):
    result = dict(items)
    need(len(result) == len(items), "Duplicate receipt key")
    return result


def verify(output, log, blends=False):
    """Stream only verified receipts. Each picker acknowledgement belongs to one click."""
    lines = (line.rstrip("\r\n") for line in output if line.startswith("MAGS_"))

    def checked_line(step):
        line = next(lines, "")
        if line.startswith("MAGS_ANIMATOR_BLOCKED"):
            raise Refusal(f"Blocked dispatch before {step}")
        if line.startswith("MAGS_ANIMATOR_FAILED"):
            # A native error may include the full project location or a bridge response.
            for issue in ("no checked controller snapshot", "controller check failed",
                          "wrong controller or transition hints", "controller inspection timed out",
                          "unexpected cue field replacement", "missing shot viewport",
                          "field input mismatch", "isolated Studio unavailable", "lost picker"):
                if issue in line:
                    raise Refusal(f"Driver stopped before {step} ({issue})")
            raise Refusal(f"Driver stopped before {step}")
        return line

    def next_event(tag, step):
        head, _, body = checked_line(step).partition(" ")
        need(head == "MAGS_ANIMATOR_" + tag, f"Expected {tag} before {step}")
        try:
            record = json.loads(body, object_pairs_hook=unique_object)
        except json.JSONDecodeError:
            raise Refusal(f"Malformed {tag} before {step}") from None
        need(type(record) is dict, f"Malformed {tag} before {step}")
        return record

    def emit(tag, body):
        print("MAGS_ANIMATOR_" + tag, json.dumps(body, separators=(",", ":")), file=log, flush=True)

    count = 0
    details = []
    for clicks, step, stage, cues in STEPS:
        if step == "filled":
            clicks = (("target", "time", "lookup", "blends", "blends", "choice") if blends
                      else ("target", "time", *PICKER))
        for target in clicks:
            click = next_event("CLICK", target)
            need(click.keys() == {"id", "x", "y", "viewport"} and click["id"] == "cs-trigger-" + target
                 and type(click["viewport"]) is list and len(click["viewport"]) == 4,
                 f"Wrong painted target before {step}")
            x, y = click["x"], click["y"]
            left, top, right, bottom = click["viewport"]
            need(all(type(n) in (int, float) and math.isfinite(n)
                     for n in (x, y, left, top, right, bottom))
                 and x > 0 and y > 0 and left + 4 < x < right - 4 and top + 4 < y < bottom - 4,
                 f"Click outside the viewport before {step}")
            emit("CLICK", click)
            count += 1
            if target == "blends":
                receipt = next_event("BLEND", target)
                expanded = not details
                expected = dict(expanded=expanded, painted=expanded, slot=1, ordered=True,
                                offset="0.125", source="DestinationThenSource")
                need(json.dumps(receipt, sort_keys=True) == json.dumps(expected, sort_keys=True),
                     "Wrong or unpainted Animator blend settings")
                details.append(receipt)
                emit("BLEND", receipt)
            if target in PICKER:
                receipt = "MAGS_ANIMATOR_PICKER " + target
                need(checked_line(target) == receipt, f"Missing checked picker result for {target}")
                print(receipt, file=log, flush=True)
        state = next_event("STATE", step)
        expected = dict(step=step, stage=stage, cues=cues, dirty=bool(cues), shot="gate",
                        diskCurrent=True, busy=False, built=False)
        need(json.dumps(state, sort_keys=True) == json.dumps(expected, sort_keys=True),
             f"Wrong Animator state after {step}")
        emit("STATE", state)
    need(checked_line("completion") == "MAGS_ANIMATOR_DONE" and next(lines, None) is None,
         "Missing completion or extra activity")
    need(count == (13 if blends else 11) and len(STEPS) == 12
         and len(details) == (2 if blends else 0), "Unexpected replay shape")
    print("MAGS_ANIMATOR_DONE", file=log, flush=True)
    result = dict(clicks=count, observations=len(STEPS), shot="gate", picker=list(PICKER))
    if blends:
        result["blends"] = details
    return result


def launch(binary, out, lab, pid, preview_seconds, log, blends=False):
    env = dict(PATH="/usr/bin:/bin:/usr/sbin:/sbin", LANG="en_US.UTF-8", HOME=str(out),
               XDG_CONFIG_HOME=str(out / "prefs"), XDG_DATA_HOME=str(out / "data"),
               GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull, GIT_ALLOW_PROTOCOL="",
               GIT_CEILING_DIRECTORIES=str(out), GIT_TERMINAL_PROMPT="0",
               MAGS_EDITOR="1", MAGS_EDITOR_LAB=str(lab), MAGS_EDITOR_START="storyboard",
               MAGS_CHECK_INPUT="story-animator", MAGS_CHECK_DRAW="1", MAGS_DISABLE_STREAM="1",
               MAGS_ANIMATOR_ATTACHED=str(pid))
    if blends:
        env["MAGS_ANIMATOR_BLENDS"] = "1"
    if preview_seconds:
        env["MAGS_ANIMATOR_PREVIEW_SECONDS"] = str(preview_seconds)
    with subprocess.Popen([binary], cwd=out, env=env, stdout=subprocess.PIPE,
                          stderr=subprocess.STDOUT, encoding="utf-8", errors="replace") as child:
        timer = threading.Timer(80, child.kill)
        timer.start()
        try:
            result = verify(child.stdout, log, blends)
            need(child.wait() == 0, "Desktop did not exit successfully")
            return result
        finally:
            timer.cancel()
            if child.poll() is None:
                child.kill()


def run(lab, pid, binary, out, preview_seconds=0, blends=False):
    need(type(blends) is bool, "Invalid blend mode")
    need(sys.platform == "darwin", "Use a macOS development desktop")
    need(type(preview_seconds) is int and preview_seconds in range(7), "Invalid preview duration")
    need(not lab.is_symlink() and not os.path.lexists(out), "Use a physical Lab and fresh output")
    lab, binary = lab.resolve(strict=True), binary.resolve(strict=True)
    out = out.parent.resolve(strict=True) / out.name
    need(not out.is_relative_to(lab) and not binary.is_relative_to(lab), "Keep output and binary outside Lab")
    binary_hash = development_binary(binary, blends)
    actor = attached(lab, pid)
    need(actor["blends"] is blends, "Mismatch between requested replay and saved blend fixture")
    assets = source_tree(lab / "Assets")
    design = source_tree(lab / "Design")
    out.mkdir(mode=0o700)
    replay = prepare(lab)
    before = snapshot(lab)
    need(assets == before[2] and (not replay or design == before[3]), "Source changed during preparation")
    path = out / "input.log"
    with path.open("x", encoding="utf-8") as log:
        try:
            need(attached(lab, pid) == actor, "Changed fixture before replay")
            try:
                result = launch(binary, out, lab, pid, preview_seconds, log, blends)
            finally:
                need(snapshot(lab) == before, "The fixture, Assets or Design changed during replay")
                need(attached(lab, pid) == actor, "Changed saved scene or controller")
            need((lab / ".gamedev-studio/studio.db").is_file(), "Missing Studio database")
        except Exception as exc:
            message = str(exc) if isinstance(exc, Refusal) else "Attached replay could not be verified"
            print("MAGS_ANIMATOR_FAILED", message, file=log)
            raise Refusal(message) from None
    result.update(scope="Native GPUI picker with attached Unity. In-memory script only.",
                  pid=pid, target=actor["request"]["target"], trigger="LightUp", time=0.625,
                  sceneSha256=actor["sceneHash"], controllerSha256=actor["controllerHash"],
                  logSha256=actor_fixture.digest(path), binarySha256=binary_hash,
                  scriptSha256=hashlib.sha256(SCRIPT).hexdigest(), replay=replay,
                  assetsSha256=before[2][0], designSha256=before[3][0], diskUnchanged=True)
    with (out / "verified.json").open("x", encoding="utf-8") as stream:
        json.dump(result, stream, indent=2)
        stream.write("\n")
    return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--blends", action="store_true", help="Require the ordered blend fixture and disclosure clicks")
    parser.add_argument("--lab", required=True, type=Path)
    parser.add_argument("--pid", required=True, type=int)
    parser.add_argument("--binary", required=True, type=Path)
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--preview-seconds", type=int, default=0, choices=range(7))
    try:
        print(json.dumps(run(**vars(parser.parse_args()))))
    except Refusal as exc:
        sys.exit(str(exc))
    except (OSError, RuntimeError, ValueError, KeyError, TypeError, OverflowError):
        sys.exit("Cannot verify the isolated Animator fixture or output")
