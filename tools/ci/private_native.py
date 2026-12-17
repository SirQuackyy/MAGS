"""Validate manual, preflight-only native inputs and emit the unsigned role handoff."""

import argparse
import hashlib
import json
import os
import re
import subprocess
from pathlib import Path

ROLES = {
    "macOS": ("darwin-arm64", "zip"),
    "Windows": ("win-x64", "zip"),
    "Linux": ("linux-x64", "tar.gz"),
    "iOS": (None, "ipa"),
}
INFRA = "SirQuackyy/MAGS-Infra"
PRODUCER = ".github/workflows/private-components.yml"
PROJECT = Path("ios/MAGSCompanion.xcodeproj/project.pbxproj")


def require(ok, message):
    if not ok:
        raise ValueError(message)


def digest(path):
    require(
        path.is_file() and not path.is_symlink() and path.stat().st_size > 0,
        "Missing or invalid file: " + path.name,
    )
    h = hashlib.sha256()
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            h.update(chunk)
    return h.hexdigest()


def load(path):
    def unique(pairs):
        obj = dict(pairs)
        require(len(obj) == len(pairs), "Duplicate receipt key")
        return obj

    require(path.stat().st_size <= 1024**2, "Oversized metadata")
    return json.loads(path.read_bytes(), object_pairs_hook=unique)


def pins(env, head, project):
    for key, size in (("CLIENT_SHA", 40), ("INFRA_SHA", 40), ("COMPONENTS_SHA256", 64)):
        require(re.fullmatch(rf"[0-9a-f]{{{size}}}", env[key]), "Invalid " + key)
    require(env["GITHUB_SHA"] == head == env["CLIENT_SHA"], "Different client revision")
    require(re.fullmatch("[1-9][0-9]{0,18}", env["COMPONENTS_RUN_ID"]), "Invalid run")
    build = env["BUILD"]
    require(
        re.fullmatch("[1-9][0-9]{0,9}", build) and int(build) < 2**31, "Invalid build"
    )
    versions = re.findall(r"(?m)^\s*CURRENT_PROJECT_VERSION\s*=\s*([^;\n]+);", project)
    require(
        len(versions) >= 2 and set(versions) == {build},
        "Build differs from checked-in project",
    )
    return {
        "build": int(build),
        "source": head,
        "componentsSource": env["INFRA_SHA"],
        "componentsRun": env["COMPONENTS_RUN_ID"],
        "componentsSha256": env["COMPONENTS_SHA256"],
    }


def producer_run(run, lock):
    require(
        run["id"] == int(lock["componentsRun"])
        and run["repository"]["full_name"] == INFRA
        and run["head_repository"]["full_name"] == INFRA
        and run["event"] == "workflow_dispatch"
        and run["path"] == PRODUCER
        and run["head_branch"] == "main"
        and run["head_sha"] == lock["componentsSource"]
        and run["status"] == "completed"
        and run["conclusion"] == "success",
        "Wrong, unfinished or unsuccessful component producer",
    )


def components(folder, lock, role=None):
    path = folder / "components.json"
    require(digest(path) == lock["componentsSha256"], "Unpinned component receipt")
    data = load(path)
    require(
        type(data["format"]) is int
        and data["format"] == 1
        and type(data["build"]) is int
        and data["build"] == lock["build"]
        and data["source"] == lock["componentsSource"],
        "Component source or build mismatch",
    )

    def match(record, name):
        require(
            record["name"] == name and digest(folder / name) == record["sha256"],
            "Changed component: " + name,
        )

    if role is None:
        match(data["helper"], "MAGS-AccountSync.zip")
        match(data["sidecar"], "MAGS-Node-Sidecars.zip")
    selected = [role] if role else list(ROLES)
    result = {}
    for key in selected:
        platform, _ = ROLES[key]
        if platform:
            record = data["platforms"][platform]
            match(record, f"MAGS-Companion-{platform}.zip")
            pin = record["manifestSha256"]
            require(re.fullmatch("[a-f0-9]{64}", pin), "Invalid manifest digest")
            result[key] = pin
    return result


def handoff(root, lock, role, manifest):
    folder = root / role
    name = f"MAGS-{role}-b{lock['build']}.{ROLES[role][1]}"
    diagnostic = role + ".preflight.json"
    require(
        {p.name for p in folder.iterdir()} == {name, diagnostic},
        "Stale or unexpected preflight output",
    )
    sha = digest(folder / name)
    report = load(folder / diagnostic)
    require(
        report
        == {
            "role": role,
            "build": lock["build"],
            "sha256": sha,
            "inventory": "passed",
            "qualification": "preflight-only",
            "production": False,
        }
        and report["production"] is False,
        "Preflight did not verify these bytes",
    )
    record = {
        "name": name,
        "build": lock["build"],
        "source": lock["source"],
        "sha256": sha,
        "protocols": [1, 2],
        "attestation": role + ".jsonl",
        # Reserved ONLY. Never generate this release check for development builds.
        "check": role + ".check.json",
    }
    for filename, payload in (
        (
            role + ".pins.json",
            {
                **lock,
                "manifestSha256": manifest,
                "qualification": "preflight-only",
                "production": False,
            },
        ),
        ("artifact.json", record),
    ):
        with (folder / filename).open("x", encoding="utf-8") as stream:
            json.dump(payload, stream, sort_keys=True, separators=(",", ":"))
            stream.write("\n")


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument(
        "action", choices=["check", "producer", "components", "stage", "handoff"]
    )
    args = cli.parse_args()
    head = subprocess.check_output(["git", "rev-parse", "HEAD"], text=True).strip()
    lock = pins(os.environ, head, PROJECT.read_text(encoding="utf-8"))
    if args.action == "producer":
        run = subprocess.check_output(
            ["gh", "api", f"repos/{INFRA}/actions/runs/{lock['componentsRun']}"],
            timeout=60,
        )
        producer_run(json.loads(run), lock)
    elif args.action == "components":
        components(Path("components"), lock)
    elif args.action in ("stage", "handoff"):
        role = os.environ["ROLE"]
        pin = components(Path("components"), lock, role).get(role)
        if args.action == "stage":
            platform, ext = ROLES[role]
            # Only derived constants, validated decimal digits and SHA256 go to runner commands.
            with Path(os.environ["GITHUB_ENV"]).open("a", encoding="utf-8") as stream:
                stream.write(
                    f"PACKAGE=native/{role}/MAGS-{role}-b{lock['build']}.{ext}\n"
                )
                if pin:
                    stream.write(f"PLATFORM={platform}\nMAGS_COMPANION_DIGEST={pin}\n")
        else:
            handoff(Path("native"), lock, role, pin)


if __name__ == "__main__":
    main()
