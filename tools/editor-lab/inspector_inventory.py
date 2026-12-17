"""Read one North Pier Inspector inventory receipt without talking to Unity.

    python3 -B tools/editor-lab/inspector_inventory.py /path/to/NEW_CLONE/Lab

For the separate census, copy inspector/PreviewInspectorInventoryTests.cs into
Assets/Tests of a closed disposable North Pier clone prepared with the Inspector
probe. Full suites without this opt-in should omit the file. Outcomes describe
the empty-object picker, never component writes.
"""
import argparse
from collections import Counter
from hashlib import sha256
import json
from pathlib import Path
import re

from review_inputs import need

HERE = Path(__file__).resolve().parent
TEST = "Assets/Tests/PreviewInspectorInventoryTests.cs"
BRIDGE = "Packages/com.studio.agentbridge/Editor/Commands/"
FILES = {"testSha256": (TEST, HERE / "inspector" / Path(TEST).name)}
for key, name in (("catalogSha256", "InspectorCatalog.cs"), ("editSha256", "EditorInspectorEdit.cs")):
    FILES[key] = (BRIDGE + name, HERE.parents[1] / "crates/studio-templates/bundle" / BRIDGE / name)
SCOPE = "loaded-public-components-empty-object"
LISTED = {"offered", "blocked"}
OMITTED = {"abstract", "open-generic", "obsolete", "editor-only", "hidden-menu", "not-indexed"}


def local(path):
    need(path.resolve(strict=True) == path and path.is_file(), "Missing or linked lab file")
    return path


def verify(receipt):
    need(type(receipt) is dict and set(receipt) == {
        "schema", "unityVersion", "scope", "assemblies", "dynamicSkipped", "publicComponents",
        "count", "pages", "pageSize", "outcomes", *FILES}, "Unknown inventory schema")
    for key in ("schema", "assemblies", "dynamicSkipped", "publicComponents", "count", "pages", "pageSize"):
        need(type(receipt[key]) is int and receipt[key] >= 0, "Malformed inventory total")
    need(receipt["schema"] == 1 and receipt["unityVersion"] == "6000.5.10f1"
         and receipt["scope"] == SCOPE and receipt["assemblies"] > 0, "Wrong version or inventory scope")
    size, count = receipt["pageSize"], receipt["count"]
    need(size == 8 and count > size and receipt["pages"] == (count + size - 1) // size,
         "Incomplete picker pages")
    for key, (_, source) in FILES.items():
        need(sha256(source.read_bytes()).hexdigest() == receipt[key], "Mismatch with this checkout's inventory sources")
    rows = receipt["outcomes"]
    need(type(rows) is list and 0 < len(rows) <= 100000, "Invalid component list")
    identities, slots, public = {}, set(), Counter()
    for entry in rows:
        need(type(entry) is dict and set(entry) == {"type", "assembly", "public", "indexed", "slot",
                                                  "outcome", "reason"}, "Unexpected inventory row")
        identity = (entry["assembly"], entry["type"])
        outcome, reason, slot = entry["outcome"], entry["reason"], entry["slot"]
        need(all(type(label) is str and label.strip() and label.isprintable() and "/" not in label
                 and "\\" not in label for label in identity) and identity not in identities,
             "Unsafe or duplicate component name")
        need(type(entry["public"]) is bool and type(entry["indexed"]) is bool and type(slot) is int
             and type(outcome) is str and outcome in LISTED | OMITTED and type(reason) is str
             and reason.isprintable() and "/" not in reason and "\\" not in reason
             and (bool(reason.strip()) if outcome == "blocked" else reason == ""), "Malformed disposition")
        if outcome in LISTED:
            need(entry["indexed"] and 1 <= slot <= count and slot not in slots, "Invalid catalog slot")
            slots.add(slot)
        else:
            need(slot == 0 and entry["public"] and (outcome != "not-indexed" or not entry["indexed"]),
                 "Invalid omitted type")
        identities[identity] = outcome
        if entry["public"]:
            public[outcome] += 1
    need(len(slots) == count and sum(public.values()) == receipt["publicComponents"], "Missing slot or public class")
    for name, expected in (("MagsInspectorProbeFields", "offered"), ("UnityEngine.Rigidbody", "offered"),
                           ("UnityEngine.Rigidbody2D", "offered"), ("UnityEngine.BoxCollider", "offered"),
                           ("UnityEngine.MeshRenderer", "blocked")):
        matches = [r for r in rows if r["type"] == name]
        need(len(matches) == 1 and matches[0]["public"] and matches[0]["outcome"] == expected
             and (name != "MagsInspectorProbeFields" or matches[0]["assembly"] == "Assembly-CSharp"),
             "Missing script, physics distinction or dependency guard")
    return dict(scope=SCOPE, pages=receipt["pages"], catalogCount=count, publicComponents=receipt["publicComponents"],
                nonPublicListed=count - public["offered"] - public["blocked"], publicOutcomes=dict(sorted(public.items())),
                dynamicAssembliesSkipped=receipt["dynamicSkipped"], unindexedPublic=public["not-indexed"])


def inspect(root):
    root = root.absolute()
    need(root.resolve(strict=True) == root and root.name == "Lab"
         and not (root / ".git").exists() and not (root / ".git").is_symlink(), "Expected a local disposable Lab")
    for name in (".mags-disposable", ".mags-inspector-probe"):
        need(local(root / name).read_bytes() == b"", "Changed disposable fixture marker")
    for name in ("Assets/North Pier.unity", "Assets/Editor/PierLab.cs", "Assets/MagsInspectorProbeFields.cs"):
        local(root / name)
    folder = root / "Library"
    need(folder.resolve(strict=True) == folder, "Linked Library")
    paths = list(folder.glob("MagsInspectorInventory-*.json"))
    need(len(paths) == 1 and re.fullmatch(r"MagsInspectorInventory-[0-9a-f]{32}\.json", paths[0].name)
         and local(paths[0]).stat().st_size <= 16 << 20, "Expected one fresh inventory receipt")
    raw = paths[0].read_bytes()
    receipt = json.loads(raw)
    summary = verify(receipt)
    for key, (name, _) in FILES.items():
        need(sha256(local(root / name).read_bytes()).hexdigest() == receipt[key], "Installed inventory sources changed")
    return dict(**summary, receiptSha256=sha256(raw).hexdigest())


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("lab", type=Path)
    print(json.dumps(inspect(parser.parse_args().lab), sort_keys=True))
