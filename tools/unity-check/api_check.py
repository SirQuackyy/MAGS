#!/usr/bin/env python3
"""Static Unity API check (no compiler needed, runs nothing it downloads).

Reads Unity's own XML API docs (<Unity>/Editor/Data/Managed/UnityEngine/*.xml)
and the C# sources of the Editor's bundled packages, then flags, in the target
C# sources:

  * `using` namespaces that do not exist,
  * `Type.Member` accesses where `Type` is a Unity/package type and `Member`
    is not a documented member (or nested type) of any type with that name,
  * `new T(` / `typeof(T)` / `[T(` / `: T` type names that resolve nowhere.

It is a triage tool: it can report false positives (undocumented public
members, members inherited from base types) and it cannot see overload or type
errors. The authoritative check is `compile.py`.

    python3 tools/unity-check/api_check.py --unity <Unity>/Editor/Data <dir-or-file>...
"""

from __future__ import annotations

import argparse
import os
import re
import sys
from collections import defaultdict
from pathlib import Path

PACKAGES = [
    "com.unity.inputsystem", "com.unity.localization", "com.unity.render-pipelines.universal",
    "com.unity.render-pipelines.core", "com.unity.test-framework", "com.unity.ugui", "com.unity.2d.sprite",
    "com.unity.2d.tilemap", "com.unity.cinemachine", "com.unity.timeline", "com.unity.ai.navigation",
    # multiplayer starter kit (6000.7 bundles NGO as a .tgz and Transport / Multiplayer Play Mode as built-ins)
    "com.unity.netcode.gameobjects", "com.unity.transport", "com.unity.multiplayer.playmode",
]
EXTERNAL_NS = ("System", "NUnit", "Newtonsoft", "Microsoft", "JetBrains", "Mono")
CS_KEYWORDS = set("""abstract as base bool break byte case catch char checked class const continue decimal default
delegate do double else enum event explicit extern false finally fixed float for foreach goto if implicit in int
interface internal is lock long namespace new null object operator out override params private protected public
readonly ref return sbyte sealed short sizeof stackalloc static string struct switch this throw true try typeof uint
ulong unchecked unsafe ushort using virtual void volatile while var dynamic nameof await async get set value""".split())


def strip_code(src: str) -> str:
    src = re.sub(r"/\*.*?\*/", " ", src, flags=re.S)
    src = re.sub(r"//[^\n]*", " ", src)
    src = re.sub(r'@"(?:[^"]|"")*"', '""', src)
    src = re.sub(r'\$?"(?:\\.|[^"\\\n])*"', '""', src)
    src = re.sub(r"'(?:\\.|[^'\\\n])'", "' '", src)
    return src


def load_xml_docs(xmls, types=None, members=None, namespaces=None):
    types = types if types is not None else defaultdict(set)      # simple name -> full names
    members = members if members is not None else defaultdict(set)  # full type name -> member names
    namespaces = namespaces if namespaces is not None else set()
    for xml in xmls:
        for m in re.finditer(r'<member name="([TMPFE?]):([^"(]+)', Path(xml).read_text(errors="ignore")):
            kind, full = m.groups()
            full = re.sub(r"`+\d+", "", full)
            if kind == "T":
                simple = full.rsplit(".", 1)[-1]
                types[simple].add(full)
                ns = full.rsplit(".", 1)[0]
                while ns:
                    namespaces.add(ns)
                    ns = ns.rsplit(".", 1)[0] if "." in ns else ""
                parent = full.rsplit(".", 1)[0]
                members[parent].add(simple)  # nested types count as members
            else:
                owner, _, name = full.rpartition(".")
                name = name.replace("#ctor", "ctor")
                members[owner].add(name)
    return types, members, namespaces


def load_unity(unity: Path):
    return load_xml_docs(sorted((unity / "Managed/UnityEngine").glob("*.xml")))


def iter_dir_sources(root: Path):
    """(relative path, text) of every package C# file under a source root (skips Tests and `~` folders)."""
    for dirpath, dirnames, files in os.walk(root):
        dirnames[:] = [d for d in dirnames if not d.endswith("~") and d not in ("Tests",)]
        for f in files:
            if f.endswith(".cs"):
                yield f, Path(dirpath, f).read_text(errors="ignore")


