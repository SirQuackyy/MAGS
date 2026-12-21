"""Open every registered tool through the disconnected desktop command palette."""
import argparse
import csv
import hashlib
import json
import mmap
from pathlib import Path
import subprocess

from review_inputs import need
from tool_sound import prepare, snapshot, unique

ROOT = Path(__file__).resolve().parents[2]
EDITOR = ROOT / "crates/gamedev-studio/src/app/editor"


def catalog():
    inventory = json.loads((ROOT / "docs/editor/role-inventory.json").read_text())["tools"]
    rows = {}
    with (EDITOR / "tool-map.tsv").open() as stream:
        for row in csv.DictReader(stream, delimiter="\t"):
            for tool in (row["tools"] or "").split():
                need(tool not in rows, "Duplicate route for " + tool)
                rows[tool] = row["id"]
    need(set(rows) == set(inventory) and len(rows) > 0, "Inventory and routes disagree")
    return rows


CONDITIONAL = [
    ("form-open", False, False, False),
    ("catalog-true", True, False, False),
    ("form-view", False, True, False),
    ("reconnect", False, False, True),
    ("form-view", False, True, False),
    ("catalog-false", False, False, True),
    ("", True, False, False),
]


def verify(lines, expected, conditional=False):
    records = {}
    done = False
    steps = []
    for line in lines:
        need(not line.startswith(("MAGS_CATALOG_ABORT", "MAGS_CHECK_FAILED")), line)
        if line == "MAGS_CATALOG_DONE":
            need(not done, "Repeated completion")
            done = True
        if line.startswith("MAGS_CATALOG_CONDITIONAL "):
            need(conditional and not done and records.keys() == expected.keys(),
                 "Conditional input outside its located tool")
            row = json.loads(line.split(" ", 1)[1], object_pairs_hook=unique)
            need(len(steps) < len(CONDITIONAL), "Repeated conditional input")
            target, path, can_preview, shown = CONDITIONAL[len(steps)]
            need(set(row) == {"target", "path", "canPreview", "shown", "still"}
                 and row["target"] == target and row["path"] is path
                 and row["canPreview"] is can_preview and row["shown"] is shown
                 and row["still"] is True, "Wrong conditional form or missing Scene")
            steps.append(row)
            continue
        if not line.startswith("MAGS_CATALOG "):
            continue
        row = json.loads(line[len("MAGS_CATALOG "):], object_pairs_hook=unique)
        tool = row["id"]
        need(not done and tool in expected and tool not in records, "Unexpected tool " + tool)
        need(row["page"] == expected[tool] and row["still"] is True, "Wrong page or lost Scene for " + tool)
        records[tool] = row
    need(done and records.keys() == expected.keys(), "Incomplete catalog replay")
    missing = [name for name, row in records.items() if row["pinPainted"] is not True]
    need(not missing, "Missing painted tool details for " + ", ".join(missing))
    need(len(steps) == (len(CONDITIONAL) if conditional else 0), "Incomplete conditional form")
    return records


def run(args):
    expected = catalog()
    if args.conditional:
        expected = {"ai_tree_check": expected["ai_tree_check"]}
    binary = args.binary.resolve(strict=True)
    out = args.out.absolute()
    with binary.open("rb") as stream, mmap.mmap(stream.fileno(), 0, access=mmap.ACCESS_READ) as data:
        for mark in (b".mags-catalog-lab", b"MAGS_CATALOG_ABORT", b"MAGS_CATALOG_DONE"):
            need(data.find(mark) >= 0, "Expected a catalog-enabled development build")
        digest = hashlib.sha256(data).hexdigest()
    phase = "catalog-conditional" if args.conditional else "catalog"
    lab, env = prepare(out, args.capture.absolute(), 500, phase=phase)
    baseline = snapshot(lab)
    log = out / "input.log"
    with log.open("x") as stream:
        subprocess.run([binary], cwd=out, env=env, stdout=stream,
                       stderr=subprocess.STDOUT, timeout=240, check=True)
    need(snapshot(lab) == baseline, "Catalog navigation changed project contents")
    rows = verify(log.read_text().splitlines(), expected, args.conditional)
    with binary.open("rb") as stream:
        need(digest == hashlib.file_digest(stream, "sha256").hexdigest(), "Changed test binary")
    report = dict(binary=digest, scope="Offline palette input and pin paint, saved Scene only",
                  tools=len(rows), destinations=len(set(expected.values())), records=rows)
    if args.conditional:
        report.update(scope="Offline GPUI palette, pointer and conditional form beside saved Scene",
                      conditionalStates=len(CONDITIONAL), offlineReattach=True,
                      actionsSent=0, unchangedProject=True)
    (out / "verified.json").write_text(json.dumps(report, indent=2) + "\n")
    print("PASS", len(rows), "tool routes,", report["destinations"], "destinations containing tools")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("capture", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("--conditional", action="store_true")
    parser.add_argument("--binary", type=Path, required=True)
    run(parser.parse_args())
