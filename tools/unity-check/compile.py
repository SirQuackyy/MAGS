#!/usr/bin/env python3
"""Compile Unity C# packages/assemblies outside Unity, the way the Editor would.

This is a verification tool: it reproduces Unity's Editor script compilation
(asmdef discovery, references by name/GUID, versionDefines, defineConstraints,
precompiled references, Editor platform defines) using the Roslyn compiler from
a .NET SDK and the managed assemblies of a Unity Editor install. It needs no
Unity license and runs on Linux, macOS or Windows.

    python3 tools/unity-check/compile.py \
        --unity  <Unity>/Editor/Data \
        --dotnet <dotnet-sdk>/dotnet \
        --package crates/studio-templates/bundle/Packages/com.studio.agentbridge \
        --manifest full          # or: minimal
        [--assets <dir with asmdefs>] [--out build/unity-check]

Exit code 0 when every *target* assembly (from --package/--assets) compiles.
Dependency packages are compiled from the Editor's bundled package sources.
"""

from __future__ import annotations

import argparse
import glob
import json
import os
import re
import shutil
import struct
import subprocess
import sys
import tarfile
import hashlib
import urllib.request
from dataclasses import dataclass, field
from pathlib import Path

# Packages a "full" project manifest has (what New Game Project installs).
FULL_MANIFEST = [
    "com.unity.test-framework",
    "com.unity.inputsystem",
    "com.unity.localization",
    "com.unity.render-pipelines.universal",
    "com.unity.nuget.newtonsoft-json",
    "com.unity.ugui",
    # bridge 0.7.0 cutscenes: STUDIO_HAS_TIMELINE / STUDIO_HAS_CINEMACHINE3 code paths
    "com.unity.timeline",
    "com.unity.cinemachine",
]
MINIMAL_MANIFEST = ["com.unity.test-framework", "com.unity.nuget.newtonsoft-json"]
# Optional integrations compiled in a separate CI step (Unity Recorder → trailer_capture MP4 path).
RECORDER_MANIFEST = FULL_MANIFEST + ["com.unity.recorder"]
MANIFESTS = {"full": FULL_MANIFEST, "minimal": MINIMAL_MANIFEST, "recorder": RECORDER_MANIFEST}

NET_REFS = [
    "mscorlib.dll", "System.dll", "System.Core.dll", "System.Runtime.Serialization.dll",
    "System.Xml.dll", "System.Xml.Linq.dll", "System.Numerics.dll", "System.Numerics.Vectors.dll",
    "System.Net.Http.dll", "System.IO.Compression.dll", "System.IO.Compression.FileSystem.dll",
    "Microsoft.CSharp.dll", "System.Data.dll", "System.Drawing.dll", "System.Transactions.dll",
    "System.ComponentModel.Composition.dll", "System.Web.dll", "System.Configuration.dll",
]


# Legacy assembly names Unity still resolves in asmdef `references`: Input System and
# Localization reference uGUI as "Unity.ugui" (its assemblies are UnityEngine.UI and the
# Editor-only UnityEditor.UI, e.g. UnityEditor.EventSystems).
REFERENCE_ALIASES = {"Unity.ugui": ["UnityEngine.UI", "UnityEditor.UI"]}

# uGUI is a core package: assemblies use it without listing it, like an engine module
# (2022.3 Core RP and Unity 6's TextMeshPro both rely on this).
CORE_PACKAGE_ASSEMBLIES = {"com.unity.ugui": (1, ["UnityEngine.UI", "UnityEditor.UI"])}

# Built-in scripting defines the Editor adds besides UNITY_x_y_OR_NEWER, read from the
# native Editor binaries (2022.3.62f3, 6000.3.30f1, 6000.7.0f1).
TEXTCORE_DEFINES = [
    ((2022, 3), ["TEXTCORE_1_0_OR_NEWER", "TEXTCORE_FONT_ENGINE_1_5_OR_NEWER"]),
    ((6000, 3), ["TEXTCORE_FONT_ENGINE_1_6_OR_NEWER", "TEXTCORE_TEXT_ENGINE_1_5_OR_NEWER"]),
]

