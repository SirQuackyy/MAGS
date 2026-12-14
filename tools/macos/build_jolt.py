#!/usr/bin/env python3
"""Build the pinned Unity package with a native Apple Silicon slice. Run on an arm64 Mac."""
import concurrent.futures
import ctypes
import json
import os
from pathlib import Path
import platform
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile

UNITY = "3faa47e845e79cc2c95cc883273341557e207fae"
ENGINE = "0373ec0dd762e4bc2f6acdb08371ee84fa23c6db"  # that revision's gitlink
ARCHIVE = "com.seep.jolt-0.6.0-mags2.tgz"


def checkout(repo, revision, directory):
    def git(*args):
        subprocess.run(["git", "-C", directory, *args], check=True)
    directory.mkdir(parents=True, exist_ok=True)
    git("init", "-q")
    git("fetch", "--depth=1", f"https://github.com/{repo}.git", revision)
    git("checkout", "-q", "--detach", revision)


def build(native, output, arch):
    # Match the source list and ABI of the fork. Upstream joltc is not ABI-compatible.
    engine = native / "lib/jolt"
    wrapper = native / "lib/joltc"
    sources = [wrapper / "joltc.cpp", wrapper / "joltc_assert.cpp"]
    sources += [engine / p for p in re.findall(r'jolt_dir \+\+ "([^"]+\.cpp)"', (native / "build.zig").read_text())]
    if len(sources) < 100 or not all(p.is_file() for p in sources):
        raise RuntimeError("Incomplete Jolt source tree")
    objects = output / ("objects-" + arch)
    objects.mkdir(exist_ok=True)
    common = ["clang++", "-arch", arch, "-mmacosx-version-min=12.0", "-std=c++17",
              "-DJPH_SHARED_LIBRARY_BUILD", "-DNDEBUG", "-fdeclspec", "-Wno-ignored-attributes",
              "-ffp-contract=off", "-O2", "-I", engine, "-I", wrapper]

    def compile_object(pair):
        index, path = pair
        obj = objects / f"{index}.o"
        subprocess.run([*common, "-c", path, "-o", obj], check=True)
        return obj

    with concurrent.futures.ThreadPoolExecutor(max_workers=min(6, os.cpu_count() or 2)) as workers:
        compiled = list(workers.map(compile_object, enumerate(sources)))
    dylib = output / (arch + ".dylib")
    subprocess.run([*common, "-dynamiclib", "-install_name", "@rpath/libjoltc.dylib",
                    *compiled, "-o", dylib], check=True)
    return dylib


def verify(path):
    lib = ctypes.CDLL(str(path.resolve()))
    lib.JPH_Init.restype = ctypes.c_bool
    lib.JPH_SphereShape_Create.argtypes = [ctypes.c_float]
    lib.JPH_SphereShape_Create.restype = ctypes.c_void_p
    lib.JPH_SphereShape_GetRadius.argtypes = [ctypes.c_void_p]
    lib.JPH_SphereShape_GetRadius.restype = ctypes.c_float
    lib.JPH_Shape_Destroy.argtypes = [ctypes.c_void_p]
    lib.JPH_Shape_Destroy.restype = lib.JPH_Shutdown.restype = None
    for _ in range(2):
        if not lib.JPH_Init():
            raise RuntimeError("JPH_Init failed")
        try:
            sphere = lib.JPH_SphereShape_Create(1.25)
            if not sphere or lib.JPH_SphereShape_GetRadius(sphere) != 1.25:
                raise RuntimeError("Jolt sphere round trip failed")
            lib.JPH_Shape_Destroy(sphere)
        finally:
            lib.JPH_Shutdown()
    print("Native arm64 Jolt passed two init / sphere / shutdown cycles.")


