"""Drive local timing edits, including external replacement, in a fresh GPUI lab."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
import time

from review_inputs import need
from story_scrub import prepare, snapshot


def rows(log):
    return [json.loads(line.removeprefix("MAGS_TRIM ")) for line in log.read_text().splitlines()
            if line.startswith("MAGS_TRIM ") and line.endswith("}")]


def verify(trace):
    steps = ["voice", "arm", "right", "undo", "redo", "stay", "palette", "palette-right",
             "dismiss", "discard", "edit-again", "left", "save", "motion", "edit-motion",
             "length", "shorten", "race", "stale-save", "cancel", "finish"]
    need([t["before"] for t in trace] == steps, "Incomplete trim input")
    for i, t in enumerate(trace):
        step = steps[i]
        need(t["scene"] and not t["busy"], f"Lost Scene or unexpected job before {step}")
        need(t["active"] == (2 <= i <= 9 or 11 <= i <= 12 or 15 <= i <= 19), f"Draft before {step}")
        need(t["palette"] == (i in (7, 8)), f"Palette focus before {step}")
        need(t["length"] == (16 <= i <= 19), f"Wrong editing mode before {step}")
        cue = None if i == 0 else "beacon_lit" if i <= 13 else "Lamp"
        need(t["cue"] == cue, f"Lost selection before {step}")
        want = 2.55 if i == 3 or 5 <= i <= 9 else 2.484 if 12 <= i else 2.517
        need(t["voice"] == t["line"] == want, f"Wrong linked line and voice before {step}")
        need(t["light"] == 2.517 and t["motion"] == 3.3, f"Unrelated cue moved before {step}")
        length = 1.266666667 if 17 <= i <= 19 else 1.3
        need(abs(t["duration"] - length) < 1e-8, f"Wrong clip length before {step}")
        if i != 18:
            need(t["stale"] == (i == 19), f"Stale flag before {step}")
    need(trace[13]["notice"].startswith("Saved to script"), "No local save acknowledgement")
    need("changed on disk" in trace[19]["notice"], "No conflict warning")


def run(args, observe=None):
    binary, out, root, script, env = prepare(args)
    (root / ".mags-trim-test").touch()
    text = script.read_text().replace('duration = 1.3 }]', '''duration = 1.3 },
    {target="Dock", clip="Assets/Hold.fbx#Idle", at=2.8}]''') + "# Writer A\n"
    script.write_text(text)
    before = snapshot(root)
    saved = text.replace("beacon_lit\", at = 0.117", "beacon_lit\", at = 0.083666667")
    external = saved.replace("# Writer A", "# Writer B")
    env.update(MAGS_STORY_TRIM="1", MAGS_CHECK_DRAW="1")
    log = out / "input.log"
    with log.open("x") as stream:
        app = subprocess.Popen([binary], env=env, cwd=out, stdout=stream, stderr=subprocess.STDOUT)
        try:
            start = time.monotonic()
            replaced = False
            while app.poll() is None:
                need(time.monotonic() - start < 75, "Trim replay timed out")
                trace = rows(log)
                if trace and not replaced and trace[-1]["before"] == "race":
                    need(script.read_text() == saved, "First save changed other source bytes")
                    meta = script.stat()
                    tmp = script.with_suffix(".swap")
                    tmp.write_text(external)
                    os.utime(tmp, ns=(meta.st_atime_ns, meta.st_mtime_ns))
                    tmp.replace(script)
                    replaced = True
                if observe:
                    observe(app.pid, len(trace))
                time.sleep(.035)
            need(app.returncode == 0, "Editor failed")
        finally:
            if app.poll() is None:
                app.terminate()
                app.wait(timeout=10)
    verify(rows(log))
    need(replaced, "External edit was not tested")
    before[script.relative_to(root)] = hashlib.sha256(external.encode()).hexdigest()
    need(snapshot(root) == before, "Stale save overwrote a revision or other project data")
    print("Passed 21 GPUI trim observations, byte-preserving save and same-size stale refusal")


def options():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ["approach", "beacon", "output"]:
        parser.add_argument(name, type=Path)
    parser.add_argument("--binary", type=Path, required=True)
    return parser.parse_args()


if __name__ == "__main__":
    run(options())