# ----------------------------------------------------------------------------- versions

def parse_ver(s: str) -> tuple:
    s = s.strip()
    main, _, pre = s.partition("-")
    parts = []
    for p in main.split("."):
        m = re.match(r"(\d+)", p)
        parts.append(int(m.group(1)) if m else 0)
    while len(parts) < 3:
        parts.append(0)
    # Unity versions like 6000.7.0f1: the letter part is ignored.
    return tuple(parts[:4]) + ((0,) if pre else (1,))


def ver_matches(expr: str, version: str) -> bool:
    """Unity versionDefines expression syntax."""
    expr = expr.strip()
    v = parse_ver(version)
    if not expr:
        return True
    if expr[0] in "[(":
        lo_inc, hi_inc = expr[0] == "[", expr[-1] == "]"
        inner = expr[1:-1]
        if "," not in inner:
            return v[:4] == parse_ver(inner)[:4]
        lo, hi = (x.strip() for x in inner.split(",", 1))
        if lo:
            lv = parse_ver(lo)
            if v < lv or (v == lv and not lo_inc):
                return False
        if hi:
            hv = parse_ver(hi)
            if v > hv or (v == hv and not hi_inc):
                return False
        return True
    return v >= parse_ver(expr)


# ----------------------------------------------------------------------------- packages

@dataclass
class Package:
    name: str
    version: str
    root: Path
    deps: dict


def load_package(root: Path) -> Package | None:
    pj = root / "package.json"
    if not pj.exists():
        return None
    d = json.loads(pj.read_text(encoding="utf-8-sig"))
    return Package(d["name"], d.get("version", "0.0.0"), root, d.get("dependencies", {}) or {})


def _extract_package_tgz(tgz: Path, dest: Path):
    dest.mkdir(parents=True, exist_ok=True)
    with tarfile.open(tgz) as tf:
        for m in tf.getmembers():
            # tgz layout is package/<...>; refuse anything that escapes or links.
            rel = Path(m.name).parts
            if not rel or rel[0] != "package" or ".." in rel or m.issym() or m.islnk():
                continue
            target = dest.joinpath(*rel[1:]) if len(rel) > 1 else dest
            if m.isdir():
                target.mkdir(parents=True, exist_ok=True)
            elif m.isfile():
                target.parent.mkdir(parents=True, exist_ok=True)
                with tf.extractfile(m) as src, open(target, "wb") as out:
                    shutil.copyfileobj(src, out)


