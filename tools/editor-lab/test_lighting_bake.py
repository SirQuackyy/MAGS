"""Offline protocol and capture receipt checks. Does not launch any application."""
import copy
import json
from pathlib import Path
import unittest
import uuid

from lighting_bake import COMMAND, PLANS, STEPS, Peer, plan, sample, verify

EPOCH = "7" * 32
PID = 7381


def frame(index):
    step, slot, mode, quality, review, notice = STEPS[index]
    shown = None if review is None else sample(review, EPOCH)
    ready = shown is not None and not shown["blocker"]
    return dict(step=step, slot=slot, x=47, y=68, mask=[20, 50, 420, 380], mode=mode, quality=quality,
                review=shown, notice=notice, offline=True, ready=ready, confirm=ready,
                dismiss=shown is not None, reviewButton=mode != "Realtime")


def trace(rows):
    lines = ["MAGS_BAKE_OBSERVE " + json.dumps(row) for row in rows]
    lines.insert(8, f"MAGS_BAKE_PREVIEW {PID}")
    return "\n".join(lines + ["MAGS_BAKE_DONE"])


def request(index=None):
    return dict(protocol=1, role="studio", id=str(uuid.uuid4()), command="ping" if index is None else COMMAND,
                timeoutMs=4000 if index is None else 30000,
                args={} if index is None else dict(op="review", editorEpoch=EPOCH, plan=plan(index)))


class BakeRead(unittest.TestCase):
    def setUp(self):
        self.rows = [frame(i) for i in range(len(STEPS))]
        self.peer = Peer(Path("/synthetic/fixture"), EPOCH)

    def test_exact_read_only_exchange(self):
        for i in range(len(PLANS)):
            response = self.peer.reply(request())["result"]
            self.assertEqual(COMMAND in response["commands"], i > 0)
            if i:
                self.assertEqual(self.peer.reply(request(i))["result"], sample(i, EPOCH))
        self.peer.complete()
        self.assertEqual(verify(trace(self.rows), EPOCH, PID)["clicks"], 14)
        with self.assertRaises(RuntimeError):
            self.peer.reply(request())

    def test_rejects_non_read_requests_at_any_position(self):
        for change in [dict(command="lighting_bake"), dict(command="lighting_bake_status"),
                       dict(args={"op": "start"}), dict(command="editor_objects", args={"action": "save"}),
                       dict(role="builder"), dict(args=dict(request(1)["args"], editorEpoch="new")),
                       dict(args=dict(request(1)["args"], plan=plan(3)))]:
            with self.subTest(change=change):
                peer = Peer(Path("/synthetic"), EPOCH)
                peer.reply(request())
                peer.reply(request())
                with self.assertRaises(RuntimeError):
                    peer.reply(dict(request(1), **change))

    def test_refuses_replays_and_incomplete_exchange(self):
        ping = request()
        self.peer.reply(ping)
        with self.assertRaises(RuntimeError):
            self.peer.reply(ping)
        with self.assertRaises(RuntimeError):
            self.peer.complete()

    def test_forbids_ambiguous_or_stale_review_and_clipped_steps(self):
        for i, field, change in [(0, "x", 20), (1, "notice", "none"), (2, "confirm", True),
                                 (4, "notice", "legacy"), (6, "slot", 8), (7, "offline", False),
                                 (7, "review", sample(3, "f" * 32)), (7, "confirm", False),
                                 (8, "review", sample(3, EPOCH)), (8, "ready", True),
                                 (9, "dismiss", False), (10, "reviewButton", True),
                                 (13, "review", sample(3, EPOCH)), (14, "review", sample(5, EPOCH))]:
            with self.subTest(index=i, field=field):
                rows = copy.deepcopy(self.rows)
                rows[i][field] = change
                with self.assertRaises(RuntimeError):
                    verify(trace(rows), EPOCH, PID)

    def test_strict_sequence_preview_pid_and_terminal_marker(self):
        clean = trace(self.rows)
        for bad in [trace(self.rows[:-1]), trace(self.rows[::-1]), trace(self.rows + [self.rows[-1]]),
                    clean.replace(f"PREVIEW {PID}", "PREVIEW 9"), clean.replace("MAGS_BAKE_DONE", ""),
                    clean + "\nMAGS_BAKE_ABORT", clean + "\nMAGS_QA_FORBIDDEN"]:
            with self.assertRaises(RuntimeError):
                verify(bad, EPOCH, PID)


if __name__ == "__main__":
    unittest.main()
