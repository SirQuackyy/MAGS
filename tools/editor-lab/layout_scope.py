"""Native GPUI checks of separate project layouts under one disposable user profile."""
import argparse
from pathlib import Path
import hashlib
import json
import os
import subprocess

from layout_library import checked_rows
from review_inputs import need


def run(binary, out, capture=None):
    binary = binary.resolve(strict=True)
    out = out.resolve()
    out.mkdir(mode=0o700, exist_ok=False)
    (out/".mags-layout-scope-lab").touch(exist_ok=False)
    prefs = out / "preferences"
    config = prefs / "gamedev-studio"
    config.mkdir(parents=True)
    roots = [out / name for name in ("ProjectA", "ProjectB")]
    for root in roots:
        (root/"Assets").mkdir(parents=True)
        for marker in (".mags-disposable", ".mags-layout-scope"):
            (root/marker).touch(exist_ok=False)
    base = {
        "version": 1, "presetRevision": 2, "active": "Studio",
        "ratios": [
            dict(left=.19, right=.265, bottom=.30),
            dict(left=.205, right=.21, bottom=.31),
            dict(left=.16, right=.29, bottom=.36),
        ],
        "windows": [[None]*3 for _ in range(3)],
    }
    legacy = config / "editor-layouts.json"
    blob = json.dumps(base, indent=2).encode()
    legacy.write_bytes(blob)

    def store(root):
        material = b"mags-project-layout-v1\0" + os.fsencode(root.resolve(strict=True))
        return config / "project-layouts" / hashlib.sha256(material).hexdigest()

    def replay(root, phase):
        env = dict(PATH=os.defpath, XDG_CONFIG_HOME=str(prefs), APPDATA=str(prefs), LANG="en_US.UTF-8",
                   MAGS_EDITOR="1", MAGS_EDITOR_LAB=str(root), MAGS_DISABLE_STREAM="1",
                   MAGS_CHECK_INPUT="layout-library", MAGS_CHECK_DRAW="1", MAGS_LAYOUT_PHASE=phase,
                   GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull)
        log = out/f"{root.name}-{phase}.log"
        with log.open("x") as stream, subprocess.Popen(
            [binary], cwd=out, stdout=stream, stderr=subprocess.STDOUT, env=env,
        ) as app:
            if capture:
                (out/f"{root.name}-{phase}.pid").write_text(f"{app.pid}\n")
            try:
                need(app.wait(timeout=65) == 0, f"{root.name} {phase} process failed")
            except subprocess.TimeoutExpired:
                app.terminate()
                try:
                    app.wait(timeout=4)
                except subprocess.TimeoutExpired:
                    app.kill()
                    app.wait(timeout=4)
                raise
        rows = checked_rows(phase, log.read_text())
        need(rows and rows[-1]["step"] == "finish", f"Incomplete {root.name} {phase} input")
        need(legacy.read_bytes() == blob and not (config/"editor-named-layouts.json").exists(),
             "A scoped action changed the legacy preferences")
        directory = store(root)
        active = (directory/"editor-layouts.json").read_bytes()
        named = (directory/"editor-named-layouts.json").read_bytes()
        need(all(os.fsencode(project) not in active + named for project in roots), "Local project path in preferences")
        return rows, active, named

    a, b = roots
    a_save, _, a_names = replay(a,"save")
    need(not store(b).exists(), "First project's save created the other scope")
    b_save, b_active, b_names = replay(b,"save")
    need(a_save[-1]["mode"] == b_save[-1]["mode"] == "Playtest"
         and a_save[0]["mode"] == b_save[0]["mode"] == "Studio", "Project inherited the other active mode")
    need([row["name"] for row in json.loads(a_names)["rows"]] == ["Lighting","Movement"]
         and json.loads(a_names) == json.loads(b_names), "First saves were not independent")
    a_reopen, _, a_restored = replay(a,"restore")
    need(a_reopen[0]["mode"]=="Playtest" and a_reopen[3]["n"]==2
         and [row["name"] for row in json.loads(a_restored)["rows"]] == ["Daylight","Movement"],
         "First project did not reopen and rename its own layout")
    need((store(b)/"editor-layouts.json").read_bytes()==b_active
         and (store(b)/"editor-named-layouts.json").read_bytes()==b_names,
         "Restoring one project changed the other")
    with (out/"result.json").open("x") as result:
        json.dump(dict(oneProfile=True, distinctScopes=True, legacyUnchanged=True,
                       independentRestore=True, states=[len(a_save),len(b_save),len(a_reopen)]),result,indent=2)
    print("PASS two project scopes, private restart and independent named layouts in one disposable user profile")


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("out", type=Path)
    cli.add_argument("--binary", type=Path, required=True)
    cli.add_argument("--record-pid", action="store_true")
    args=cli.parse_args()
    run(args.binary,args.out,args.record_pid)
