"""Offline checker cases. Never run the Unity suite or claim attached evidence."""
import copy
from hashlib import sha256
import json
from pathlib import Path
import tempfile
import unittest

from inspector_inventory import FILES, SCOPE, inspect, verify


def fixture():
    rows = []
    for slot, name in enumerate(("MagsInspectorProbeFields", "Rigidbody", "Rigidbody2D", "BoxCollider", "MeshRenderer",
                                 "Collider2DProbe", "ColliderProbe", "LightProbe", "InternalProbe"), start=1):
        dependency = name == "MeshRenderer"
        rows.append(dict(type=name if slot == 1 else "UnityEngine." + name,
                         assembly="Assembly-CSharp" if slot == 1 else "UnityEngine.CoreModule",
                         public=slot != 9, indexed=True, slot=slot, outcome="blocked" if dependency else "offered",
                         reason="Add MeshFilter first." if dependency else ""))
    rows += [dict(type="Sample." + kind, assembly="Example", public=True, indexed=kind != "not-indexed",
                  slot=0, outcome=kind, reason="") for kind in ("abstract", "editor-only", "hidden-menu", "not-indexed")]
    hashes = {k: sha256(src.read_bytes()).hexdigest() for k, (_, src) in FILES.items()}
    return dict(schema=1, unityVersion="6000.5.10f1", scope=SCOPE, assemblies=30, dynamicSkipped=3,
                publicComponents=12, count=9, pages=2, pageSize=8, outcomes=rows, **hashes)


class InventoryTests(unittest.TestCase):
    def test_full_suites_never_discover_the_optional_test_without_explicit_install(self):
        relative, source = FILES["testSha256"]
        self.assertEqual(relative, "Assets/Tests/PreviewInspectorInventoryTests.cs")
        self.assertEqual(source.parent.name, "inspector")
        self.assertFalse((source.parents[1] / "Tests" / source.name).exists())

    def test_unindexed_and_blocked_public_components_are_distinct_from_offers(self):
        result = verify(fixture())
        self.assertEqual(result["publicOutcomes"]["offered"], 7)
        self.assertEqual(result["publicOutcomes"]["blocked"], 1)
        self.assertEqual(result["unindexedPublic"], 1)
        self.assertEqual(result["nonPublicListed"], 1)

    def test_partial_pages_unpinned_compiler_or_changed_policy_fail(self):
        for key, value in (("count", 8), ("pages", 1), ("pageSize", 16), ("publicComponents", 11),
                           ("schema", True), ("catalogSha256", "0"*64), ("testSha256", "0"*64),
                           ("editSha256", "0"*64), ("unityVersion", "6000.5.10f2")):
            with self.subTest(key=key), self.assertRaises(ValueError):
                verify({**fixture(), key: value})

    def test_duplicate_slots_hidden_classes_in_the_picker_and_privacy_leaks_fail(self):
        data = fixture()
        for idx, patch in ((0, dict(slot=True)), (1, dict(type="UnityEngine.Rigidbody2D")),
                           (2, dict(slot=2)), (4, dict(reason="")), (4, dict(outcome="offered", reason="")),
                           (5, dict(indexed=False)), (-1, dict(indexed=True)), (-1, dict(slot=10)),
                           (-1, dict(type="/private/project/Name")), (0, dict(path="unexpected")),
                           (2, dict(type="UnityEngine.Only2D")), (0, dict(assembly="Other"))):
            changed = copy.deepcopy(data)
            changed["outcomes"][idx].update(patch)
            with self.subTest(idx=idx, patch=patch), self.assertRaises(ValueError):
                verify(changed)

    def test_one_fresh_unlinked_receipt_and_exact_installed_sources(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve() / "Lab"
            for name in (".mags-disposable", ".mags-inspector-probe", "Assets/Editor/PierLab.cs",
                         "Assets/North Pier.unity", "Assets/MagsInspectorProbeFields.cs"):
                (root / name).parent.mkdir(parents=True, exist_ok=True)
                (root / name).touch()
            for path, src in FILES.values():
                (root / path).parent.mkdir(parents=True, exist_ok=True)
                (root / path).write_bytes(src.read_bytes())
            folder = root / "Library"
            folder.mkdir()
            name = folder / ("MagsInspectorInventory-" + "a"*32 + ".json")
            name.write_text(json.dumps(fixture()))
            self.assertEqual(inspect(root)["receiptSha256"], sha256(name.read_bytes()).hexdigest())
            extra = folder / ("MagsInspectorInventory-" + "b"*32 + ".json")
            extra.write_bytes(name.read_bytes())
            with self.assertRaises(ValueError):
                inspect(root)
            extra.unlink()
            (root / FILES["editSha256"][0]).write_bytes(b"changed")
            with self.assertRaises(ValueError):
                inspect(root)


if __name__ == "__main__":
    unittest.main()
