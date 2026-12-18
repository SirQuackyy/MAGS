"""Offline negative tests for the manual workflow and its exact role handoff.

Use Python 3.11+ with PyYAML. No checkout, login, SDK, code signing or runner needed.
"""

import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

import private_native as ci
import yaml

ROOT = Path(__file__).resolve().parents[2]
WORKFLOWS = ROOT / ".github/workflows"
WORKFLOW = WORKFLOWS / "private-native.yml"


def job_config():
    return yaml.load(WORKFLOW.read_bytes(), Loader=yaml.BaseLoader)


class Contract(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.path = Path(tmp.name)
        self.project = "CURRENT_PROJECT_VERSION = 76;\n" * 2
        self.env = {
            "GITHUB_SHA": "1" * 40,
            "CLIENT_SHA": "1" * 40,
            "INFRA_SHA": "2" * 40,
            "BUILD": "76",
            "COMPONENTS_RUN_ID": "123456",
        }
        self.folder = self.path / "components"
        self.folder.mkdir()

        def fake(name):
            p = self.folder / name
            p.write_bytes(("fixture " + name).encode())
            return {"name": name, "sha256": ci.digest(p)}

        self.receipt = {
            "source": self.env["INFRA_SHA"],
            "format": 1,
            "build": 76,
            "helper": fake("MAGS-AccountSync.zip"),
            "sidecar": fake("MAGS-Node-Sidecars.zip"),
            "platforms": {
                platform: {
                    **fake(f"MAGS-Companion-{platform}.zip"),
                    "manifestSha256": "3" * 64,
                }
                for platform, _ in ci.ROLES.values()
                if platform
            },
        }
        self.lock = self.approve()

    def approve(self):
        path = self.folder / "components.json"
        path.write_text(json.dumps(self.receipt))
        self.env["COMPONENTS_SHA256"] = ci.digest(path)
        return ci.pins(self.env, self.env["GITHUB_SHA"], self.project)

    def test_source_and_build_are_not_overridable(self):
        for key, bad in [
            ("CLIENT_SHA", "4" * 40),
            ("INFRA_SHA", "main"),
            ("COMPONENTS_SHA256", "5" * 63),
            ("BUILD", "77"),
            ("BUILD", "76\nMAGS_COMPANION_DIGEST=bad"),
            ("COMPONENTS_RUN_ID", "../123"),
            ("COMPONENTS_RUN_ID", "0"),
        ]:
            with self.subTest(key=key), self.assertRaises(ValueError):
                ci.pins({**self.env, key: bad}, self.env["GITHUB_SHA"], self.project)
        with self.assertRaises(ValueError):
            ci.pins(self.env, "6" * 40, self.project)
        with self.assertRaises(ValueError):
            ci.pins(
                self.env, self.env["GITHUB_SHA"], self.project.replace("76", "77", 1)
            )

    def test_approved_producer_identity(self):
        run = {
            "id": 123456,
            "event": "workflow_dispatch",
            "repository": {"full_name": ci.INFRA},
            "head_repository": {"full_name": ci.INFRA},
            "path": ci.PRODUCER,
            "head_branch": "main",
            "head_sha": self.env["INFRA_SHA"],
            "status": "completed",
            "conclusion": "success",
        }
        ci.producer_run(run, self.lock)
        for key, value in [
            ("id", 1),
            ("event", "pull_request"),
            ("path", ".github/workflows/other.yml"),
            ("head_branch", "next"),
            ("head_sha", "0" * 40),
            ("status", "in_progress"),
            ("conclusion", "cancelled"),
            ("head_repository", {"full_name": "fork/example"}),
        ]:
            with self.subTest(key=key), self.assertRaises(ValueError):
                ci.producer_run({**run, key: value}, self.lock)

    def test_only_exact_archives_are_accepted(self):
        self.assertEqual(
            ci.components(self.folder, self.lock),
            {r: "3" * 64 for r in ("macOS", "Windows", "Linux")},
        )
        for path in self.folder.iterdir():
            with self.subTest(name=path.name):
                original = path.read_bytes()
                path.write_bytes(original + b" ")
                with self.assertRaises(ValueError):
                    ci.components(self.folder, self.lock)
                path.write_bytes(original)

    def test_wrong_but_rehashed_receipt_still_fails(self):
        for key, value in (("source", "8" * 40), ("build", 75), ("format", True)):
            previous = self.receipt[key]
            self.receipt[key] = value
            with self.subTest(key=key), self.assertRaises(ValueError):
                ci.components(self.folder, self.approve())
            self.receipt[key] = previous
        win = self.receipt["platforms"]["win-x64"]
        for key, value in (
            ("name", "../arbitrary"),
            ("manifestSha256", "e" * 64 + "\nextra"),
        ):
            previous = win[key]
            win[key] = value
            with self.subTest(key=key), self.assertRaises(ValueError):
                ci.components(self.folder, self.approve(), "Windows")
            win[key] = previous

    def test_identical_receipt_keys_cannot_mask_replacements(self):
        path = self.folder / "components.json"
        path.write_text('{"build":77,"build":76}')
        with self.assertRaisesRegex(ValueError, "Duplicate"):
            ci.load(path)

    def make_role(self, role):
        platform, ext = ci.ROLES[role]
        directory = self.path / "native" / role
        directory.mkdir(parents=True)
        package = directory / f"MAGS-{role}-b76.{ext}"
        package.write_bytes(b"synthetic " + role.encode())
        evidence = {
            "role": role,
            "build": 76,
            "sha256": ci.digest(package),
            "inventory": "passed",
            "qualification": "preflight-only",
            "production": False,
        }
        (directory / f"{role}.preflight.json").write_text(json.dumps(evidence))
        pin = "3" * 64 if platform else None
        return directory, package, pin

    def test_all_role_handoffs_execute_the_actual_isolated_validation_step(self):
        steps = job_config()["jobs"]["provenance"]["steps"]
        check = next(s["run"] for s in steps if "python3 -I" in s.get("run", ""))
        for role, (_, ext) in ci.ROLES.items():
            with tempfile.TemporaryDirectory() as run:
                self.path = Path(run)
                directory, package, pin = self.make_role(role)
                ci.handoff(directory.parent, self.lock, role, pin)
                self.assertEqual(
                    ci.load(directory / "artifact.json"),
                    {
                        "name": package.name,
                        "build": 76,
                        "source": self.env["GITHUB_SHA"],
                        "sha256": ci.digest(package),
                        "protocols": [1, 2],
                        "attestation": role + ".jsonl",
                        "check": role + ".check.json",
                    },
                )
                self.assertFalse((directory / (role + ".check.json")).exists())
                env = {
                    **self.env,
                    "PATH": str(Path(sys.executable).parent) + os.pathsep + os.defpath,
                    "ROLE": role,
                    "EXT": ext,
                }

                def validate(env=env):
                    return subprocess.run(
                        ["bash", "-eu", "-c", check],
                        env=env,
                        cwd=run,
                        capture_output=True,
                        check=False,
                        timeout=15,
                    )

                result = validate()
                self.assertEqual(result.returncode, 0, result.stderr)
                (directory / (role + ".check.json")).write_text("{}")
                self.assertNotEqual(validate().returncode, 0)
                (directory / (role + ".check.json")).unlink()
                package.write_bytes(b"changed after smoke")
                self.assertNotEqual(validate().returncode, 0)

    def test_reject_stale_or_foreign_diagnostics(self):
        folder, package, pin = self.make_role("Linux")
        before = package.read_bytes()
        package.write_bytes(b"different")
        with self.assertRaises(ValueError):
            ci.handoff(folder.parent, self.lock, "Linux", pin)
        package.write_bytes(before)
        (folder / "Linux.check.json").write_text("{}")
        with self.assertRaises(ValueError):
            ci.handoff(folder.parent, self.lock, "Linux", pin)

    def test_only_manual_private_jobs_and_pinned_actions(self):
        document = job_config()
        self.assertEqual(set(document["on"]), {"workflow_dispatch"})
        self.assertEqual(
            set(document["on"]["workflow_dispatch"]["inputs"]),
            {
                "build",
                "infra_sha",
                "client_sha",
                "components_run_id",
                "components_sha256",
            },
        )
        self.assertEqual(document["permissions"], {"contents": "read"})
        jobs = document["jobs"]
        self.assertEqual(set(jobs), {"inputs", "native", "provenance", "handoff"})
        guard = jobs["inputs"]["if"]
        for token in (
            "github.ref_protected",
            "github.event.repository.private",
            "refs/heads/main",
            "SirQuackyy/MAGS",
        ):
            self.assertIn(token, guard)
        for job in ("native", "provenance"):
            matrix = jobs[job]["strategy"]["matrix"]["include"]
            self.assertEqual({m["role"] for m in matrix}, set(ci.ROLES))
            self.assertEqual(len(matrix), 4)
        approved = {
            "actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1",
            "actions/download-artifact@9000827ccba6bdab643e8b6fd33ac0654aef8333",
            "actions/upload-artifact@cf430e030ddbb5b0abf93d22962f4752f3646cd9",
            "actions/setup-dotnet@0f4a354dd5547a28c70b7853dbd95d5b67886e73",
            "actions/attest@1e69f48acb82d1966a394da916b4c1698aa569d6",
        }
        seen = set()
        for name, job in jobs.items():
            if name != "inputs":
                self.assertNotIn("secrets.", json.dumps(job))
            if name != "provenance":
                self.assertNotIn("write", job.get("permissions", {}).values())
            else:
                self.assertNotIn("actions/checkout@", json.dumps(job))
                self.assertEqual(
                    job["permissions"],
                    {"contents": "read", "attestations": "write", "id-token": "write"},
                )
            for step in job["steps"]:
                if "uses" in step:
                    seen.add(step["uses"])
                if "run" in step:
                    self.assertNotIn("${{", step["run"])
                    subprocess.run(
                        ["bash", "-n"],
                        input=step["run"],
                        text=True,
                        check=True,
                        timeout=5,
                    )
        self.assertEqual(seen, approved)
        self.assertEqual(
            jobs["handoff"]["steps"][-1]["with"]["name"], "MAGS-Private-Native"
        )
        script = ROOT / "tools/ci/private_native.sh"
        subprocess.run(["bash", "-n", script], check=True, timeout=5)
        self.assertNotIn("--production", script.read_text())
        self.assertNotIn("native_evidence.py verify", script.read_text())

    def test_legacy_bundle_steps_set_and_check_the_actual_project_build(self):
        for workflow, job in (("macos.yml", "build"), ("release.yml", "macos")):
            doc = yaml.load((WORKFLOWS / workflow).read_bytes(), Loader=yaml.BaseLoader)
            step = next(
                s["run"]
                for s in doc["jobs"][job]["steps"]
                if "tools/macos/bundle.sh" in s.get("run", "")
            )
            self.assertIn('MAGS_BUILD_NUMBER="$build" tools/macos/bundle.sh', step)
            self.assertIn("plutil -extract CFBundleVersion raw", step)
            guard = "\n".join(step.splitlines()[1:3])
            result = subprocess.check_output(
                ["bash", "-eu", "-c", guard + '\necho "$build"'], text=True, cwd=ROOT
            )
            self.assertRegex(result.strip(), "^[1-9][0-9]*$")
            with tempfile.TemporaryDirectory() as tmp:
                project = Path(tmp) / ci.PROJECT
                project.parent.mkdir(parents=True)
                project.write_text(self.project.replace("76", "77", 1))
                self.assertNotEqual(
                    subprocess.run(
                        ["bash", "-eu", "-c", guard], cwd=tmp, check=False, timeout=5
                    ).returncode,
                    0,
                )


if __name__ == "__main__":
    unittest.main()
