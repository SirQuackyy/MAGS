#!/usr/bin/env python3
"""Check a packaged Studio MCP binary in a throwaway project with an empty home."""
import argparse
import contextlib
import itertools
import json
import os
from pathlib import Path
import re
import signal
import subprocess
import tempfile

ROLES = ("orchestrator", "ideation-generalist", "unity-systems", "3d-modeling",
         "animation-rigging", "2d-ui-design", "audio-sound", "qa-telemetry")
CLIENT = {"name": "mags_mac_check", "version": "1"}


@contextlib.contextmanager
def server(argv, home, root, extra_env=None):
    env = dict(HOME=str(home), CODEX_HOME=str(home), PATH=os.environ["PATH"],
               TMPDIR=str(home.parent / "temp"), RUST_LOG="off")
    env.update(extra_env or {})
    with subprocess.Popen(argv, cwd=root, env=env, stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE, text=True) as process:
        ids = itertools.count(1)

        def send(msg):
            print(json.dumps(dict(jsonrpc="2.0", **msg)), file=process.stdin, flush=True)

        def call(method, **params):
            ident = next(ids)
            send(dict(id=ident, method=method, params=params))
            for line in process.stdout:
                msg = json.loads(line)
                if "method" in msg and "id" in msg:
                    raise RuntimeError(f"Unexpected server request: {msg['method']}")
                if msg.get("id") != ident:
                    continue
                if "error" in msg:
                    raise RuntimeError(f"{method}: {msg['error']}")
                return msg["result"]
            raise RuntimeError(f"{argv[0]} stopped during {method}")

        try:
            if argv[0] == "codex":
                call("initialize", clientInfo=CLIENT, capabilities={"experimentalApi": False})
                send(dict(method="initialized"))
            else:
                call("initialize", clientInfo=CLIENT, protocolVersion="2025-06-18", capabilities={})
                send(dict(method="notifications/initialized"))
            yield call
        finally:
            process.terminate()
            try:
                process.wait(timeout=4)
            except subprocess.TimeoutExpired:
                process.kill()


def check(binary, codex, tmp):
    root = tmp / "project with spaces"
    home = tmp / "home"
    for folder in (root / "Assets", root / "Packages", root / "ProjectSettings", home, tmp / "temp"):
        folder.mkdir(parents=True)
    (root / "Packages/manifest.json").write_text('{"dependencies":{}}')
    unique = set()
    count = 0
    for role in ROLES:
        args = ["--project", str(root), "--worktree", str(root), "--role", role, "--idea", "idea-test"]
        with server([str(binary), *args], home, root) as call:
            tools = call("tools/list")["tools"]
            names = {t["name"] for t in tools}
            if len(tools) != len(names) or "report_progress" not in names:
                raise RuntimeError(f"{role}: duplicate or missing tools")
            for tool in tools:
                if not re.fullmatch(r"[A-Za-z0-9_-]{1,64}", tool["name"]) or tool["inputSchema"]["type"] != "object":
                    raise RuntimeError(f"{role}: invalid tool {tool['name']}")
            example = {"percent": 10, "message": "Mac package check"}
            if call("tools/call", name="report_progress", arguments=example).get("isError"):
                raise RuntimeError(f"{role}: progress call failed")
        if codex:
            with server(["codex", "app-server"], home, root) as rpc:
                config = {"mcp_servers.gamedev-studio.command": str(binary),
                          "mcp_servers.gamedev-studio.args": args}
                tid = rpc("thread/start", cwd=str(root), ephemeral=True, approvalPolicy="on-request",
                          sandbox="workspace-write", config=config)["thread"]["id"]
                servers = rpc("mcpServerStatus/list", threadId=tid, serverName="gamedev-studio")["data"]
                received = set(next(s["tools"] for s in servers if s["name"] == "gamedev-studio"))
                if names != received:
                    raise RuntimeError(f"{role}: Codex tool mismatch {sorted(names ^ received)}")
                result = rpc("mcpServer/tool/call", threadId=tid, server="gamedev-studio",
                             tool="report_progress", arguments=example)
                if result.get("isError"):
                    raise RuntimeError(f"{role}: Codex progress call failed")
        print(f"{role}: {len(names)} tools", flush=True)
        unique.update(names)
        count += len(names)
    print(f"{len(unique)} distinct tools, {count} role assignments, {len(ROLES)} roles")
    if len(unique) < 191 or count < 444:
        raise RuntimeError("The package is missing tools or role assignments")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--codex", action="store_true", help="Also verify registration in the local Codex app-server")
    args = parser.parse_args()
    def timeout(*_):
        raise TimeoutError("Studio MCP check timed out")
    signal.signal(signal.SIGALRM, timeout)
    signal.alarm(180)
    with tempfile.TemporaryDirectory() as directory:
        check(args.binary.resolve(strict=True), args.codex, Path(directory).resolve())
