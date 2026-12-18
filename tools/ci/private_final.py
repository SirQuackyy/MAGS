"""Import an attended signing return. No private keys, package rebuilding or publishing."""

import argparse
import base64
import json
import os
import re
import shutil
import subprocess
import tarfile
import time
import zipfile
from pathlib import Path

import native_evidence as native
import private_native as preflight

REPO = "SirQuackyy/MAGS"
BASE = ".github/workflows/private-native.yml"
FINAL = ".github/workflows/private-native-final.yml"
SLSA = "https://slsa.dev/provenance/v1"
AUTH = {"origin.json", "origin.sig", "origin.pem", "release.pem", "device.pem"}
ROLES = preflight.ROLES
require = native.require


def hex_pin(value, length=64):
    require(
        isinstance(value, str) and re.fullmatch(f"[0-9a-f]{{{length}}}", value),
        "Invalid trust pin",
    )
    return value


def expect(folder, names):
    require(
        not folder.is_symlink()
        and folder.is_dir()
        and {p.name for p in folder.iterdir()} == set(names)
        and not any(p.is_symlink() for p in folder.iterdir()),
        "Unexpected input in " + folder.name,
    )


def data(path, maximum=1024**2):
    return native.decode(native.file(path, maximum).read_bytes())


def file_hash(path, expected, maximum=native.MAX_SIZE):
    require(
        native.digest(native.file(path, maximum)) == hex_pin(expected),
        "Changed input: " + path.name,
    )


def policy(env, checkout, project):
    require(
        env["GITHUB_REPOSITORY"] == REPO
        and env["GITHUB_REF"] == "refs/heads/main"
        and env["GITHUB_EVENT_NAME"] == "workflow_dispatch"
        and env["GITHUB_REF_PROTECTED"] == "true"
        and env["GITHUB_SHA"] == checkout == hex_pin(env["CLIENT_SHA"], 40),
        "Expected the approved, protected client revision",
    )
    require(
        re.fullmatch("[1-9][0-9]{0,9}", env["BUILD"]) and int(env["BUILD"]) < 2**31,
        "Invalid build",
    )
    versions = re.findall(r"(?m)^\s*CURRENT_PROJECT_VERSION\s*=\s*([^;\n]+);", project)
    require(
        len(versions) >= 2 and set(versions) == {env["BUILD"]},
        "Build differs from source",
    )
    for field in ("PREFLIGHT_RUN", "RETURN_RUN"):
        require(re.fullmatch("[1-9][0-9]{0,18}", env[field]), "Invalid prior run")
    require(
        env["PREFLIGHT_RUN"] != env["RETURN_RUN"]
        and re.fullmatch(
            r"\.github/workflows/[a-zA-Z0-9_-]+\.ya?ml", env["RETURN_WORKFLOW"]
        )
        and env["RETURN_WORKFLOW"] not in (BASE, FINAL),
        "Separate attended return required",
    )
    require(
        hex_pin(env["ORIGIN_SHA256"]) == hex_pin(env["APPROVED_ORIGIN_SHA256"]),
        "Unapproved origin index",
    )
    require(
        len({hex_pin(env[k + "_KEY_SHA256"]) for k in ("ORIGIN", "RELEASE", "DEVICE")})
        == 3,
        "Distinct protected verification keys required",
    )
    require(re.fullmatch("[A-Z0-9]{10}", env["APPLE_TEAM"]), "Missing Apple team")
    hex_pin(env["WINDOWS_PUBLISHER_SHA256"])
    return {
        "source": checkout,
        "build": int(env["BUILD"]),
        "preflightRun": env["PREFLIGHT_RUN"],
    }


def verify_run(reply, expected, workflow, source):
    require(
        type(reply.get("id")) is int
        and str(reply["id"]) == expected
        and reply["path"] == workflow
        and reply["event"] == "workflow_dispatch"
        and reply["head_branch"] == "main"
        and reply["head_sha"] == source
        and reply["status"] == "completed"
        and reply["conclusion"] == "success"
        and all(
            reply[k]["full_name"] == REPO and reply[k]["private"] is True
            for k in ("repository", "head_repository")
        ),
        "Expected a successful private manual run at the approved revision",
    )


def verify_runs(env, lock):
    for name, workflow in (
        ("PREFLIGHT_RUN", BASE),
        ("RETURN_RUN", env["RETURN_WORKFLOW"]),
    ):
        raw = subprocess.check_output(
            ["gh", "api", f"repos/{REPO}/actions/runs/{env[name]}"], timeout=60
        )
        verify_run(native.decode(raw), env[name], workflow, lock["source"])


def name(role, lock):
    return f"MAGS-{role}-b{lock['build']}.{ROLES[role][1]}"


def record(role, lock, sha):
    return {
        "name": name(role, lock),
        "build": lock["build"],
        "source": lock["source"],
        "sha256": sha,
        "protocols": [1, 2],
        "attestation": role + ".jsonl",
        "check": role + ".check.json",
    }


