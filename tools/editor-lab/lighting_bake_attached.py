"""Native GPUI review using a read-only relay to one already verified disposable Unity bake study.

The desktop only knows its separate empty staging Lab. A pair of exact review
reads is rebuilt here and sent to Unity. No Editor launch, selection, save,
bake, direct command passthrough or retry is supported.
"""
import argparse
import json
import math
import os
from pathlib import Path
import time
import uuid

import lighting_bake as driver
import lighting_bake_close as close
import lighting_bake_scene as study
from lighting_bake import need


STEPS = (
    ("live-mixed", 6, "Mixed", "Draft", None),
    ("change-quality", 4, "Mixed", "Draft", 0),
    ("live-baked", 2, "Mixed", "Medium", None),
    ("live-review", 6, "Baked", "Medium", None),
    ("dismiss-ready", 7, "Baked", "Medium", 1),
    ("finish", 6, "Baked", "Medium", None),
)
PLANS = (study.preset("Mixed", "Draft"), study.preset("Baked", "Medium"))


def verify_log(text, pid, receipts):
    records = [s for s in text.splitlines() if s.startswith("MAGS_BAKE_")]
    need(type(pid) is int and pid > 0 and "MAGS_QA_FORBIDDEN" not in text and len(records) == 8
         and records[2] == f"MAGS_BAKE_PREVIEW {pid}" and records[-1] == "MAGS_BAKE_DONE"
         and len(receipts) == 2, "Missing or duplicate steps, wrong capture owner or incomplete review")
    rows = [json.loads(s.removeprefix("MAGS_BAKE_OBSERVE ")) for s in records
            if s.startswith("MAGS_BAKE_OBSERVE ")]
    need(len(rows) == len(STEPS), "Unexpected terminal status or missing input receipt")
    for state, (step, slot, mode, quality, index) in zip(rows, STEPS):
        ready = index is not None
        expected = receipts[index] if ready else None
        need(state["step"] == step and state["slot"] == slot and state["mode"] == mode
             and state["quality"] == quality and state["notice"] == "none"
             and state["offline"] is False and state["relay"] is True and state["confirmationDisabled"] is True
             and state["reviewButton"] is True and state["ready"] is ready and state["confirm"] is ready
             and state["dismiss"] is ready and state["review"] == expected,
             f"Wrong preset, stale Unity receipt or enabled confirmation at {step}")
        x, y = state["x"], state["y"]
        left, top, right, bottom = state["mask"]
        need(all(type(f) in (float, int) and math.isfinite(f) and 0 <= f < 32768
                 for f in (x, y, left, top, right, bottom))
             and left + 3 < x < right - 3 and top + 3 < y < bottom - 3, f"Clipped control at {step}")


