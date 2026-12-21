"""One reviewed, reversible two-Light edit in an explicitly armed North Pier clone.

Requires a matching desktop, attached 6000.5.10f1 and --write. Selection uses
the same native Shift/Ctrl/Cmd replay. Review, cancel, review again, commit once
and Undo once. No launch of Unity, save, batch fallback or repeat submission.
"""
import argparse
import json
from pathlib import Path
import re
import secrets

from check_group_selection import HERE, QUERY, SCENE, need, run, twins, verify_trace


GUARD = """if (req.Command=="editor_objects" &&
    ((string)req.Args["action"]=="selectGroup" || (string)req.Args["action"]=="editGroupLights") &&
    (req.Role!="studio" || exitOnComplete))
    throw new CliException("Group selection and editing require the attached desktop.");"""


def click(control):
    return f"MAGS_GROUP_CLICK {control} shift=false ctrl=false cmd=false"


def unchanged(group):
    # Undo increments Unity's native dirty counters, even when every serialized
    # value and prefab override is back to the original state.
    return dict(group, members=[{k: v for k, v in member.items() if k != "lightStamp"}
                                for member in group["members"]])


def check_refusal(log):
    # Only report native fixed categories. Never include a raw error, path,
    # ticket or bridge exception in a failed CLI summary.
    known = {
        "window-focus", "editor-busy", "editor-revision", "pending-gesture", "stale-review",
        "selection-event", "hierarchy-event", "undo-event", "expired", "inactive", "ticket",
        "editor-session", "desktop-role",
        "refresh-pending", "scene-revision", "component-identity", "signature", "field-access",
        "write-rejected", "readback", "foreign-undo", "timeout", "unclassified",
    }
    for line in log.splitlines():
        if line.startswith("MAGS_GROUP_REFUSED"):
            match = re.fullmatch(r"MAGS_GROUP_REFUSED stage=(select|review|cancel|apply) cause=([a-z-]+)", line)
            if match and match[2] in known:
                raise ValueError(f"Group command refused at {match[1]} ({match[2]}). No retry.")
            raise ValueError("Group command refused. No retry.")


def verify_edit(log, before, restored, hold):
    check_refusal(log)
    lines = log.splitlines()
    start = next((i for i, line in enumerate(lines) if line == click("group-lights-off")), None)
    end = next((i for i, line in enumerate(lines) if line == click("inspector-second")), None)
    need(start is not None and end is not None and start < end, "Missing native Light review or restoration")
    base = "\n".join(lines[:start] + lines[end:])
    steps, _ = verify_trace(base, before, hold)
    initial = steps[-2]
    need(initial["step"] == "added" and initial.get("review") is False, "Wrong Light selection")
    first, second, _ = twins(before)
    members = initial["group"]["members"]
    need({m["id"] for m in members} == {first, second} and len({m["lightKey"] for m in members}) == 2
         and all(m.get("lightEnabled") is True and m.get("lightKey") and m.get("lightStamp")
                 and not m.get("lightIssue") for m in members), "Missing exact enabled Light pair")

    actions, states, timings = [], [], []
    for line in lines[start:end]:
        if line.startswith("MAGS_RECEIPT "):
            match = re.fullmatch(r'MAGS_RECEIPT "(editGroupLights|undo|snapshot)" ok=true ms=(\d+)', line)
            need(match, "Unexpected or failed Light command")
            actions.append(match[1])
            timings.append(int(match[2]))
        elif line.startswith("MAGS_GROUP_STATE "):
            state = json.loads(line.split(" ", 1)[1])
            actions.append(state["step"])
            states.append(state)
        else:
            actions.append(line)
    need(actions == [
        click("group-lights-off"), "editGroupLights", "review",
        click("group-lights-cancel"), "editGroupLights", "cancelled",
        click("group-lights-off"), "editGroupLights", f"MAGS_GROUP_LIGHT_PREVIEW {hold}", "review-again",
        click("group-lights-apply"), "editGroupLights", "disabled", "MAGS_GROUP_LIGHT_KEY ctrl-z",
        "undo", "snapshot", f"MAGS_GROUP_LIGHT_RESTORED {hold}", "undone"],
        "Wrong review, Cancel, Apply, Undo, readback or command order")
    prior = initial["revision"]
    for s in states:
        step = s["step"]
        changed = step == "disabled"
        need(s["tree"] == before["treeRevision"] and s["query"] == QUERY
             and s["dirty"] is changed and s["review"] is (step in ("review", "review-again"))
             and s["selection"] is None and s["single"] is False and s["paintRevision"] == s["revision"]
             and s["position"] == initial["position"] and s["light"] == initial["light"]
             and (s["revision"] > prior if step in ("disabled", "undone") else s["revision"] == prior),
             "Stale control, changed scene, wrong confirmation state or missing new revision")
        prior = s["revision"]
        if changed:
            expected = dict(initial["group"], members=[
                dict(m, dirty=True, lightEnabled=False, overrides=True) for m in members])
            need(unchanged(s["group"]) == unchanged(expected), "Different members or incomplete Light edit")
        elif step == "undone":
            need(unchanged(s["group"]) == unchanged(initial["group"]), "Undo did not restore both Lights")
        else:
            need(s["group"] == initial["group"], "Review or Cancel changed Light state")
    need(restored is not None and restored["epoch"] == before["epoch"]
         and restored["activeScene"] == SCENE and restored["treeRevision"] == before["treeRevision"]
         and restored["revision"] == prior < steps[-1]["revision"]
         and restored["selectionGroup"] == states[-1]["group"] and restored["selection"] is None
         and restored["playing"] is False and restored["dirty"] is False and restored.get("inspector") is None
         and restored.get("inspectorStamp") is None, "Post-Undo live status does not match the native Inspector")
    return base, dict(clicks=9, nativeStates=12, edits=1, affectedLights=2, reviews=2, cancellations=1,
                      undos=1, independentUndoStatus=True, lightReceiptsMs=timings)


