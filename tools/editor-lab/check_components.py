"""One native GPUI Inspector replay on a clean, attached North Pier lab.

Default mode only selects and reads. --keys exercises the keyboard picker
without editing. --prerequisite adds keyboard and pointer round-trips for
FixedJoint → Rigidbody. --write separately permits one Is Trigger change and
one verified Ctrl+Z. A rejected or lost receipt is terminal. No save or replay.
"""
import argparse
import hashlib
import json
import mmap
import os
from pathlib import Path
import re
import subprocess

from probe import call

SCENE = "Assets/North Pier.unity"


def need(ok, reason):
    if not ok:
        raise ValueError(reason)


def fingerprint(root):
    """Digest both file identity and content without copying project data."""
    digest = hashlib.sha256()
    count = 0
    for name in ("Assets", "Packages", "ProjectSettings"):
        folder = root / name
        need(folder.is_dir() and not folder.is_symlink(), "Unexpected project layout")
        for path in sorted(folder.rglob("*")):
            need(not path.is_symlink(), "Linked project content")
            if path.is_dir():
                continue
            need(path.is_file(), "Unexpected file type")
            content = hashlib.sha256()
            with path.open("rb") as f:
                for chunk in iter(lambda: f.read(1024 * 1024), b""):
                    content.update(chunk)
            digest.update(path.relative_to(root).as_posix().encode() + b"\0" + content.digest())
            count += 1
    return {"files": count, "sha256": digest.hexdigest()}


KEYS = [
    ("key-down", "Row(0)", "down"), ("key-up", "Row(1)", "up"),
    ("key-end", "Row(0)", "end"), ("key-next", "Row(7)", "down"),
    ("key-prev", "Row(0)", "up"), ("key-home", "Row(7)", "home"),
    ("key-search", "Row(0)", "/"), ("key-held", "Row(0)", "enter"),
    ("key-ime", "Row(0)", "enter"), ("key-review", "Row(0)", "enter"),
    ("key-repeat", "Review", "enter"), ("key-cancel", "Review", "escape"),
    ("key-close", "Row(0)", "escape"),
]


REQUIRED_KEYS = [
    ("key-required", "Row(0)", "enter"),
    ("key-required-back", "Row(0)", "backspace"),
    ("key-required-close", "Row(0)", "escape"),
]