def write_notices(pkg, native):
    # Unity cannot generate a missing sidecar inside an immutable UPM archive.
    notices = pkg / "Third Party Notices.md"
    notices.write_text("\n\n".join((native / "lib" / name / "LICENSE").read_text() for name in ["jolt", "joltc"]))
    sidecar = pkg / "Third Party Notices.md.meta"
    if not sidecar.exists():
        sidecar.write_text("fileFormatVersion: 2\nguid: e9e6cd2eed3c586998591087910858d6\n"
                           "TextScriptImporter:\n  externalObjects: {}\n  userData: \n"
                           "  assetBundleName: \n  assetBundleVariant: \n")


def package(source, native, arm, intel, tmp, destination):
    pkg = tmp / "package"
    shutil.copytree(source, pkg, ignore=shutil.ignore_patterns(".git*", "Jolt.Native~", "Jolt.SourceGenerator~", ".github", ".DS_Store"))
    manifest = pkg / "package.json"
    meta = json.loads(manifest.read_text(encoding="utf-8-sig"))
    if (meta["name"], meta["version"], meta.pop("_fingerprint", UNITY)) != ("com.seep.jolt", "0.6.0", UNITY):
        raise RuntimeError("Unexpected Jolt package revision")
    manifest.write_text(json.dumps(meta, indent=2) + "\n")
    native_dir = pkg / "Jolt.Native"
    # Unity must see only one macOS plug-in with the P/Invoke name joltc.
    # Other platforms retain their original Debug and Release plug-ins.
    shutil.rmtree(native_dir / "Debug/macos-x64")
    (native_dir / "Debug/macos-x64.meta").unlink()
    lib = native_dir / "Release/macos-x64/libjoltc.dylib"
    universal = tmp / "universal.dylib"
    subprocess.run(["lipo", "-create", intel, arm, "-output", universal], check=True)
    subprocess.run(["lipo", universal, "-verify_arch", "x86_64", "arm64"], check=True)
    subprocess.run(["codesign", "--force", "--sign", "-", universal], check=True)
    shutil.copyfile(universal, lib)
    verify(lib)
    importer = lib.with_suffix(".dylib.meta")
    importer.write_text(importer.read_text().replace("CPU: x86_64", "CPU: AnyCPU"))
    loader = native_dir / "NativeLibrary.cs"
    text = loader.read_text(encoding="utf-8-sig")
    marker = "if (libptr != IntPtr.Zero)"
    if text.count(marker) != 1:
        raise RuntimeError("Native loader changed")
    # Absolute Packages/... paths are not filesystem paths for a tarball. Resolve
    # the single compatible plug-in via Unity's standard [DllImport("joltc")].
    loader.write_text(text.replace(marker, "// MAGS: Unity resolves the universal Mac plugin on first P/Invoke.\n            if (IsMacOS()) return;\n            " + marker))
    write_notices(pkg, native)
    destination.mkdir(exist_ok=True, parents=True)
    with tarfile.open(destination / ARCHIVE, "w:gz", compresslevel=6) as tar:
        tar.add(pkg, arcname="package")
    with tarfile.open(destination / ARCHIVE, "r:gz") as tar:
        for suffix in ("", ".meta"):
            if not tar.getmember("package/Third Party Notices.md" + suffix).size:
                raise RuntimeError("Jolt notices or metadata missing")
    print(destination / ARCHIVE)


def main():
    if platform.system() != "Darwin" or platform.machine() != "arm64":
        raise SystemExit("Use an Apple Silicon Mac to build and test the native plugin")
    with tempfile.TemporaryDirectory() as directory:
        tmp = Path(directory)
        source = tmp / "source"
        checkout("seep/JoltPhysicsUnity", UNITY, source)
        native = source / "Jolt.Native~"
        checkout("jrouwe/JoltPhysics", ENGINE, native / "lib/jolt")
        package(source, native, build(native, tmp, "arm64"), build(native, tmp, "x86_64"), tmp, Path(sys.argv[1]))


if __name__ == "__main__":
    main()
