"""Check captured Game shortcuts within the sealed split Playtest evidence.

Enable MAGS_GAME_CHORDS=<same Editor PID> alongside MAGS_PLAYTEST_FRAMES
on the normal one-shot split runner. This verifier reads an existing log only.
"""
import argparse
import json
from pathlib import Path
import re

from check_playtest_frames import check as check_frames, need, one


PROBES = ([f"{mod}-{key}" for mod in ("ctrl", "cmd", "alt") for key in "wasd"]
          + ["ctrl-shift-s", "cmd-shift-s", "held-w", "held-shift-d"])


def verify_chords(trace):
    lines = trace.splitlines()
    step = one(lines, "MAGS_GAME step=down ")
    start = one(lines, "MAGS_INPUT before=down ")
    source = one(lines, "MAGS_EVENT_SOURCE ")
    end = one(lines, "MAGS_GAME step=up ")
    need(step < start < source < end, "Missing real captured press interval")
    captured = re.fullmatch(
        r"MAGS_GAME step=down playing=true paused=false capture=true game=Some\((\d+)\)",
        lines[step])
    event = json.loads(lines[source].split(" ", 1)[1])
    need(captured and event["event"] == 4 and event["packets"][0]["seq"] == int(captured[1]),
         "Changed source event or Game frame")
    records = [(i, line) for i, line in enumerate(lines) if line.startswith("MAGS_CAPTURE_CHORD")]
    need(len(records) == len(PROBES), "Missing or duplicated chord")
    for (i, row), name in zip(records, PROBES):
        need(start < i < source, "Chord outside the captured interval")
        need(row == f"MAGS_CAPTURE_CHORD {name} game={captured[1]} down=192 up=192 "
                    "events=3/3 consumed=true/true", f"Unexpected or unconsumed chord at {name}")
    need(not any(line.startswith(("MAGS_RECEIPT ", "MAGS_CONTROL_ROUTE ", "MAGS_INPUT_GUARD",
                                  "MAGS_INPUT_TIMEOUT", "MAGS_GAME step="))
                 for line in lines[start + 1:source]), "Extra command, error or capture transition")
    return dict(swallowedChords=len(records), game=int(captured[1]), journalBeforeMovement=3,
                capturedMask=192, nextInputEvent=4)


def check(trace):
    # Require the full Play/Pause/Step/Stop, ruler, frame pair and retained
    # journal after Stop. A disconnected keyboard trace alone cannot pass.
    result = check_frames(trace)
    result["chords"] = verify_chords(trace)
    return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("log", type=Path)
    path = parser.parse_args().log
    need(path.is_file() and not path.is_symlink() and path.stat().st_size <= 64*2**20,
         "Unexpected split log")
    print(json.dumps(check(path.read_text()), indent=2, allow_nan=False))
