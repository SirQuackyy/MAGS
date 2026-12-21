"""Offline M10 protocol and evidence tests. No native apps or Unity."""
import copy
import hashlib
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import home_context as home


def transcript(until="finish", changed=None):
    result = []
    for row in copy.deepcopy(list(home.expected())):
        if row["step"] == "log":
            result.append('MAGS_RECEIPT "console" ok=true ms=21')
        row.update((changed or {}).get(row["step"], {}))
        result.append("MAGS_HOME " + json.dumps(row, ensure_ascii=False))
        if row["step"] == until:
            break
    if until == "finish":
        result.append("MAGS_HOME_DONE")
    return "\n".join(result)


class ContextPeer(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.out = Path(temp.name).resolve()
        self.source = self.out / "source" / "Lab"
        files = self.source / "Assets"
        files.mkdir(parents=True)
        for marker in (".mags-disposable", ".mags-inspector-probe"):
            (self.source / marker).touch()
        (self.source.parent / "closed.exit").write_text("0\n")
        checks = {}
        for i, name in enumerate(home.FILES):
            # Opaque sentinels test copy integrity, never Unity serialization.
            data = bytes([i, i + 1, i + 2])
            checks[name] = (len(data), hashlib.sha256(data).hexdigest())
            (files / name).write_bytes(data)
        override = patch.dict(home.FILES, checks)
        override.start()
        self.addCleanup(override.stop)
        self.peer = home.Peer(self.out, self.source)
        self.serial = 0

    def request(self, command, args, trace="", **changes):
        self.serial += 1
        req = dict(protocol=1, role="studio", command=command, args=args, timeoutMs=6000, id=str(self.serial))
        req.update(changes)
        return self.peer.request(req, trace)

    def started(self):
        self.request("ping", {})
        result = self.request("editor_objects", dict(action="snapshot", editorEpoch=home.EPOCH))
        self.assertEqual(result["rows"][0]["id"], result["selection"]["id"])
        self.request("editor_objects", dict(action="status", editorEpoch=home.EPOCH, componentOverview=True))

    def complete(self):
        self.started()
        self.peer.advance(transcript("replace"))
        self.request("console", dict(limit=500, editorEpoch=home.EPOCH), transcript("console"))

    def test_transcript_and_exact_copy(self):
        self.complete()
        rows = home.verify(self.peer, transcript())
        self.assertEqual((len(rows), sum(e["target"] is not None for e in rows)), (22, 12))
        self.assertEqual(rows[-1]["pins"][-1]["revision"],
                         "f045e043cc0a8537e58a53363fa0ac596ad7c9382e30afc6e4d4c7dbe9f3f47c")
        self.assertNotEqual((self.source / "Assets" / home.SIDECAR).read_bytes(),
                            (self.peer.assets / home.SIDECAR).read_bytes())

    def test_no_editor_undo_stale_reads_or_reconnect(self):
        self.started()
        for cmd, args in [("ping", {}), ("editor_objects", dict(action="snapshot", editorEpoch=home.EPOCH)),
                          ("editor_objects", dict(action="status", editorEpoch="other", componentOverview=True)),
                          ("editor_objects", dict(action="undo", editorEpoch=home.EPOCH)),
                          ("console", dict(limit=500, editorEpoch=home.EPOCH))]:
            with self.subTest(cmd=cmd, args=args), self.assertRaises(ValueError):
                self.request(cmd, args)

    def test_marker_config_or_source_change_denied(self):
        for path in [self.source.parent / "closed.exit", self.source / ".mags-disposable",
                     self.peer.root / ".mags-home-fixture", self.source / "Assets" / home.ASSET,
                     self.peer.root / "ProjectSettings/ProjectVersion.txt",
                     self.peer.assets / home.SIDECAR]:
            old = path.read_bytes()
            path.write_bytes(b"bad")
            with self.subTest(name=path.name), self.assertRaises(ValueError):
                self.peer.advance(transcript("replace"))
            path.write_bytes(old)
        (self.peer.root / "ProjectSettings/EditorSettings.asset").touch()
        with self.assertRaises(ValueError):
            self.peer.isolated()

    def test_no_real_editor_or_redirected_version(self):
        settings = self.peer.root / "ProjectSettings"
        path = settings / "ProjectVersion.txt"
        self.assertEqual(path.read_bytes(), b"m_EditorVersion: Home pin fixture\n")
        redirect = self.peer.root / "version"
        path.rename(redirect)
        path.symlink_to(redirect)
        with self.assertRaises(ValueError):
            self.peer.isolated()
        path.unlink()
        redirect.rename(path)
        (self.peer.root / "Packages").mkdir()
        with self.assertRaises(ValueError):
            self.peer.isolated()

    def test_link_and_extra_assets_denied(self):
        (self.peer.assets / "extra").touch()
        with self.assertRaises(ValueError):
            self.peer.isolated()
        (self.peer.assets / "extra").unlink()
        (self.peer.assets / home.ASSET).unlink()
        (self.peer.assets / home.ASSET).symlink_to(self.source / "Assets" / home.ASSET)
        with self.assertRaises(ValueError):
            self.peer.isolated()

    def test_history_and_privacy_must_match(self):
        self.complete()
        for step, field in [("wrong-focus", {"focus": "pane"}), ("redo-asset", {"refused": False}),
                            ("redo-log", {"pins": []}), ("return", {"section": "Git & LFS"}),
                            ("finish", {"projects": False}), ("asset", {"target": None}),
                            ("undo-scene", {"focus": "pane"}), ("stale", {"stale": False}),
                            ("choose", {"pins": [{"scene": home.SCENE, "message": "unwanted"}]})]:
            with self.subTest(step=step), self.assertRaises(ValueError):
                home.verify(self.peer, transcript(changed={step: field}))
        for extra in ("PIN_PRIVATE_WARNING", "MAGS_HOME_DONE", 'MAGS_RECEIPT "undo" ok=true ms=1',
                      self.peer.nonce):
            with self.assertRaises(ValueError):
                home.verify(self.peer, transcript() + "\n" + extra)
        with self.assertRaises(ValueError):
            home.verify(self.peer, transcript().replace('ok=true', 'ok=false'))

    def test_console_exactly_once_and_after_observed_key(self):
        self.started()
        self.peer.advance(transcript("replace"))
        args = dict(limit=500, editorEpoch=home.EPOCH)
        with self.assertRaises(ValueError):
            self.request("console", args, transcript("no-log"))
        self.request("console", args, transcript("console"))
        with self.assertRaises(ValueError):
            self.request("console", args, transcript("console"))

    def test_roles_nonces_and_duplicate_request_ids_are_guarded(self):
        for changes in [dict(role="qa"), dict(protocol=True)]:
            with self.assertRaises(ValueError):
                self.request("ping", {}, **changes)
        self.request("ping", {}, id="fixed")
        with self.assertRaises(ValueError):
            self.request("editor_objects", dict(action="snapshot", editorEpoch=home.EPOCH), id="fixed")

    def test_existing_destination_rejected_before_native_launch(self):
        with patch("home_context.subprocess.Popen") as launch:
            with self.assertRaises(FileExistsError):
                home.run(self.out, self.source, Path(__file__), 0)
            launch.assert_not_called()


if __name__ == "__main__":
    unittest.main()
