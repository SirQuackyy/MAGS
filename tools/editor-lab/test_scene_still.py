"""Offline protocol and receipt checks. Neither desktop nor Unity is launched."""
import json
from pathlib import Path
import unittest

import scene_still as lab


def fixture(case):
    old = case == "legacy"
    missing = case == "missing"
    lines = []
    for i, step in enumerate(lab.STEPS):
        active = 0 < i < 7 and not missing
        surface = "missing" if i and missing else "empty" if not active else "camera" if old else "saved"
        row = dict(step=step, surface="fallback-" + surface, split=i in (3, 4), modern=not old,
                   visible=active, live=old and active, saved=active and not old, missing=missing and i > 0,
                   button="Hide still" if active else "Still" if old else "Saved still", open=True,
                   requests=1 if i >= 6 else 0, capture=False, play=False, dirty=False, freshGame=False,
                   handoff=(lab.CHANGED if case == "retired" else lab.HANDOFF) if i == 6 else None)
        lines.append(lab.PREFIX + json.dumps(row))
        if i == 5 and case != "retired":
            lines.append("MAGS_STILL_HANDOFF verified")
    lines.append("MAGS_STILL_DONE")
    actions = ["ping", "scene_graph", "status", "screenshot", "ping"] if old else ["ping", "snapshot", "status", "ping"]
    return "\n".join(lines), actions


class FallbackChecks(unittest.TestCase):
    def test_four_complete_trajectories(self):
        for case in lab.CASES:
            self.assertEqual(len(lab.verify(case, *fixture(case))), 8)

    def test_reject_live_claims_stale_handoff_and_extra_actions(self):
        trace, actions = fixture("saved")
        for a, b in (('"capture": false', '"capture": true'), ('"open": true', '"open": false'),
                     ('"saved": true', '"saved": false'), ('"split": true', '"split": false'),
                     ('"dirty": false', '"dirty": 0'), ('"freshGame": false', '"freshGame": true'),
                     ("fallback-saved", "fallback-camera"), ("MAGS_STILL_DONE", ""),
                     ("MAGS_STILL_HANDOFF verified", "MAGS_STILL_FAILED")):
            with self.subTest(a=a), self.assertRaises(ValueError):
                lab.verify("saved", trace.replace(a, b, 1), actions)
        for bad in (actions[:-1], actions + ["ping"], actions + ["pick"], actions + ["screenshot"]):
            with self.assertRaises(ValueError):
                lab.verify("saved", trace, bad)
        with self.assertRaises(ValueError):
            lab.verify("retired", trace, actions)
        with self.assertRaises(ValueError):
            lab.verify("legacy", fixture("legacy")[0], ["ping", "scene_graph", "ping"])

    def test_peer_rejects_writes_replay_wrong_role_and_unsupported_capture(self):
        peer = lab.Peer(Path("Test"), "saved")

        def request(key, cmd, args, role="studio"):
            return peer.answer(dict(id=key, protocol=1, role=role, command=cmd, args=args))

        request("1", "ping", {})
        request("2", "editor_objects", dict(editorEpoch=lab.EPOCH, action="snapshot"))
        for args in (("2", "ping", {}), ("3", "ping", {}, "worker"), ("4", "screenshot", {}),
                     ("5", "editor_objects", dict(editorEpoch=lab.EPOCH, action="pick")),
                     ("6", "play_mode", dict(action="enter")),
                     ("7", "editor_objects", dict(editorEpoch="stale", action="status", componentOverview=True))):
            with self.assertRaises(ValueError):
                request(*args)
        self.assertEqual(peer.actions, ["ping", "snapshot"])

    def test_epoch_loss_and_legacy_screenshot_are_independent(self):
        def send(peer, key, cmd, **args):
            return peer.answer(dict(id=key, protocol=1, role="studio", command=cmd, args=args))

        old = lab.Peer(Path("Test"), "legacy")
        self.assertNotIn("epoch", send(old, "1", "ping"))
        send(old, "2", "scene_graph", includeComponents=False)
        send(old, "3", "play_mode", action="status")
        send(old, "4", "screenshot", view="camera", width=1280, height=720)
        with self.assertRaises(ValueError):
            send(old, "5", "screenshot", view="camera", width=1280, height=720)
        self.assertNotIn("epoch", send(old, "6", "ping"))
        new = lab.Peer(Path("Test"), "retired")
        self.assertEqual(send(new, "1", "ping")["epoch"], lab.EPOCH)
        send(new, "2", "editor_objects", action="snapshot", editorEpoch=lab.EPOCH)
        self.assertNotEqual(send(new, "3", "ping")["epoch"], lab.EPOCH)


if __name__ == "__main__":
    unittest.main()
