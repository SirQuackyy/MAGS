"""Private producer and read-only consumer for the verified Quick Edit receipt lab.

The produce command runs one ignored local test under the existing network
fence. The replay command never opens Unity, the producer DB or its checkout.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import sqlite3
import stat
import subprocess
import sys
from contextlib import closing

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import seed
from seed import digest, read, require, write_new

TEST = "engine::verification::quick_compile::archive::quick_edit_unity_receipt_only"
PROFILE = HERE / "loopback.sb"
FENCE = "524a085034c322efda4a5261d1787c5ce7ac5c04bbd2d645c0a837c26d160b88"
BEFORE = b"class A {}\n"
AFTER = b"public static class A { public const int Speed = 7; }\n"
STEPS = ("rv-receipt", "rv-receipt-hide", "rv-receipt", "rv-close", "rv-close")


def binary_hash(path):
    require(path.is_absolute() and path.resolve(strict=True) == path and path.is_file()
            and os.access(path, os.X_OK), "Use a canonical executable")
    with path.open("rb") as file:
        return hashlib.file_digest(file, "sha256").hexdigest()


def private(folder):
    s = folder.lstat()
    require(folder.resolve(strict=True) == folder and stat.S_ISDIR(s.st_mode)
            and s.st_uid == os.geteuid() and stat.S_IMODE(s.st_mode) == 0o700,
            "Expected a private local directory")
    for parent in (folder, *folder.parents):
        require(not any(os.path.lexists(parent / key) for key in (".git", "ProjectSettings")),
                "Keep evidence outside any checkout or project")


def local_file(path, limit):
    s = path.lstat()
    require(path.resolve(strict=True) == path and s.st_uid == os.geteuid()
            and not s.st_mode & 0o077, "Private evidence permissions required")
    return read(path, limit)


def exact(value, expected):
    return json.dumps(value, sort_keys=True) == json.dumps(expected, sort_keys=True)


def blob(data):
    return hashlib.sha1(b"blob %d\0" % len(data) + data).hexdigest()


def validate_packet(data, expected):
    require(len(data) <= 16384 and digest(data) == expected, "Wrong packet digest")
    p = json.loads(data)
    require(set(p) == set("format seed producer proof tree failed branch checked diff stage result editor log".split())
            and p["format"] == "mags-quick-compile-v1" and p["editor"] == seed.EDITOR_SHA
            and p["branch"] == "main" and p["stage"] == "Compile" and p["result"] == "Passed"
            and type(p["checked"]) is int and 0 < p["checked"] < (1 << 63)
            and all(re.fullmatch("[0-9a-f]{64}", p[k]) for k in ("seed", "producer", "proof", "log")),
            "Wrong source or check identity")
    d = p["diff"]
    ids = (d["base"], d["head"], p["failed"], p["tree"])
    require(len(set(ids)) == 4 and all(re.fullmatch("[0-9a-f]{40}", v) for v in ids)
            and len(d["files"]) == 1 and exact([d["insertions"], d["deletions"]], [1, 1]),
            "Wrong revision or diff scope")
    validate_diff(d)
    return p


def validate_diff(d):
    """Exact single-source change shared with the live disposable replay."""
    require(len(d["files"]) == 1 and exact([d["insertions"], d["deletions"]], [1, 1]),
            "Expected one replacement")
    f = d["files"][0]
    h, = f["hunks"]
    require(exact(f, dict(path=seed.CODE, oldPath=None, status="modified", kind="cSharp",
                          binary=False, lfs=False, insertions=1, deletions=1, hunks=[h], truncated=False,
                          oldOid=blob(BEFORE), newOid=blob(AFTER), oldSize=len(BEFORE),
                          newSize=len(AFTER), newLineCount=1, yaml=None)),
            "Unexpected candidate source, path or blob")
    require(len(h["lines"]) == 2 and exact(h, dict(oldStart=1, newStart=1, oldLines=1,
            newLines=1, header="", lines=h["lines"])), "Unexpected hunk")
    for line, kind, old, new, text in zip(h["lines"], ("removed", "added"),
                                          (1, None), (None, 1), (BEFORE, AFTER)):
        spans = line.get("spans", [])
        require(set(line) <= {"text", "oldNo", "newNo", "kind", "spans"}
                and exact([line["kind"], line["oldNo"], line["newNo"]], [kind, old, new])
                and line["text"].encode() + b"\n" == text
                and (not spans or "".join(s["text"] for s in spans) == line["text"]),
                "Changed source presentation")


def verify_producer(p, sha, raw, core, seal):
    lines = raw.decode("utf-8", "replace").splitlines()
    require(sum("1 passed; 0 failed;" in line for line in lines) == 1
            and sum(TEST in line for line in lines) >= 1
            and not any("MAGS_QUICK_COMPILE" in line or "panicked at" in line for line in lines),
            "Producer failed or ran a decision")

    def events(tag):
        return [json.loads(line.split(tag + " ", 1)[1]) for line in lines if tag + " " in line]

    checks = events("MAGS_UNITY_COMPILER")
    exported, = events("MAGS_QUICK_ARCHIVE")
    require([v["result"] for v in checks] == ["CS0103", "Passed"]
            and checks[0]["log"] != checks[1]["log"] == p["log"]
            and all(v["seed"] == seal == p["seed"] and v["editor"] == seed.EDITOR_SHA
                    and re.fullmatch("[0-9a-f]{64}", v["log"]) for v in checks),
            "Missing ordered failure and recovery")
    require(core == p["producer"] and exact(exported, dict(sha256=sha, base=p["diff"]["base"],
            head=p["diff"]["head"], blob=blob(AFTER), tree=p["tree"], checked=p["checked"],
            log=p["log"], producer=core, decisions=0)), "Unverified producer or candidate")
    return checks


def environment(home, tmp):
    return dict(HOME=str(home), TMPDIR=str(tmp), PATH="/usr/bin:/bin:/usr/sbin:/sbin",
                LANG="en_US.UTF-8", XDG_CONFIG_HOME=str(home), XDG_DATA_HOME=str(home),
                GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1", GIT_ALLOW_PROTOCOL="",
                GIT_TERMINAL_PROMPT="0", GIT_CONFIG_COUNT="1", GIT_CONFIG_KEY_0="core.hooksPath",
                GIT_CONFIG_VALUE_0=os.devnull, GIT_AUTHOR_NAME="Lab", GIT_AUTHOR_EMAIL="lab@example.invalid",
                GIT_COMMITTER_NAME="Lab", GIT_COMMITTER_EMAIL="lab@example.invalid")


def check_profile():
    require(digest(read(PROFILE)) == FENCE, "Changed network fence")


def seed_identity(q, expected):
    seed.location(q)
    manifest = read(q / "seed.json")
    require(digest(manifest) == expected
            and json.loads(manifest) == {"editor": seed.EDITOR_SHA, "files": seed.inputs(q)},
            "Changed seed")


def produce(args):
    q, core, seal = args.seed, args.core, args.seal
    parent = q.parent
    private(parent)
    check_profile()
    seed.check_editor()
    seed_identity(q, seal)
    binary = binary_hash(core)
    folder = parent / "QuickReceipt"
    run = parent / "QuickReceiptRun"
    require(not any(os.path.lexists(p) for p in (folder, run)), "Use a fresh producer location")
    run.mkdir(mode=0o700)
    folder.mkdir(mode=0o700)
    for leaf in ("home", "tmp"):
        (run / leaf).mkdir(mode=0o700)
    env = environment(run / "home", run / "tmp")
    env.update(MAGS_QUICK_ROSLYN_SDK=str(seed.APP / "Contents/Resources/Scripting/DotNetSdk"),
               MAGS_QUICK_UNITY_SEED=str(q), MAGS_QUICK_UNITY_SEAL=seal, MAGS_QUICK_RECEIPT_OUT=str(folder))
    command = ["/usr/bin/sandbox-exec", "-f", PROFILE, core, "--ignored", "--exact", TEST]
    listing = subprocess.check_output([*command, "--list"], env=env, cwd=run, timeout=60, stderr=subprocess.STDOUT)
    require((TEST + ": test") in listing.decode().splitlines(), "Missing exact read-only test")
    write_new(run / "issued.json", json.dumps(dict(core=binary, seed=seal, test=TEST)).encode())
    require(binary_hash(core) == binary, "Changed core before launch")
    check_profile()
    with (run / "verification.log").open("xb") as log:
        result = subprocess.run([*command, "--nocapture", "--test-threads=1"], cwd=run, env=env,
                                stdin=subprocess.DEVNULL, stdout=log, stderr=subprocess.STDOUT, timeout=1320)
    write_new(run / "exit", f"{result.returncode}\n".encode())
    require(result.returncode == 0 and binary_hash(core) == binary, "Producer failed or changed")
    seed_identity(q, seal)
    raw = local_file(folder / "receipt.json", 16384)
    sha = digest(raw)
    packet = validate_packet(raw, sha)
    verify_producer(packet, sha, local_file(run / "verification.log", 8 << 20), binary, seal)
    write_new(run / "verified.sha256", (sha + "\n").encode())
    print(sha)


def load_archive(folder, expected):
    run = folder.parent / "QuickReceiptRun"
    private(folder)
    private(run)
    require(folder.name == "QuickReceipt" and local_file(run / "exit", 20) == b"0\n"
            and local_file(run / "verified.sha256", 65) == (expected + "\n").encode(),
            "Unsealed archive")
    pins = json.loads(local_file(run / "issued.json", 1024))
    require(pins["test"] == TEST, "Unexpected producer test")
    raw = local_file(folder / "receipt.json", 16384)
    packet = validate_packet(raw, expected)
    verify_producer(packet, expected, local_file(run / "verification.log", 8 << 20), pins["core"], pins["seed"])
    return raw, packet


def verify_desktop(packet, sha, lines):
    events = [line.partition(" ")[::2] for line in lines
              if line.startswith(("MAGS_ARCHIVE_", "MAGS_SAMPLE_", "MAGS_CHECK_FAILED", "MAGS_CHECK_REVIEW",
                                  "MAGS_CHECK_PROOF", "MAGS_CHECK_RESULT", "MAGS_QUICK_COMPILE"))]
    tags = ["MAGS_ARCHIVE_REVIEW", "MAGS_ARCHIVE_CLICK"] * 4 + [
        "MAGS_ARCHIVE_STALE", "MAGS_ARCHIVE_REVIEW", "MAGS_ARCHIVE_CLICK", "MAGS_ARCHIVE_RESULT"]
    require([tag for tag, _ in events] == tags and events[8][1] == "callback-refused"
            and tuple(raw for tag, raw in events if tag == "MAGS_ARCHIVE_CLICK") == STEPS,
            "Missing, extra or stale native action")
    states = [json.loads(raw) for tag, raw in events if tag == "MAGS_ARCHIVE_REVIEW"]
    first = states[0]["generation"]
    base, head = packet["diff"]["base"], packet["diff"]["head"]
    for i, s in enumerate(states):
        generation = s["generation"]
        expanded = i in (1, 3)
        require(type(generation) is int and generation > 0 and
                (generation == first if i < 4 else generation > first), "No fresh generation")
        painted = {"rv-receipt": "Compile passed"}
        if expanded:
            painted.update({"receipt-project": base, "receipt-head": head, "receipt-editor": packet["editor"],
                            "receipt-log": packet["log"]})
        require(exact(s, dict(index=i, step=STEPS[i], generation=generation, digest=sha, base=base, head=head,
                              checked=packet["checked"], path=seed.CODE, blob=blob(AFTER),
                              selected=0 if expanded else None, painted=painted, range=[base, head],
                              target=False, synthetic=False)), f"Wrong native range or digest at {i}")
    require(exact(json.loads(events[-1][1]), dict(digest=sha, closed=True, decisions=0, rechecks=0)),
            "Unexpected decision, recheck or close")
    return dict(digest=sha, base=base, head=head, checked=packet["checked"], tree=packet["tree"],
                log=packet["log"], editor=packet["editor"], producer=packet["producer"], proof=packet["proof"],
                seed=packet["seed"], clicks=STEPS, staleCallbackRefused=True, decisions=0,
                scope="Archived Unity Quick Edit compile on a read-only desktop diff")


def replay(args):
    binary, out, folder, sha = args.binary, args.out, args.archive, args.digest
    check_profile()
    desktop = binary_hash(binary)
    raw, packet = load_archive(folder, sha)
    require(out.is_absolute() and out.resolve() == out and folder not in out.parents
            and folder.parent / "QuickReceiptRun" not in out.parents, "New local output required")
    for ancestor in out.parents:
        require(not any(os.path.lexists(ancestor / name) for name in (".git", "ProjectSettings")),
                "Output outside any project required")
    out.mkdir(mode=0o700)
    private(out)
    lab = out / "Lab"
    prefs = lab / "Library/Preferences"
    prefs.mkdir(parents=True)
    (lab / "Assets").mkdir()
    (out / "tmp").mkdir()
    write_new(lab / ".mags-disposable", b"")
    write_new(lab / "Library/VerifiedQuick.json", raw)
    env = environment(out, out / "tmp")
    env.update(XDG_CONFIG_HOME=str(prefs), APPDATA=str(prefs), MAGS_EDITOR="1", MAGS_CHECK_DRAW="1",
               MAGS_CHECK_INPUT="merge-recheck", MAGS_REVIEW_SCENARIO="verified-receipt",
               MAGS_EDITOR_LAB=str(lab), MAGS_DISABLE_STREAM="1", MAGS_QUICK_RECEIPT_SHA=sha)
    with (out / "input.log").open("xb") as trace:
        status = subprocess.run(["/usr/bin/sandbox-exec", "-f", PROFILE, binary], cwd=out, env=env,
                                stdin=subprocess.DEVNULL, stdout=trace, stderr=subprocess.STDOUT, timeout=80)
    require(status.returncode == 0 and binary_hash(binary) == desktop
            and local_file(lab / "Library/VerifiedQuick.json", 16384) == raw
            and load_archive(folder, sha)[0] == raw, "Consumer failed or a pinned input changed")
    evidence = verify_desktop(packet, sha, local_file(out / "input.log", 8 << 20).decode().splitlines())
    host, = lab.glob("review-*")
    require(host.resolve() == host and (host / ".mags-disposable").is_file()
            and not (host / "ProjectSettings").exists(), "Wrong desktop owner")
    db = host / ".gamedev-studio/studio.db"
    require(db.resolve(strict=True) == db, "Replaced host DB")
    with closing(sqlite3.connect(db.as_uri() + "?mode=ro", uri=True)) as conn:
        conn.execute("PRAGMA trusted_schema=OFF")
        require(conn.execute("SELECT count(*) FROM ideas").fetchone() == (0,)
                and conn.execute("SELECT count(*) FROM tasks").fetchone() == (0,)
                and not any(key.startswith(("main-merge:", "discarded:", "verified-v1:", "merge-done:"))
                            for (key,) in conn.execute("SELECT key FROM meta")), "Unexpected host activity")
    refs = subprocess.check_output(["/usr/bin/git", "for-each-ref", "--format=%(refname)"],
                                  cwd=host, env=env, stderr=subprocess.STDOUT, timeout=10)
    require(refs.splitlines() == [b"refs/heads/main"], "Unexpected branch in the viewer host")
    write_new(out / "verified.json", (json.dumps(dict(evidence, desktop=desktop), indent=2) + "\n").encode())
    print("PASS archived Unity receipt, expanded digests, Hide, fresh reopen and stale refusal")
    print(sha)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    actions = parser.add_subparsers(dest="command", required=True)
    prod = actions.add_parser("produce")
    prod.add_argument("--seed", type=Path, required=True)
    prod.add_argument("--seal", required=True)
    prod.add_argument("--core", type=Path, required=True)
    view = actions.add_parser("replay")
    view.add_argument("--archive", type=Path, required=True)
    view.add_argument("--digest", required=True)
    view.add_argument("--binary", type=Path, required=True)
    view.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    os.umask(0o077)
    try:
        (produce if args.command == "produce" else replay)(args)
    except (KeyError, TypeError, ValueError, OSError, sqlite3.Error, subprocess.SubprocessError) as err:
        # Logs and private paths stay in their new local evidence directories.
        print("Receipt verification stopped.", type(err).__name__, file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
