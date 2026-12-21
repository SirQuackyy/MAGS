#!/usr/bin/env python3
"""Verify GPUI paint passes on a logged-in Mac or headless Linux with a temporary, empty profile."""
import os
import re
from pathlib import Path
import subprocess
import sys
import tempfile

NAV = Path(__file__).resolve().parents[2] / "crates/gamedev-studio/src/app/nav.rs"
PAGES = re.findall(r'^ +[A-Za-z0-9_]+ => [(]"([^"]+)",', NAV.read_text(), re.M)
if len(PAGES) < 66 or len(set(PAGES)) != len(PAGES):
    raise RuntimeError("Incomplete or duplicate Studio page inventory")


def validate(output, compact, wide=False):
    rows = [line.split()[1:] for line in output.splitlines() if line.startswith("MAGS_PAINT ")]
    if [row[0] for row in rows if len(row) == 3] != PAGES or len(rows) != len(PAGES):
        raise RuntimeError(f"Missing or unexpected paint callbacks: {rows}")
    for name, width, height in rows:
        w, h = int(width), int(height)
        # Allow for a smaller physical display and native titlebar.
        if not (500 <= w <= (820 if compact else 1360 if wide else 1180) and 300 <= h <= (620 if compact else 900 if wide else 740)):
            raise RuntimeError(f"Unexpected workspace size on {name}: {w} x {h}")
    return rows


def check(binary, compact, wide=False, mode="solo"):
    with tempfile.TemporaryDirectory(prefix="mags-ui-") as home:
        env = {key: os.environ[key] for key in ("PATH", "LANG", "TMPDIR", "USER") if key in os.environ}
        env.update(MAGS_CHECK_MODULES=mode, HOME=home, XDG_CONFIG_HOME=home, XDG_DATA_HOME=home, CODEX_HOME=home)
        if os.environ.get("MAGS_CHECK_DRAW") == "1":
            env["MAGS_CHECK_DRAW"] = "1"
        if sys.platform.startswith("linux"):
            env["GPUI_HEADLESS"] = "1"
        # On a locked Mac, the compositor can stop sending frames partway
        # through a test. Explicit drawing uses the same layout and paint
        # callbacks but must be reported separately from normal frame delivery.
        if sys.platform == "darwin" and os.environ.get("MAGS_CHECK_DRAW") == "1":
            env["MAGS_CHECK_DRAW"] = "1"
        if compact:
            env["MAGS_CHECK_COMPACT"] = "1"
        if wide:
            env["MAGS_CHECK_WIDE"] = "1"
        try:
            result = subprocess.run([str(binary), "--check-ui"], env=env, cwd=home, timeout=150,
                                    capture_output=True, text=True)
        except subprocess.TimeoutExpired as e:
            last = (e.stdout or b"").decode(errors="replace").splitlines()[-3:]
            raise RuntimeError(f"Timed out during {mode} checks. Last callbacks: {last}") from e
        if result.returncode:
            raise RuntimeError(f"UI check exited with {result.returncode}\n{result.stderr[-1500:]}")
        rows = validate(result.stdout, compact, wide)
        print(f"{'Compact' if compact else 'Wide' if wide else 'Standard'} window ({mode}) painted {len(rows)} pages, including the task graph.")


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.exit("Usage: python3 tools/macos/check_ui.py /path/to/MAGS.app-or-linux-binary")
    exe = Path(sys.argv[1]).resolve(strict=True)
    if exe.is_dir():
        exe /= "Contents/MacOS/gamedev-studio"
    if sys.platform == "darwin" and os.environ.get("MAGS_CHECK_DRAW") == "1":
        print("Explicit GPUI drawing enabled. Native frame delivery is untested.")
    for mode in ("solo", "workflow"):
        for compact, wide in ((False, False), (True, False), (False, True)):
            check(exe, compact, wide, mode)
