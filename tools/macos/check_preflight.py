"""Check the staged host against a disposable project, without starting a coordinator."""

import hashlib
import json
import os
import sqlite3
import subprocess
import sys
import tempfile
from pathlib import Path


def exercise(binary):
    with tempfile.TemporaryDirectory(prefix="MAGS host preflight ") as temporary:
        base = Path(temporary).resolve()
        root = base / "Project"
        database = root / ".gamedev-studio/studio.db"
        database.parent.mkdir(parents=True)
        config = base / "config/gamedev-studio/config.toml"
        config.parent.mkdir(parents=True)
        env = {
            "PATH": "/usr/bin:/bin:/usr/sbin:/sbin",
            "HOME": str(base),
            "TMPDIR": str(base),
            "XDG_CONFIG_HOME": str(base / "config"),
            "XDG_DATA_HOME": str(base / "data"),
            "RUST_LOG": "off",
        }

        def probe(allowed):
            reply = subprocess.run(
                [str(binary), "--mags-preflight", str(root)],
                cwd=base, env=env, stdin=subprocess.DEVNULL, capture_output=True, timeout=55,
            )
            if reply.returncode < 0 or (reply.returncode == 0) != allowed:
                raise RuntimeError(f"Unexpected preflight outcome {reply.returncode} for allowed={allowed}")
            if allowed:
                state = json.loads(reply.stdout)
                assert state["hostProtocol"] == 2 and state["database"] is True
                assert state["project"] == hashlib.sha256(os.fsencode(root)).hexdigest()
                assert state["companion"] is False and len(state["binding"]) == 64

        probe(False)
        assert not database.exists()
        config.write_text('[[projects]]\nname = "Fixture"\npath = ' + json.dumps(str(root)) + '\n')
        probe(False)
        assert not database.exists()
        db = sqlite3.connect(database)
        try:
            db.executescript("""
                CREATE TABLE tasks(idea_id TEXT,task_id TEXT,status TEXT,attempts INTEGER);
                INSERT INTO tasks VALUES('a','done','completed',1),('a','live','running',1);
                CREATE TABLE ideas(id TEXT,gate TEXT);
                INSERT INTO ideas VALUES('a','review');
            """)
            probe(False)
            db.executescript("""
                CREATE TABLE meta(key TEXT PRIMARY KEY, value TEXT);
                INSERT INTO meta VALUES('approval','pinned'),('effect','accepted');
            """)
            initial = database.read_bytes()
            db.execute("BEGIN IMMEDIATE")
            db.execute("UPDATE tasks SET attempts=99 WHERE task_id='live'")
            probe(True)
            db.rollback()
            probe(True)
            assert initial == database.read_bytes()
            assert db.execute('SELECT * FROM tasks ORDER BY task_id').fetchall() == [
                ('a','done','completed',1), ('a','live','running',1)]
            assert db.execute('SELECT count(*) FROM meta').fetchone() == (2,)
            print("PASS staged host refused unknown, missing and incomplete stores")
            print("PASS concurrent checkpoint retained all attempts, accepted effect and approval byte for byte")
        finally:
            db.close()


if __name__ == "__main__":
    exercise(Path(sys.argv[1]).resolve(strict=True))
