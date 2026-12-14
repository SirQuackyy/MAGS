"""Verify license retention and the Unity sidecar on any build host."""
from pathlib import Path
import tempfile
import unittest
import build_jolt


class JoltNotices(unittest.TestCase):
    def test_generated_notices_have_stable_metadata(self):
        with tempfile.TemporaryDirectory() as t:
            root = Path(t)
            for name in ("jolt", "joltc"):
                source = root / "lib" / name
                source.mkdir(parents=True)
                (source / "LICENSE").write_text("license-" + name)
            build_jolt.write_notices(root, root)
            self.assertEqual((root / "Third Party Notices.md").read_text(), "license-jolt\n\nlicense-joltc")
            path = root / "Third Party Notices.md.meta"
            sidecar = path.read_text()
            self.assertRegex(sidecar, r"^fileFormatVersion: 2\nguid: [a-f0-9]{32}\nTextScriptImporter:")
            path.unlink()
            build_jolt.write_notices(root, root)
            self.assertEqual(sidecar, path.read_text())
            path.write_text("existing metadata")
            build_jolt.write_notices(root, root)
            self.assertEqual("existing metadata", path.read_text())


if __name__ == "__main__":
    unittest.main()
