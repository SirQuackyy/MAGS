"""Offline native package preflight and private release evidence. Never signs or publishes."""

import argparse
import json
import mmap
import os
import platform
import plistlib
import re
import shutil
import stat
import struct
import subprocess
import sys
import tarfile
import tempfile
import zipfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "portable"))
import companion
import smoke

ROLES = {"macOS": "Darwin", "iOS": "Darwin", "Linux": "Linux", "Windows": "Windows"}
MAX_SIZE = 2 * 1024**3
MAX_FILES = 16384
IDENTITY = {"macOS": "dev.gamedev-studio.app", "iOS": "studio.mags.companion"}
STAMP = "MAGS-BUILD.json"
BRIDGE = (
    "account-companion",
    "account-local",
    "account-jobs",
    "cognito",
    "vault",
    "studio-pickup",
    "pickup-codex",
    "terminal-receipts",
)
require = companion.require
digest = companion.digest


def decode(data):
    def unique(pairs):
        obj = dict(pairs)
        require(len(pairs) == len(obj), "Duplicate JSON key")
        return obj

    return json.loads(data, object_pairs_hook=unique)


def file(path, limit=MAX_SIZE):
    require(isinstance(path, Path), "Required file missing")
    meta = companion.regular(path)
    require(
        stat.S_ISREG(meta.st_mode) and 0 < meta.st_size <= limit,
        "Missing or invalid " + path.name,
    )
    return path


def publish(path, data):
    # Never overwrite old evidence or render a partial JSON document on failure.
    payload = json.dumps(data, sort_keys=True, separators=(",", ":")) + "\n"
    path.parent.mkdir(parents=True, exist_ok=True)
    with path.open("x", encoding="utf-8") as out:
        out.write(payload)


def unpack(package, dest, role):
    """No links, duplicate/case aliases, device names or writes outside a new directory."""
    names = set()
    total = 0
    dest.mkdir()

    def entry(name, directory, mode, size, stream):
        nonlocal total
        name = name.removesuffix("/") if directory else name
        parts = name.split("/")
        require(
            all(
                part
                and part not in (".", "..")
                and not part.endswith((" ", "."))
                and not re.search(r'[\\:\x00-\x1f<>|?*"]', part)
                and not re.match(
                    r"(?i)^(con|prn|aux|nul|com[1-9]|lpt[1-9])(\.|$)", part
                )
                for part in parts
            ),
            "Unsafe archive path",
        )
        require(
            name.casefold() not in names and len(names) < MAX_FILES,
            "Duplicate or excessive entries",
        )
        names.add(name.casefold())
        total += size
        require(
            0 <= size <= MAX_SIZE and total <= MAX_SIZE, "Archive exceeds size limits"
        )
        output = dest.joinpath(*parts)
        if directory:
            require(not size, "Invalid archive directory")
            output.mkdir(parents=True, exist_ok=True)
            return
        output.parent.mkdir(parents=True, exist_ok=True)
        with stream() as source, output.open("xb") as sink:
            shutil.copyfileobj(source, sink, length=1024 * 1024)
        require(output.stat().st_size == size, "Truncated package entry")
        if os.name != "nt":
            output.chmod(0o700 if mode & 0o111 else 0o600)

    if role == "Linux":
        with tarfile.open(package, "r|gz") as tar:
            for info in tar:
                require(
                    info.type in (tarfile.REGTYPE, tarfile.AREGTYPE, tarfile.DIRTYPE)
                    and not info.issparse(),
                    "Unsupported tar entry",
                )
                entry(
                    info.name,
                    info.isdir(),
                    info.mode,
                    info.size,
                    lambda i=info: tar.extractfile(i),
                )
    else:
        with zipfile.ZipFile(package) as z:
            for info in z.infolist():
                mode = info.external_attr >> 16
                require(
                    info.orig_filename == info.filename
                    and not (info.flag_bits & 1)
                    and stat.S_IFMT(mode)
                    in (0, stat.S_IFDIR if info.is_dir() else stat.S_IFREG),
                    "Unsupported zip entry",
                )
                entry(
                    info.filename,
                    info.is_dir(),
                    mode,
                    info.file_size,
                    lambda i=info: z.open(i),
                )