def live(origin):
    require(
        type(origin["issuedAt"]) is int
        and type(origin["expiresAt"]) is int
        and 0
        < origin["issuedAt"]
        <= int(time.time())
        < origin["expiresAt"]
        <= origin["issuedAt"] + 7 * 86400,
        "Stale or invalid origin approval",
    )


def inspect_index(origin, lock):
    require(
        set(origin) == {"format", *lock, "issuedAt", "expiresAt", "roles"}
        and type(origin["format"]) is int
        and origin["format"] == 1
        and type(origin["build"]) is int
        and all(origin[k] == v for k, v in lock.items())
        and set(origin["roles"]) == set(ROLES),
        "Wrong origin schema, source, build or preflight run",
    )
    live(origin)
    digests = set()
    for role, row in origin["roles"].items():
        hashes = {"inputSha256", "inputAttestationSha256", "sha256", "signatureSha256"}
        hashes.update(
            ("deviceReportSha256", "deviceSignatureSha256")
            if role == "iOS"
            else ("manifestSha256",)
        )
        require(
            set(row) == {"name", *hashes} and row["name"] == name(role, lock),
            "Wrong origin role",
        )
        for k in hashes:
            hex_pin(row[k])
        for key in ("inputSha256", "sha256"):
            require(row[key] not in digests, "Original or final archive reused")
            digests.add(row[key])


def index(folder, env, lock):
    path = folder / "origin.json"
    file_hash(path, env["ORIGIN_SHA256"], 65536)
    public_keys = set()
    for key in ("origin", "release", "device"):
        pem = folder / (key + ".pem")
        file_hash(pem, env[key.upper() + "_KEY_SHA256"], 65536)
        der, _ = native.command(
            "openssl", "pkey", "-pubin", "-in", pem, "-outform", "DER"
        )
        require(der and der not in public_keys, "Overlapping role keys")
        public_keys.add(der)
    native.signed(
        path, folder / "origin.pem", folder / "origin.sig", env["ORIGIN_KEY_SHA256"]
    )
    origin = data(path, 65536)
    file_hash(path, env["ORIGIN_SHA256"], 65536)
    inspect_index(origin, lock)
    return origin


def original_bundle(binary, bundle, lock):
    # Verify one exact envelope, not one valid line mixed with other statements.
    container = data(bundle, 4 * 1024**2)
    statement = native.decode(
        base64.b64decode(container["dsseEnvelope"]["payload"], validate=True)
    )
    subject = statement["subject"]
    require(
        statement["predicateType"] == SLSA
        and len(subject) == 1
        and subject[0]["name"].split("/")[-1] == binary.name
        and subject[0]["digest"]["sha256"] == native.digest(binary),
        "Preflight provenance names different bytes",
    )
    # Bind the verified subject to the original build run, not this import run.
    invocation = statement["predicate"]["runDetails"]["metadata"]["invocationId"]
    url = f"https://github.com/{REPO}/actions/runs/{lock['preflightRun']}"
    require(
        re.fullmatch(re.escape(url) + r"/attempts/[1-9][0-9]*", invocation),
        "Unexpected build invocation",
    )
    subprocess.run(
        [
            "gh",
            "attestation",
            "verify",
            str(binary),
            "--bundle",
            str(bundle),
            "-R",
            REPO,
            "--source-ref",
            "refs/heads/main",
            "--source-digest",
            lock["source"],
            "--signer-workflow",
            REPO + "/" + BASE,
            "--signer-digest",
            lock["source"],
            "--predicate-type",
            SLSA,
            "--deny-self-hosted-runners",
        ],
        check=True,
        timeout=180,
        stdout=subprocess.DEVNULL,
    )


def original_manifest(binary, role):
    rel = "AccountSync/manifest.json"
    if role == "Linux":
        with tarfile.open(binary, "r:gz") as archive:
            matches = [
                o for o in archive if o.name == "gamedev-studio-linux-x64/" + rel
            ]
            require(
                len(matches) == 1 and matches[0].isfile() and matches[0].size < 500000,
                "Missing preflight manifest",
            )
            return archive.extractfile(matches[0]).read(500000)
    with zipfile.ZipFile(binary) as archive:
        allowed = (
            {"MAGS.app/Contents/Resources/" + rel}
            if role == "macOS"
            else {rel, "gamedev-studio-windows-x64/" + rel}
        )
        matches = [o for o in archive.infolist() if o.filename in allowed]
        require(
            len(matches) == 1 and matches[0].file_size < 500000,
            "Missing preflight manifest",
        )
        return archive.read(matches[0])


