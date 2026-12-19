import unittest
from fly.paints import minimum_second, report, sustained_motion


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

    def test_floor_uses_every_moving_phase_and_ignores_release(self):
        moving = ("forward", "diagonal", "strafe", "back", "left", "opposed", "forward-again", "held")
        paints = {phase: {"min_rolling_second": 30} for phase in moving}
        paints["keys-up"] = {"min_rolling_second": None}
        paints["escape"] = {"min_rolling_second": 0}
        self.assertTrue(sustained_motion(paints, 30)["passed"])
        paints["opposed"]["min_rolling_second"] = 29
        result = sustained_motion(paints, 30)
        self.assertFalse(result["passed"])
        self.assertEqual(result["rolling_second_floors"]["opposed"], 29)
        paints["opposed"]["min_rolling_second"] = 30
        paints["held"]["min_rolling_second"] = None
        self.assertFalse(sustained_motion(paints, 30)["passed"])
