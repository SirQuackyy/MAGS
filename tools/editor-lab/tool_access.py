"""Validate the offline Rust sweep against the installed inventory and export a sanitized matrix.

MAGS_TOOL_ACCESS_SWEEP=1 cargo test --locked --offline -p gamedev-studio \
    built_in_tool_access_sweep -- --nocapture --test-threads=1 > sweep.log
python3 tools/editor-lab/tool_access.py sweep.log new-report.json

No subprocesses, project reads, provider checks, credential checks or dispatch.
The synthetic fixture checks role policy and requirements only.
"""
import argparse
from collections import Counter
import csv
import hashlib
import json
from pathlib import Path
import re


ROOT = Path(__file__).resolve().parents[2]
APP = ROOT / "crates/gamedev-studio/src/app"
CORE = ROOT / "crates/studio-core/src"
MARK = "MAGS_TOOL_ACCESS "
CONTEXT = {
    "scope": "Built-in grants only. No dispatch or provider checks.",
    "offline": "No project",
    "fixture": "Synthetic project and core setup. No Editor, online library, batch, budget stop or active QA session. No input selections.",
}
FIELDS = set("tool panel role granted scope source requires offline offlineReason fixture fixtureReason qaSession".split())
DENIED = "Choose a role marked +. A panel or draft cannot grant access."
NO_PROJECT = "Open a project to route work. You can still prepare inputs locally."
CONDITIONAL = "The dispatcher still checks the assigned task, arguments and approvals."


def require(ok, message):
    if not ok:
        raise ValueError(message)


def unique(pairs):
    obj = dict(pairs)
    require(len(obj) == len(pairs), "Duplicate JSON field")
    return obj


def parse(log):
    require(log.count(MARK) == 1, "Expected a single Rust sweep")
    before, after = log.split(MARK)
    line, _, result = after.partition("\n")
    require("built_in_tool_access_sweep" in before and
            re.search(r"^test result: ok\. [1-9]\d* passed; 0 failed;", result, re.M) and
            "test result: FAILED" not in log, "Missing successful Rust test result")
    return json.loads(line, object_pairs_hook=unique)


def table(name):
    with (APP / "editor" / name).open(encoding="utf-8") as f:
        return list(csv.DictReader(f, delimiter="\t"))


def registry():
    inventory = json.loads((ROOT / "docs/editor/role-inventory.json").read_text(), object_pairs_hook=unique)
    forms = json.loads((APP / "editor/tool_inspector/forms.json").read_text(), object_pairs_hook=unique)
    roles = (CORE / "roles.rs").read_text()
    names = set(re.findall(r'Role::\w+ => "([^"]+)"', roles.split("pub fn dir(self)")[1].split("pub fn display_name")[0]))
    nav = re.findall(r'^    (\w+) => \("([^"]+)"', (APP / "nav.rs").read_text(), re.M)
    require(len(nav) == 66 and dict(nav) == inventory["panels"], "Panel map differs from navigation")
    targets, panels = {}, {}
    for p in table("tool-map.tsv"):
        tools = (p.get("tools") or "").split()
        require(p["id"] not in panels, "Duplicate panel")
        panels[p["id"]] = len(tools)
        for tool in tools:
            require(tool not in targets, "Multiple destinations for one tool")
            targets[tool] = p["id"]
    grants = inventory["tools"]
    require(len(names) == 8 and len(targets) == 191 and set(panels) == set(inventory["panels"].values())
            and targets.keys() == grants.keys() == forms.keys(), "Inventory coverage mismatch")
    inputs = table("tool-inputs.tsv")
    require([r["tool"] for r in inputs] == sorted(grants), "Unknown, missing or duplicate contract")
    for row in inputs:
        tool = row["tool"]
        form = forms[tool]
        digest = hashlib.sha256(json.dumps(form, sort_keys=True).encode()).hexdigest()
        required = sorted(form.get("required", []))
        optional = sorted(set(form.get("properties", {})) - set(required))
        require(grants[tool] and set(grants[tool]).issubset(names) and set(grants[tool].values()) == {digest}
                and row["roles"].split() == sorted(grants[tool])
                and row["required"] == (" ".join(required) or "-")
                and row["optional"] == (" ".join(optional) or "-"), f"Role schema disagreement for {tool}")
    return names, grants, targets, panels