class PackageIndex:
    def __init__(self, unity: Path, work: Path, unity_version: str = "6000.0", registry: bool = False, pins: dict | None = None):
        self.unity = unity
        self.work = work
        self.unity_version = unity_version
        self.registry = registry
        # name -> exact registry version (e.g. Cinemachine 2.x for 2022.3 projects)
        self.pins = dict(pins or {})
        self.builtin = unity / "Resources/PackageManager/BuiltInPackages"
        self.tgz = unity / "Resources/PackageManager/Editor"
        self.cache: dict[str, Package] = {}

    def find(self, name: str) -> Package | None:
        if name in self.cache:
            return self.cache[name]
        pkg = None
        d = self.builtin / name
        if name in self.pins and self.registry:
            pkg = self.from_registry(name)
        elif d.is_dir():
            pkg = load_package(d)
        else:
            hits = sorted(self.tgz.glob(f"{name}-*.tgz"))
            hits = [h for h in hits if re.fullmatch(re.escape(name) + r"-\d[\w.\-]*\.tgz", h.name)]
            if hits:
                dest = self.work / "pkgs" / hits[-1].stem
                if not (dest / "package.json").exists():
                    _extract_package_tgz(hits[-1], dest)
                pkg = load_package(dest)
            elif self.registry:
                pkg = self.from_registry(name)
        if pkg:
            self.cache[name] = pkg
        return pkg

    def from_registry(self, name: str) -> Package | None:
        """Newest non-preview version on packages.unity.com whose `unity` minimum this editor meets."""
        try:
            with urllib.request.urlopen(f"https://packages.unity.com/{name}", timeout=60) as r:
                meta = json.load(r)
        except Exception as e:
            print(f"  note: registry lookup for {name} failed: {e}")
            return None
        ed = parse_ver(self.unity_version)[:2]
        best = None
        if name in self.pins:
            v = self.pins[name]
            if v not in meta.get("versions", {}):
                raise SystemExit(f"{name}@{v}: no such version on packages.unity.com")
            best = (v, meta["versions"][v])
        for v, m in ({} if best else meta.get("versions", {})).items():
            if "-" in v:
                continue
            need = parse_ver(m.get("unity", "2018.1"))[:2]
            if need <= ed and (best is None or parse_ver(v) > parse_ver(best[0])):
                best = (v, m)
        if not best:
            return None
        v, m = best
        dest = self.work / "pkgs" / f"{name}-{v}"
        if not (dest / "package.json").exists():
            tgz = self.work / "pkgs" / f"{name}-{v}.tgz"
            tgz.parent.mkdir(parents=True, exist_ok=True)
            with urllib.request.urlopen(m["dist"]["tarball"], timeout=300) as r:
                data = r.read()
            want = m["dist"].get("shasum")
            if want and hashlib.sha1(data).hexdigest() != want:
                raise SystemExit(f"{name}@{v}: tarball sha1 mismatch")
            tgz.write_bytes(data)
            _extract_package_tgz(tgz, dest)
        print(f"  fetched {name}@{v} from packages.unity.com (unity >= {m.get('unity')})")
        return load_package(dest)

    def closure(self, names: list[str], extra: list[Package]) -> dict[str, Package]:
        out: dict[str, Package] = {}
        todo = list(names)
        for p in extra:
            out[p.name] = p
            todo.extend(p.deps.keys())
        while todo:
            n = todo.pop()
            if n in out or n.startswith("com.unity.modules."):
                continue
            p = self.find(n)
            if not p:
                print(f"  note: package {n} not bundled with this Editor (skipped)")
                continue
            out[n] = p
            todo.extend(p.deps.keys())
        return out


# ----------------------------------------------------------------------------- assemblies

@dataclass
class Asm:
    name: str
    path: Path            # .asmdef file
    data: dict
    package: Package | None
    guid: str | None
    sources: list[Path] = field(default_factory=list)
    target: bool = False


def asmdef_guid(p: Path) -> str | None:
    meta = Path(str(p) + ".meta")
    if meta.exists():
        m = re.search(r"^guid:\s*([0-9a-f]{32})", meta.read_text(errors="ignore"), re.M)
        if m:
            return m.group(1)
    return None


def skip_dir(name: str) -> bool:
    return name.endswith("~") or name.startswith(".") or name in ("cvs", "CVS")


def discover(root: Path, package: Package | None, target: bool) -> tuple[list[Asm], list[tuple[Path, dict]]]:
    asms, asmrefs = [], []
    for dirpath, dirnames, filenames in os.walk(root):
        dirnames[:] = [d for d in dirnames if not skip_dir(d)]
        for f in filenames:
            p = Path(dirpath) / f
            if f.endswith(".asmdef"):
                d = json.loads(p.read_text(encoding="utf-8-sig"))
                asms.append(Asm(d["name"], p, d, package, asmdef_guid(p), target=target))
            elif f.endswith(".asmref"):
                asmrefs.append((p, json.loads(p.read_text(encoding="utf-8-sig"))))
    return asms, asmrefs