def check_trace(log, write, keys=False, prerequisite=False):
    need(not (write and keys) and (not prerequisite or (keys and not write)),
         "Prerequisite replay must use the read-only keyboard picker")
    lines = log.splitlines()
    need(not any(s.startswith(("MAGS_COMPONENT_FAILED", "MAGS_INPUT_TIMEOUT")) for s in lines),
         "Driver stopped. Check Unity before another run.")

    def rows(prefix):
        return [json.loads(s[len(prefix):]) for s in lines if s.startswith(prefix)]

    base = rows("MAGS_COMPONENT_BASE ")
    need(len(base) == 1 and rows("MAGS_COMPONENT_DONE ") == [{"write": write}], "Incomplete replay")
    base = base[0]
    need(base["trigger"] is True and base["write"] is write
         and re.fullmatch("[0-9a-f]{64}", base["signature"])
         and base["key"] and 0 <= base["page"] < base["pages"] <= 64, "Invalid baseline")
    events = rows("MAGS_COMPONENT_STEP ")
    steps = ["ctrl-3", "component-read-box"]
    if base["pages"] > 1:
        steps += ["property-next", "property-prev"]
    steps += ["component-fold", "component-search", "cancel-search", "component-search",
              "search", "catalog-next", "catalog-prev"]
    if keys:
        steps += [step for step, _, _ in KEYS[:7]] + ["search"] + [step for step, _, _ in KEYS[7:]]
    else:
        steps += ["component-search", "search", "component-add-rigidbody", "component-cancel", "component-close"]
    if prerequisite:
        steps += ["component-search", "search", "key-required", "key-required-back",
                  "component-required-rigidbody", "component-required-back", "key-required-close"]
    steps += ["component-read-box"] + ["property-next"] * base["page"]
    expected_keys = [{"step": step, "from": owner, "key": key, "held": step == "key-held",
                      "ime": step == "key-ime"} for step, owner, key in
                     KEYS + (REQUIRED_KEYS if prerequisite else [])] if keys else []
    need(rows("MAGS_COMPONENT_KEY ") == expected_keys, "Unexpected key, order or focused picker control")
    need([e["step"] for e in events] == steps, "Missing, duplicated or reordered panel input")
    pages = rows("MAGS_REQUIRED_PAGE ")
    need(len(pages) == (5 if prerequisite else 0), "Missing or unrequested prerequisite checks")
    if prerequisite:
        signature = pages[0].get("signature")
        need(isinstance(signature, str) and re.fullmatch("[0-9a-f]{64}", signature),
             "Invalid prerequisite signature")
        expected_pages = [dict(step=step, revision=base["revision"], signature=signature,
                               query="UnityEngine.Rigidbody" if i % 2 else "UnityEngine.FixedJoint",
                               eligible=bool(i % 2))
                          for i, step in enumerate(("source", "keyboard", "key-back", "pointer", "button-back"))]
        need(json.dumps(pages, sort_keys=True) == json.dumps(expected_pages, sort_keys=True),
             "Wrong prerequisite, changed page signature or stale return")
        # Relate each fresh page to exactly one input and one successful
        # inspect receipt. Counts alone would allow an extra read elsewhere.
        observed = []
        for line in lines:
            tag, _, data = line.partition(" ")
            if tag == "MAGS_COMPONENT_STEP":
                observed.append("step:" + json.loads(data)["step"])
            elif tag == "MAGS_REQUIRED_PAGE":
                observed.append("page:" + json.loads(data)["step"])
            elif tag == "MAGS_COMPONENT_KEY":
                observed.append("key:" + json.loads(data)["step"])
            elif tag == "MAGS_COMPONENT_CLICK":
                observed.append("click:" + data)
            elif tag == "MAGS_RECEIPT":
                observed.append(data.split()[0].strip('"'))
        start, end = observed.index("step:key-close"), observed.index("step:key-required-close")
        need(observed[start + 1:end] == [
            "click:component-search", "step:component-search", "inspect", "step:search", "page:source",
            "key:key-required", "inspect", "step:key-required", "page:keyboard",
            "key:key-required-back", "inspect", "step:key-required-back", "page:key-back",
            "click:component-required-rigidbody", "inspect", "step:component-required-rigidbody", "page:pointer",
            "click:component-required-back", "inspect", "step:component-required-back", "page:button-back",
            "key:key-required-close"], "Prerequisite pages did not follow their inputs and receipts")
    for event in events:
        step = event["step"]
        need(event["revision"] == base["revision"]
             and event["field"] is (step in ("component-search", "key-search"))
             and event["confirm"] is (step in ("component-add-rigidbody", "key-review", "key-repeat")),
             "Read-only step changed data")
        if step.startswith("key-"):
            page = None if step in ("key-close", "key-required-close") else int(step == "key-next")
            need(event["catalogPage"] == page, "Unexpected keyboard result page")
        if step in ("component-required-rigidbody", "component-required-back"):
            need(event["catalogPage"] == 0, "Wrong prerequisite pointer page")
        if step in ("catalog-next", "catalog-prev"):
            need(event["catalogPage"] == int(step == "catalog-next"), "Catalog page did not change")
    clicks = [s.split(" ", 1)[1] for s in lines if s.startswith("MAGS_COMPONENT_CLICK ")]
    expected = [s for s in steps if not s.startswith("key-") and s not in ("ctrl-3", "cancel-search", "search")]
    need(clicks == expected + ["property-is-trigger"] * int(write), "Duplicate or unrelated click")
    receipts = []
    for line in lines:
        if line.startswith("MAGS_RECEIPT "):
            match = re.fullmatch(r'MAGS_RECEIPT "(select|inspect|undo|snapshot)" ok=true ms=\d+', line)
            need(match, "Unexpected or failed command")
            receipts.append(match[1])
    reads = {"component-read-box", "component-fold", "property-next", "property-prev",
             "search", "catalog-next", "catalog-prev", "key-next", "key-prev"}
    if prerequisite:
        reads.update(("key-required", "key-required-back", "component-required-rigidbody", "component-required-back"))
    expected = ["select"] + ["inspect" for s in steps if s in reads]
    if write:
        expected += ["inspect", "undo", "snapshot"]
    need(receipts == expected, "Unexpected Unity receipt count or order")
    edits, undos = rows("MAGS_COMPONENT_EDIT "), rows("MAGS_COMPONENT_UNDO ")
    need(len(edits) == len(undos) == int(write), "Unexpected mutation or Undo")
    if write:
        changed = edits[0]
        need(changed["trigger"] is False and changed["confirmed"] is True
             and changed["dirty"] is True and changed["signature"] != base["signature"]
             and re.fullmatch("[0-9a-f]{64}", changed["signature"])
             and base["revision"] < changed["revision"] < undos[0]["revision"],
             "Missing one confirmed mutation and Undo")
    return base, len(events), len(receipts)


