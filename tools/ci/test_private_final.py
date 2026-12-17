"""Synthetic signed-origin admission and exact handoff. Never runs gh or native code."""

import base64
import copy
import hashlib
import json
import os
import shutil
import subprocess
import sys
import tempfile
import textwrap
import time
import unittest
from pathlib import Path
from unittest.mock import patch

import private_final as final

SOURCE = "a" * 40
PROJECT = "CURRENT_PROJECT_VERSION = 76;\n" * 2
WORKFLOW = Path(__file__).resolve().parents[2] / final.FINAL


def put(path, data):
    path.parent.mkdir(parents=True, exist_ok=True)
    payload = data if isinstance(data, bytes) else json.dumps(data).encode()
    path.write_bytes(payload)
    return hashlib.sha256(payload).hexdigest()


class TestOrigin(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.original = self.root / "original"
        self.returned = self.root / "returned"
        self.stage = self.root / "stage"
        self.env = {
            "GITHUB_REPOSITORY": final.REPO,
            "GITHUB_REF": "refs/heads/main",
            "GITHUB_SHA": SOURCE,
            "GITHUB_REF_PROTECTED": "true",
            "GITHUB_EVENT_NAME": "workflow_dispatch",
            "CLIENT_SHA": SOURCE,
            "BUILD": "76",
            "PREFLIGHT_RUN": "123",
            "RETURN_RUN": "456",
            "RETURN_WORKFLOW": ".github/workflows/attended-return.yml",
            "APPLE_TEAM": "A123456789",
            "WINDOWS_PUBLISHER_SHA256": "7" * 64,
        }
        self.lock = {"source": SOURCE, "build": 76, "preflightRun": "123"}
        for key in ("origin", "release", "device"):
            self.env[key.upper() + "_KEY_SHA256"] = put(
                self.returned / (key + ".pem"), key.encode()
            )
        put(self.returned / "origin.sig", b"approved")
        now = int(time.time())
        self.index = {
            "format": 1,
            **self.lock,
            "issuedAt": now - 10,
            "expiresAt": now + 3600,
            "roles": {},
        }
        for role in final.ROLES:
            name = final.name(role, self.lock)
            folder = self.original / role
            received = self.returned / role
            initial = put(folder / name, ("development " + role).encode())
            row = {
                "name": name,
                "inputSha256": initial,
                "sha256": put(received / name, ("returned " + role).encode()),
                "signatureSha256": put(received / "archive.sig", b"approved"),
            }
            statement = {
                "predicateType": final.SLSA,
                "subject": [{"name": name, "digest": {"sha256": initial}}],
                "predicate": {
                    "runDetails": {
                        "metadata": {
                            "invocationId": "https://github.com/"
                            + final.REPO
                            + "/actions/runs/123/attempts/1"
                        }
                    }
                },
            }
            if role == "iOS":
                row["deviceReportSha256"] = put(
                    received / "device.json", b"verified lab result"
                )
                row["deviceSignatureSha256"] = put(received / "device.sig", b"approved")
            else:
                row["manifestSha256"] = "4" * 64
            row["inputAttestationSha256"] = self.bundle(role, statement)
            put(folder / "artifact.json", final.record(role, self.lock, initial))
            put(
                folder / (role + ".preflight.json"),
                {
                    "role": role,
                    "build": 76,
                    "sha256": initial,
                    "inventory": "passed",
                    "qualification": "preflight-only",
                    "production": False,
                },
            )
            self.index["roles"][role] = row
        self.pin()
        self.assertEqual(final.policy(self.env, SOURCE, PROJECT), self.lock)

    def bundle(self, role, statement):
        return put(
            self.original / role / (role + ".jsonl"),
            {
                "dsseEnvelope": {
                    "payload": base64.b64encode(json.dumps(statement).encode()).decode()
                }
            },
        )

    def pin(self):
        sha = put(self.returned / "origin.json", self.index)
        self.env.update(ORIGIN_SHA256=sha, APPROVED_ORIGIN_SHA256=sha)

    @staticmethod
    def signed(path, key, sig, pin):
        if sig.read_bytes() != b"approved" or final.native.digest(key) != pin:
            raise ValueError("untrusted signature")

    @staticmethod
    def mock_key(*args):
        return args[4].read_bytes(), b""

    def admit(self):
        with (
            patch.object(final.native, "signed", side_effect=self.signed),
            patch.object(final.native, "command", side_effect=self.mock_key),
            patch.object(final, "original_manifest", return_value=b"manifest"),
            patch.object(final.native.companion, "inventory"),
            patch.object(final.subprocess, "run") as gh,
        ):
            plan = final.admit(
                self.original, self.returned, self.stage, self.lock, self.env
            )
            self.assertEqual(gh.call_count, 4)
            for call in gh.call_args_list:
                args = call.args[0]
                self.assertIn(final.REPO + "/" + final.BASE, args)
                self.assertIn("--deny-self-hosted-runners", args)
                self.assertEqual(args[args.index("--source-digest") + 1], SOURCE)
            return plan

    def test_protected_manual_exact_source_and_build_only(self):
        for override in (
            {"GITHUB_REPOSITORY": "other/client"},
            {"GITHUB_REF": "refs/heads/dev"},
            {"GITHUB_SHA": "b" * 40},
            {"GITHUB_EVENT_NAME": "push"},
            {"GITHUB_REF_PROTECTED": "false"},
            {"BUILD": "75"},
            {"RETURN_WORKFLOW": final.BASE},
            {"RETURN_WORKFLOW": final.FINAL},
            {"PREFLIGHT_RUN": "456"},
            {"ORIGIN_SHA256": "0" * 64},
            {"DEVICE_KEY_SHA256": self.env["RELEASE_KEY_SHA256"]},
        ):
            with self.subTest(override=override), self.assertRaises(ValueError):
                final.policy({**self.env, **override}, SOURCE, PROJECT)
        repo = {"full_name": final.REPO, "private": True}
        run = {
            "id": 123,
            "head_sha": SOURCE,
            "head_branch": "main",
            "path": final.BASE,
            "repository": repo,
            "head_repository": repo,
            "status": "completed",
            "conclusion": "success",
            "event": "workflow_dispatch",
        }
        final.verify_run(run, "123", final.BASE, SOURCE)
        for override in (
            {"conclusion": "failure"},
            {"event": "pull_request"},
            {"id": 124},
            {"head_sha": "c" * 40},
            {"head_repository": {"full_name": final.REPO, "private": False}},
        ):
            with self.assertRaises(ValueError):
                final.verify_run({**run, **override}, "123", final.BASE, SOURCE)

    def test_origin_is_current_complete_unique_and_exactly_the_approved_blob(self):
        for change in (
            {"source": "8" * 40},
            {"build": 75},
            {"format": True},
            {"preflightRun": "222"},
            {"expiresAt": 1},
            {"expiresAt": int(time.time()) + 10 * 86400},
            {"roles": {}},
            {"extra": 1},
        ):
            with self.assertRaises(ValueError):
                final.inspect_index({**self.index, **change}, self.lock)
        bad = copy.deepcopy(self.index)
        bad["roles"]["Linux"]["sha256"] = bad["roles"]["Linux"]["inputSha256"]
        with self.assertRaises(ValueError):
            final.inspect_index(bad, self.lock)
        put(
            self.returned / "origin.json",
            {**self.index, "expiresAt": self.index["expiresAt"] + 1},
        )
        with self.assertRaisesRegex(ValueError, "Changed input"):
            self.admit()

    def test_modified_subject_origin_key_and_native_input_all_fail_before_staging(self):
        for folder, leaf in (
            (self.returned, "origin.pem"),
            (self.returned, "origin.sig"),
            (self.original / "macOS", "macOS.jsonl"),
            (self.original / "iOS", "artifact.json"),
            (self.original / "Linux", "MAGS-Linux-b76.tar.gz"),
            (self.returned / "iOS", "device.sig"),
            (self.returned / "iOS", "device.json"),
            (self.returned / "Windows", "MAGS-Windows-b76.zip"),
            (self.returned / "Linux", "archive.sig"),
        ):
            target = folder / leaf
            before = target.read_bytes()
            put(target, b"different")
            with self.subTest(leaf=leaf), self.assertRaises(ValueError):
                self.admit()
            put(target, before)
            self.assertFalse(self.stage.exists())

    def test_signed_index_does_not_override_failed_lineage_or_untrusted_signer(self):
        role = "iOS"
        row = self.index["roles"][role]
        path = self.original / role / (role + ".jsonl")
        valid = json.loads(
            base64.b64decode(final.data(path)["dsseEnvelope"]["payload"])
        )
        for edit in ("name", "hash", "run", "slsa"):
            doc = copy.deepcopy(valid)
            if edit == "name":
                doc["subject"][0]["name"] = "other-file"
            elif edit == "hash":
                doc["subject"][0]["digest"]["sha256"] = row["sha256"]
            elif edit == "slsa":
                doc["predicateType"] = "other"
            else:
                doc["predicate"]["runDetails"]["metadata"]["invocationId"] = (
                    "https://github.com/elsewhere"
                )
            row["inputAttestationSha256"] = self.bundle(role, doc)
            self.pin()
            with self.assertRaises(ValueError):
                self.admit()
        row["inputAttestationSha256"] = self.bundle(role, valid)
        row["signatureSha256"] = put(
            self.returned / role / "archive.sig", b"wrong signer"
        )
        self.pin()
        with self.assertRaisesRegex(ValueError, "untrusted signature"):
            self.admit()

    def qualify(self, role, fail=None):
        def smoke(args):
            self.assertEqual(args[0], "verify")
            self.assertIn("--release-key-sha256", args)
            self.assertEqual("--team" in args, role in ("macOS", "iOS"))
            self.assertEqual("--publisher-sha256" in args, role == "Windows")
            self.assertEqual("--device-report" in args, role == "iOS")
            self.assertEqual("--companion-digest" in args, role != "iOS")
            path = Path(args[args.index("--package") + 1])
            if fail == "native":
                raise ValueError("rejected package")
            result = {
                "role": role,
                "build": 76,
                "sha256": final.native.digest(path),
                "smoke": "passed",
                "signature": "passed",
            }
            put(Path(args[args.index("--output") + 1]), result)
            if fail == "after":
                put(path, b"changed after validation")

        out = self.root / "isolated" / ("MAGS-Final-Checked-1-" + role)
        with (
            patch.object(final.native, "signed", side_effect=self.signed),
            patch.object(final.native, "command", side_effect=self.mock_key),
            patch.object(final.native, "main", side_effect=smoke),
        ):
            final.qualify(self.stage / role, role, out, self.lock, self.env)
        return out

    def test_failed_native_smoke_or_late_package_replacement_blocks_provenance(self):
        self.admit()
        with self.assertRaisesRegex(ValueError, "rejected package"):
            self.qualify("iOS", "native")
        with self.assertRaisesRegex(ValueError, "Changed input"):
            self.qualify("Windows", "after")

    def test_isolated_provenance_job_validates_raw_role_folders_and_reports(self):
        plan = self.admit()
        for role in final.ROLES:
            self.qualify(role)
        workflow = WORKFLOW.read_text()
        privileged = workflow.split("\n  provenance:\n", 1)[1]
        self.assertNotIn("actions/checkout", privileged)
        self.assertNotIn("secrets.", workflow)
        self.assertNotIn("id-token: write", workflow.split("\n  provenance:\n", 1)[0])
        self.assertEqual(privileged.count("uses: actions/attest@"), 4)
        self.assertIn("needs: [lineage, native]", privileged)
        code = textwrap.dedent(
            privileged.split("<<'PYCODE'\n", 1)[1].split("\n          PYCODE", 1)[0]
        )

        def invoke():
            return subprocess.run(
                [sys.executable, "-I", "-c", code],
                cwd=self.root,
                env={
                    **{
                        k: v
                        for k, v in os.environ.items()
                        if k in ("SYSTEMROOT", "WINDIR", "PATH")
                    },
                    **self.env,
                    "PLAN": json.dumps(plan),
                    "GITHUB_RUN_ATTEMPT": "1",
                    "CURRENT_APPROVAL": self.env["ORIGIN_SHA256"],
                },
                capture_output=True,
                check=False,
                timeout=10,
            )

        result = invoke()
        self.assertEqual(result.returncode, 0, result.stderr)
        for role in final.ROLES:
            name = final.name(role, self.lock)
            folder = self.root / "native" / role
            self.assertEqual(
                {p.name for p in folder.iterdir()}, {name, "artifact.json"}
            )
            self.assertEqual(
                (folder / name).read_bytes(), (self.returned / role / name).read_bytes()
            )
            self.assertEqual(
                final.data(folder / "artifact.json"),
                final.record(role, self.lock, plan["hashes"][role]),
            )
        self.assertEqual(
            {p.name for p in (self.root / "native-checks").iterdir()},
            {r + ".check.json" for r in final.ROLES},
        )
        shutil.rmtree(self.root / "native")
        shutil.rmtree(self.root / "native-checks")
        put(
            self.root
            / "isolated/MAGS-Final-Checked-1-Linux/native-checks/Linux.check.json",
            {"smoke": "passed"},
        )
        self.assertNotEqual(invoke().returncode, 0)


if __name__ == "__main__":
    unittest.main()
