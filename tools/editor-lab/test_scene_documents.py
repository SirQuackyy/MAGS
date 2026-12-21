"""Display-independent peer/verifier preflight. Does not launch MAGS or Unity."""
import json
from pathlib import Path
import unittest
from scene_documents import EPOCH, LEGACY, STEPS, Peer, check_native_guard, state, verify


def event(i, step, index, legacy=False):
    shown = state(index, legacy)
    return dict(i=i, step=step, field=i in (4, 5, 6), active=True, panel="Scene", connected=step != "lost",
                held=step.startswith("busy-") or step == "lost", busy=step.startswith("busy-"),
                revision=shown["revision"], tree=shown["treeRevision"], scene=shown["activeScene"],
                dirty=shown["dirty"], ticket=shown.get("sceneSet"), unconfirmed=step == "lost",
                unsupported=legacy and i >= 8, cancelled=not legacy and i in (9, 11))


def sample(legacy=False):
    peer = Peer(Path("/fixture"), legacy)
    trace = ""

    def request(args, timeout=6000, command="editor_objects"):
        packet = dict(id=str(len(peer.seen)), protocol=1, role="studio", command=command,
                      args=args, timeoutMs=timeout)
        return peer.request(packet, trace, 5000)

    request({}, 4000, "ping")
    snapshot = dict(action="snapshot", editorEpoch=EPOCH)
    request(snapshot)
    request(dict(action="status", editorEpoch=EPOCH, componentOverview=True))
    schedule = {7: ("openScene", "cancelled"), 9: ("newScene", "cancelled"),
                11: ("newScene", "created"), 12: ("openScene", "opened"), 13: ("openScene", "cancelled")}
    index = 0
    for i, step in enumerate(LEGACY if legacy else STEPS):
        if step.startswith("busy-"):
            continue
        trace += "MAGS_DOCUMENTS " + json.dumps(event(i, step, index, legacy)) + "\n"
        if legacy or i not in schedule:
            continue
        action, outcome = schedule[i]
        s = state(index)
        reply, delay = request(dict(action=action, expectedEpoch=EPOCH, editorEpoch=EPOCH, sceneDocuments=1,
                                    sceneSet=s["sceneSet"], activeScene=s["activeScene"], issuedMs=4990,
                                    revision=s["revision"], treeRevision=s["treeRevision"],
                                    id=(s["selection"] or {}).get("id")), 120000)
        assert reply["documentOutcome"] == outcome and delay > 0
        if index < 2:
            trace += "MAGS_DOCUMENTS " + json.dumps(event(i+1, STEPS[i+1], index)) + "\n"
        peer.publish_receipt(2.)
        peer.pulse(2.5)
        status, _ = request(dict(action="status", editorEpoch=EPOCH), 1500)
        if step == "restart":
            assert status["epoch"] != EPOCH
            continue
        index += 1
        request(snapshot)
        ok = str(outcome != "cancelled").lower()
        trace += f'MAGS_RECEIPT "{action}" ok={ok} ms=2800\n'
    return peer, trace


def candidate():
    s = state(0)
    args = dict(action="openScene", expectedEpoch=EPOCH, editorEpoch=EPOCH, sceneDocuments=1, issuedMs=1000,
                sceneSet=s["sceneSet"], activeScene=s["activeScene"], revision=7, treeRevision=2, id="fixture-1")
    return dict(id="one", protocol=1, role="studio", command="editor_objects", args=args, timeoutMs=120000)


