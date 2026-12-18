"""Exercise the packaged Windows/Linux host and standby adapter in an empty profile."""
import argparse
import base64
import hashlib
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import tempfile
import uuid

from companion import ENTRY, NODE, PICKUP, digest, require, verify


def profile(home):
    env = {key: os.environ[key] for key in ("SYSTEMROOT", "WINDIR", "LANG") if key in os.environ}
    env.update({name: str(home) for name in (
        "HOME", "USERPROFILE", "APPDATA", "LOCALAPPDATA", "XDG_DATA_HOME", "XDG_CONFIG_HOME",
        "CODEX_HOME", "TMP", "TEMP", "TMPDIR",
    )})
    env["PATH"] = str(Path(env["SYSTEMROOT"]) / "System32") if os.name == "nt" else "/usr/bin:/bin"
    env["MAGS_CONFIG_DIR"] = str(home / "gamedev-studio")
    return env


def probe(args, home, *, stdin=b"", success=True):
    proc = subprocess.run(args, cwd=home, env=profile(home), input=stdin, capture_output=True, timeout=30)
    require((proc.returncode == 0) if success else (proc.returncode == 1),
            f"{Path(args[0]).name} probe returned {proc.returncode}, expected "
            f"{'success' if success else 'rejection'}: {proc.stderr[-512:]!r}")
    return proc.stdout


def host_smoke(root, home):
    exe = root / ("gamedev-studio.exe" if os.name == "nt" else "gamedev-studio")
    project = home / "local fixture"
    db = project / ".gamedev-studio" / "studio.db"
    db.parent.mkdir(parents=True)
    cfg = home / "gamedev-studio"
    cfg.mkdir(exist_ok=True)
    (cfg / "config.toml").write_text(
        '[[projects]]\nname="Fixture"\npath=' + json.dumps(str(project), ensure_ascii=False) + '\n',
        encoding="utf-8",
    )
    # No account and no background opt-in. The supervisor must exit without a child.
    probe([exe, "--mags-host"], home)
    require((cfg / "host-supervisor.mode").read_bytes() == b"selected", "Wrong supervisor mode")
    probe([exe, "--mags-preflight", project], home, success=False)
    require(not db.exists(), "Preflight created an unregistered database")
    con = sqlite3.connect(db)
    try:
        con.executescript("""
          CREATE TABLE tasks(idea_id, task_id, status, attempts);
          CREATE TABLE ideas(id, gate);
          CREATE TABLE meta(key PRIMARY KEY, value);
          INSERT INTO tasks VALUES('idea', 'finished', 'done', 1);
          INSERT INTO tasks VALUES('idea', 'working', 'running', 1);
        """)
        before = digest(db)
        expected = {
            "hostProtocol": 2, "database": True, "companion": False,
            "project": hashlib.sha256(str(project).encode()).hexdigest(),
            "binding": hashlib.sha256(b"null").hexdigest(),
        }
        # Hold the existing coordinator's write reservation through both
        # checks. A replacement cannot migrate, recover, or claim a task here.
        con.execute("BEGIN IMMEDIATE")
        con.execute("UPDATE tasks SET attempts=99 WHERE task_id='working'")
        report = json.loads(probe([exe, "--mags-preflight", project], home))
        require(report == expected, "The host did not verify the expected offline project")
        output = probe([exe, "--mags-worker", project, "--standby"], home,
                       stdin=b"RECHECK\nCANCEL\n", success=False)
        require(output.splitlines() == [b"MAGS_WORKER_READY", b"MAGS_WORKER_VERIFIED"],
                "Standby did not recheck before the cancelled transfer")
        require(con.in_transaction and con.execute(
            "SELECT attempts FROM tasks WHERE task_id='working'").fetchone() == (99,),
            "Standby displaced the existing writer")
        con.rollback()
        require(json.loads(probe([exe, "--mags-preflight", project], home)) == expected,
                "Read-only preflight changed after rollback")
    finally:
        con.close()
    require(digest(db) == before and list(db.parent.iterdir()) == [db],
            "Standby wrote to the project or changed a task")


def companion_smoke(root, home):
    # The helper must reject invalid identities before it can open a browser,
    # contact a service or start a Codex process.
    rejected = probe([root / NODE, root / PICKUP, "--studio"], home,
                     stdin=b'{"owner":"invalid","project":"invalid"}\n')
    require(json.loads(rejected) == {"event": "failed"}, "Pickup did not reject an invalid identity")
    project = home / "adapter fixture"
    project.mkdir()
    folder = str(project)
    if os.name == "nt":
        folder = "\\\\?\\UNC\\" + folder[2:] if folder.startswith("\\\\") else "\\\\?\\" + folder
    key = base64.urlsafe_b64encode(hashlib.sha256(folder.encode()).digest()).decode().rstrip("=")
    binding = home / "gamedev-studio" / "account-projects" / key
    binding.parent.mkdir(parents=True, exist_ok=True)
    ids = [str(uuid.uuid4()), str(uuid.uuid4())]
    binding.write_text("/".join(ids), encoding="ascii")
    args = [root / NODE, root / ENTRY, "--standby", folder]
    request = json.dumps(ids).encode()
    reply = probe(args, home, stdin=request)
    require(json.loads(reply) == {"bridge": 2, "readOnly": True, "verified": True},
            "Unexpected Companion protocol")
    probe(args, home, stdin=json.dumps([str(uuid.uuid4()), ids[1]]).encode(), success=False)
    binding.with_suffix(".hold").write_text("paused", encoding="ascii")
    probe(args, home, stdin=request, success=False)
    require(not list(project.iterdir()) and binding.read_text() == "/".join(ids),
            "Companion standby changed the project or binding")


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("root", type=Path)
    cli.add_argument("--offline", action="store_true")
    args = cli.parse_args()
    root = args.root.resolve(strict=True)
    pinned = verify(root, os.environ.get("MAGS_COMPANION_DIGEST", ""), offline=args.offline)
    with tempfile.TemporaryDirectory(prefix="mags-standby-") as temp:
        home = Path(temp).resolve()
        host_smoke(root, home)
        if pinned:
            companion_smoke(root, home)
        print("Host + pinned Companion standby passed" if pinned else "Offline host standby passed")