def device_platform(handle, header):
    # An arm64 simulator has the same CPU header as a physical iPhone.
    # Verify the actual LC_BUILD_VERSION instead of trusting the folder name.
    filetype, count, size = struct.unpack_from("<III", header, 12)
    require(
        filetype == 2 and 1 <= count <= 8192 and 24 <= size <= 4 * 1024**2,
        "Invalid iOS executable",
    )
    handle.seek(32)
    commands = handle.read(size)
    require(len(commands) == size, "Truncated iOS load commands")
    pos, platforms = 0, []
    for _ in range(count):
        require(pos + 8 <= size, "Invalid iOS load command")
        kind, length = struct.unpack_from("<II", commands, pos)
        require(
            8 <= length <= size - pos and length % 8 == 0,
            "Invalid iOS load command size",
        )
        if kind == 0x32:
            require(length >= 24, "Truncated platform command")
            platforms.append(struct.unpack_from("<I", commands, pos + 8)[0])
        pos += length
    require(pos == size and platforms == [2], "Expected a physical iOS device build")


def binary(path, role):
    with file(path).open("rb") as handle:
        header = handle.read(64)
        require(len(header) == 64, "Truncated executable")
        if role == "Windows":
            handle.seek(int.from_bytes(header[60:64], "little"))
            ok = header[:2] == b"MZ" and handle.read(6) == b"PE\0\0\x64\x86"
        elif role == "Linux":
            ok = header[:6] == b"\x7fELF\x02\x01" and header[18:20] == b"\x3e\0"
        else:
            ok = header[:8] == b"\xcf\xfa\xed\xfe\x0c\0\0\x01"
            if role == "macOS" and header[:4] in (
                b"\xca\xfe\xba\xbe",
                b"\xca\xfe\xba\xbf",
            ):
                count = struct.unpack(">I", header[4:8])[0]
                width = 20 if header[3] == 190 else 32
                require(1 <= count <= 16, "Invalid Mach-O architecture count")
                handle.seek(8)
                ok = any(
                    handle.read(width)[:4] == b"\x01\0\0\x0c" for _ in range(count)
                )
        require(ok, f"Expected {role} native executable in {path.name}")
        if role == "iOS":
            device_platform(handle, header)
    return path


def contains(path, patterns):
    with (
        path.open("rb") as stream,
        mmap.mmap(stream.fileno(), 0, access=mmap.ACCESS_READ) as data,
    ):
        require(
            all(data.find(marker) >= 0 for marker in patterns),
            "Missing account bridge or build pin in " + path.name,
        )


def bridge_modules(assets, pin):
    # Match the producer's transitive relative imports. An entry point can
    # still exist after another helper has been omitted from the bundle.
    folder = (assets / "AccountSync").resolve(strict=True)
    pending = [assets / companion.ENTRY, assets / companion.PICKUP]
    seen = set()
    while pending:
        path = pending.pop().resolve(strict=True)
        if path in seen:
            continue
        require(
            path.is_relative_to(folder)
            and path.suffix in (".mjs", ".json")
            and len(seen) < 2048,
            "Invalid bridge dependency",
        )
        file(path, 8 * 1024**2)
        seen.add(path)
        if path.suffix == ".mjs":
            for dep in re.findall(
                r"""(?:from\s*|import\s*\(?\s*)['"](\.[^'"]+)['"]""",
                path.read_text(encoding="utf-8"),
            ):
                pending.append(path.parent / dep)
    if pin:
        manifest = file(assets / companion.MANIFEST, 500000)
        expected = companion.inventory(manifest.read_bytes(), pin, "mags-node")
        # The final Mac signature can change the staged Node executable.
        # Require every staged module and licence to retain the original pin.
        del expected["mags-node"]
        actual = {
            p.relative_to(assets).as_posix(): digest(p)
            for p in folder.rglob("*")
            if p.is_file() and p != manifest
        }
        require(actual == expected, "Incomplete or changed signed Mac bridge")


