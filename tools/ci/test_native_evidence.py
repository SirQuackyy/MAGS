"""Offline policy tests. No signing key, code execution or device is used."""

import json
import plistlib
import stat
import struct
import tarfile
import tempfile
import unittest
import zipfile
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

import native_evidence as check


def put(path, data):
    path.parent.mkdir(exist_ok=True, parents=True)
    path.write_bytes(data)
    return path


def archive(folder, path):
    with zipfile.ZipFile(path, "w") as stream:
        for p in folder.rglob("*"):
            if p.is_file():
                stream.write(p, p.relative_to(folder))
    return path


def executable(role):
    if role == "Windows":
        return b"MZ" + bytes(58) + (64).to_bytes(4, "little") + b"PE\0\0\x64\x86"
    if role == "Linux":
        return b"\x7fELF\x02\x01" + bytes(12) + b"\x3e\0" + bytes(50)
    if role == "iOS":
        return struct.pack(
            "<14I", 0xFEEDFACF, 0x0100000C, 0, 2, 1, 24, 0, 0, 0x32, 24, 2, 0, 0, 0
        ) + bytes(12)
    return b"\xcf\xfa\xed\xfe\x0c\0\0\x01" + bytes(60)


def adapter(root, bindir, role):
    suffix = ".exe" if role == "Windows" else ""
    node = put(bindir / ("mags-node" + suffix), executable(role))
    put(bindir / ("gamedev-studio-mcp" + suffix), executable(role))
    put(root / check.companion.LICENSE, b"License")
    for name in check.BRIDGE:
        put(root / "AccountSync/clients" / (name + ".mjs"), b"// module")
    put(root / check.companion.ENTRY, b"// --standby readOnly\nimport './other.mjs'")
    put(root / "AccountSync/clients/other.mjs", b"// dependency")
    put(root / check.companion.PICKUP, b"// --studio startProtocol /start")
    manifest = {
        p.relative_to(root).as_posix(): check.digest(p)
        for p in (root / "AccountSync").rglob("*")
        if p.is_file()
    }
    manifest[node.name] = check.digest(node)
    pin = check.digest(
        put(
            root / check.companion.MANIFEST,
            json.dumps(manifest, sort_keys=True, separators=(",", ":")).encode(),
        )
    )
    host = put(bindir / ("gamedev-studio" + suffix), executable(role) + pin.encode())
    return host, pin