def check_shutdown(log):
    """A gesture receipt does not prove that a concurrent overview poll finished."""
    markers = [line for line in log.splitlines() if line.startswith("MAGS_")]
    done = [line for line in markers if line.startswith("MAGS_COMPONENT_DONE ")]
    drains = [line for line in markers if line.startswith("MAGS_INSPECTOR_DRAIN")]
    need(len(done) == len(drains) == 1 and markers[-2:] == [done[0], drains[0]]
         and drains[0].startswith("MAGS_INSPECTOR_DRAIN ")
         and not any(line.startswith(("MAGS_COMPONENT_FAILED", "MAGS_INPUT_TIMEOUT")) for line in markers),
         "Missing, late or repeated Inspector worker shutdown")
    data = json.loads(drains[0].split(" ", 1)[1])
    need(type(data) is dict and set(data) == {"workerClosed", "updatesEmpty", "waitMs"}
         and data["workerClosed"] is True and data["updatesEmpty"] is True
         and type(data["waitMs"]) is int and 0 <= data["waitMs"] <= 8000,
         "Inspector worker or last overview reply was not confirmed")
    return data


def clear_mailbox(root):
    """Strict disposable lab only. A stray reply belongs to its original caller."""
    for folder in ("inbox", "outbox"):
        directory = root/"Library"/"AgentBridge"/folder
        need(directory.is_dir() and directory.resolve() == directory and not any(directory.iterdir()),
             "Unresolved bridge traffic. Preserve the mailbox for inspection.")


