"""Request a one-use graceful exit of this exact MagsCameraFixture process.
Use --reconcile after a timeout to verify existing evidence without writing or requesting another exit.
No OS quit events or signals. No automatic retry after an uncertain outcome.
"""
import argparse
import json
import os
from pathlib import Path
import subprocess
import sys
import time
import uuid

if __name__ == "__main__" and "--reconcile" in sys.argv:
    sys.dont_write_bytecode = True

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
from storyboard.camera_fixture import check as fixture
from storyboard.actor_fixture.check import checked, digest, encoded_hash, fresh, need, INPUTS


def read(root, rel):
    file = checked(root, rel)
    need(file.is_file() and file.stat().st_nlink == 1 and file.stat().st_size <= 16384, "Unsafe receipt")
    return json.loads(file.read_text())


def identity(root, pid):
    need(type(pid) is int and pid > 0 and root.name == "Lab" and root.resolve(strict=True) == root
         and not os.path.lexists(root/".git"), "Use an independent camera lab and exact Editor PID")
    work = checked(root, fixture.RECORD)
    token = read(work, "prepared.json")
    lease = read(work, "lease.json")
    ticket, nonce = lease["ticket"], lease["nonce"]
    need(type(lease["pid"]) is int and lease["pid"] == pid and type(ticket) is str and type(nonce) is str
         and uuid.UUID(hex=ticket).hex == ticket and uuid.UUID(hex=nonce).hex == nonce
         and ticket == token["ticket"] and digest(checked(work, "issued")) == encoded_hash(ticket)
         and token["rootHash"] == encoded_hash(root.as_posix())
         and token["script"] == digest(checked(root, fixture.INSTALL))
         and token["hashes"] == [digest(checked(root, name)) for name in (*INPUTS, *fixture.PACKAGE)],
         "Editor identity, original files or launch ticket changed")
    return work, ticket, nonce, token


def authorize(root, pid):
    work, ticket, nonce, _ = identity(root, pid)
    h = read(root, "Library/AgentBridge/heartbeat.json")
    need(h["pid"] == pid and h["protocol"] == 1 and h["unityVersion"] == "6000.5.10f1"
         and Path(h["projectPath"]).resolve(strict=True) == root
         and -1000 < time.time_ns() // 1_000_000 - h["utcMs"] < 6000
         and all(h[k] is False for k in ("isPlaying", "isCompiling", "isUpdating")) and h["busyJobId"] is None,
         "Editor changed or busy")
    return work, ticket, nonce


def gone(pid):
    status = subprocess.run(["/bin/ps", "-p", str(pid), "-o", "stat="], stdout=subprocess.PIPE,
                            stderr=subprocess.DEVNULL, text=True, timeout=3)
    return (status.returncode == 1 and not status.stdout.strip()) or (
        status.returncode == 0 and status.stdout.strip().startswith("Z"))


def confirmed(root, pid, work, ticket, nonce):
    receipt = read(work, "closing.json")
    need(type(receipt["pid"]) is int and receipt["pid"] == pid and receipt["ticket"] == ticket and receipt["nonce"] == nonce
         and type(receipt["dirty"]) is bool, "Mismatched close receipt")
    recovery = checked(root, f"Assets/MagsCameraRecovery_{ticket}.unity")
    need((digest(recovery) if receipt["dirty"] else "") == receipt["recoverySha256"],
         "Scratch scene recovery was not verified")
    result = dict(scope="ticketed camera fixture only", pid=pid, exited=True, lockReleased=True,
                  recoveredDirtyScene=receipt["dirty"], recoverySha256=receipt["recoverySha256"])
    return result


def reconcile(root, pid):
    # The Editor may have removed its heartbeat or a later build may have
    # changed the source tree. Use the original sealed inputs in this clone.
    work, ticket, nonce, token = identity(root, pid)
    need(token["request"] == digest(checked(work, "request.json"))
         and digest(checked(work, "close")) == encoded_hash(ticket + ":" + nonce)
         and not os.path.lexists(work/"close.tmp"), "Original launch or close request changed")
    result = confirmed(root, pid, work, ticket, nonce)
    if not result["recoveredDirtyScene"]:
        need(not os.path.lexists(root/f"Assets/MagsCameraRecovery_{ticket}.unity"),
             "Unexpected recovery file for a clean scene")
    if os.path.lexists(work/"closed.json"):
        need(read(work,"closed.json") == result, "Conflicting prior close verification")
    need(gone(pid) and not os.path.lexists(checked(root,"Temp/UnityLockfile")),
         "Editor exit or lock release unconfirmed. Do not resubmit.")
    return dict(result, reconciled=True)


def close(root, pid):
    work, ticket, nonce = authorize(root, pid)
    for name in ("close", "closing.json", "closed.json", "close.tmp"):
        fresh(work, name)
    # Publish the complete request without replacing anyone else's intent.
    with (work/"close.tmp").open("x") as stream:
        stream.write(ticket + ":" + nonce)
    os.link(work/"close.tmp", work/"close")
    (work/"close.tmp").unlink()
    deadline = time.monotonic() + 50
    while time.monotonic() < deadline:
        if (work/"closing.json").is_file() and not os.path.lexists(root/"Temp/UnityLockfile") and gone(pid):
            result = confirmed(root, pid, work, ticket, nonce)
            with (work/"closed.json").open("x") as stream:
                json.dump(result,stream,indent=2)
            return result
        time.sleep(.25)
    raise RuntimeError("Close unconfirmed. Preserve this lab and inspect its Editor log. Do not resubmit.")


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("root", type=Path)
    cli.add_argument("--pid", type=int, required=True)
    cli.add_argument("--reconcile", action="store_true",
                     help="Verify the existing exit request and receipt with no dispatch or writes")
    args = cli.parse_args()
    try:
        action = reconcile if args.reconcile else close
        print(json.dumps(action(args.root.absolute(), args.pid)))
    except RuntimeError as error:
        sys.exit(str(error))
    except (ValueError, KeyError, TypeError, OSError, subprocess.SubprocessError):
        sys.exit("Camera fixture close could not be verified.")
