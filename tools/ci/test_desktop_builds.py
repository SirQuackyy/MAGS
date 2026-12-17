"""Offline desktop build contract tests. No Rust targets, network or installers required."""
import json
import os
from pathlib import Path
import re
import shlex
import shutil
import subprocess
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[2]
WORKFLOWS = ROOT / ".github/workflows"
LINUX = "gamedev-studio/linux-desktop"


class DesktopBuilds(unittest.TestCase):
    def test_native_tests_use_the_release_features_and_lockfile(self):
        for platform in ("linux", "windows", "macos"):
            for name, job in ((platform, "build"), ("release", platform)):
                with self.subTest(workflow=name, platform=platform):
                    # Inspect only the specific job. Missing commands or changed
                    # layout must fail rather than silently skipping a platform.
                    source = (WORKFLOWS / f"{name}.yml").read_text(encoding="utf-8")
                    body = re.search(rf"^  {job}:\n(.*?)(?=^  [\w-]+:|\Z)", source, re.M | re.S)
                    self.assertIsNotNone(body)
                    commands = [shlex.split(s.split("|")[0]) for s in body.group(1).splitlines()
                                if s.lstrip().startswith(("cargo test ", "cargo build "))]
                    expected = 3 if name == "release" and platform != "macos" else 2
                    self.assertEqual(len(commands), expected)
                    self.assertIn("--workspace", commands[0])
                    self.assertIn("--no-fail-fast", commands[0])
                    self.assertIn("--release", commands[-1])
                    self.assertIn("studio-mcp", commands[-1])
                    self.assertIn("gamedev-studio", commands[-1])
                    if expected == 3:
                        self.assertIn("worker::adapter::tests::staged_companion_matches_compiled_digest",
                                      commands[1])
                    for cmd in commands:
                        self.assertIn("--locked", cmd)
                        features = [cmd[i + 1] for i, flag in enumerate(cmd) if flag == "--features"]
                        self.assertEqual(features, [LINUX] if platform == "linux" else [])

    def test_windows_checkouts_preserve_bash_scripts(self):
        self.assertIn("*.sh text eol=lf", (ROOT / ".gitattributes").read_text().splitlines())
        if not (ROOT / ".git").exists():
            return
        for path in ("tools/ci/private_native.sh", "tools/portable/stage-release.sh"):
            with self.subTest(script=path):
                # Simulate checkout filters without touching the checkout or index.
                raw = subprocess.check_output(
                    ["git", "-c", "core.autocrlf=true", "cat-file", "--filters", f"HEAD:{path}"],
                    cwd=ROOT)
                self.assertNotIn(b"\r", raw)
                subprocess.run(["bash", "-n"], input=raw, check=True)

    def test_private_build_and_companion_check_share_native_flags(self):
        script = (ROOT / "tools/ci/private_native.sh").read_text(encoding="utf-8")
        self.assertIn("local cargo_flags=(--locked --release -p gamedev-studio)", script)
        self.assertIn(f'if [[ "$ROLE" == Linux ]]; then cargo_flags+=(--features {LINUX}); fi', script)
        self.assertIn('cargo build "${cargo_flags[@]}" -p studio-mcp', script)
        self.assertIn('cargo test "${cargo_flags[@]}" --bin gamedev-studio', script)

    @unittest.skipUnless(os.name == "posix", "The check script is for Linux and macOS hosts")
    def test_windows_checker_isolates_stubs_and_cleans_after_success_and_error(self):
        for code, flags in ((0, []), (42, ["-p", "gamedev-studio", "--offline"])):
            with self.subTest(code=code), tempfile.TemporaryDirectory(prefix="MAGS check ") as tmp:
                root = Path(tmp).resolve()
                tools = root / "tools/win-check"
                shutil.copytree(ROOT / "tools/win-check", tools)
                stub = tools / "fake_msvc_tool.py"
                stub.chmod(0o400)
                cargo = root / "cargo"
                cargo.write_text("""#!/usr/bin/env python3
import json, os, pathlib, sys
compiler = pathlib.Path(os.environ['CC_x86_64_pc_windows_msvc'])
print(json.dumps([sys.argv[1:], os.environ['CARGO_TARGET_DIR'], os.environ['CARGO_BUILD_BUILD_DIR'],
                  str(compiler), compiler.is_file() and os.access(compiler, os.X_OK)]))
sys.exit(int(os.environ['RETURN_CODE']))
""", encoding="utf-8")
                cargo.chmod(0o700)
                shared = str(root / "normal target")
                env = dict(os.environ, TMPDIR=str(root), PATH=f"{root}:{os.environ['PATH']}",
                           CARGO_TARGET_DIR=shared, CARGO_BUILD_BUILD_DIR=shared, RETURN_CODE=str(code))
                result = subprocess.run(["bash", str(tools / "check.sh"), *flags], cwd=root,
                                        text=True, capture_output=True, env=env, timeout=15)
                self.assertEqual(result.returncode, code, result.stderr)
                args, target, build, compiler, executable = json.loads(result.stdout)
                self.assertTrue(executable)
                self.assertEqual(args[args.index("--target-dir") + 1], target)
                self.assertEqual(args[args.index("--target") + 1], "x86_64-pc-windows-msvc")
                self.assertIn("--all-targets", args)
                self.assertIn("--locked", args)
                self.assertEqual("--workspace" in args, not flags)
                if flags:
                    self.assertEqual(args[-len(flags):], flags)
                for entry in (target, build, compiler):
                    self.assertNotEqual(entry, shared)
                    self.assertTrue(Path(entry).is_relative_to(root))
                self.assertEqual(stub.stat().st_mode & 0o777, 0o400)
                self.assertFalse(list(root.glob("mags-win-check.*")))


if __name__ == "__main__":
    unittest.main()
