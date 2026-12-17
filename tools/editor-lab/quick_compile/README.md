# Quick Edit local compiler probe

This macOS arm64 test uses a private one-task scheduler, scripted Codex turns and the real candidate verifier. It is ignored by default. Each decision starts again in its own temporary Git repository. Local Roslyn checks the worker's C# file. The selected Unity Editor compiles separate exports of the broken checkpoint and the corrected merge candidate. The test never launches Unity against the working checkout or the sealed seed.

The only supported executable is the signed arm64 Unity 6000.5.10f1 (3bd4f66ad299) named in `seed.py`. It needs existing local activation. The network profile denies external IP while allowing loopback and Unix sockets for local IPC. It cannot supply a missing license, package or toolchain. Keep Studio and other Unity validation runs idle. Allow disk space for fresh imports. Keep the bootstrap and raw Editor logs private.

### Prepare a new disposable lab

From the repository root, run the following in Bash on the local test Mac. Python 3.11 or later is required. The seed contains one fixed script and a metadata-only embedded package. No game assets, project overrides, remote package references or credentials are needed.

```bash
set -eu
umask 077
S="$PWD/tools/editor-lab/quick_compile"
P="$(mktemp -d /private/tmp/mq.XXXXXXXX)"
P="$(cd "$P" && pwd -P)"
Q="$P/QuickCompile"
APP=/Applications/Unity/Hub/Editor/6000.5.10f1-arm64/Unity.app
U="$APP/Contents/MacOS/Unity"
SDK="$APP/Contents/Resources/Scripting/DotNetSdk"
python3 -IB "$S/seed.py" prepare "$Q"
mkdir "$P/home" "$P/tmp"
echo "Local lab at $Q"
```

Keep this temporary path short so the Unity build process can open its local socket. The preparation script never launches an Editor. The next explicit command bootstraps only the new marked Lab so the Editor can author its own default settings and importers. Use this **once** per fresh lab. A blocked activation or import is a failed precondition. Keep the original evidence, and do not relax the network profile or remove input checks.

```bash
test -f "$Q/Lab/.mags-disposable"
test ! -e "$Q/bootstrap.log" && test ! -e "$Q/bootstrap.exit" || exit 1
status=0
/usr/bin/env -i HOME="$P/home" TMPDIR="$P/tmp" PATH=/usr/bin:/bin:/usr/sbin:/sbin \
  /usr/bin/sandbox-exec -f "$S/loopback.sb" "$U" \
  -batchmode -nographics -projectPath "$Q/Lab" -logFile "$Q/bootstrap.log" -quit || status=$?
(set -C; printf '%s\n' "$status" > "$Q/bootstrap.exit")
test "$status" = 0
SEAL="$(python3 -IB "$S/seed.py" seal "$Q")"
test "$SEAL" = "$(python3 -IB "$S/seed.py" verify "$Q")"
```

The seal pins the generated settings, package files, importers and original code. Only the three project input roots are exported. Library and user preferences never enter the Git fixture. A changed seed, new script, redirected directory, linked file, surprise package or subsequent Unity rewrite of an export invalidates the run. Inspect the failure in place and start a fresh fixture when needed.

### Run the exact Rust test

Use a test executable built from the reviewed revision. The following reads Cargo's JSON result for the library test only. It needs the pinned dependencies already installed locally. Keep the path and full source revision with each result.

```bash
set -o pipefail
git rev-parse HEAD
CORE="$(cargo test --release --offline --locked -p studio-core --lib --no-run --message-format=json |
  python3 -IB -c 'import json,sys
paths = [o["executable"] for o in map(json.loads,sys.stdin)
         if o.get("target",{}).get("name")=="studio_core" and o.get("executable") and o.get("profile",{}).get("test")]
assert len(paths)==1
print(paths[0])')"
NAME=engine::verification::quick_compile::native::quick_edit_unity_compiler_recovery
"$CORE" --ignored --exact "$NAME" --list | grep -Fx "$NAME: test"
test "$SEAL" = "$(python3 -IB "$S/seed.py" verify "$Q")"
test ! -e "$Q/verification.log"
/usr/bin/env -i HOME="$P/home" TMPDIR="$P/tmp" PATH=/usr/bin:/bin:/usr/sbin:/sbin \
  XDG_CONFIG_HOME="$P/home" XDG_DATA_HOME="$P/home" \
  GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null GIT_ALLOW_PROTOCOL= GIT_TERMINAL_PROMPT=0 \
  GIT_AUTHOR_NAME=Lab GIT_AUTHOR_EMAIL=lab@example.invalid \
  GIT_COMMITTER_NAME=Lab GIT_COMMITTER_EMAIL=lab@example.invalid \
  MAGS_QUICK_ROSLYN_SDK="$SDK" MAGS_QUICK_UNITY_SEED="$Q" MAGS_QUICK_UNITY_SEAL="$SEAL" \
  /usr/bin/sandbox-exec -f "$S/loopback.sb" "$CORE" --ignored --exact "$NAME" \
  --nocapture --test-threads=1 > "$Q/verification.log" 2>&1
grep -F '1 passed; 0 failed' "$Q/verification.log"
grep -E 'MAGS_UNITY_COMPILER |MAGS_QUICK_COMPILE ' "$Q/verification.log"
```

Require one passing test, four `MAGS_UNITY_COMPILER` receipts alternating CS0103 and Passed, and a `MAGS_QUICK_COMPILE` receipt for each decision. The matching log digest binds the visible check to the candidate. The test rejects substituted logs and a changed displayed digest before it allows Apply. Discard must remove only the reviewed edit and leave the original branch head alone. The six receipts contain hashes and results only. A successful run covers local compilation and scheduler decisions. It does not establish GPUI, network, phone, EditMode or PlayMode coverage.

### Offline checks

Run `python3 -B -m unittest discover -s tools/editor-lab/quick_compile -p 'test_*.py'` without invoking the Editor. These cases use placeholders in temporary directories and exercise the seed verifier separately.