class SceneDocuments(unittest.TestCase):
    def test_modern_and_old_bridge_samples(self):
        for legacy in [False, True]:
            peer, trace = sample(legacy)
            self.assertEqual(len(verify(peer, trace)), 10 if legacy else 15)

    def test_misleading_native_traces(self):
        peer, trace = sample()
        for before, after in [
            ('"active": true', '"active": false'), ('"field": false', '"field": true'),
            ('"cancelled": true', '"cancelled": false'), ('"held": true', '"held": false'),
            ('"busy": true', '"busy": false'), ('"step": "held-new"', '"step": "cmd-n"'),
            ('"revision": 7', '"revision": 99'), ('"unconfirmed": true', '"unconfirmed": false'),
            ('"panel": "Scene"', '"panel": "Game"'), ('ok=false', 'ok=true'), ('ms=2800', 'ms=100'),
            ('"dirty": true', '"dirty": false'), ('"connected": false', '"connected": true'),
            ('"tree": 2', '"tree": 3'), ('"ticket": "aaaa', '"ticket": "bbbb'),
            ('MAGS_RECEIPT', 'HIDDEN_RECEIPT'), ('MAGS_DOCUMENTS ', 'HIDDEN '),
        ]:
            with self.subTest(before=before), self.assertRaises(ValueError):
                verify(peer, trace.replace(before, after, 1))

    def test_environment_block_requires_actual_deactivation(self):
        with self.assertRaisesRegex(RuntimeError, "BLOCKED"):
            check_native_guard("MAGS_DOCUMENTS_FAILED inactive display")
        guard = dict(step="cmd-n", active=False, root=True, field=False, cancelled=True)
        def trace(reason):
            return "MAGS_DOCUMENTS_GUARD " + json.dumps(guard) + "\nMAGS_DOCUMENTS_FAILED " + reason
        with self.assertRaisesRegex(RuntimeError, "BLOCKED"):
            check_native_guard(trace("inactive window at cmd-n"))
        with self.assertRaises(ValueError):
            check_native_guard("MAGS_DOCUMENTS_FAILED inactive display or wrong focus at cmd-n")
        guard.update(active=True, root=False)
        for reason in ["wrong focus at cmd-n", "inactive window at cmd-n", "inactive display"]:
            with self.subTest(reason=reason), self.assertRaises(ValueError):
                check_native_guard(trace(reason))
        with self.assertRaises(ValueError):
            check_native_guard("MAGS_DOCUMENTS_GUARD " + json.dumps(guard))

    def test_denied_wire_fields_and_wrong_focus(self):
        for key, bad in [("path", "Assets/Other.unity"), ("skipSave", True), ("sceneDocuments", 0),
                         ("id", None), ("expectedEpoch", "old"), ("editorEpoch", "other"),
                         ("treeRevision", 0), ("revision", 3), ("action", "newScene"),
                         ("activeScene", ""), ("issuedMs", -6000), ("sceneSet", "f"*32)]:
            peer = Peer(Path("/fixture"))
            peer.pending = None
            req = candidate()
            req["args"][key] = bad
            with self.subTest(key=key), self.assertRaises(ValueError):
                peer.request(req, "MAGS_DOCUMENTS " + json.dumps(event(7, "ctrl-o", 0)), 1000)
        for step in ("held-new", "field-open", "ime-open", "busy-open"):
            peer = Peer(Path("/fixture"))
            peer.pending = None
            with self.subTest(step=step), self.assertRaises(ValueError):
                peer.request(candidate(), "MAGS_DOCUMENTS " + json.dumps(event(7, step, 0)), 1000)

    def test_no_replay_while_held_or_after_restart(self):
        trace = "MAGS_DOCUMENTS " + json.dumps(event(7, "ctrl-o", 0))
        for gate in ("chooser", "heartbeat", "probe", "lost", "snapshot"):
            peer = Peer(Path("/fixture"))
            peer.pending = gate
            with self.subTest(gate=gate), self.assertRaises(ValueError):
                peer.request(candidate(), trace, 1000)
        peer = Peer(Path("/fixture"))
        peer.pending = "chooser"
        with self.assertRaises(ValueError):
            peer.pulse(1.)
        peer.publish_receipt(2.)
        with self.assertRaises(ValueError):
            peer.pulse(2.49)


if __name__ == "__main__":
    unittest.main()
