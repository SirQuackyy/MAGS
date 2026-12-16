"""Compare Companion --verify-offline --verify-route outputs to a local desktop MCP."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import struct
import subprocess
import tempfile


def require(value, message):
    if not value:
        raise ValueError(message)


def compare_response(layout, saved):
    # serde_json::Value widens f32, while the layout serializer emits its
    # shortest decimal. Compare the actual f32 bits only for those two fields.
    differences = 0
    for group in ("rooms", "markers"):
        require(len(layout[group]) == len(saved[group]), f"{group} count changed")
        for left, right in zip(layout[group], saved[group]):
            a, b = left.pop("difficulty"), right.pop("difficulty")
            require(struct.pack("!f", a) == struct.pack("!f", b), f"{group} difficulty changed")
            differences += a != b
    require(layout == saved, "MCP response differs from saved layout")
    return differences


def verify(binary, layout_path, route_path):
    phone = layout_path.read_bytes()
    board = json.loads(phone)
    route = json.loads(route_path.read_bytes())
    grid = "".join(board["grid"])
    require((board["kind"], board["seed"], board["width"], board["height"]) ==
            ("bsp", 42, 48, 32), "Wrong simulator fixture")
    require(grid.index("S") == route["start"] and grid.index("G") == route["goal"] ==
            route["position"], "The route did not reach the expected goal")
    require(board["validation"]["ok"] and board["validation"]["goalReachable"] and
            board["validation"]["pathLength"] == route["steps"] == 73, "Unexpected route")
    path = "Assets/_Project/Levels/Proof.level.json"
    args = dict(kind="bsp", width=48, height=32, seed=42, enemyDensity=1.0, save=path)
    request = dict(jsonrpc="2.0", id=1, method="tools/call",
                   params=dict(name="level_generate", arguments=args))
    with tempfile.TemporaryDirectory(prefix="mags-phone-layout-") as folder:
        output = Path(folder) / path
        output.parent.mkdir(parents=True)
        env = dict(HOME=folder, USERPROFILE=folder, APPDATA=folder, XDG_CONFIG_HOME=folder,
                   PATH=os.environ["PATH"])
        cmd = [binary.resolve(strict=True), "--project", folder, "--role", "unity-systems"]
        process = subprocess.run(cmd, input=json.dumps(request) + "\n", cwd=folder, env=env,
                                 capture_output=True, text=True, check=True, timeout=45)
        responses = [json.loads(line) for line in process.stdout.splitlines() if line.strip()]
        reply, = [row for row in responses if row.get("id") == 1]
        result = reply["result"]
        require(not result.get("isError"), "MCP rejected the local generation")
        payload = result.get("structuredContent") or json.loads(result["content"][0]["text"])
        require(payload["valid"] and payload["saved"] == path, "Unexpected MCP output")
        require(output.read_bytes() == phone, "Saved desktop and simulator files differ")
        count = compare_response(payload["layout"], board)
        print("PASS 73 steps, identical files, SHA-256", hashlib.sha256(phone).hexdigest())
        print("PASS", count, "decimal representations differ, all f32 bits match")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("layout", type=Path)
    parser.add_argument("route", type=Path)
    args = parser.parse_args()
    verify(args.binary, args.layout, args.route)