class Evidence(unittest.TestCase):
    def setUp(self):
        td = tempfile.TemporaryDirectory()
        self.addCleanup(td.cleanup)
        self.root = Path(td.name)
        self.folder = self.root / "source"

    def apple(self, role):
        ios = role == "iOS"
        app = self.folder / ("Payload/MAGSCompanion.app" if ios else "MAGS.app")
        meta = {
            "CFBundleIdentifier": check.IDENTITY[role],
            "CFBundleVersion": "76",
            "CFBundleExecutable": "MAGSCompanion" if ios else "gamedev-studio",
            "CFBundlePackageType": "APPL",
        }
        if ios:
            meta.update(
                CFBundleSupportedPlatforms=["iPhoneOS"],
                CFBundleURLTypes=[{"CFBundleURLSchemes": ["mags-companion"]}],
            )
            put(
                app / "MAGSCompanion",
                executable(role) + b"JobRecovery localProject execution-unconfirmed",
            )
        else:
            meta["MAGSAccountRunner"] = True
            _, self.pin = adapter(
                app / "Contents/Resources", app / "Contents/MacOS", role
            )
        put(
            app / ("Info.plist" if ios else "Contents/Info.plist"), plistlib.dumps(meta)
        )
        return app

    def cli(self, role, package, release=False, pin=None, build=76):
        out = self.root / (role + (".check.json" if release else ".diagnostics.json"))
        args = [
            "verify" if release else "preflight",
            "--role",
            role,
            "--package",
            str(package),
            "--build",
            str(build),
            "--output",
            str(out),
        ]
        if pin:
            args.extend(["--companion-digest", pin])
        return args, out

    def test_diagnostics_are_not_release_proof(self):
        self.apple("iOS")
        ipa = archive(self.folder, self.root / "Device.ipa")
        args, out = self.cli("iOS", ipa)
        with patch.object(
            check, "command", side_effect=AssertionError("Unexpected executable")
        ):
            check.main(args)
            data = json.loads(out.read_bytes())
            self.assertIs(data["production"], False)
            self.assertNotIn("signature", data)
            self.assertNotIn("smoke", data)
            self.assertEqual(data["sha256"], check.digest(ipa))
            with self.assertRaises(ValueError):
                check.main([*args[:-1], str(self.root / "iOS.check.json")])
            with self.assertRaises(ValueError):
                check.main(self.cli("iOS", ipa, True)[0])
            self.assertFalse((self.root / "iOS.check.json").exists())

    def test_wrong_build_or_missing_iphone_bridge_is_refused(self):
        app = self.apple("iOS")
        ipa = archive(self.folder, self.root / "Device.ipa")
        with self.assertRaisesRegex(ValueError, "build number"):
            check.main(self.cli("iOS", ipa, build=77)[0])
        put(app / "MAGSCompanion", executable("iOS"))
        with self.assertRaisesRegex(ValueError, "account bridge"):
            check.main(self.cli("iOS", archive(self.folder, ipa))[0])

    def test_simulator_with_mislabeled_device_metadata_is_refused(self):
        app = self.apple("iOS")
        binary = app / "MAGSCompanion"
        raw = bytearray(binary.read_bytes())
        struct.pack_into("<I", raw, 40, 7)
        put(binary, raw)
        with self.assertRaisesRegex(ValueError, "physical iOS"):
            check.main(
                self.cli("iOS", archive(self.folder, self.root / "Simulator.ipa"))[0]
            )

    def test_mac_rejects_incomplete_dependency_or_different_pin(self):
        app = self.apple("macOS")
        package = archive(self.folder, self.root / "desktop.zip")
        with self.assertRaisesRegex(ValueError, "manifest"):
            check.main(self.cli("macOS", package, pin="8" * 64)[0])
        aux = app / "Contents/Resources/AccountSync/clients/other.mjs"
        aux.unlink()
        with self.assertRaises(FileNotFoundError):
            check.main(self.cli("macOS", archive(self.folder, package))[0])
        put(aux, b"changed")
        with self.assertRaisesRegex(ValueError, "bridge"):
            check.main(
                self.cli("macOS", archive(self.folder, package), pin=self.pin)[0]
            )

    def test_signed_mac_requires_native_smoke_and_exact_archived_bytes(self):
        self.apple("macOS")
        package = archive(self.folder, self.root / "desktop.zip")
        args, out = self.cli("macOS", package, True, self.pin)
        with (
            patch.object(check.platform, "system", return_value="Darwin"),
            patch.object(check, "signed") as signed,
            patch.object(check, "apple") as apple,
            patch.object(check.smoke, "host_smoke") as host,
            patch.object(check.smoke, "companion_smoke") as bridge,
        ):
            bridge.side_effect = ValueError("smoke failed")
            with self.assertRaisesRegex(ValueError, "smoke failed"):
                check.main(args)
            self.assertFalse(out.exists())
            bridge.side_effect = lambda app, _: put(
                app / check.companion.PICKUP, b"modified"
            )
            with self.assertRaisesRegex(ValueError, "modified"):
                check.main(args)
            bridge.side_effect = None
            check.main(args)
            for hook in (signed, apple, host, bridge):
                self.assertEqual(hook.call_count, 3)
            self.assertEqual(
                json.loads(out.read_bytes()),
                {
                    "role": "macOS",
                    "build": 76,
                    "sha256": check.digest(package),
                    "smoke": "passed",
                    "signature": "passed",
                },
            )

    def test_distribution_app_rejects_cross_environment_or_missing_aps(self):
        team = "A123456789"
        details = (
            "TeamIdentifier=" + team + "\nAuthority=Apple Distribution: Test"
        ).encode()
        app = self.apple("iOS")
        info = app / "Info.plist"
        original = plistlib.loads(info.read_bytes())
        for mode, signed in (
            ("development", "production"),
            ("production", "development"),
            (None, "production"),
            ("production", None),
            ("production", "production"),
        ):
            put(
                info,
                plistlib.dumps(
                    {**original, **({"MAGSAPNSEnvironment": mode} if mode else {})}
                ),
            )
            ent = {"application-identifier": team + "." + check.IDENTITY["iOS"]}
            if signed:
                ent["aps-environment"] = signed
            with patch.object(
                check,
                "command",
                side_effect=[(b"", b""), (b"", details), (plistlib.dumps(ent), b"")],
            ):
                if mode == signed == "production":
                    check.apple(app, "iOS", team)
                else:
                    with self.assertRaisesRegex(ValueError, "APNs"):
                        check.apple(app, "iOS", team)

    def test_native_signing_rejects_adhoc_development_and_debug(self):
        team = "A123456789"
        for identity in (
            "Signature=adhoc",
            "Authority=Apple Development: Test",
            "Authority=Developer ID Application: Test",
        ):
            details = (
                "TeamIdentifier=" + team + "\n" + identity + "\nflags=0x10000(runtime)"
            ).encode()
            with (
                patch.object(
                    check,
                    "command",
                    side_effect=[
                        (b"", b""),
                        (b"", details),
                        (
                            plistlib.dumps({"com.apple.security.get-task-allow": True}),
                            b"",
                        ),
                    ],
                ),
                self.assertRaises(ValueError),
            ):
                check.apple(self.folder, "macOS", team)

    def test_portable_stamp_cannot_change_host_or_promote_development(self):
        for role in ("Windows", "Linux"):
            with self.subTest(role=role):
                root = self.root / role / ("gamedev-studio-" + role.lower() + "-x64")
                host, pin = adapter(root, root, role)
                check.main(
                    [
                        "stamp",
                        "--role",
                        role,
                        "--build",
                        "76",
                        "--root",
                        str(root),
                        "--companion-digest",
                        pin,
                    ]
                )
                package = self.root / (role + ".bin")
                if role == "Linux":
                    with tarfile.open(package, "w:gz") as tar:
                        tar.add(root, arcname=root.name)
                else:
                    archive(root, package)
                check.main(self.cli(role, package, pin=pin)[0])
                args, out = self.cli(role, package, True, pin)
                with (
                    patch.object(
                        check.platform, "system", return_value=check.ROLES[role]
                    ),
                    patch.object(check, "signed"),
                    self.assertRaisesRegex(ValueError, "Development"),
                ):
                    check.main(args)
                self.assertFalse(out.exists())
                put(host, host.read_bytes() + b"modified")
                args = SimpleNamespace(
                    role=role, build=76, companion_digest=pin, operation="preflight"
                )
                with self.assertRaisesRegex(ValueError, "Different build"):
                    check.inspect(root.parent if role == "Linux" else root, args)

    def test_unsafe_archives_cannot_write_outside_private_extraction(self):
        for i, name in enumerate(
            ("../bad", "C:/bad", "MAGS.app/../bad", "link", "duplicate")
        ):
            package = self.root / "bad.zip"
            with zipfile.ZipFile(package, "w") as z:
                info = zipfile.ZipInfo(name)
                if name == "link":
                    info.external_attr = (stat.S_IFLNK | 0o755) << 16
                if name == "duplicate":
                    z.writestr("DUPLICATE", b"one")
                z.writestr(info, b"bad")
            with self.assertRaises(ValueError):
                check.unpack(package, self.root / str(i), "macOS")
            self.assertFalse((self.root / "bad").exists())

    def test_device_receipt_requires_independent_signature_and_identical_ipa(self):
        host = put(self.root / "device", executable("iOS"))
        report = self.root / "lab.json"
        args = SimpleNamespace(
            device_report=report,
            release_key_sha256="a" * 64,
            device_key_sha256="b" * 64,
            release_key="release",
            device_key="device",
            device_signature="test",
            build=76,
        )
        raw = {
            "role": "iOS",
            "build": 76,
            "sha256": "4" * 64,
            "bundleId": check.IDENTITY["iOS"],
            "executableSha256": check.digest(host),
            "runner": "physical-iPhone",
            "launch": "passed",
            "accountBridge": "passed",
            "workflowRecovery": "passed",
            "exitCode": 0,
        }
        with (
            patch.object(check, "signed") as signed,
            patch.object(
                check, "command", side_effect=lambda *cmd: (cmd[4].encode(), b"")
            ),
        ):
            for change in (
                {"sha256": "9" * 64},
                {"exitCode": False},
                {"runner": "Simulator"},
                {"build": 75},
                {"workflowRecovery": "failed"},
                {"executableSha256": "7" * 64},
            ):
                put(report, json.dumps({**raw, **change}).encode())
                with self.assertRaises(ValueError):
                    check.ios_smoke(args, raw["sha256"], host)
            put(report, json.dumps(raw).encode())
            check.ios_smoke(args, raw["sha256"], host)
            self.assertEqual(signed.call_count, 7)
            args.device_key = "release"
            with self.assertRaisesRegex(ValueError, "Independent lab key"):
                check.ios_smoke(args, raw["sha256"], host)

    def test_rejected_archive_signature_cannot_start_smoke(self):
        self.apple("macOS")
        args, out = self.cli(
            "macOS", archive(self.folder, self.root / "desktop.zip"), True, self.pin
        )
        key = put(self.root / "key", b"test public key")
        signature = put(self.root / "sig", b"invalid")
        with (
            patch.object(check.platform, "system", return_value="Darwin"),
            patch.object(
                check.subprocess, "run", return_value=SimpleNamespace(returncode=1)
            ),
            patch.object(
                check, "unpack", side_effect=AssertionError("attempted extraction")
            ),
            self.assertRaisesRegex(ValueError, "Native check failed"),
        ):
            check.main(
                [
                    *args,
                    "--release-key",
                    str(key),
                    "--release-key-sha256",
                    check.digest(key),
                    "--release-signature",
                    str(signature),
                ]
            )
        self.assertFalse(out.exists())


if __name__ == "__main__":
    unittest.main()