class LightEdit:
    restored = None

    def arm(self, root, before, args, env):
        need(args.write and before.get("editGroupLights") == 1, "Require --write and the Light group bridge")
        package = Path("Packages/com.studio.agentbridge/Editor")
        for filename in ("EditorInspectorEdit.cs", "EditorSelectionLights.cs"):
            rel = package / "Commands" / filename
            need((root / rel).read_bytes() == (HERE.parents[1] / "crates/studio-templates/bundle" / rel).read_bytes(),
                 "Use the matching embedded Light review package")
        bridge = (root / package / "Core/Bridge.cs").read_text()
        need("".join(GUARD.split()) in "".join(bridge.split()), "Missing attached-only Light selection guard")
        first, second, _ = twins(before)
        ticket = secrets.token_hex(16)
        marker = root / "Library/MagsGroupLights.json"
        issued = root / "Library/MagsGroupLights.issued"
        need(all(not p.is_symlink() and not p.exists() for p in (marker, issued)),
             "Already armed or issued. Do not retry on this clone.")
        with marker.open("x") as f:
            json.dump(dict(ticket=ticket, pid=args.pid, epoch=before["epoch"], first=first, second=second,
                           tree=before["treeRevision"]), f)
        env["MAGS_GROUP_WRITE"] = ticket

    def observe(self, line, read, pid, out):
        if line.startswith("MAGS_GROUP_LIGHT_PREVIEW "):
            print(f"Light confirmation visible in desktop PID {pid}", flush=True)
        if line.startswith("MAGS_GROUP_LIGHT_RESTORED "):
            need(self.restored is None, "Duplicate Undo readback")
            self.restored = read("status", componentOverview=True)
            (out / "restored.json").write_text(json.dumps(self.restored, indent=2))

    def check(self, root, log, before, hold):
        check_refusal(log)
        issued = root / "Library/MagsGroupLights.issued"
        need(issued.is_file() and not issued.is_symlink() and issued.stat().st_size == 0,
             "No one-use edit dispatch")
        return verify_edit(log, before, self.restored, hold)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("lab", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("--pid", type=int, required=True)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--hold-ms", type=int, default=2600)
    parser.add_argument("--write", action="store_true", required=True)
    run(parser.parse_args(), light_edit=LightEdit())
