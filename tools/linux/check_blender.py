"""Exercise Blender's bundled add-on and the MAGS stdio proxy on a disposable GUI."""
import importlib.util
import json
import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
import time


def in_blender():
    import bpy
    addon, ready = sys.argv[sys.argv.index("--") + 1:]
    spec = importlib.util.spec_from_file_location("blender_mcp", addon)
    mod = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = mod
    spec.loader.exec_module(mod)
    # The add-on installs the scene properties used by every command.
    # Own just one ephemeral loopback listener for this process.
    os.environ[mod.ADDON_UPDATE_CHECK_ENV] = "1"
    mod.register()
    bpy.context.scene.blendermcp_auto_start_server = False
    bpy.context.active_object.name = "MAGS_Probe"
    listener = mod.BlenderMCPServer(host="127.0.0.1", port=0)
    listener.start()
    if not listener.running:
        raise RuntimeError("The Blender MCP add-on needs a GUI")
    Path(ready).write_text(str(listener.socket.getsockname()[1]))


def probe(binary, venv, temp):
    sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "macos"))
    from check_tools import server
    addon, = venv.glob("lib/python*/site-packages/blender_mcp/bundled/addon.py")
    home, root, ready = temp / "home", temp / "project", temp / "port"
    for folder in (temp / "temp", root / "Assets", root / "ProjectSettings",
                   root / "Packages", home / ".local/share/gamedev-studio"):
        folder.mkdir(parents=True)
    (root / "Packages/manifest.json").write_text('{"dependencies":{}}')
    (home / ".local/share/gamedev-studio/venv").symlink_to(venv, target_is_directory=True)
    cmd = ["xvfb-run", "-a", "blender", "--factory-startup", "--disable-autoexec",
           "--python-exit-code", "1", "--python", str(Path(__file__).resolve()), "--", str(addon), str(ready)]
    gui = subprocess.Popen(cmd, cwd=root, start_new_session=True,
                           env={"HOME": str(home), "PATH": os.environ["PATH"], "LIBGL_ALWAYS_SOFTWARE": "1"})
    try:
        for _ in range(600):
            if gui.poll() is not None:
                raise RuntimeError("Blender closed before the add-on was ready")
            if ready.exists() and ready.stat().st_size:
                break
            time.sleep(0.1)
        extra = {"BLENDER_HOST": "127.0.0.1", "BLENDER_PORT": str(int(ready.read_text())),
                 "BLENDER_MCP_DISABLE_TELEMETRY": "1", "BLENDER_MCP_SAFE_MODE": "1"}
        args = [str(binary), "--project", str(root), "--role", "3d-modeling", "--idea", "probe"]
        with server(args, home, root, extra) as call:
            def proxy(**params):
                result = call("tools/call", name="blender_queue_lock", arguments=params)
                if result.get("isError"):
                    raise RuntimeError(result["content"])
                return result["structuredContent"]
            if not any(t["name"] == "get_scene_info" for t in proxy(listTools=True)["tools"]):
                raise RuntimeError("Blender scene inspector missing")
            scene = proxy(tool="get_scene_info", arguments={}, timeoutSec=30)
            if "MAGS_Probe" not in json.dumps(scene):
                raise RuntimeError(f"Could not read temporary scene: {str(scene)[:500]}")
            print("Read the factory cube through blender_queue_lock and the live Blender add-on")
    finally:
        if gui.poll() is None:
            os.killpg(gui.pid, signal.SIGTERM)
            gui.wait(timeout=10)


if __name__ == "__main__":
    if "--" in sys.argv:
        in_blender()
    else:
        with tempfile.TemporaryDirectory() as tmp:
            probe(Path(sys.argv[1]).resolve(), Path(sys.argv[2]).resolve(), Path(tmp))
