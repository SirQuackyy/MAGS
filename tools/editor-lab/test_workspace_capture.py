"""Offline proof for the native Workspace preview acknowledgement."""
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

from pinned_rgba import png
from workspace_sections import capture_window


class WorkspaceCapture(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.path = Path(temporary.name) / "capture.png"

    @patch("workspace_sections.subprocess.run")
    def test_one_capture_for_exact_pid(self, run):
        run.side_effect = lambda *a, **kw: self.path.write_bytes(png(1))
        capture_window("capture", 123, self.path)
        with self.assertRaises(ValueError):
            capture_window("capture", 123, self.path)
        run.assert_called_once_with(["capture", "123", self.path], timeout=8, check=True)

    @patch("workspace_sections.subprocess.run")
    def test_helper_timeout_even_if_a_file_appeared(self, run):
        def timed_out(*a, **kw):
            self.path.write_bytes(png(1))
            raise subprocess.TimeoutExpired("capture", 8)
        run.side_effect = timed_out
        with self.assertRaises(subprocess.TimeoutExpired):
            capture_window("capture", 123, self.path)
        self.assertEqual(run.call_count, 1)

    @patch("workspace_sections.subprocess.run")
    def test_damage_truncation_or_trailing_bytes_do_not_acknowledge(self, run):
        data = png(1)
        for case in (data[:32], data[:-12], data[:-1], data + b"x", data[:53] + b"!" + data[54:],
                     data[:33] + data[-12:]):
            with self.subTest(size=len(case)), self.assertRaises(ValueError):
                self.path.unlink(missing_ok=True)
                run.side_effect = lambda *a, **kw: self.path.write_bytes(case)
                capture_window("capture", 123, self.path)

    @patch("workspace_sections.subprocess.run")
    def test_dangling_symlink_never_starts_helper(self, run):
        self.path.symlink_to(self.path.with_name("unrelated"))
        with self.assertRaises(ValueError):
            capture_window("capture", 123, self.path)
        run.assert_not_called()