def desktop(root, role, pin=None):
    suffix = ".exe" if role == "Windows" else ""
    executables = root / "Contents/MacOS" if role == "macOS" else root
    assets = root / "Contents/Resources" if role == "macOS" else root
    host, _, node = [
        binary(executables / (name + suffix), role)
        for name in ("gamedev-studio", "gamedev-studio-mcp", "mags-node")
    ]
    if role != "macOS":
        companion.verify(root, pin, node=node.name)
        contains(host, [pin.encode("ascii")])
    bridge_modules(assets, pin if role == "macOS" else None)
    for module in BRIDGE:
        file(assets / "AccountSync/clients" / (module + ".mjs"), 8 * 1024**2)
    file(assets / companion.LICENSE, 8 * 1024**2)
    contains(assets / companion.ENTRY, [b"--standby", b"readOnly"])
    contains(assets / companion.PICKUP, [b"--studio", b"startProtocol", b"/start"])
    return host


def stamp_data(role, build, host, pin, production):
    return {
        "role": role,
        "build": build,
        "hostSha256": digest(host),
        "companionSha256": pin,
        "configuration": "release" if production else "development",
    }


def inspect(root, args):
    role, build = args.role, args.build
    if role in ("Windows", "Linux"):
        folder = "gamedev-studio-" + role.lower() + "-x64"
        if role == "Linux" or (root / folder).exists():
            require(
                {p.name for p in root.iterdir()} == {folder}, "Unexpected package root"
            )
            root = root / folder
        host = desktop(root, role, args.companion_digest)
        stamp = decode(file(root / STAMP, 2048).read_bytes())
        require(
            isinstance(stamp, dict)
            and type(stamp.get("build")) is int
            and stamp.get("configuration") in ("release", "development")
            and stamp
            == stamp_data(
                role,
                build,
                host,
                args.companion_digest,
                stamp["configuration"] == "release",
            ),
            "Different build or portable package bytes",
        )
        if args.operation == "verify":
            require(
                stamp["configuration"] == "release", "Development build cannot qualify"
            )
        return root, host
    ios = role == "iOS"
    if ios:
        require(
            {p.name for p in root.iterdir()}
            <= {"Payload", "SwiftSupport", "Symbols", "__MACOSX"},
            "Unexpected device package root",
        )
        root = root / "Payload"
    require(
        {p.name for p in root.iterdir() if p.name != "__MACOSX"}
        == {"MAGSCompanion.app" if ios else "MAGS.app"},
        "Unexpected application bundle",
    )
    app = root / ("MAGSCompanion.app" if ios else "MAGS.app")
    info = plistlib.loads(
        file(
            app / ("Info.plist" if ios else "Contents/Info.plist"), 1024**2
        ).read_bytes()
    )
    require(
        info.get("CFBundleIdentifier") == IDENTITY[role]
        and info.get("CFBundlePackageType") == "APPL"
        and info.get("CFBundleVersion") == str(build)
        and info.get("CFBundleExecutable")
        == ("MAGSCompanion" if ios else "gamedev-studio"),
        "Wrong application or build number",
    )
    if ios:
        require(
            info.get("CFBundleSupportedPlatforms") == ["iPhoneOS"]
            and any(
                "mags-companion" in scheme.get("CFBundleURLSchemes", [])
                for scheme in info.get("CFBundleURLTypes", [])
            ),
            "Device or account sign-in bridge missing",
        )
        host = binary(app / "MAGSCompanion", role)
        contains(host, [b"JobRecovery", b"localProject", b"execution-unconfirmed"])
    else:
        require(info.get("MAGSAccountRunner") is True, "Account runner disabled")
        host = desktop(app, role, args.companion_digest)
    return app, host


def command(*args):
    result = subprocess.run(
        args, capture_output=True, stdin=subprocess.DEVNULL, timeout=90, check=False
    )
    require(result.returncode == 0, "Native check failed: " + Path(args[0]).name)
    return result.stdout, result.stderr


def signed(path, key, signature, expected):
    require(
        re.fullmatch("[0-9a-f]{64}", expected or "")
        and digest(file(key, 65536)) == expected,
        "Missing independent signer pin",
    )
    file(signature, 16384)
    command("openssl", "dgst", "-sha256", "-verify", key, "-signature", signature, path)
    require(digest(key) == expected, "Verification key changed")


