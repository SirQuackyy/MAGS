"""Only generated runtime bytes and temporary, credential-free projects."""
import hashlib
import json
import sqlite3
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch
import zipfile

from companion import ENTRY, LICENSE, MANIFEST, PICKUP, archive, digest, stage, verify
from smoke import companion_smoke, host_smoke, profile


def fixture(root, node):
    files = {}
    for name in (node, ENTRY, PICKUP, LICENSE, "AccountSync/control/shared.mjs"):
        path = root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(("fixture " + name).encode())
        files[name] = digest(path)
    (root / MANIFEST).write_bytes(json.dumps(files, sort_keys=True, separators=(",", ":")).encode())


class PortableTests(unittest.TestCase):
    def setUp(self):
        self.dir = TemporaryDirectory(prefix="portable-fixture-")
        self.addCleanup(self.dir.cleanup)
        self.home = Path(self.dir.name).resolve()
        self.pkg = self.home / "input"
        self.out = self.home / "output"
        self.bundle = self.home / "bundle.zip"

    def test_linux_and_windows_closure_and_idempotent_install(self):
        for node in ("mags-node", "mags-node.exe"):
            with self.subTest(node=node):
                src = self.pkg / node
                out = self.out / node
                filename = src / "input.zip"
                fixture(src, node)
                pin = archive(src, filename, node)
                self.assertEqual(pin, digest(src / MANIFEST))
                for _ in range(2):
                    stage(filename, out, pin, node)
                self.assertEqual(len(verify(out, pin, node=node)), 5)
                for path in (out / node, out / ENTRY, out / PICKUP, out / "AccountSync/control/shared.mjs"):
                    saved = path.read_bytes()
                    path.write_bytes(b"tampered")
                    with self.assertRaises(ValueError):
                        verify(out, pin, node=node)
                    path.write_bytes(saved)
                (out / "AccountSync/extra.mjs").write_bytes(b"not listed")
                with self.assertRaises(ValueError):
                    verify(out, pin, node=node)

    def test_a_valid_old_manifest_without_pickup_cannot_ship(self):
        fixture(self.pkg, "mags-node")
        (self.pkg / PICKUP).unlink()
        manifest = self.pkg / MANIFEST
        contents = json.loads(manifest.read_bytes())
        del contents[PICKUP]
        manifest.write_bytes(json.dumps(contents, sort_keys=True, separators=(",", ":")).encode())
        with self.assertRaisesRegex(ValueError, "pickup"):
            verify(self.pkg, digest(manifest), node="mags-node")

    def test_clean_offline_only_and_preexisting_partial_output(self):
        self.out.mkdir()
        self.assertFalse(verify(self.out, "", offline=True))
        with self.assertRaises(ValueError):
            verify(self.out, "")
        with self.assertRaises(ValueError):
            verify(self.out, "a" * 64, offline=True)
        (self.out / "mags-node").write_bytes(b"old")
        with self.assertRaises(ValueError):
            verify(self.out, "", offline=True)
        fixture(self.pkg, "mags-node")
        pin = archive(self.pkg, self.bundle, "mags-node")
        with self.assertRaises(ValueError):
            stage(self.bundle, self.out, pin, "mags-node")
        self.assertEqual((self.out / "mags-node").read_bytes(), b"old")
        self.assertFalse((self.out / "AccountSync").exists())

    def test_wrong_os_wrong_pin_unsafe_member_and_duplicate(self):
        fixture(self.pkg, "mags-node")
        pin = archive(self.pkg, self.bundle, "mags-node")
        for wrong, node in [("0" * 64, "mags-node"), (pin, "mags-node.exe")]:
            with self.assertRaises(ValueError):
                stage(self.bundle, self.out, wrong, node)
        with zipfile.ZipFile(self.bundle, "a") as source:
            source.writestr("../../escaped", b"reject")
        with self.assertRaises(ValueError):
            stage(self.bundle, self.out, pin, "mags-node")
        self.assertFalse((self.home / "escaped").exists())
        self.assertFalse(list(self.out.iterdir()))
        self.bundle.unlink()
        archive(self.pkg, self.bundle, "mags-node")
        with self.assertWarns(UserWarning), zipfile.ZipFile(self.bundle, "a") as source:
            source.writestr(MANIFEST, b"{}")
        with self.assertRaises(ValueError):
            stage(self.bundle, self.out, pin, "mags-node")

    def test_fixture_host_never_commits_or_uses_a_real_profile(self):
        calls = []
        def fake(args, home, *, stdin=b"", success=True):
            calls.append((args[1], success))
            self.assertEqual(profile(home)["HOME"], str(self.home))
            self.assertNotIn(b"TRANSFER", stdin)
            if args[1] == "--mags-host":
                (home / "gamedev-studio/host-supervisor.mode").write_bytes(b"selected")
            if args[1] == "--mags-preflight" and success:
                return json.dumps({
                    "hostProtocol": 2, "database": True, "companion": False,
                    "project": hashlib.sha256(str(args[2]).encode()).hexdigest(),
                    "binding": hashlib.sha256(b"null").hexdigest(),
                }).encode()
            if args[1] == "--mags-worker":
                db = args[2] / ".gamedev-studio/studio.db"
                reader = sqlite3.connect(db, timeout=0)
                try:
                    self.assertEqual(reader.execute(
                        "SELECT task_id,attempts FROM tasks ORDER BY task_id").fetchall(),
                        [("finished", 1), ("working", 1)])
                    with self.assertRaisesRegex(sqlite3.OperationalError, "locked"):
                        reader.execute("BEGIN IMMEDIATE")
                finally:
                    reader.close()
                self.assertEqual(stdin, b"RECHECK\nCANCEL\n")
                return b"MAGS_WORKER_READY\nMAGS_WORKER_VERIFIED\n"
            if args[2:] and args[2] == "--studio":
                self.assertEqual(args[1], self.pkg / PICKUP)
                self.assertEqual(json.loads(stdin), {"owner": "invalid", "project": "invalid"})
                return b'{"event":"failed"}'
            if args[2:] and args[2] == "--standby":
                return b'{"bridge":2,"verified":true,"readOnly":true}'
            return b""

        with patch("smoke.probe", side_effect=fake):
            host_smoke(self.pkg, self.home)
            companion_smoke(self.pkg, self.home)
        self.assertEqual([ok for _, ok in calls], [True, False, True, False, True, True, True, False, False])


if __name__ == "__main__":
    unittest.main()
