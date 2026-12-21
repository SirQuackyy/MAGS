"""Protocol fixture and evidence unit tests. No Unity, desktop, or live project."""
from copy import deepcopy
import json
from pathlib import Path
import tempfile
import unittest

from project_move_peer import (DRAFT, EPOCH, FINAL, GUID, Peer, REQUESTS, SOURCE, STEPS, TAKEN,
                               metadata, png, sha, verify)


def sequence(drift=False):
    events = []
    for i, step in enumerate(STEPS):
        form = i in (*range(6, 12), *range(13, 18))
        old = step in ("hold-old", "escape")
        new = step in ("release-old", "guard", "accept")
        selected = SOURCE if 2 <= i < 18 else FINAL if i >= 18 and not drift else None
        focus = "prompt" if step in ("wrong-f2", "focus-pane") else (
            "edit" if step.endswith(("-review", "-path")) else "pane")
        events.append(dict(step=step, i=i, active=True, focus=focus, dirty=False, busy=False,
                           form=form, selected=selected, review=DRAFT if old else FINAL if new else None,
                           collision=step in ("edited-path", "draft-review"), field=31 if old else 32,
                           generation=8 if old else 9, hit=[850, 619] if old or new else None,
                           confirmed=not drift and i >= 18, unconfirmed=drift and i >= 18))
    return events


def trace(events):
    return "".join("MAGS_MOVE_OFFLINE " + json.dumps(row) + "\n" for row in events)


def request(i, action, **args):
    return dict(id=str(i), protocol=1, command="editor_objects", role="studio", timeoutMs=6000,
                args=dict(editorEpoch=EPOCH, action=action, **args))


class OfflineProjectMove(unittest.TestCase):
    def prepare(self, drift=False):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        peer = Peer(Path(temp.name), drift)
        events = sequence(drift)
        self.assertEqual(peer.request(request(0, "snapshot"), "")["fixtureNonce"], peer.nonce)
        replies = []
        for i, (step, destination) in enumerate(REQUESTS):
            args = dict(source=SOURCE, destination=destination, guid=GUID, sha256=sha(png(255)))
            reply = peer.request(request(i + 1, "assetPlan", **args), trace(events[:STEPS.index(step) + 1]))
            replies.append(reply)
        self.assertIsNone(replies[0])
        self.assertEqual(peer.plans, [TAKEN, DRAFT, FINAL])
        peer.check(False)
        return peer, events, replies

    def test_exact_commit_and_forged_retained_importer_receipt(self):
        for drift in (False, True):
            peer, events, replies = self.prepare(drift)
            receipt = peer.request(request(4, "assetMove", **replies[-1]), trace(events[:18]))
            self.assertEqual(receipt["importer"], sha(metadata(GUID)))
            self.assertEqual(sha((peer.root / (FINAL + ".meta")).read_bytes()) != receipt["importer"], drift)
            self.assertEqual(verify(peer, trace(events)), events)
            with self.assertRaises(ValueError):
                peer.request(request(5, "assetMove", **replies[-1]), trace(events[:18]))
            peer.check(True)

    def test_collision_stale_pointer_wrong_token_and_changed_destination_never_move(self):
        peer, events, plans = self.prepare()
        altered = deepcopy(plans[-1])
        altered["plan"]["destination"] = "Assets/Arbitrary.png"
        old_token = deepcopy(plans[-1])
        old_token["token"] = plans[1]["token"]
        wrong_focus = deepcopy(events)
        wrong_focus[17]["focus"] = "prompt"
        for i, (offer, log) in enumerate([(plans[-1], events[:16]), (plans[1], events[:18]),
                                         (altered, events[:18]), (old_token, events[:18]),
                                         (plans[-1], wrong_focus[:18])], 4):
            with self.assertRaises(ValueError):
                peer.request(request(i, "assetMove", **offer), trace(log))
            self.assertEqual(peer.moves, [])
            peer.check(False)

    def test_bad_protocol_or_stale_identity_rejected(self):
        peer, events, plans = self.prepare()
        for i, key, value in [(4, "protocol", 2), (5, "role", "automation"), (6, "timeoutMs", 1000)]:
            wrong = request(i, "assetMove", **plans[-1])
            wrong[key] = value
            with self.assertRaises(ValueError):
                peer.request(wrong, trace(events[:18]))
        peer.check(False)

    def test_evidence_rejects_incomplete_or_misleading_observations(self):
        peer, events, plans = self.prepare(True)
        peer.request(request(4, "assetMove", **plans[-1]), trace(events[:18]))
        for i, key, value in [(3, "focus", "pane"), (8, "collision", False), (10, "generation", 9),
                              (15, "hit", [1, 1]), (15, "field", 31), (16, "generation", 10),
                              (17, "selected", TAKEN), (18, "confirmed", True), (19, "unconfirmed", False)]:
            changed = deepcopy(events)
            changed[i][key] = value
            with self.assertRaises(ValueError):
                verify(peer, trace(changed))
        for bad in [events[:-1], events + [events[-1]]]:
            with self.assertRaises(ValueError):
                verify(peer, trace(bad))

    def test_boundary_rejects_existing_root_or_replacement(self):
        peer, events, plans = self.prepare()
        with self.assertRaises(FileExistsError):
            Peer(peer.root.parent, False)
        (peer.root / ".mags-offline-move").write_text("invalid")
        with self.assertRaises(ValueError):
            peer.request(request(4, "assetMove", **plans[-1]), trace(events[:18]))
        self.assertFalse((peer.root / FINAL).exists())


if __name__ == "__main__":
    unittest.main()
