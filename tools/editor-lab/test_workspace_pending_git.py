"""Read real index snapshots through Git, with test-only journal inputs.

The desktop --pending run separately requires a verified GPUI receipt.
"""
import hashlib
import json
import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory
import unittest

from workspace_pending import CASES, INDEX, LOCK, MARKERS, PERMISSIONS, TARGET, capture, prepare


class GitRecoveryTests(unittest.TestCase):
    def test_git_reopens_private_original_and_candidate_without_writes(self):
        with TemporaryDirectory() as tmp:
            scratch = Path(tmp).resolve()
            source = scratch / "producer"
            home = scratch / "home"
            source.mkdir()
            home.mkdir()
            env = dict(PATH="/usr/bin:/bin:/opt/homebrew/bin:/usr/local/bin", HOME=str(home),
                       LANG="C", XDG_CONFIG_HOME=str(home), GIT_CONFIG_NOSYSTEM="1",
                       GIT_CONFIG_GLOBAL=os.devnull, GIT_OPTIONAL_LOCKS="0", GIT_CONFIG_COUNT="1",
                       GIT_CONFIG_KEY_0="core.hooksPath", GIT_CONFIG_VALUE_0=os.devnull,
                       GIT_ALLOW_PROTOCOL="", GIT_TERMINAL_PROMPT="0", GIT_AUTHOR_NAME="Test",
                       GIT_COMMITTER_NAME="Test", GIT_AUTHOR_EMAIL="test@example.invalid",
                       GIT_COMMITTER_EMAIL="test@example.invalid")

            def git(root, *args, data=None):
                return subprocess.run(["git", *args], env=env, cwd=root, check=True, timeout=15,
                                      input=data, stdout=subprocess.PIPE).stdout

            git(source, "init", "--template=", "-b", "scene/lighting", "-q")
            for marker in (*MARKERS, *PERMISSIONS):
                (source / marker).touch(exist_ok=False)
            (source / "Artist.txt").write_bytes(b"Existing work")
            git(source, "add", "--", "Artist.txt")
            git(source, "commit", "-qm", "Known base")
            head = git(source, "rev-parse", "HEAD").strip().decode()
            (source / "Artist.txt").write_bytes(b"Keep this edit")
            doc = source / TARGET
            doc.write_bytes(b"Combined result")
            folder = source / ".git/mags-recovery-abcdef0123456789"
            folder.mkdir(mode=0o700)
            entries, records = [], []
            digest = lambda data: hashlib.sha256(data).hexdigest()
            for i, name in enumerate(("base", "ours", "theirs"), start=1):
                data = name.encode()
                uid = git(source, "hash-object", "-w", "--stdin", data=data).decode().strip()
                records.append(f"100644 {uid} {i}\t{TARGET}\n")
                entries.append(dict(role=name, blob=uid, sha256=digest(data)))
            git(source, "update-index", "--index-info", data="".join(records).encode())
            original = (source / INDEX).read_bytes()
            versions = git(source, "ls-files", "-s")
            git(source, "add", "--", TARGET)
            candidate = (source / INDEX).read_bytes()
            installed = git(source, "ls-files", "-s")
            chosen = git(source, "rev-parse", ":" + TARGET).decode().strip()
            manifest = json.dumps(dict(versions=entries)).encode()
            journal = dict(version=2, branch="scene/lighting", head=head, merge=None,
                           path=TARGET, folder=folder.name, manifest=digest(manifest), blob=chosen,
                           work=digest(doc.read_bytes()), original=digest(original), candidate=digest(candidate))
            for name, data in {"candidate.index": candidate, "before.index": original,
                               "resolution.json": json.dumps(journal).encode(), "manifest.json": manifest,
                               "reviewed-merge.txt": doc.read_bytes()}.items():
                (folder / name).write_bytes(data)
            source_snapshot = capture(source)
            for case in CASES:
                with self.subTest(case=case):
                    copy = scratch / case
                    prepare(source_snapshot, copy, folder.name, case)
                    before = capture(copy)
                    self.assertEqual(git(copy, "rev-parse", "HEAD").decode().strip(), head)
                    self.assertEqual(git(copy, "ls-files", "-s"), installed if case == "installed" else versions)
                    self.assertEqual(git(copy, "cat-file", "blob", chosen), doc.read_bytes())
                    self.assertEqual((copy / "Artist.txt").read_bytes(), b"Keep this edit")
                    self.assertEqual((copy / LOCK).exists(), case != "installed")
                    self.assertEqual(before, capture(copy))
                    self.assertEqual(source_snapshot, capture(source))