def run(args):
    prerequisite = getattr(args, "prerequisite", False)
    need(not (args.write and (args.keys or prerequisite)), "Keep keyboard and prerequisite checks read-only")
    keys = args.keys or prerequisite
    root = args.lab.resolve(strict=True)
    for name in (".mags-disposable", SCENE, "Assets/Editor/PierLab.cs", "Assets/Lantern.prefab",
                 "Library/AgentBridge/heartbeat.json"):
        path = root / name
        need(path.is_file() and path.resolve() == path, "North Pier lab required")
    app = args.binary.resolve(strict=True)
    out = args.out.resolve()
    need(root not in (out, *out.parents) and app.is_file(), "Use a new evidence directory outside the lab")
    with app.open("rb") as binary, mmap.mmap(binary.fileno(), 0, access=mmap.ACCESS_READ) as image:
        need(image.find(b"MAGS_INSPECTOR_DRAIN") >= 0, "Use the development binary with Inspector shutdown proof")
    clear_mailbox(root)
    out.mkdir(parents=True, exist_ok=False)
    ping = call(root, "ping", {})
    need(ping["pid"] == args.pid and Path(ping["projectPath"]).resolve() == root
         and ping["unityVersion"] == "6000.5.10f1" and ping["epoch"], "Wrong attached Editor")
    epoch = ping["epoch"]

    def read(action, **fields):
        state = call(root, "editor_objects", dict(action=action, editorEpoch=epoch, **fields))
        need(state["epoch"] == epoch and state["activeScene"] == SCENE and state["playing"] is False
             and state["componentInspector"] == 1, "Unexpected Inspector or Editor session")
        return state

    before = read("snapshot")
    need(before["dirty"] is False and not before["limited"], "Check the clean, complete scene first")
    bells = [row for row in before["rows"] if row["name"] == "Bell" and row["scene"] == SCENE]
    need(len(bells) == 1 and bells[0]["id"].startswith("GlobalObjectId_"), "Unique saved Bell required")
    identity = bells[0]["id"]
    original = fingerprint(root)
    home = out / "home"
    home.mkdir()
    env = dict(PATH="/usr/bin:/bin", HOME=str(home), XDG_CONFIG_HOME=str(home / "config"),
               APPDATA=str(home / "preferences"), LANG="en_US.UTF-8", GIT_ALLOW_PROTOCOL="",
               GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1", MAGS_EDITOR="1",
               MAGS_EDITOR_LAB=str(root), MAGS_CHECK_DRAW="1", MAGS_CHECK_INPUT="components",
               MAGS_DISABLE_STREAM="1", MAGS_COMPONENT_DISPOSABLE="1", MAGS_COMPONENT_ID=identity,
               MAGS_COMPONENT_PID=str(args.pid), MAGS_COMPONENT_EPOCH=epoch)
    if args.write:
        env["MAGS_COMPONENT_WRITE"] = "1"
    if keys:
        env["MAGS_COMPONENT_KEYS"] = "1"
    if prerequisite:
        env["MAGS_COMPONENT_PREREQUISITE"] = "1"
    log = out / "input.log"
    try:
        with log.open("x") as f:
            subprocess.run([app], cwd=out, env=env, stdout=f, stderr=subprocess.STDOUT,
                           check=True, timeout=95)
    finally:
        final = fingerprint(root)
        (out / "hashes.json").write_text(json.dumps({"before": original, "after": final}, indent=2))
        need(original == final, "Unexpected change to project source files")
    recorded = log.read_text()
    base, steps, receipts = check_trace(recorded, args.write, keys, prerequisite)
    check_shutdown(recorded)
    clear_mailbox(root)
    after = read("snapshot")
    need(after["selection"]["id"] == identity and after["rows"] == before["rows"]
         and (args.write or after["dirty"] is False), "Selection, scene or hierarchy changed")
    state = read("inspect", op="read", id=identity, revision=after["revision"],
                 page=0, key=base["key"], propertyPage=base["page"])
    view = state["inspector"]
    props = [p for p in view["detail"]["properties"] if p["path"] == "m_IsTrigger"]
    need(state["selection"]["id"] == identity and view["detail"]["key"] == base["key"]
         and view["signature"] == base["signature"] and len(props) == 1
         and props[0]["kind"] == "bool" and props[0]["value"] is True,
         "Serialized component bytes or Is Trigger changed")
    result = dict(verified="live local", steps=steps, receipts=receipts, edits=int(args.write),
                  undo=int(args.write), sameSignature=True, sourceUnchanged=True,
                  trigger=True, dirty=state["dirty"], saved=False, pickerKeys=len(KEYS) if keys else 0)
    if prerequisite:
        need(after["revision"] == state["revision"] == base["revision"] and state["dirty"] is False,
             "The verified Inspector changed after the prerequisite review")
        result.update(prerequisite="FixedJoint → Rigidbody", inputRoutes=["keyboard", "pointer"],
                      pickerKeys=len(KEYS) + len(REQUIRED_KEYS), matchingReturns=2)
    clear_mailbox(root)
    (out / "result.json").write_text(json.dumps(result, indent=2))
    print(json.dumps(result))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("lab", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("--pid", type=int, required=True)
    parser.add_argument("--binary", type=Path, required=True)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--write", action="store_true")
    mode.add_argument("--keys", action="store_true")
    mode.add_argument("--prerequisite", action="store_true", help="Read-only picker plus Find and Back")
    run(parser.parse_args())