def apple(app, role, team):
    require(re.fullmatch("[A-Z0-9]{10}", team or ""), "Missing trusted Apple team")
    ios = role == "iOS"
    extension = "1.2.840.113635.100.6.1." + ("4" if ios else "13")
    requirement = f'anchor apple generic and certificate leaf[subject.OU] = "{team}" and certificate leaf[field.{extension}] exists'
    tool = "/usr/bin/codesign"
    command(
        tool,
        "--verify",
        "--strict",
        "--deep",
        "--all-architectures",
        "-R=" + requirement,
        app,
    )
    _, details = command(tool, "--display", "--verbose=4", app)
    lines = details.decode().splitlines()
    identity = "Apple Distribution:" if ios else "Developer ID Application:"
    require(
        "TeamIdentifier=" + team in lines
        and any(line.startswith("Authority=" + identity) for line in lines)
        and "Signature=adhoc" not in lines,
        "Expected a trusted distribution identity",
    )
    raw, _ = command(tool, "--display", "--entitlements", "-", app)
    entitlements = plistlib.loads(raw) if raw else {}
    require(
        not entitlements.get("get-task-allow")
        and not entitlements.get("com.apple.security.get-task-allow"),
        "Debugging entitlements enabled",
    )
    if ios:
        identifier = team + "." + IDENTITY[role]
        require(
            entitlements.get("application-identifier") == identifier,
            "Invalid app signature scope",
        )
        require(
            entitlements.get("aps-environment") == "production"
            and plistlib.loads(file(app / "Info.plist", 1024**2).read_bytes()).get(
                "MAGSAPNSEnvironment"
            )
            == "production",
            "Distribution app and signature require the production APNs environment",
        )
        profile_path = app / "embedded.mobileprovision"
        if profile_path.exists():
            data, _ = command("/usr/bin/security", "cms", "-D", "-i", profile_path)
            profile = plistlib.loads(data)
            require(
                "ProvisionedDevices" not in profile
                and not profile.get("ProvisionsAllDevices")
                and profile["Entitlements"].get("get-task-allow") is False
                and profile["Entitlements"].get("aps-environment") == "production"
                and profile["Entitlements"]["application-identifier"] == identifier,
                "Development, ad hoc or enterprise provisioning profile",
            )
    else:
        require(
            any("runtime" in line and "flags=" in line for line in lines),
            "Hardened runtime is required",
        )
        command("/usr/bin/xcrun", "stapler", "validate", app)


def windows(root, fingerprint):
    require(
        re.fullmatch("[a-f0-9]{64}", fingerprint or ""), "Missing Windows publisher pin"
    )
    check = """$ErrorActionPreference='Stop'
    $sig=Get-AuthenticodeSignature -LiteralPath $args[0]
    if ($sig.Status -ne 'Valid' -or !$sig.SignerCertificate) {exit 1}
    $sig.SignerCertificate.GetCertHashString([System.Security.Cryptography.HashAlgorithmName]::SHA256)
    """
    for name in ("gamedev-studio.exe", "gamedev-studio-mcp.exe", "mags-node.exe"):
        # Supply the absolute path as data, never as a PowerShell program fragment.
        program = "& { " + check + " } '" + str(root / name).replace("'", "''") + "'"
        signer, _ = command(
            "pwsh.exe", "-NoProfile", "-NonInteractive", "-Command", program
        )
        if name != "mags-node.exe":
            require(
                signer.decode().strip().lower() == fingerprint,
                "Wrong Windows publisher",
            )


class MacBridge:
    def __init__(self, app):
        self.app = app

    def __truediv__(self, name):
        folder = "MacOS" if name == companion.NODE else "Resources"
        return self.app / "Contents" / folder / name


def ios_smoke(args, sha, host):
    # Device code cannot be tested by substituting a simulator or a different
    # signed build. The independent physical lab signs the exact IPA result.
    report = file(args.device_report, 4096)
    raw = report.read_bytes()
    require(
        args.device_key_sha256 != args.release_key_sha256,
        "Independent lab key required",
    )
    signed(report, args.device_key, args.device_signature, args.device_key_sha256)

    # Rewrapping the same PEM must not turn one signer into two.
    def canonical(key):
        key_bytes, _ = command(
            "openssl", "pkey", "-pubin", "-in", key, "-outform", "DER"
        )
        require(key_bytes, "Missing verification key")
        return key_bytes

    require(
        canonical(args.device_key) != canonical(args.release_key),
        "Independent lab key required",
    )
    require(raw == report.read_bytes(), "Device report changed")
    result = decode(raw)
    require(
        isinstance(result, dict)
        and type(result.get("build")) is int
        and type(result.get("exitCode")) is int
        and result
        == {
            "role": "iOS",
            "build": args.build,
            "sha256": sha,
            "bundleId": IDENTITY["iOS"],
            "executableSha256": digest(host),
            "runner": "physical-iPhone",
            "launch": "passed",
            "accountBridge": "passed",
            "workflowRecovery": "passed",
            "exitCode": 0,
        },
        "Missing exact-package device smoke",
    )