def strings(source, key):
    block = (CORE / source).read_text().split(f"pub const {key}:", 1)[1].split("=", 1)[1].split(";", 1)[0]
    return set(re.findall(r'"(\w+)"', block))


def verify(data):
    require(set(data) == CONTEXT.keys() | {"rows", "panels"} and
            all(data[k] == v for k, v in CONTEXT.items()), "Unexpected sweep scope")
    names, grants, targets, panels = registry()
    require(data["panels"] == panels and all(type(n) is int for n in data["panels"].values()),
            "Incorrect destination counts")
    common = strings("roles.rs", "COMMON_TOOLS")
    session = strings("ai_playtest.rs", "SESSION_TOOLS")
    policy = (APP / "editor/tool_inspector/form/access.rs").read_text()
    requirements = {label: key for key, label in
                    re.findall(r'Self::(\w+) => "([^"]+)"', policy.split("Self::Unknown =>")[0])}
    reasons = set(re.findall(r'"([^"\n]{25,})"', policy.split("pub(super) fn inspect(")[1]))
    expected = {(name, role) for name in targets for role in names}
    needs = {}
    for row in data["rows"]:
        require(set(row) == FIELDS, "Unexpected evidence fields")
        tool, role = row["tool"], row["role"]
        require((tool, role) in expected, "Duplicate or unknown role and tool")
        expected.remove((tool, role))
        granted = role in grants[tool]
        scope = "project" if role in {"orchestrator", "ideation-generalist"} else "role-worktree"
        require(row["panel"] == targets[tool] and row["scope"] == scope and row["granted"] is granted
                and row["qaSession"] is (granted and (role != "qa-telemetry" or tool in session))
                and row["source"] == ("common" if tool in common else "role" if granted else "none"),
                "Incorrect routing or permission")
        need = row["requires"]
        require(need in requirements and needs.setdefault(tool, need) == need, "Missing or inconsistent requirement")
        require((row["offline"], row["offlineReason"]) ==
                (("No project", NO_PROJECT) if granted else ("No role grant", DENIED)), "Incorrect offline state")
        status, reason = row["fixture"], row["fixtureReason"]
        if not granted:
            require((status, reason) == ("No role grant", DENIED), "Incorrect reason for a denied role")
        elif requirements[need] in {"Project", "OptionalUnity", "Plan", "Proposal", "Workflow"} and tool != "studio_job":
            require((status, reason) == ("Role permitted", CONDITIONAL), "Missing dispatcher check")
        else:
            require(status == "Needs a check" and reason in reasons and reason not in {DENIED, NO_PROJECT, CONDITIONAL},
                    "Missing prerequisite or unsupported claim")
    count = sum(map(len, grants.values()))
    require(not expected and count == 444, "Incomplete grant coverage")
    summary = {"tools": len(targets), "roles": len(names), "pairs": len(data["rows"]), "grants": count,
               "destinations": len(panels), "withTools": sum(n > 0 for n in panels.values()),
               "fixtureStates": dict(Counter(r["fixture"] for r in data["rows"]))}
    return dict(data, summary=summary)


def export(log, destination):
    result = verify(parse(log.read_text(encoding="utf-8")))
    with destination.open("x", encoding="utf-8") as f:
        json.dump(result, f, ensure_ascii=False, sort_keys=True, indent=2)
        f.write("\n")
    return result["summary"]


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("log", type=Path)
    parser.add_argument("destination", type=Path)
    args = parser.parse_args()
    print(json.dumps(export(args.log, args.destination), sort_keys=True))
