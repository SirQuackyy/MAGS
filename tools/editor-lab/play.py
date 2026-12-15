"""Live Play/visibility probe in a marked PierLab. Save only the two viewport images."""
from probe import call
from pathlib import Path
import argparse, math, socket, struct, threading, time, uuid
from PIL import Image

parser = argparse.ArgumentParser()
parser.add_argument("project", type=Path)
parser.add_argument("--visibility", action="store_true")
args = parser.parse_args()
project = args.project.resolve(strict=True)
def play(action):
    return call(project, "play_mode", {"action": action}, 50)
def evaluate(code):
    return call(project, "eval", {"code": code})["value"]
def player():
    state = evaluate('return new {pos=GameObject.Find("Player").transform.position.z,frame=Time.frameCount,devices=UnityEngine.InputSystem.InputSystem.devices.Count(d=>d.name.StartsWith("MAGS")),held=UnityEngine.InputSystem.Keyboard.current?.wKey.isPressed==true};')
    print("Player", state, flush=True)
    return state

def probe():
    run = evaluate('return GameObject.Find("Player").GetComponent<PierWalk>().RunId;')
    owner = uuid.uuid4().hex
    address = Path("/tmp/mags-" + owner)
    address.mkdir(mode=0o700)
    listener = socket.socket(socket.AF_UNIX)
    session = dict(owner=owner, editorEpoch=call(project, "ping", {})["epoch"])
    # Count independently as sequence numbers are shared across surfaces.
    frames, last, stopped = [[], []], {}, threading.Event()
    def counts():
        return [len(v) for v in frames]
    def read():
        try:
            while not stopped.is_set():
                header = stream.read(56)
                if not header:
                    break
                seq, t, drops, w, h, size, kind = struct.unpack("<7q", header)
                if (w, h, size) != (1280, 720, 3686400) or kind not in (0, 1):
                    raise ValueError("frame mismatch")
                pixels = stream.read(size)
                if len(pixels) != size:
                    break
                frames[kind].append((seq, time.time_ns() // 1000000 - t, drops))
                last[kind] = pixels
        except (OSError, ValueError) as error:
            if not stopped.is_set(): print("reader stopped",error)
        finally:
            stopped.set()
    def send(value, seconds):
        end = time.monotonic() + seconds
        while time.monotonic() < end:
            if stopped.is_set():
                raise ConnectionError("frame reader stopped")
            client.sendall(bytes([value]))
            time.sleep(.035)
    def save(name):
        for kind in list(last):
            image = Image.frombytes("RGBA", (1280, 720), last[kind], "raw", "BGRA")
            if kind == 0:
                image = image.transpose(Image.Transpose.FLIP_TOP_BOTTOM)
            image.save(project.parent / (name + str(kind) + ".png"))
    try:
        listener.bind(str(address / "frames"))
        listener.listen(1)
        listener.settimeout(6)
        handshake = call(project, "viewport_open", session)
        assert handshake["wire"] == 2 and handshake["input"]
        client, _ = listener.accept()
        with client, client.makefile("rb") as stream:
            client.settimeout(10)
            assert stream.read(32) == owner.encode()
            thread = threading.Thread(target=read, daemon=True)
            thread.start()
            send(64, 2)
            print("initial two seconds", counts())
            assert min(counts()) > 0
            save("start")
            before = player()
            send(193, 1.85)
            send(64, 1)
            save("trigger")
            after = player()
            assert before["pos"] < 0 < after["pos"] and not after["held"] and after["devices"] == 0
            assert play("pause")["isPaused"]
            time.sleep(.5)
            first = player()
            assert play("step")["isPaused"]
            time.sleep(.6)
            step = player()
            assert step["frame"] == first["frame"] + 1
            assert not play("resume")["isPaused"]
            send(64, 1)
            if args.visibility:
                evaluate('SceneView.lastActiveSceneView.Focus(); return true;')
                try:
                    start = counts()
                    send(64, 3)
                    print("Scene focused, frames in three seconds", [n-m for n,m in zip(counts(),start)])
                finally:
                    assert evaluate('return EditorApplication.ExecuteMenuItem("Window/General/Game");')
                start = counts()
                send(64, 3)
                print("Game restored, frames in three seconds", [n-m for n,m in zip(counts(),start)])
                assert counts()[1] > start[1]
            console = call(project, "console", {"limit": 180})["entries"]
            records = [row["message"].splitlines()[0] for row in console if "MAGS_LAB_" in row["message"] and run in row["message"]]
            print("lab messages", records)
            assert records.count("MAGS_LAB_TRIGGER 1 " + run) == 1
            print("nonzero listener samples", "MAGS_LAB_AUDIO nonzero " + run in records)
            for index, values in enumerate(frames):
                print("surface", index, "frames", len(values), "p95 age ms",
                      sorted(age for _,age,_ in values)[math.ceil(.95*len(values))-1],
                      "producer drops across surfaces", values[-1][2])
            stopped.set()
            client.shutdown(socket.SHUT_RDWR)
            thread.join(timeout=2)
    finally:
        stopped.set()
        listener.close()
        (address/"frames").unlink(missing_ok=True)
        address.rmdir()
        call(project, "viewport_close", session)

if play("status")["isPlaying"] or not evaluate('return SceneManager.GetActiveScene().path=="Assets/North Pier.unity" && !SceneManager.GetActiveScene().isDirty;'):
    raise RuntimeError("Expected a clean PierLab in Edit mode")
if not play("enter")["isPlaying"]:
    raise RuntimeError("Play did not start")
try:
    time.sleep(2)
    probe()
finally:
    print("stop", play("exit"))
