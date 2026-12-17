"""Offline validation of the optional read-only prerequisite trace."""
import json
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory

from check_components import KEYS, REQUIRED_KEYS, check_shutdown, check_trace, clear_mailbox


def trace(required=True):
    lines = ['MAGS_RECEIPT "select" ok=true ms=2']
    keys = {step: (owner, key) for step, owner, key in KEYS + REQUIRED_KEYS}

    def event(prefix, **kwargs):
        lines.append("MAGS_" + prefix + " " + json.dumps(kwargs))

    def step(name, read=False, page=None):
        if name in keys:
            owner, key = keys[name]
            event("COMPONENT_KEY", step=name, **{"from": owner}, key=key,
                  held=name == "key-held", ime=name == "key-ime")
        elif name not in ("ctrl-3", "search", "cancel-search"):
            lines.append("MAGS_COMPONENT_CLICK " + name)
        if read:
            lines.append('MAGS_RECEIPT "inspect" ok=true ms=4')
        event("COMPONENT_STEP", step=name, revision=9, catalogPage=page,
              field=name in ("component-search", "key-search"), confirm=name in ("key-review", "key-repeat"))

    def observed(name, body):
        event("REQUIRED_PAGE", step=name, revision=9, signature="a" * 64,
              query="UnityEngine.Rigidbody" if body else "UnityEngine.FixedJoint", eligible=body)

    step("ctrl-3")
    step("component-read-box", True)
    step("component-fold", True)
    step("component-search")
    step("cancel-search")
    step("component-search")
    step("search", True, 0)
    step("catalog-next", True, 1)
    step("catalog-prev", True, 0)
    for name, _, _ in KEYS:
        step(name, name in ("key-next", "key-prev"), None if name == "key-close" else int(name == "key-next"))
        if name == "key-search":
            step("search", True, 0)
    if required:
        step("component-search")
        step("search", True, 0)
        observed("source", False)
        step("key-required", True, 0)
        observed("keyboard", True)
        step("key-required-back", True, 0)
        observed("key-back", False)
        step("component-required-rigidbody", True, 0)
        observed("pointer", True)
        step("component-required-back", True, 0)
        observed("button-back", False)
        step("key-required-close")
    step("component-read-box", True)
    event("COMPONENT_BASE", revision=9, page=0, pages=1, signature="b" * 64,
          key="box", trigger=True, write=False)
    event("COMPONENT_DONE", write=False)
    return "\n".join(lines)


class PrerequisiteTrace(unittest.TestCase):
    def test_original_picker_and_extended_read_only_trace_are_distinct(self):
        self.assertEqual(check_trace(trace(False), False, True)[1:], (24, 10))
        self.assertEqual(check_trace(trace(), False, True, True)[1:], (31, 15))
        for legacy, write, keys, required in [(True, False, True, True), (False, False, True, False),
                                               (False, True, True, True), (False, False, False, True)]:
            with self.assertRaises(ValueError):
                check_trace(trace(not legacy), write, keys, required)

    def test_stale_or_wrong_component_hidden_writes_and_blur_are_rejected(self):
        original = trace()
        for before, after in [
            ("UnityEngine.Rigidbody", "UnityEngine.Rigidbody2D"),
            ("UnityEngine.FixedJoint", "UnityEngine.HingeJoint"),
            ('"eligible": true', '"eligible": 1'),
            ("a" * 64, "c" * 64),
            ('"step": "button-back", "revision": 9', '"step": "button-back", "revision": 10'),
            ('"key": "backspace"', '"key": "enter"'),
            ('"step": "key-required", "from": "Row(0)"', '"step": "key-required", "from": "Row(1)"'),
            ("MAGS_COMPONENT_CLICK component-required-rigidbody", "MAGS_COMPONENT_CLICK component-add-rigidbody"),
            ("MAGS_COMPONENT_DONE ", "MAGS_COMPONENT_EDIT {}\nMAGS_COMPONENT_DONE "),
            ("MAGS_COMPONENT_DONE ", "MAGS_COMPONENT_FAILED inactive\nMAGS_COMPONENT_DONE "),
        ]:
            self.assertIn(before, original)
            with self.assertRaises(ValueError, msg=before):
                check_trace(original.replace(before, after, 1), False, True, True)

    def test_receipt_must_be_for_the_timed_input(self):
        lines = trace().splitlines()
        index = lines.index("MAGS_COMPONENT_CLICK component-required-back")
        self.assertTrue(lines[index + 1].startswith("MAGS_RECEIPT"))
        lines[index], lines[index + 1] = lines[index + 1], lines[index]
        with self.assertRaises(ValueError):
            check_trace("\n".join(lines), False, True, True)


class ShutdownProof(unittest.TestCase):
    marker = 'MAGS_INSPECTOR_DRAIN {"workerClosed":true,"updatesEmpty":true,"waitMs":55}'

    def test_historical_trace_readable_but_new_runs_need_the_worker_receipt(self):
        old = trace()
        self.assertEqual(check_trace(old, False, True, True)[1:], (31, 15))
        with self.assertRaises(ValueError):
            check_shutdown(old)
        current = old + "\n" + self.marker
        self.assertEqual(check_trace(current, False, True, True)[1:], (31, 15))
        self.assertEqual(check_shutdown(current)["waitMs"], 55)
        for invalid in [self.marker + "\n" + old, current + "\n" + self.marker,
                        current + '\nMAGS_RECEIPT "inspect" ok=true ms=8',
                        current + "\nMAGS_COMPONENT_FAILED stale"]:
            with self.assertRaises(ValueError):
                check_shutdown(invalid)

    def test_shutdown_requires_actual_closed_worker_and_bounded_wait(self):
        valid = trace() + "\n" + self.marker
        for old, new in [('true', '1'), ('"updatesEmpty":true', '"updatesEmpty":false'),
                         ('"workerClosed":true', '"workerClosed":false'), ('55', '8001'),
                         ('55', '-1'), ('55', 'false'), ('55', '0.1'), ('55', 'null')]:
            with self.assertRaises(ValueError):
                check_shutdown(valid.replace(old, new))

    def test_unclaimed_or_late_replies_remain_intact(self):
        with TemporaryDirectory() as folder:
            root = Path(folder).resolve()
            mb = root / "Library/AgentBridge"
            for d in ["inbox", "outbox"]:
                (mb/d).mkdir(parents=True)
            clear_mailbox(root)
            for d, name in [("inbox", "op.json.taken"), ("inbox", "op.json"), ("outbox", "reply.json")]:
                pending = mb/d/name
                pending.write_bytes(b"unrelated or late")
                with self.assertRaises(ValueError):
                    clear_mailbox(root)
                self.assertEqual(pending.read_bytes(), b"unrelated or late")
                pending.unlink()
            (mb/"outbox").rmdir()
            with self.assertRaises(ValueError):
                clear_mailbox(root)
            (mb/"outbox").symlink_to(mb/"inbox", target_is_directory=True)
            with self.assertRaises(ValueError):
                clear_mailbox(root)


if __name__ == "__main__":
    unittest.main()