def assign_sources(roots: list[Path], asms: list[Asm], asmrefs, by_name, by_guid):
    owner_dirs: dict[Path, Asm] = {a.path.parent.resolve(): a for a in asms}
    for p, d in asmrefs:
        ref = d.get("reference", "")
        a = by_guid.get(ref[5:]) if ref.startswith("GUID:") else by_name.get(ref)
        if a:
            owner_dirs[p.parent.resolve()] = a
    for root in roots:
        for dirpath, dirnames, filenames in os.walk(root):
            dirnames[:] = [d for d in dirnames if not skip_dir(d)]
            cs = [f for f in filenames if f.endswith(".cs")]
            if not cs:
                continue
            d = Path(dirpath).resolve()
            owner = None
            while True:
                if d in owner_dirs:
                    owner = owner_dirs[d]
                    break
                if d == root.resolve() or d.parent == d:
                    break
                d = d.parent
            if owner:
                owner.sources.extend(Path(dirpath) / f for f in cs)


# ----------------------------------------------------------------------------- defines

def unity_defines(unity_version: str, input_system: bool) -> set[str]:
    major, minor = (int(x) for x in re.match(r"(\d+)\.(\d+)", unity_version).groups())
    d = {
        "UNITY_EDITOR", "UNITY_EDITOR_64", "UNITY_EDITOR_WIN", "UNITY_STANDALONE_WIN", "UNITY_STANDALONE",
        "PLATFORM_STANDALONE_WIN", "PLATFORM_STANDALONE", "UNITY_64", "ENABLE_MONO", "ENABLE_PROFILER",
        "UNITY_ASSERTIONS", "DEBUG", "TRACE", "NET_4_6", "NET_UNITY_4_8", "NET_STANDARD", "NET_STANDARD_2_0",
        "NET_STANDARD_2_1", "NETSTANDARD", "NETSTANDARD2_1", "CSHARP_7_3_OR_NEWER", "CSHARP_7_OR_LATER",
        "ENABLE_UNITYWEBREQUEST", "ENABLE_CLOUD_SERVICES", "ENABLE_UNITY_COLLECTIONS_CHECKS",
        "ENABLE_BURST_AOT", "ENABLE_DIRECTOR", "ENABLE_PHYSICS", "ENABLE_UNITYEVENTS", "ENABLE_UIELEMENTS",
        "ENABLE_SPRITES", "ENABLE_TERRAIN", "ENABLE_VIDEO", "ENABLE_AUDIO", "ENABLE_PARTICLE_SYSTEM",
        "ENABLE_TEXTURE_STREAMING", "ENABLE_MANAGED_JOBS", "ENABLE_MANAGED_TRANSFORM_JOBS",
        "ENABLE_MANAGED_ANIMATION_JOBS", "ENABLE_MANAGED_AUDIO_JOBS", "ENABLE_LEGACY_INPUT_MANAGER",
        "ENABLE_RUNTIME_GI", "ENABLE_NAVIGATION", "UNITY_INCLUDE_TESTS",
    }
    if input_system:
        d.add("ENABLE_INPUT_SYSTEM")
    for m in (3, 4, 5, 6):
        d.add(f"UNITY_5_{m}_OR_NEWER")
    for since, names in TEXTCORE_DEFINES:
        if (major, minor) >= since:
            d.update(names)
    d.add(f"UNITY_{major}")
    d.add(f"UNITY_{major}_{minor}")
    d.add(f"UNITY_{unity_version.split('f')[0].split('b')[0].split('a')[0].replace('.', '_')}")
    for y in range(2017, 2024):
        for m in range(1, 5):
            if major >= 6000 or (major, minor) >= (y, m):
                if not (y == 2023 and m > 3):
                    d.add(f"UNITY_{y}_{m}_OR_NEWER")
    if major >= 6000:
        for m in range(0, minor + 1):
            d.add(f"UNITY_6000_{m}_OR_NEWER")
    return d


def constraints_ok(constraints: list[str], defines: set[str]) -> bool:
    for c in constraints:
        alts = [x.strip() for x in c.split("||")]
        if not any((a[1:] not in defines) if a.startswith("!") else (a in defines) for a in alts):
            return False
    return True


# ----------------------------------------------------------------------------- managed dll helpers

