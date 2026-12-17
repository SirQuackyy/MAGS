"""Strict offline verifier tests. No subprocess or application launch."""
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

import json_report as r


def log(edit=None):
    rows = []
    for i, step in enumerate(r.STEPS):
        row = r.expected(step, [284 + i, 373] if step[-1] else None)
        if edit is not None:
            edit(row)
        rows.append("MAGS_JSON " + json.dumps(row, sort_keys=True, separators=(",", ":")))
    rows.insert(7, r.MARKER)
    return "\n".join(rows + [r.DONE])


class JsonReport(unittest.TestCase):
    def test_manifest_source_bytes_and_mode(self):
        with TemporaryDirectory() as tmp:
            out = Path(tmp).resolve() / "Proof"
            lab, env = r.prepare(out, 500)
            before = r.sources(lab)
            self.assertEqual(env["MAGS_DISABLE_STREAM"], "1")
            self.assertEqual(env["MAGS_CHECK_INPUT"], "repeat")
            self.assertEqual(env["MAGS_CHECK_JSON_REPORT"], "1")
            self.assertNotIn("MAGS_REVIEW_FIXTURE", env)
            self.assertNotIn("MAGS_CHECK_FILE_REPORT", env)
            with self.assertRaises(ValueError):
                r.prepare(out, 2000)
            self.assertEqual(before, r.sources(lab))
            path = lab / "Assets" / r.A
            old = path.read_bytes()
            path.write_bytes(old.replace(b"Harbor", b"Garden"))
            with self.assertRaises(ValueError):
                r.sources(lab)
            path.write_bytes(old)
            self.assertNotEqual(before, r.sources(lab))
            path.unlink()
            path.symlink_to(lab / "Assets" / r.B)
            with self.assertRaises(ValueError):
                r.sources(lab)

    def test_source_pins_match_native(self):
        root = Path(__file__).resolve().parents[2]
        driver = (root / "crates/gamedev-studio/src/app/editor/outputs/repeat_input/json_report.rs").read_text()
        for name in (r.A, r.B):
            length, digest = r.identity(name)
            self.assertIn(digest, driver)
            self.assertIn(f"Assets/{name}", driver)
            self.assertIn(f"{length},", driver)
        for name, *_, control in r.STEPS:
            self.assertIn(f'("{name}", "{control}")', driver)

    def test_navigation_and_empty_inputs_never_reveal_private_values(self):
        text = log()
        self.assertNotIn(r.CANARY, text)
        self.assertEqual(len(r.verify(text)), 17)
        self.assertEqual(r.expected(r.STEPS[7], None)["report"]["valueSha256"],
                         "5e953490a9e5b52669cea43615d1a9db654bf6a16cf8c7b6ca241e3cf7ebf21b")
        self.assertEqual(r.expected(r.STEPS[8], None)["report"]["valueSha256"], r.hashlib.sha256(b"72").hexdigest())

    def test_wrong_owner_page_chunk_row_hit_or_restore_fails(self):
        cases = [
            ("other", "oldClickRejected", False), ("finish", "oldClickRejected", 1),
            ("replace", "fileSha256", r.identity(r.B)[1]), ("fields", "hit", [0, 0]),
            ("root", "control", "json-next"), ("detail", "page", 0), ("next", "pages", 2),
            ("chunk", "chunkSha256", "0" * 64), ("damage", "hidden", 0),
            ("back-list", "path", [0]), ("back-detail", "valueSha256", "1" * 64),
        ]
        for step, key, wrong in cases:
            def change(row):
                if row["step"] == step:
                    (row if key in row else row["report"])[key] = wrong
            with self.subTest(step=step), self.assertRaises(ValueError):
                r.verify(log(change))

    def test_missing_reordered_duplicate_or_unexpected_activity_is_blocked(self):
        text = log()
        lines = text.splitlines()
        for bad in (text + "\n" + r.CANARY, text + "\npanicked at", text + "\nMAGS_INPUT_GUARD wrong",
                    text + "\n" + r.DONE, text.replace(r.MARKER, ""), text.replace("MAGS_JSON ", 'MAGS_JSON {"hit":0,', 1),
                    "\n".join([lines[1], lines[0], *lines[2:]]), "\n".join(lines[:-2])):
            with self.assertRaises(ValueError):
                r.verify(bad)


if __name__ == "__main__":
    unittest.main()
