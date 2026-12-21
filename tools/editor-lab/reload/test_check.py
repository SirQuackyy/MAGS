"""Offline validation of receipt identity and one-shot startup. No Unity calls."""
from pathlib import Path
import sys
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
import check as c


def baseline():
    pid = 9
    nonce = b"1" * 32
    prev, new = "a"*32, "b"*32
    result = dict(mode="EditMode", passed=2, skipped=0, failed=0, inconclusive=0, failures=[])

    def row(epoch, x, y, **data):
        return dict(epochSha=c.sha(epoch.encode()), pid=pid, nonceSha=c.sha(nonce), dirty=True,
                    domainSha=c.sha(("domain"+epoch).encode()), targetSha=x*64, siblingSha=y*64, **data)
    return [result, row(prev,"1","2",angles=[0,25,0,25],otherAngle=0),
            row(prev,"3","4",tokenSha="7"*64,revision=5),
            row(new,"5","6",tokenSha="7"*64,heldAtReload=True,rejected=True,angle=0.,otherAngle=0.),
            pid,prev,new,nonce]


class ReceiptTests(unittest.TestCase):
    def test_exact_handoff(self):
        c.validate_evidence(*baseline())

    def test_refuses_partial_or_foreign_results(self):
        for i, change in ((0,dict(passed=1)),(0,dict(failed=1)),(0,dict(skipped=True)),
                (0,dict(inconclusive=1)),(0,dict(failures=[{}])),(1,dict(otherAngle=.1)),
                (1,dict(angles=[0,25,25,0])),(2,dict(pid=10)),(2,dict(nonceSha="8"*64)),
                (2,dict(revision=0)),(2,dict(domainSha="0"*64)),(3,dict(tokenSha="5"*64)),
                (3,dict(heldAtReload=False)),(3,dict(rejected=False)),(3,dict(targetSha="3"*64)),
                (3,dict(siblingSha="4"*64)),(3,dict(angle=25.)),(3,dict(dirty=False))):
            trial = baseline()
            trial[i].update(change)
            with self.subTest(i=i, change=change), self.assertRaises(ValueError):
                c.validate_evidence(*trial)

    def test_different_bridge_and_managed_domain_both_required(self):
        for key in ("domainSha", "epochSha"):
            trial = baseline()
            trial[3][key] = trial[2][key]
            with self.assertRaises(ValueError):
                c.validate_evidence(*trial)
        trial = baseline()
        trial[-2] = trial[-3]
        with self.assertRaises(ValueError):
            c.validate_evidence(*trial)

    def test_install_never_dispatches_or_reuses_an_open_library(self):
        root=Path("/Lab")
        with patch.object(c, "validate"), patch.object(Path, "iterdir", return_value=iter([root / "existing"])), \
             patch.object(c, "call", side_effect=AssertionError("No mailbox calls")), \
             patch.object(c, "store", side_effect=AssertionError("No writes")), self.assertRaises(ValueError):
            c.install(root)


if __name__ == "__main__":
    unittest.main()