def iter_tgz_sources(tgz: Path):
    """Same, read straight from a package .tgz (nothing is extracted or executed)."""
    import tarfile
    with tarfile.open(tgz) as tf:
        for m in tf.getmembers():
            parts = m.name.split("/")
            if not m.isfile() or not m.name.endswith(".cs") or any(x.endswith("~") or x == "Tests" for x in parts[:-1]):
                continue
            fh = tf.extractfile(m)
            if fh is not None:
                yield parts[-1], fh.read().decode("utf-8", errors="ignore")


def scan_package_sources(root: Path, types, members, namespaces):
    scan_sources(iter_dir_sources(root), types, members, namespaces)


def scan_sources(sources, types, members, namespaces):
    decl = re.compile(r"\b(?:public|protected)\s+(?:[\w<>\[\],\s]*?\s)?(?:class|struct|interface|enum|delegate\s+\S+)\s+(\w+)")
    memb = re.compile(r"\b(?:public|protected)\s+(?:static\s+|virtual\s+|override\s+|abstract\s+|readonly\s+|const\s+|sealed\s+|new\s+|extern\s+|unsafe\s+|event\s+)*[\w<>\[\],.?]+\s+(\w+)\s*(?:[({;=]|=>|$)")
    enum_body = re.compile(r"\benum\s+(\w+)[^{]*\{([^}]*)\}", re.S)
    for _name, text in sources:
        src = strip_code(text)
        ns = re.search(r"\bnamespace\s+([\w.]+)", src)
        nsn = ns.group(1) if ns else ""
        if nsn:
            n = nsn
            while n:
                namespaces.add(n)
                n = n.rsplit(".", 1)[0] if "." in n else ""
        # Track type nesting by indentation so nested types/members land on the right owner.
        stack: list[tuple[int, str]] = []
        for line in src.splitlines():
            if not line.strip() or line.lstrip().startswith("#"):
                continue
            ind = len(line) - len(line.lstrip())
            while stack and ind <= stack[-1][0] and not line.strip().startswith("{"):
                stack.pop()
            m = decl.search(line)
            if m:
                owner = stack[-1][1] if stack else (nsn or "")
                full = f"{owner}.{m.group(1)}" if owner else m.group(1)
                types[m.group(1)].add(full)
                if stack:
                    members[stack[-1][1]].add(m.group(1))
                stack.append((ind, full))
                continue
            if stack:
                # `Action<object, InputActionChange> onActionChange`: no spaces inside generic args
                mm = memb.search(re.sub(r",\s+", ",", line))
                if mm:
                    members[stack[-1][1]].add(mm.group(1))
        for em in enum_body.finditer(src):
            full = f"{nsn}.{em.group(1)}" if nsn else em.group(1)
            for v in em.group(2).split(","):
                v = v.strip().split("=")[0].strip()
                if v:
                    members[full].add(v)


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--unity", required=True, type=Path)
    ap.add_argument("paths", nargs="+", type=Path)
    ap.add_argument("--allow", default="", help="comma-separated Type.Member pairs to ignore")
    ap.add_argument("--dotnet-ref", type=Path, help="dir with .NET reference XML docs (e.g. <sdk>/packs/Microsoft.NETCore.App.Ref/<v>/ref/net8.0)")
    ap.add_argument("--extra-xml", action="append", default=[], type=Path, help="extra XML doc files (Newtonsoft.Json.xml, nunit.framework.xml)")
    ap.add_argument("--package-src", action="append", default=[], type=Path, help="extra package source roots to scan for types (e.g. a fetched com.unity.recorder)")
    args = ap.parse_args()
    unity = args.unity.resolve()
    types, members, namespaces = load_unity(unity)
    ext_xml = list(args.extra_xml)
    if args.dotnet_ref:
        ext_xml += sorted(args.dotnet_ref.glob("*.xml"))
    load_xml_docs(ext_xml, types, members, namespaces)
    have_bcl = bool(args.dotnet_ref)
    builtin = unity / "Resources/PackageManager/BuiltInPackages"
    editor_tgz = unity / "Resources/PackageManager/Editor"
    for p in PACKAGES:
        if (builtin / p).is_dir():
            scan_package_sources(builtin / p, types, members, namespaces)
        else:
            hits = sorted(t for t in editor_tgz.glob(f"{p}-*.tgz") if re.fullmatch(re.escape(p) + r"-\d[\w.\-]*\.tgz", t.name))
            if hits:
                scan_sources(iter_tgz_sources(hits[-1]), types, members, namespaces)
    for extra in args.package_src:
        if extra.is_dir():
            scan_package_sources(extra, types, members, namespaces)

    files: list[Path] = []
    for p in args.paths:
        files += [p] if p.is_file() else sorted(p.rglob("*.cs"))
    own_types: set[str] = set()
    own_ns: set[str] = set()
    texts = {}
    for f in files:
        src = strip_code(f.read_text(errors="ignore"))
        texts[f] = src
        own_types.update(re.findall(r"\b(?:class|struct|interface|enum|record)\s+(\w+)", src))
        own_types.update(re.findall(r"\bdelegate\s+[\w<>\[\],.?]+\s+(\w+)\s*\(", src))
        for n in re.findall(r"\bnamespace\s+([\w.]+)", src):
            while n:
                own_ns.add(n)
                n = n.rsplit(".", 1)[0] if "." in n else ""
    allow = {a.strip() for a in args.allow.split(",") if a.strip()}

    problems: list[str] = []
    for f, src in texts.items():
        lines = src.splitlines()
        usings = re.findall(r"^\s*using\s+(?:static\s+)?([\w.]+)\s*;", src, re.M)
        aliases = dict(re.findall(r"^\s*using\s+(\w+)\s*=\s*([\w.]+)\s*;", src, re.M))
        for u in usings:
            if u in namespaces or u in own_ns or (not have_bcl and u.startswith(EXTERNAL_NS)):
                continue
            problems.append(f"{f}: using {u}; — namespace not found")
        scope = set(usings) | {""}
        for n in re.findall(r"\bnamespace\s+([\w.]+)", src):
            while n:
                scope.add(n)
                n = n.rsplit(".", 1)[0] if "." in n else ""
        generics = set()
        for g in re.findall(r"<\s*([A-Z]\w*(?:\s*,\s*[A-Z]\w*)*)\s*>\s*(?:\(|where|:|\{)", src):
            generics.update(x.strip() for x in g.split(","))
        locals_ = set(re.findall(r"\b[\w<>\[\],.?]+\s+(\w+)\s*(?:=|;|,|\)|\bin\b)", src))

        def in_scope(simple: str) -> set[str]:
            return {full for full in types.get(simple, ()) if full.rsplit(".", 1)[0] in scope or "." not in full}

        def known_type(t: str) -> bool:
            if t in own_types or (t + "Attribute") in own_types or t in generics or t in aliases or t in CS_KEYWORDS:
                return True
            if in_scope(t) or in_scope(t + "Attribute"):
                return True
            # Without BCL docs, accept anything that exists somewhere (can't scope System types).
            return not have_bcl and (t in types or (t + "Attribute") in types)

        for i, line in enumerate(lines, 1):
            for m in re.finditer(r"(?<![\w.])([A-Z]\w*)\.([A-Za-z_]\w*)", line):
                t, mem = m.groups()
                if t in own_types or t in locals_ or t in aliases or t in generics or f"{t}.{mem}" in allow:
                    continue
                fulls = in_scope(t)
                if not fulls:
                    continue
                if any(mem in members.get(full, ()) for full in fulls):
                    continue
                if any(f"{full}.{mem}" in namespaces for full in fulls) or f"{t}.{mem}" in namespaces:
                    continue
                # Inherited members (e.g. Object.name, Component.transform) live on base types.
                if mem in ("name", "hideFlags", "GetInstanceID", "ToString", "Equals", "GetHashCode", "GetType",
                           "transform", "gameObject", "tag", "enabled", "GetComponent", "Instantiate", "Destroy",
                           "DestroyImmediate", "FindObjectsByType", "FindFirstObjectByType", "FindAnyObjectByType"):
                    continue
                problems.append(f"{f}:{i}: {t}.{mem} — no documented member `{mem}` on {', '.join(sorted(fulls))}")
            for m in re.finditer(r"(?:\bnew\s+|typeof\(\s*|(?<![\w\]])\[\s*|\b(?:class|struct|interface)\s+\w+(?:<[^>]*>)?\s*:\s*)([A-Z]\w*)(?=\s*[\(<\]\{,;)]|\s*$)", line):
                t = m.group(1)
                if known_type(t):
                    continue
                problems.append(f"{f}:{i}: type `{t}` not found in scope (usings: {', '.join(sorted(u for u in usings))})")
    for p in sorted(set(problems)):
        print(p)
    print(f"\n{len(set(problems))} potential problem(s) in {len(files)} file(s).")
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