def inventory(root):
    # Check the native smoke actually saw the same tree that was verified.
    return {
        p.relative_to(root).as_posix(): digest(p)
        for p in root.rglob("*")
        if stat.S_ISREG(companion.regular(p).st_mode)
    }


def qualify(args, package, dest, sha):
    release = args.operation == "verify"
    if release:
        require(platform.system() == ROLES[args.role], "Use the native platform runner")
        signed(
            package, args.release_key, args.release_signature, args.release_key_sha256
        )
    unpack(package, dest, args.role)
    app, host = inspect(dest, args)
    if not release:
        return {
            "role": args.role,
            "build": args.build,
            "sha256": sha,
            "inventory": "passed",
            "qualification": "preflight-only",
            "production": False,
        }
    before = inventory(dest)
    if args.role in IDENTITY:
        apple(app, args.role, args.team)
    elif args.role == "Windows":
        windows(app, args.publisher_sha256)
    if args.role == "iOS":
        ios_smoke(args, sha, host)
    else:
        with tempfile.TemporaryDirectory(prefix="mags-native-profile-") as tmp:
            home = Path(tmp).resolve()
            smoke.host_smoke(host.parent, home)
            smoke.companion_smoke(MacBridge(app) if args.role == "macOS" else app, home)
    require(before == inventory(dest), "Native smoke modified the verified package")
    return {
        "role": args.role,
        "build": args.build,
        "sha256": sha,
        "smoke": "passed",
        "signature": "passed",
    }


def main(argv=None):
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("operation", choices=("stamp", "preflight", "verify"))
    cli.add_argument("--role", choices=tuple(ROLES), required=True)
    cli.add_argument("--build", type=int, required=True)
    for option in (
        "root",
        "package",
        "output",
        "release-key",
        "release-signature",
        "device-report",
        "device-key",
        "device-signature",
    ):
        cli.add_argument("--" + option, type=Path)
    for option in (
        "companion-digest",
        "team",
        "publisher-sha256",
        "release-key-sha256",
        "device-key-sha256",
    ):
        cli.add_argument("--" + option)
    cli.add_argument("--production", action="store_true")
    args = cli.parse_args(argv)
    require(0 < args.build < 2**31, "Incorrect build")
    if args.operation == "stamp":
        require(
            args.role in ("Linux", "Windows")
            and args.root
            and not args.package
            and not args.output,
            "Only a complete portable directory can be stamped",
        )
        host = desktop(args.root, args.role, args.companion_digest)
        publish(
            args.root / STAMP,
            stamp_data(
                args.role, args.build, host, args.companion_digest, args.production
            ),
        )
        return
    require(
        args.output is not None and not args.root and not args.production,
        "Specify the archive and output",
    )
    require(
        args.output.name == args.role + ".check.json"
        if args.operation == "verify"
        else not args.output.name.endswith(".check.json"),
        "Reserved release evidence name",
    )
    require(not args.output.exists(), "Evidence path must be new")
    original = file(args.package)
    with tempfile.TemporaryDirectory(prefix="mags-native-package-") as td:
        package = Path(td).resolve() / "artifact"
        shutil.copyfile(original, package)
        sha = digest(package)
        data = qualify(args, package, package.parent / "contents", sha)
        require(
            digest(package) == sha == digest(original),
            "Archive changed during verification",
        )
    publish(args.output, data)


if __name__ == "__main__":
    try:
        main()
    except (
        ValueError,
        KeyError,
        RuntimeError,
        AttributeError,
        TypeError,
        OSError,
        EOFError,
        tarfile.TarError,
        zipfile.BadZipFile,
        plistlib.InvalidFileException,
        subprocess.SubprocessError,
    ) as exc:
        sys.exit("Native evidence refused: " + str(exc))
