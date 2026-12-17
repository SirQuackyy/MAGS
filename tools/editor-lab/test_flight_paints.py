import unittest
from fly.paints import report, minimum_second


class FrameTests(unittest.TestCase):
    def test_minimum_includes_between_grid_and_last_window(self):
        self.assertEqual(minimum_second([0, 1001], 0, 1010), 0)
        self.assertEqual(minimum_second([0, 1000, 1000], 0, 1001), 1)
        self.assertEqual(minimum_second([0, 0, 3], 0, 1000), 3)
        self.assertIsNone(minimum_second([], 0, 999))

    def test_missing_reconnected_and_incomplete_rejected(self):
        for log in ("", "MAGS_FLIGHT_ABORT", "MAGS_FLIGHT_DONE", "MAGS_FRAME 11 2 556\nMAGS_FLIGHT_DONE",
                    "MAGS_DELTA 0 1 1\nMAGS_DELTA 1 2 1\nMAGS_FLIGHT_DONE"):
            with self.assertRaises(ValueError):
                report(log)
