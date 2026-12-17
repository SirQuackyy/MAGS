"""Regression tests for the isolated merge screen evidence verifier."""

import unittest
from MergeSimulator import STAGES, verify


class ReceiptTests(unittest.TestCase):
    def row(self, index):
        name,enabled,held,reason,reads,posts=STAGES[index]
        return dict(stage=name,enabled=enabled,held=held,reason=reason,
                    reads=reads,posts=posts,ticketHash="d"*64 if posts else "")

    def test_all_screens_share_one_attempt(self):
        ticket=None
        for index,stage in enumerate(STAGES):
            ticket=verify(stage,self.row(index),ticket)
        self.assertEqual(ticket,"d"*64)
        self.assertEqual(len(STAGES),8)

    def test_hold_fails_on_replay_or_edited_identity(self):
        for change in (dict(posts=2),dict(ticketHash="a"*64),dict(held=False),dict(enabled=True),
                       dict(reason="exactStale"),dict(reads=4),dict(enabled=0),dict(posts=True)):
            with self.subTest(change=change),self.assertRaises(RuntimeError):
                verify(STAGES[6],dict(self.row(6),**change),"d"*64)

    def test_changed_head_does_not_allow_approval_or_another_fetch(self):
        for change in (dict(enabled=True),dict(posts=1),dict(reads=2),dict(reason="")):
            with self.subTest(change=change),self.assertRaises(RuntimeError):
                verify(STAGES[1],dict(self.row(1),**change),None)

    def test_missing_identity_and_incorrect_preview(self):
        for index,change in [(4,dict(ticketHash="")),(2,dict(reason="lfsSize")),(2,dict(reads=4))]:
            with self.subTest(change=change),self.assertRaises(RuntimeError):
                verify(STAGES[index],dict(self.row(index),**change),None)


if __name__=="__main__":
    unittest.main()
