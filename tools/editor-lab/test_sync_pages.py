"""Independent edge cases for the disconnected local Sync pages driver."""
import unittest

from sync_pages import STEPS, expected, verify

HEAD = "e" * 40


class PageProof(unittest.TestCase):
    def test_jump_to_deletion_and_last_page_then_reopen(self):
        self.assertEqual(len(STEPS), 12)
        for i in range(len(STEPS)):
            verify(i, 11 if i == 11 else 2, expected(i, HEAD), HEAD)
        self.assertEqual(expected(2, HEAD)["observed"]["rows"][2], ["Assets/Z100.txt", "—", "Deleted"])
        self.assertEqual(expected(3, HEAD)["observed"]["rows"], [
            ["Assets/Z103.txt", "—", "Modified"], ["Assets/Z104.txt", "—", "Modified"]])
        self.assertEqual(expected(4, HEAD)["observed"]["rows"], expected(6, HEAD)["observed"]["rows"])

    def test_no_truncation_wrong_page_or_dispatch(self):
        for name, value in [("page", 0), ("jumps", 0), ("attempts", 1), ("count", 100),
                            ("riskCount", True), ("rows", []), ("sha", "d"*40)]:
            row = expected(7, HEAD)
            row["observed"][name] = value
            with self.assertRaises(ValueError):
                verify(7, 2, row, HEAD)
        with self.assertRaises(ValueError):
            verify(8, 2, expected(7, HEAD), HEAD)
        with self.assertRaises(ValueError):
            verify(11, 2, expected(11, HEAD), HEAD)