def is_managed(dll: Path) -> bool:
    try:
        with open(dll, "rb") as f:
            b = f.read(4096)
        if b[:2] != b"MZ":
            return False
        pe = struct.unpack_from("<I", b, 0x3C)[0]
        if b[pe:pe + 4] != b"PE\0\0":
            return False
        opt = pe + 24
        magic = struct.unpack_from("<H", b, opt)[0]
        dd = opt + (96 if magic == 0x10B else 112)
        rva, size = struct.unpack_from("<II", b, dd + 14 * 8)
        return rva != 0 and size != 0
    except Exception:
        return False


def plugin_explicit(dll: Path) -> bool:
    meta = Path(str(dll) + ".meta")
    return meta.exists() and re.search(r"isExplicitlyReferenced:\s*1", meta.read_text(errors="ignore")) is not None


def plugin_editor_compatible(dll: Path) -> bool:
    meta = Path(str(dll) + ".meta")
    if not meta.exists():
        return True
    t = meta.read_text(errors="ignore")
    if "Any:" not in t and "Editor:" not in t:
        return True
    m = re.search(r"Editor:\s*\n\s*enabled:\s*(\d)", t)
    if m:
        return m.group(1) == "1"
    m = re.search(r"Any:\s*\n\s*enabled:\s*(\d)", t)
    return not m or m.group(1) == "1"


# ----------------------------------------------------------------------------- main

