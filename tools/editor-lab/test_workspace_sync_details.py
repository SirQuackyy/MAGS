"""Negative verifier cases for the disconnected native receipt inspector."""
import copy
import unittest

from workspace_sections import verify_details


def sample():
    out = []
    for i, step in enumerate(("click", "repeat", "checkpoint", "inspect", "advance",
                              "hide", "inspect-again", "show", "return")):
        state = "confirmed" if i > 2 else ("idle" if not i else "pending")
        details = None
        if i > 2:
            expanded = i not in (3, 6)
            details = dict(
                expanded=expanded, warning=True, visible=True,
                process="Adapter finished and acknowledged sync" if expanded else None,
                limits=("The adapter supplies no service-accepted manifest digest, "
                        "archive commit or device delivery receipt.") if expanded else None,
                observation="Before 7  ·  Manual 8  ·  Last watch " + ("7" if i < 5 else "11"),
                title="Last watch reported " + ("an older" if i < 5 else "a newer") + " checkpoint",
            )
        seen = dict(disabled=i in (1, 2), attempts=min(i, 1), details=details, state=state,
                    receipt=i > 2, connected=False)
        row = dict(step=step, mainFocus=True, online=False, observed=seen, source="simulation")
        out.append((11 if i == 8 else 2, row))
    return out


class InspectorEvidence(unittest.TestCase):
    def test_distinct_heads_and_navigation(self):
        verify_details(sample())

    def test_rejects_repeated_or_out_of_order_actions(self):
        data = sample()
        for rows in [data[:-1], data[:4] + data[3:], data[::-1], data[:-1] + [(2, data[-1][1])]]:
            with self.assertRaises(ValueError):
                verify_details(rows)

    def test_no_missing_limits_stale_paint_extra_attempt_or_inactive_window(self):
        for i, changes in [
            (5, dict(observation="Before 7  ·  Manual 11  ·  Last watch 11")),
            (5, dict(title="Last watch reported an older checkpoint")),
            (8, dict(limits=None)), (7, dict(process=None)), (6, dict(expanded=True)),
            (3, dict(visible=False)), (8, dict(warning=False)),
        ]:
            data = sample()
            data[i][1]["observed"]["details"].update(changes)
            with self.subTest(changes=changes), self.assertRaises(ValueError):
                verify_details(data)
        for changes in [dict(mainFocus=False), dict(online=True), dict(source="live")]:
            data = sample()
            data[5][1].update(changes)
            with self.assertRaises(ValueError):
                verify_details(data)
        data = sample()
        for changes in [dict(attempts=True), dict(attempts=2), dict(connected=True)]:
            copy_data = copy.deepcopy(data)
            copy_data[4][1]["observed"].update(changes)
            with self.assertRaises(ValueError):
                verify_details(copy_data)
