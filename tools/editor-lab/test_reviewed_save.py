"""Offline evidence checks. These tests never start GPUI or touch a user repository."""
import hashlib
import unittest

import reviewed_save as review

HEAD = "0" * 40


def trace(legacy=False, revised=b"revised\n"):
    if legacy:
        steps = "switch-shell legacy-save external-edit refresh-save finish"
        states = "idle idle preview preview preview"
        fresh = 4
    else:
        steps = ("ctrl-k query enter down up escape review-save external-edit confirm-save "
                 "refresh-save confirm-save escape finish")
        states = "idle idle idle preview preview preview idle preview preview failed preview saved idle"
        fresh = 10
    rows = []
    for i, (step, state) in enumerate(zip(steps.split(), states.split())):
        row = dict(i=i, step=step, state=state, autopilot=False,
                   palette=not legacy and i in (1, 2), legacy=legacy and i > 0,
                   tab="Home" if i < (2 if legacy else 3) else "Workspace")
        if state == "preview":
            binary = not legacy and i == 4
            value = b"\x00\x01\x02" if binary else (revised if i == fresh else b"preview\n")
            row.update(branch="art/pier", count=3, staged=1, parent=HEAD, writable=not legacy,
                       original=not binary and i != fresh, edited=i == fresh, binary=binary,
                       file="Staged.bin" if binary else "Notes.txt", bytes=len(value),
                       sha256=hashlib.sha256(value).hexdigest(), tree=("2" if i == fresh else "1") * 40)
        if state == "failed":
            row["error"] = "Changed"
        if state == "saved":
            row["receipt"] = "3" * 40
        rows.append(row)
    return rows


class EvidenceTests(unittest.TestCase):
    def test_equal_size_or_original_script(self):
        self.assertEqual(len(review.ORIGINAL), len(review.SAME_SIZE))
        for legacy in (False, True):
            for revised in (review.SAME_SIZE, review.REVISED):
                rows = trace(legacy, revised)
                new = review.verify_rows(rows, HEAD, revised, legacy)
                self.assertEqual(new["sha256"], hashlib.sha256(revised).hexdigest())

    def test_same_count_and_size_do_not_validate_stale_or_mixed_bytes(self):
        for legacy in (False, True):
            for field, new in (("sha256", hashlib.sha256(review.ORIGINAL).hexdigest()),
                               ("tree", "1" * 40), ("file", "Other.txt"), ("staged", True),
                               ("bytes", 7), ("branch", "main"), ("parent", "a" * 40)):
                rows = trace(legacy)
                rows[4 if legacy else 10][field] = new
                with self.subTest(legacy=legacy, field=field), self.assertRaises(ValueError):
                    review.verify_rows(rows, HEAD, review.SAME_SIZE, legacy)

    def test_legacy_never_inherits_writer_or_new_shell(self):
        for i, field, value in ((1, "step", "enter"), (2, "writable", True), (2, "legacy", False),
                                (3, "receipt", "0" * 40), (4, "state", "saved"), (2, "tab", "Home")):
            rows = trace(True)
            rows[i][field] = value
            with self.subTest(field=field), self.assertRaises(ValueError):
                review.verify_rows(rows, HEAD, review.SAME_SIZE, True)

    def test_stale_refusal_requires_exact_trace_and_one_receipt(self):
        for i, field, value in ((3, "writable", False), (4, "binary", False), (7, "edited", True),
                                (8, "receipt", "0" * 40), (9, "error", "Busy"), (10, "legacy", True),
                                (11, "receipt", "bad"), (12, "state", "saved"), (1, "i", True)):
            rows = trace()
            rows[i][field] = value
            with self.subTest(index=i, field=field), self.assertRaises(ValueError):
                review.verify_rows(rows, HEAD, review.SAME_SIZE, False)
        with self.assertRaises(ValueError):
            review.verify_rows(trace() + [trace()[-1]], HEAD, review.SAME_SIZE, False)


if __name__ == "__main__":
    unittest.main()