class Relay:
    def __init__(self, lab, pid):
        self.lab = lab
        self.pid = pid
        self.ids = set()
        self.tickets = set()
        self.calls = []
        self.receipts = []
        self.dependency = None
        self.poisoned = False

    def bind(self, staging, token, sha):
        need(__debug__ and study.valid_hex(token) and study.valid_hex(sha, 64)
             and not staging.is_relative_to(self.lab) and not self.lab.is_relative_to(staging)
             and not any(os.path.lexists(self.lab / name) for name in
                         (study.NATIVE, study.NATIVE_READ, study.NATIVE_FINAL, study.NATIVE_PROOF,
                          study.CLOSE, study.CLOSING)), "Unsafe, unverified, closed or reused native lab")
        self.staging = staging
        self.baseline = close.unchanged(self.lab, self.pid)
        lease, owner, self.ready, self.files = self.baseline
        need(lease["expires"] - study.now() > 150000, "Insufficient fixture lease for native verification")
        self.epoch = owner["epoch"]
        self.intent = dict(token=token, owner=owner, binary=sha, expires=study.now() + 145000)
        study.publish(self.lab, study.NATIVE, json.dumps(self.intent))
        return self.epoch

    def current(self):
        need(not self.poisoned and 0 < self.intent["expires"] - study.now() <= 145000
             and not any(os.path.lexists(self.lab / p) for p in (study.CLOSE, study.CLOSING))
             and study.read(self.lab, study.NATIVE) == self.intent and close.unchanged(self.lab, self.pid) == self.baseline,
             "Stale fixture lease, scene revision, selection or owner")

    def reply(self, request):
        name, args, ident = request["command"], request["args"], request["id"]
        n = len(self.calls)
        need(not self.poisoned and n < 4 and request["protocol"] == 1 and request["role"] == "studio"
             and str(uuid.UUID(ident)) == ident and ident not in self.ids and type(args) is dict,
             "Untrusted, repeated or uncertain read")
        self.ids.add(ident)
        if n % 2 == 0:
            need(name == "ping" and args == {} and request["timeoutMs"] == 4000, "Only a local relay handshake is allowed")
            # This identity belongs to the staging process, never the physical Editor.
            result = dict(pid=os.getpid(), projectPath=str(self.staging), unityVersion="MAGS READ RELAY",
                          epoch=self.epoch, commands=["lighting_bake_status", study.COMMAND])
        else:
            plan = PLANS[n // 2]
            expected = dict(op="review", editorEpoch=self.epoch, plan=plan)
            need(name == study.COMMAND and request["timeoutMs"] == 30000 and args == expected
                 and args["plan"]["bakedGI"] is True, "Refused non-review, wrong preset or stale epoch")
            self.current()
            # Never publish caller-controlled commands, paths, flags or nested arguments.
            # Any uncertainty after publication consumes this relay instead of retrying.
            self.poisoned = True
            result = study.call(self.lab, study.COMMAND, expected, timeout=14)
            self.dependency = study.check_review(result, plan, self.epoch, self.ready, self.intent["owner"]["scope"],
                                                 self.tickets, self.dependency)
            self.receipts.append(result)
            self.poisoned = False
            try:
                self.current()
            except Exception:
                self.poisoned = True
                raise
        self.calls.append(name)
        return dict(protocol=1, id=ident, ok=True, durationMs=0, result=result)

    def complete(self):
        need(not self.poisoned and self.calls == ["ping", study.COMMAND] * 2 and len(self.tickets) == 2
             and len(self.receipts) == 2, "The two unique review reads did not complete")

    def verify(self, text, desktop_pid):
        self.complete()
        need(desktop_pid not in (self.pid, os.getpid()), "Ambiguous desktop owner")
        verify_log(text, desktop_pid, self.receipts)
        self.current()
        study.publish(self.lab, study.NATIVE_READ, self.ready["nonce"])
        deadline = time.monotonic() + 12
        while not (self.lab / study.NATIVE_FINAL).is_file() and time.monotonic() < deadline:
            time.sleep(.08)
        time.sleep(.15)
        observation = study.read(self.lab, study.NATIVE_FINAL)
        study.witness(observation, self.pid, self.ready["nonce"], self.files, self.ready)
        need(observation["observations"] > study.read(self.lab, study.FINAL)["observations"],
             "No new Editor observation during native use")
        self.current()
        proof = dict(token=self.intent["token"], owner=self.intent["owner"], binary=self.intent["binary"],
                     desktopPid=desktop_pid, desktopExited=True, writes=0, reviewReads=2)
        study.publish(self.lab, study.NATIVE_PROOF, json.dumps(proof))
        return dict(scope="native GPUI / read-only test relay / attached Unity scene review",
                    editorPid=self.pid, desktopPid=desktop_pid, observations=6, clicks=5, reviewReads=2,
                    presets=["Mixed Draft", "Baked Medium"], sceneSha256=self.ready["sceneHash"],
                    sourceRevision=self.intent["owner"]["revision"], serializedFingerprint=self.ready["fingerprint"],
                    sourceAssetsUnchanged=True, sameSelection=True, editorWrites=0, saves=0, bakesStarted=0,
                    verifiedBakeOutput=False)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path)
    parser.add_argument("--pid", type=int, required=True)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--preview-seconds", type=int, choices=range(16), default=0)
    args = parser.parse_args()
    print(json.dumps(driver.run(args.binary, args.out, args.preview_seconds,
                                relay=Relay(args.root.absolute(), args.pid))))