def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--unity", required=True, type=Path, help="<Unity>/Editor/Data")
    ap.add_argument("--dotnet", required=True, type=Path)
    ap.add_argument("--csc", type=Path, help="csc.dll (default: from the .NET SDK)")
    ap.add_argument("--package", action="append", default=[], type=Path, help="target package root(s)")
    ap.add_argument("--assets", action="append", default=[], type=Path, help="target Assets-style dir(s) with asmdefs")
    ap.add_argument("--dep-package", action="append", default=[], type=Path,
                    help="extra package root(s) available as dependencies but not checked themselves (e.g. a pinned git package)")
    ap.add_argument("--manifest", choices=sorted(MANIFESTS), default="full")
    ap.add_argument("--unity-version", default=None)
    ap.add_argument("--langversion", default="9.0")
    ap.add_argument("--out", type=Path, default=Path("build/unity-check"))
    ap.add_argument("--registry", action="store_true", help="fetch packages the Editor does not bundle from packages.unity.com")
    ap.add_argument("--with", dest="with_packages", action="append", default=[], metavar="PACKAGE",
                    help="extra manifest package (bundled, or the newest compatible one from the registry with --registry), e.g. com.unity.netcode.gameobjects")
    ap.add_argument("--pin", action="append", default=[], metavar="NAME=VERSION",
                    help="use exactly this registry version of a package (needs --registry), e.g. com.unity.cinemachine=2.10.7")
    ap.add_argument("--warn-as-error", default="CS0618,CS0619,CS0612", help="warning codes that fail target assemblies")
    args = ap.parse_args()

    unity: Path = args.unity.resolve()
    work: Path = args.out.resolve()
    (work / "bin").mkdir(parents=True, exist_ok=True)
    csc = args.csc or next(iter(sorted(args.dotnet.resolve().parent.glob("sdk/*/Roslyn/bincore/csc.dll"))), None)
    if not csc:
        print("csc.dll not found; pass --csc"); return 2

    uver = args.unity_version
    if not uver:
        m = re.search(r"Unity-(\d+\.\d+\.\d+\w*)", str(unity)) or re.search(r"unity-(\d+\.\d+)", str(unity))
        uver = m.group(1) if m else "6000.0.0f1"
    pins = {}
    for pin in args.pin:
        n, _, v = pin.partition("=")
        if not n or not v:
            print(f"--pin expects NAME=VERSION, got {pin!r}"); return 2
        pins[n.strip()] = v.strip()
    idx = PackageIndex(unity, work, uver, args.registry, pins)
    targets = [load_package(p.resolve()) for p in args.package]
    if any(t is None for t in targets):
        print("a --package has no package.json"); return 2
    deps = [load_package(p.resolve()) for p in args.dep_package]
    if any(d is None for d in deps):
        print("a --dep-package has no package.json"); return 2
    manifest = MANIFESTS[args.manifest] + list(args.with_packages)
    pkgs = idx.closure(manifest, targets + deps)
    versions = {n: p.version for n, p in pkgs.items()}
    versions["Unity"] = uver
    defines = unity_defines(uver, "com.unity.inputsystem" in pkgs)
    print(f"Unity {uver}, manifest={args.manifest}: {', '.join(f'{n}@{p.version}' for n, p in sorted(pkgs.items()))}")

    # ---- discover assemblies
    asms: list[Asm] = []
    asmrefs = []
    roots: list[Path] = []
    target_roots = {t.root.resolve() for t in targets} | {a.resolve() for a in args.assets}
    for p in pkgs.values():
        a, r = discover(p.root, p, p.root.resolve() in target_roots)
        asms += a; asmrefs += r; roots.append(p.root)
    for d in args.assets:
        a, r = discover(d.resolve(), None, True)
        asms += a; asmrefs += r; roots.append(d.resolve())
    by_name = {a.name: a for a in asms}
    by_guid = {a.guid: a for a in asms if a.guid}
    assign_sources(roots, asms, asmrefs, by_name, by_guid)

    # precompiled dlls in packages
    dlls: dict[str, Path] = {}
    auto_dlls: list[Path] = []
    for p in pkgs.values():
        for f in glob.glob(str(p.root / "**/*.dll"), recursive=True):
            fp = Path(f)
            if any(skip_dir(x) for x in fp.relative_to(p.root).parts[:-1]):
                continue
            if not is_managed(fp) or not plugin_editor_compatible(fp):
                continue
            dlls.setdefault(fp.name, fp)
            if not plugin_explicit(fp):
                auto_dlls.append(fp)

    engine = sorted((unity / "Managed/UnityEngine").glob("*.dll"))
    engine += [unity / "Managed/UnityEditor.Graphs.dll"]
    api = unity / "UnityReferenceAssemblies/unity-4.8-api"
    net = [api / n for n in NET_REFS if (api / n).exists()] + sorted((api / "Facades").glob("*.dll"))
    # Unity 6 adds extra BCL assemblies to Editor compiles (e.g. System.Reflection.Metadata,
    # used by Test Framework 1.9).
    bcl_ext = unity / "BCLExtensions/TargetingPacks/netstandard2.1/ref"
    if bcl_ext.is_dir():
        net += sorted(bcl_ext.glob("*.dll"))

    # ---- which assemblies to build: targets + their reference closure
    def asm_defines(a: Asm) -> set[str]:
        ds = set(defines)
        for vd in a.data.get("versionDefines", []) or []:
            n = vd.get("name", "")
            if n in versions and ver_matches(vd.get("expression", ""), versions[n]):
                ds.add(vd["define"])
        rsp = a.path.parent / "csc.rsp"
        if rsp.exists():
            for line in rsp.read_text().split():
                if line.startswith(("-define:", "/define:", "-d:")):
                    ds.update(x for x in re.split("[;,]", line.split(":", 1)[1]) if x)
        return ds

    def editor_ok(a: Asm) -> bool:
        inc = a.data.get("includePlatforms") or []
        exc = a.data.get("excludePlatforms") or []
        return (not inc or "Editor" in inc) and "Editor" not in exc

    def resolve_refs(r: str) -> list[Asm]:
        if r.startswith("GUID:"):
            a = by_guid.get(r[5:])
            return [a] if a else []
        if r in by_name:
            return [by_name[r]]
        return [by_name[n] for n in REFERENCE_ALIASES.get(r, []) if n in by_name]

    def explicit_refs(a: Asm) -> list[Asm]:
        out: list[Asm] = []
        for r in a.data.get("references", []) or []:
            out += [x for x in resolve_refs(r) if x not in out]
        return out

    closure_memo: dict[str, set[str]] = {}

    def closure(a: Asm) -> set[str]:
        if a.name not in closure_memo:
            closure_memo[a.name] = set()
            acc: set[str] = set()
            for x in explicit_refs(a):
                acc.add(x.name)
                acc |= closure(x)
            closure_memo[a.name] = acc
        return closure_memo[a.name]

    implicit_names: list[str] = []
    for pkg_name, (min_major, names) in CORE_PACKAGE_ASSEMBLIES.items():
        if pkg_name in pkgs and parse_ver(pkgs[pkg_name].version)[0] >= min_major:
            implicit_names += names

    def all_refs(a: Asm) -> list[Asm]:
        out = explicit_refs(a)
        if not a.data.get("noEngineReferences"):
            for n in implicit_names:
                x = by_name.get(n)
                # cycle-safe: never make a core assembly depend on something that needs it
                if x and x.name != a.name and x not in out and a.name not in closure(x):
                    out.append(x)
        return out

    order: list[Asm] = []
    state: dict[str, str] = {}
    skipped: dict[str, str] = {}

    def visit(a: Asm, chain: tuple = ()):
        if state.get(a.name) == "done" or a.name in skipped:
            return
        if state.get(a.name) == "busy":
            raise SystemExit(f"assembly reference cycle: {' -> '.join(chain + (a.name,))}")
        if not editor_ok(a):
            skipped[a.name] = "not an Editor assembly"; return
        if not constraints_ok(a.data.get("defineConstraints", []) or [], asm_defines(a)):
            skipped[a.name] = f"defineConstraints {a.data.get('defineConstraints')} unmet"; return
        state[a.name] = "busy"
        for ra in all_refs(a):
            visit(ra, chain + (a.name,))
        state[a.name] = "done"
        order.append(a)

    for a in asms:
        if a.target:
            visit(a)

    built: dict[str, Path] = {}
    failures: list[str] = []
    report: list[tuple[str, str, list[str]]] = []  # (assembly, headline, detail lines) for CI
    warn_err = {w.strip() for w in args.warn_as_error.split(",") if w.strip()}
    for a in order:
        if not a.sources:
            print(f"  (no sources) {a.name}")
            continue
        refs: list[Path] = list(net)
        if not a.data.get("noEngineReferences"):
            refs += engine
        missing = []
        # references to packages that are not installed resolve to nothing: Unity ignores them
        for ra in all_refs(a):
            if ra.name in built:
                refs.append(built[ra.name])
            elif ra.name not in skipped:
                missing.append(ra.name)
        if a.data.get("overrideReferences"):
            for n in a.data.get("precompiledReferences", []) or []:
                if n in dlls:
                    refs.append(dlls[n])
                else:
                    print(f"  note: {a.name}: precompiled reference {n} not found")
        else:
            refs += auto_dlls
        # The IL postprocessor API belongs to code-generation assemblies.
        # Exposing it as a global reference to runtime assemblies makes
        # Unity.CompilationPipeline shadow UnityEditor.Compilation.CompilationPipeline.
        if not a.name.endswith((".CodeGen", ".ILPostProcessor")):
            refs = [r for r in refs if not (
                r.name.startswith("Unity.CompilationPipeline.") and
                r.name not in (a.data.get("precompiledReferences") or [])
            )]
        if missing:
            failures.append(a.name)
            print(f"FAIL {a.name}: dependencies failed to build: {', '.join(missing)}")
            report.append((a.name, f"dependencies failed: {', '.join(missing)}", []))
            continue
        out = work / "bin" / f"{a.name}.dll"
        rsp = work / f"{a.name}.rsp"
        ds = sorted(asm_defines(a))
        lines = [
            "-target:library", "-nologo", "-nostdlib", "-noconfig", "-deterministic", "-debug-",
            f"-langversion:{args.langversion}", f"-out:{out}", "-nowarn:1701,1702,0169,0649,0414,1591",
            f"-define:{';'.join(ds)}",
        ]
        if a.data.get("allowUnsafeCode"):
            lines.append("-unsafe")
        seen = set()
        for r in refs:
            key = r.name.lower()
            if key in seen:
                continue
            seen.add(key)
            lines.append(f'-r:"{r}"')
        lines += [f'"{s}"' for s in sorted(set(a.sources))]
        rsp.write_text("\n".join(lines))
        proc = subprocess.run([str(args.dotnet), str(csc), f"@{rsp}"], capture_output=True, text=True)
        outtxt = (proc.stdout + proc.stderr).strip()
        diag = [l for l in outtxt.splitlines() if re.search(r"(error|warning) CS\d+", l)]
        errors = [l for l in diag if " error " in l]
        bad_warn = [l for l in diag if " warning " in l and re.search(r"warning (CS\d+)", l).group(1) in warn_err] if a.target else []
        tag = "TARGET " if a.target else ""
        if proc.returncode != 0 or errors:
            failures.append(a.name)
            print(f"FAIL {tag}{a.name} ({len(a.sources)} files): {len(errors)} error(s)")
            for l in (errors or outtxt.splitlines())[:60]:
                print("   ", l)
            report.append((a.name, f"{tag}{len(errors)} compile error(s)", (errors or outtxt.splitlines())[:40]))
            continue
        built[a.name] = out
        warns = [l for l in diag if " warning " in l]
        print(f"ok   {tag}{a.name} ({len(a.sources)} files{f', {len(warns)} warnings' if warns else ''})")
        if a.target:
            for l in warns[:40]:
                print("   ", l)
        if bad_warn:
            failures.append(a.name)
            print(f"FAIL {tag}{a.name}: {len(bad_warn)} warning(s) treated as errors ({', '.join(sorted(warn_err))})")
            report.append((a.name, f"{tag}{len(bad_warn)} obsolete-API warning(s) treated as errors", bad_warn[:40]))
    for n, why in sorted(skipped.items()):
        if any(a.name == n and a.target for a in asms):
            print(f"skip TARGET {n}: {why}")
    target_fail = [f for f in failures if by_name.get(f) and by_name[f].target]
    print(f"\n{len(built)} assemblies built, {len(failures)} failed ({len(target_fail)} target).")
    if os.environ.get("GITHUB_ACTIONS") == "true" and report:
        github_report(report, uver, args.manifest, work)
    return 1 if target_fail else 0


