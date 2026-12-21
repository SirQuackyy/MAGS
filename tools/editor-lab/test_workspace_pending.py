"""Offline fixture and verifier tests. The GPUI executable never runs here."""
import hashlib
import json
import os
from pathlib import Path
import tempfile
import unittest

from workspace_pending import CASES, INDEX, LOCK, MARKERS, PENDING, PERMISSIONS, TARGET, capture, prepare, verify

FOLDER = "mags-recovery-1234567890ABCDEF"


def sample(choice="merged"):
    sha = lambda b: hashlib.sha256(b).hexdigest()
    head = "0" * 40
    before, after = b"index before", b"index after"
    entries = [dict(role=role, blob=str(i) * 40, sha256=sha(role.encode()))
               for i, role in enumerate(["base", "ours", "theirs", "merged"], 1)]
    manifest = json.dumps(dict(versions=entries[:3])).encode()
    chosen, = [item for item in entries if item["role"] == choice]
    journal = dict(version=2 if choice == "merged" else 1, merge=None, branch="scene/lighting",
                   path=TARGET, folder=FOLDER, manifest=sha(manifest), head=head,
                   blob=chosen["blob"], work=chosen["sha256"], original=sha(before), candidate=sha(after))
    f = ".git/" + FOLDER + "/"
    data = {".git/HEAD": b"ref: refs/heads/scene/lighting\n",
            ".git/refs/heads/scene/lighting": (head + "\n").encode(), INDEX: after,
            TARGET: choice.encode(), f + "manifest.json": manifest,
            f + "resolution.json": json.dumps(journal).encode(),
            f + "before.index": before, f + "candidate.index": after}
    if choice == "merged":
        data[f + "reviewed-merge.txt"] = b"merged"
    data.update({p: b"" for p in (*MARKERS, *PERMISSIONS)})
    return {p: (v, None) for p, v in data.items()}


def rows_for(case, journal, versions):
    known = case != "unknown"
    expected = {k: journal[k] for k in ("head", "blob", "manifest", "work", "original", "candidate")}
    expected["lock"] = case == "prepared"
    rows = []
    steps = (["ctrl-0", "inspect-interrupted-copy", "up", "down", "recovery-back", "finish"]
             if known else ["ctrl-0", "right", "finish"])
    for i, key in enumerate(steps):
        index, = [n for n, v in enumerate(versions) if journal["blob"] == v[1]]
        if i == 3:
            index -= 1
        browsing = known and i in (2, 3, 4)
        proof = dict(state=case, linked=known and not browsing, withheld=not known,
                     evidence=dict(expected) if known else None)
        rows.append(dict(step=key, tab="Workspace" if i else "Home", view=int(not known and i == 2),
                         receipt=False, recovery=["idle", 0, None], proposal=None, staged=None,
                         resolution="idle", stages=None, conflicts=4 if case == "installed" else 5,
                         archive=[len(versions), index, 0, 0] if browsing else None,
                         savedPreview=versions[index] if browsing else None,
                         interruption=proof if i else None))
    return rows


def log(rows):
    return "".join("MAGS_CONFLICT " + json.dumps(item) + "\n" for item in rows)


class PendingTests(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.dest = Path(scratch.name)

    def test_exact_copies_and_verification_for_both_sides_and_edited_result(self):
        for choice in ("ours", "theirs", "merged"):
            for case in CASES:
                lab = self.dest / (choice + "-" + case)
                src = sample(choice)
                j, versions = prepare(src, lab, FOLDER, case)
                files = capture(lab)
                self.assertFalse(any(m in files for m in PERMISSIONS))
                self.assertEqual(files[INDEX][0], b"index after" if case == "installed" else b"index before")
                self.assertEqual(files.get(LOCK, (None,))[0],
                                 {"prepared": b"index after", "unknown": b"foreign index lock"}.get(case))
                self.assertEqual(json.loads(files[PENDING][0]), j)
                self.assertEqual(src, sample(choice))
                self.assertEqual(verify(case, log(rows_for(case, j, versions)), j, versions),
                                 3 if case == "unknown" else 6)

    def test_refuses_missing_marker_previous_operation_wrong_branch_and_changed_index(self):
        for i, key in enumerate([*MARKERS, *PERMISSIONS, ".git/HEAD", INDEX, TARGET, LOCK, PENDING]):
            src = sample()
            src[key] = (b"altered", None)
            with self.assertRaises(RuntimeError):
                prepare(src, self.dest / str(i), FOLDER, "installed")
            self.assertFalse((self.dest / str(i)).exists())

    def test_no_hot_reuse_shared_files_or_redirected_destination(self):
        lab = self.dest / "fresh"
        prepare(sample(), lab, FOLDER, "installed")
        locked = capture(lab)
        with self.assertRaises(FileExistsError):
            prepare(sample(), lab, FOLDER, "installed")
        self.assertEqual(locked, capture(lab))
        with self.assertRaises(RuntimeError):
            prepare(sample(), self.dest / "escape", "../bad", "installed")
        os.link(lab / TARGET, self.dest / "other")
        with self.assertRaises(RuntimeError):
            capture(lab)
        (self.dest / "other").unlink()
        (lab / "link").symlink_to(lab / TARGET)
        with self.assertRaises(RuntimeError):
            capture(lab)

    def test_rejects_mixed_receipts_missing_navigation_and_reissued_actions(self):
        j, versions = prepare(sample(), self.dest / "known", FOLDER, "prepared")
        for fn in [
            lambda rows: rows.pop(4),
            lambda rows: rows.insert(1, rows[1]),
            lambda rows: rows[2].update(savedPreview=versions[0]),
            lambda rows: rows[3].update(archive=[4, 3, 0, 0]),
            lambda rows: rows[1]["interruption"].update(linked=False),
            lambda rows: rows[1]["interruption"].update(state="installed"),
            lambda rows: rows[2]["interruption"]["evidence"].update(lock=False),
            lambda rows: rows[3]["interruption"]["evidence"].update(manifest="other"),
            lambda rows: rows[-1].update(staged=["a", "b", "c"]),
            lambda rows: rows[0].update(recovery=["busy", 0, None]),
        ]:
            rows = rows_for("prepared", j, versions)
            fn(rows)
            with self.assertRaises(RuntimeError):
                verify("prepared", log(rows), j, versions)
        for extra in ["MAGS_GIT_COMPARE ", "MAGS_RECEIPT", TARGET, FOLDER, "Joint lighting decision"]:
            with self.assertRaises(RuntimeError):
                verify("prepared", log(rows_for("prepared", j, versions)) + extra, j, versions)

    def test_invalid_lock_never_claims_identity_or_enables_deep_link(self):
        j, versions = prepare(sample(), self.dest / "foreign", FOLDER, "unknown")
        for field, value in [("linked", True), ("withheld", False), ("evidence", j), ("state", "prepared")]:
            rows = rows_for("unknown", j, versions)
            rows[-1]["interruption"][field] = value
            with self.assertRaises(RuntimeError):
                verify("unknown", log(rows), j, versions)


if __name__ == "__main__":
    unittest.main()