def baseline(folder, role, row, lock):
    binary = folder / row["name"]
    bundle = folder / (role + ".jsonl")
    diagnostic = role + ".preflight.json"
    expect(folder, {"artifact.json", binary.name, bundle.name, diagnostic})
    file_hash(binary, row["inputSha256"])
    file_hash(bundle, row["inputAttestationSha256"], 4 * 1024**2)
    # Compare types too. JSON true must never count as protocol 1.
    expected = record(role, lock, row["inputSha256"])
    before = {
        "role": role,
        "build": lock["build"],
        "sha256": row["inputSha256"],
        "inventory": "passed",
        "qualification": "preflight-only",
        "production": False,
    }
    require(
        json.dumps(data(folder / "artifact.json"), sort_keys=True)
        == json.dumps(expected, sort_keys=True)
        and json.dumps(data(folder / diagnostic), sort_keys=True)
        == json.dumps(before, sort_keys=True),
        "Wrong initial package, source or preflight",
    )
    original_bundle(binary, bundle, lock)
    if role != "iOS":
        native.companion.inventory(
            original_manifest(binary, role),
            row["manifestSha256"],
            "mags-node.exe" if role == "Windows" else "mags-node",
        )


def inputs(role, row):
    files = {row["name"]: row["sha256"], "archive.sig": row["signatureSha256"]}
    if role == "iOS":
        files.update(
            {
                "device.json": row["deviceReportSha256"],
                "device.sig": row["deviceSignatureSha256"],
            }
        )
    return files


def verify_return(folder, role, row, env, keys):
    entries = inputs(role, row)
    expect(folder, entries)
    for leaf, sha in entries.items():
        file_hash(folder / leaf, sha, native.MAX_SIZE if leaf == row["name"] else 16384)
    native.signed(
        folder / row["name"],
        keys / "release.pem",
        folder / "archive.sig",
        env["RELEASE_KEY_SHA256"],
    )


def admit(initial, returned, out, lock, env):
    require(not out.exists(), "A clean input stage is required")
    expect(initial, ROLES)
    expect(returned, AUTH | set(ROLES))
    origin = index(returned, env, lock)
    for role, row in origin["roles"].items():
        baseline(initial / role, role, row, lock)
        verify_return(returned / role, role, row, env, returned)
    live(origin)
    for role, row in origin["roles"].items():
        dest = out / role
        dest.mkdir(parents=True)
        for leaf in AUTH:
            shutil.copyfile(returned / leaf, dest / leaf)
        shutil.copytree(returned / role, dest / "archive")
    return {
        "build": lock["build"],
        "source": lock["source"],
        "expiresAt": origin["expiresAt"],
        "hashes": {role: row["sha256"] for role, row in origin["roles"].items()},
    }


def qualify(source, role, out, lock, env):
    require(role in ROLES and not out.exists(), "Expected a fresh native verification")
    expect(source, AUTH | {"archive"})
    origin = index(source, env, lock)
    row = origin["roles"][role]
    folder = source / "archive"
    verify_return(folder, role, row, env, source)
    result = out / "native" / role
    original = folder / row["name"]
    check = out / "native-checks" / (role + ".check.json")
    args = [
        "verify",
        "--build",
        str(lock["build"]),
        "--role",
        role,
        "--package",
        str(original),
        "--release-key",
        str(source / "release.pem"),
        "--release-key-sha256",
        env["RELEASE_KEY_SHA256"],
        "--release-signature",
        str(folder / "archive.sig"),
        "--output",
        str(check),
    ]
    if role != "iOS":
        args += ["--companion-digest", row["manifestSha256"]]
    if role in ("iOS", "macOS"):
        args += ["--team", env["APPLE_TEAM"]]
    if role == "Windows":
        args += ["--publisher-sha256", env["WINDOWS_PUBLISHER_SHA256"]]
    if role == "iOS":
        args += [
            "--device-key",
            str(source / "device.pem"),
            "--device-key-sha256",
            env["DEVICE_KEY_SHA256"],
            "--device-signature",
            str(folder / "device.sig"),
            "--device-report",
            str(folder / "device.json"),
        ]
    native.main(args)
    require(
        data(check)
        == {
            "role": role,
            "build": lock["build"],
            "sha256": row["sha256"],
            "signature": "passed",
            "smoke": "passed",
        },
        "Native evidence mismatch",
    )
    live(origin)
    result.mkdir(parents=True)
    shutil.copyfile(original, result / original.name)
    file_hash(result / original.name, row["sha256"])
    native.publish(result / "artifact.json", record(role, lock, row["sha256"]))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=["runs", "admit", "qualify"])
    args = parser.parse_args()
    env = os.environ
    head = subprocess.check_output(["git", "rev-parse", "HEAD"], text=True).strip()
    lock = policy(env, head, preflight.PROJECT.read_text(encoding="utf-8"))
    if args.action == "runs":
        verify_runs(env, lock)
    elif args.action == "admit":
        plan = admit(Path("original"), Path("returned"), Path("staged"), lock, env)
        with Path(env["GITHUB_OUTPUT"]).open("a", encoding="utf-8") as out:
            out.write("plan=" + json.dumps(plan, separators=(",", ":")) + "\n")
    else:
        qualify(Path("input"), env["ROLE"], Path("checked"), lock, env)


if __name__ == "__main__":
    main()