def github_report(report, uver: str, manifest: str, work: Path):
    """Surface failures as GitHub annotations (readable without a login, unlike job logs)
    and in the job summary. GitHub keeps at most 10 error annotations per step, so each
    annotation carries one assembly's errors, root causes (real compile errors) first."""
    def esc(t: str) -> str:
        return t.replace("%", "%25").replace("\r", "%0D").replace("\n", "%0A")

    def prop(t: str) -> str:  # annotation properties additionally escape ':' and ','
        return esc(t).replace(":", "%3A").replace(",", "%2C")

    def short(line: str) -> str:
        line = line.replace(str(work) + os.sep, "").replace(str(Path.cwd()) + os.sep, "")
        return re.sub(r"^.*?/(pkgs/|crates/)", r"\1", line)

    roots = [r for r in report if not r[1].startswith("dependencies failed")]
    deps = [r for r in report if r[1].startswith("dependencies failed")]
    for name, head, lines in roots[:9]:
        body = "\n".join(short(l) for l in lines)
        print(f"::error title={prop(f'Unity {uver} ({manifest}) {name} - {head}')}::{esc(body)}")
    rest = roots[9:] + deps
    if rest:
        print(f"::error title={prop(f'Unity {uver} ({manifest}) also failed')}::{esc(chr(10).join(f'{n}: {h}' for n, h, _ in rest))}")
    summary = os.environ.get("GITHUB_STEP_SUMMARY")
    if summary:
        with open(summary, "a", encoding="utf-8") as f:
            f.write(f"### Unity {uver} — {manifest} manifest\n\n")
            for name, head, lines in report:
                f.write(f"**{name}** — {head}\n\n")
                if lines:
                    f.write("```\n" + "\n".join(short(l) for l in lines) + "\n```\n\n")


if __name__ == "__main__":
    sys.exit(main())
