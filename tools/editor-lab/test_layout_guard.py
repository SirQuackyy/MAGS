"""Offline checks of active-window layout receipts. No GUI or preferences writes."""
import json
import unittest

from layout_library import checked_rows


def sample(i, step, focus="main", phase="move", **extra):
    data = dict(step=step, index=i, focus=focus, phase=phase, active=True,
                move=None, remove=None, panel=focus in {"menu", "name", "remove"},
                palette=focus == "palette")
    data.update(extra)
    return "MAGS_LAYOUT " + json.dumps(data) + "\n"


def guard(i, reason, phase="move", step="down"):
    data = dict(index=i, phase=phase, reason=reason, step=step, expected="Menu")
    return "MAGS_LAYOUT_GUARD " + json.dumps(data) + "\n"


class LayoutGuardTests(unittest.TestCase):
    def test_initial_inactive_display_never_counts_as_pass(self):
        for phase in ("move", "save", "restore", "remove", "repair", "check", "float", "dock", "rail"):
            with self.subTest(phase=phase), self.assertRaisesRegex(RuntimeError, "BLOCKED"):
                checked_rows(phase, guard(0, "inactive-display", phase, step="startup"))

    def test_wrong_focus_and_transient_loss_are_failures(self):
        for why in ("interrupted", "wrong-focus", "pending-input", "composition", "lost-window",
                    "inactive-window", "changed-owner", "missing-control", "inactive-display"):
            with self.subTest(why=why), self.assertRaisesRegex(ValueError, why):
                checked_rows("move", sample(0, "ctrl-k") + guard(1, why))

    def test_rejects_wrong_owner_phase_and_missing_focus(self):
        for change in (dict(active=False), dict(active=1), dict(focus="other"),
                       dict(phase="check"), dict(index=2), dict(panel=True)):
            with self.subTest(change=change), self.assertRaises(ValueError):
                checked_rows("move", sample(0, "ctrl-k", **change))
        with self.assertRaisesRegex(ValueError, "disagree"):
            checked_rows("move", guard(2, "wrong-focus"))
        with self.assertRaisesRegex(ValueError, "Legacy"):
            checked_rows("rail", "MAGS_RAIL_GUARD inactive window before 0")

    def test_missed_tab_and_click_stop_before_down(self):
        for key in ("tab", "move-panel"):
            first = sample(0, key, "name")
            for bad in (sample(1, "down", "name"),
                        sample(1, "down", "menu", move="Window(Inspector, true)")):
                with self.assertRaisesRegex(ValueError, "did not open"):
                    checked_rows("move", first + bad)
            with self.assertRaisesRegex(ValueError, "menu-did-not-open"):
                checked_rows("move", first + guard(1, "menu-did-not-open"))

    def test_menu_focus_required_even_on_expected_choice(self):
        with self.assertRaisesRegex(ValueError, "Expected menu"):
            checked_rows("move", sample(0, "tab", "name") +
                         sample(1, "down", "name", move="Window(Hierarchy, true)"))

    def test_rail_rejects_forced_activation(self):
        with self.assertRaisesRegex(ValueError, "requested activation"):
            checked_rows("rail", sample(0, "rail-toggle", phase="rail", rail=dict(activationRequested=True)))

    def test_detach_and_redock_have_opposite_actions(self):
        for phase, arg in (("float", "true"), ("dock", "false")):
            trace = sample(0, "tab", "name", phase) + sample(
                1, "enter", "menu", phase, move=f"Window(Hierarchy, {arg})")
            self.assertEqual(len(checked_rows(phase, trace)), 2)
            with self.assertRaisesRegex(ValueError, "did not open"):
                checked_rows(phase, trace.replace(arg + ")", "wrong)"))

    def test_guard_after_finish_is_not_a_pass(self):
        with self.assertRaisesRegex(ValueError, "changed-owner"):
            checked_rows("move", sample(0, "finish") + guard(1, "changed-owner"))


if __name__ == "__main__":
    unittest.main()
