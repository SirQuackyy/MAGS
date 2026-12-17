"""Exercise the native Workspace rail and verify isolation from hidden Git actions."""
import argparse
import json
import os
from pathlib import Path
import subprocess

from review_inputs import need

PREVIEWS = {1: "repository", 2: "devices", 5: "jobs", 7: "projects"}
KEYS = ("ctrl-0 right ctrl-alt-right right ctrl-alt-i ctrl-alt-right down ctrl-alt-right "
        "ctrl-alt-right ctrl-alt-left ctrl-alt-left ctrl-alt-left ctrl-alt-left ctrl-1 "
        "ctrl-alt-right").split()


def run(binary, out, capture=None):
    binary = binary.resolve(strict=True)
    out = out.resolve()
    out.mkdir()
    root = out / "Lab"
    root.mkdir()
    env = dict(PATH="/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin",
               HOME=str(out), LANG="en_US.UTF-8", XDG_CONFIG_HOME=str(out / "prefs"),
               GIT_TERMINAL_PROMPT="0", GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1",
               GIT_CONFIG_COUNT="1", GIT_CONFIG_KEY_0="core.hooksPath", GIT_CONFIG_VALUE_0=os.devnull,
               GIT_AUTHOR_NAME="Workspace Lab", GIT_AUTHOR_EMAIL="lab@example.invalid",
               GIT_COMMITTER_NAME="Workspace Lab", GIT_COMMITTER_EMAIL="lab@example.invalid",
               MAGS_EDITOR="1", MAGS_EDITOR_LAB=str(root), MAGS_DISABLE_STREAM="1",
               MAGS_CHECK_INPUT="workspace-sections", MAGS_CHECK_DRAW="1",
               MAGS_WORKSPACE_CAPTURE="1" if capture else "0")

    def git(*args):
        return subprocess.check_output(["git", *args], cwd=root, env=env, timeout=10)

    git("init", "-q", "--template=", "-b", "art/harbour")
    (root / ".mags-disposable").touch()
    (root / "Assets").mkdir()
    (root / "Assets/Lighting.txt").write_text("day\n")
    git("add", "Assets")
    git("commit", "-qm", "Check the pier lighting")
    (root / "Assets/Lighting.txt").write_text("evening\n")
    (root / "Assets/Storyboard.txt").write_text("staged separately\n")
    git("add", "Assets/Storyboard.txt")

    def state():
        return (git("rev-parse", "HEAD"), git("ls-files", "-s"), git("diff", "--binary"),
                git("remote"), [(p.name, p.read_bytes()) for p in sorted((root / "Assets").iterdir())])

    before = state()
    rows = []
    with (out / "stderr.log").open("x") as errors, (out / "input.jsonl").open("x") as log:
        with subprocess.Popen([binary], cwd=root, env=env, stdout=subprocess.PIPE, text=True,
                              stderr=errors) as app:
            import threading
            deadline = threading.Timer(90, app.kill)
            deadline.start()
            try:
                for line in app.stdout:
                    if not line.startswith("MAGS_WORKSPACE "):
                        continue
                    row = json.loads(line.split(" ", 1)[1])
                    rows.append(row)
                    print(json.dumps(row), file=log, flush=True)
                    if capture and row["i"] in PREVIEWS:
                        index = row["i"]
                        need(index == len(rows)-1 and row["key"] == KEYS[index]
                             and row.get("active") and row.get("mainFocus") and row.get("sameWindow"),
                             "Unverified capture target")
                        path = out / (PREVIEWS[index] + ".png")
                        subprocess.run([capture, str(app.pid), path], timeout=8, check=True)
                        need(path.is_file() and not path.is_symlink() and path.stat().st_size > 24,
                             "Missing preview")
                        with path.open("rb") as stream:
                            need(stream.read(8) == b"\x89PNG\r\n\x1a\n", "Invalid preview")
                        # Acknowledge only after the PID-scoped helper returns.
                        # The native side holds this section until the marker.
                        (out / f".workspace-captured-{app.pid}-{index}").touch(exist_ok=False)
                need(app.wait(timeout=10) == 0, "Native Workspace input failed")
            finally:
                deadline.cancel()
                if app.poll() is None:
                    app.kill()
    need(state() == before, "Workspace navigation changed staged or unstaged work")
    verify(rows, bool(capture))
    print(f"{len(rows)} focused native inputs, 4 sections, both directions, hidden Git and other tab protected")


def verify(rows, capture):
    need([r["key"] for r in rows] == KEYS, "Missed or repeated input")
    need(all(r.get("active") is True and r.get("mainFocus") is True and r.get("sameWindow") is True
             and r.get("sceneFocus") is False for r in rows), "Unverified window activation or focus")
    need(all(type(r.get("activationRequested")) is bool for r in rows)
         and sum(r["activationRequested"] for r in rows) <= 1, "Repeated activation attempt")
    for index, row in enumerate(rows):
        expected_ack = index - 1 if capture and index - 1 in PREVIEWS else None
        need("captureAck" in row and row["captureAck"] == expected_ack,
             "Stale or missing capture acknowledgment")
    git_section, sync, jobs, projects = "Git & LFS", "Sync & devices", "Cloud jobs", "Projects"
    expected = [git_section, git_section, sync, sync, sync, jobs, jobs, projects, git_section,
                projects, jobs, sync, git_section, "", ""]
    need([r["section"] for r in rows] == expected, "Wrong section or shortcut leaked out of Workspace")
    need(all(row["i"] == i and not row["live"] and not row["project"] for i, row in enumerate(rows)),
         "Unexpected session or input ordering")
    need(all(r["tab"] == "Workspace" and r["checked"] for r in rows[:13]), "Git did not load")
    need(rows[0]["view"] == "History" and all(r["view"] == "Changes" and
         r["index"] == rows[1]["index"] for r in rows[1:13]), "Input changed the hidden Git browser")
    need(rows[-1]["tab"] == rows[-2]["tab"] != "Workspace", "Wrong focus handler")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--capture-helper", type=Path)
    args = parser.parse_args()
    run(args.binary, args.out, args.capture_helper)
