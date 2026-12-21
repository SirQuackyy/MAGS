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

### Review a checked compile without making a decision

Use a closed, previously sealed QuickCompile seed, a core library test executable and a MAGS development executable with debug assertions. The two executables must include the receipt-only producer and archive viewer respectively. Use the same reviewed revision for both. Keep the local seed parent private, canonical and short as described above. The producer needs two new sibling directories named `QuickReceipt` and `QuickReceiptRun`. The script creates them once. Never remove or reuse an issued directory to retry an uncertain run.

Set `Q` to the sealed seed, `SEAL` to its independently retained digest, `CORE` and `BIN` to the canonical executable paths, and `OUT` to a fresh absolute location outside a checkout or game. From the root of the reviewed MAGS source, run the stages separately.

```bash
set -eu
umask 077
S="$PWD/tools/editor-lab/quick_compile"
P="$(dirname "$Q")"
DIGEST="$(python3 -IB "$S/receipt.py" produce --core "$CORE" --seed "$Q" --seal "$SEAL")"
test "$DIGEST" = "$(cat "$P/QuickReceiptRun/verified.sha256")"
```

This runs only the ignored `engine::verification::quick_compile::archive::quick_edit_unity_receipt_only` test. Unity compiles two private exports. The broken checkpoint must fail with CS0103 and the corrected candidate must pass. The producer uses the normal one-task scheduler with scripted Codex replies, verifies the candidate and sealed log while it owns the original checkout, and exits before all decision attempts. It retains the one-file fixture diff, hashes and IDs without exporting the original checkout, raw compiler log, service keys or database. The reviewed producer hash and successful test transcript bind the artifact to this local run. Keep the digest and transcript together in private storage.

```bash
python3 -IB "$S/receipt.py" replay --archive "$P/QuickReceipt" --digest "$DIGEST" \
  --binary "$BIN" --out "$OUT"
```

Replay verifies the original producer transcript, receipt and seed digest before starting the desktop under the loopback-only profile. The desktop uses an empty disposable owner and the ordinary range and receipt UI. There is no decision target. It checks the packet before each click, expands the receipt twice, hides it and closes the review, then reopens the same snapshot and rejects the old callback. For a screenshot, watch `input.log` for the first `MAGS_ARCHIVE_REVIEW` with step `rv-receipt-hide`. The expanded panel remains visible for 1.6 seconds. A successful `verified.json` covers the archived compile and displayed identities. It does not establish live project readiness, Apply, Discard, recheck, EditMode or PlayMode results.

### Active desktop pilot with real compiler receipts

The verifier binds evidence to the executable that ran the check. This opt-in
pilot creates a new project and runs the existing one-task, scripted Codex
fixture inside the debug desktop. It uses the signed local Editor twice on
separate Git exports. The original sealed seed remains read-only. Neither a
saved workflow nor an archive can supply an actionable checkout.

Use a separate build target. Keep the lock file unchanged and check the
feature on both packages. The entry point requires debug assertions in both
crates. Ordinary builds omit the pilot.

```bash
export CARGO_TARGET_DIR="$P/active-target"
cargo tree --locked --offline -p gamedev-studio --features gamedev-studio/quick-compile-lab -e features -i studio-core
cargo build --locked --offline -j 1 -p studio-core -p gamedev-studio --features gamedev-studio/quick-compile-lab
git diff --exit-code -- Cargo.lock
BIN="$CARGO_TARGET_DIR/debug/gamedev-studio"
python3 -B -m unittest discover -s "$S" -p 'test_*.py'
```

Use the sealed `Q`, `SEAL` and short private parent `P` from the first section.
The pilot can create, compile and decide only a fresh local fixture. Keep its
window visible. It clicks both receipt badges, reads the displayed digests,
chooses Keep edit first, then uses one explicitly selected test action.
The commands are independent. Each one creates its own single-use lab.

```bash
python3 -IBu "$S/active.py" run --binary "$BIN" --seed "$Q" --seal "$SEAL" --out "$P/Apply" --allow-disposable-decision Apply
python3 -IBu "$S/active.py" run --binary "$BIN" --seed "$Q" --seal "$SEAL" --out "$P/Discard" --allow-disposable-decision Discard
```

A missing acknowledgement is an unknown outcome. Do not issue another click
or resume a partially completed lab. Preserve the original private directory.
The following commands inspect the existing results without starting Unity,
starting the app or making a decision.

```bash
python3 -IBu "$S/active.py" verify --binary "$BIN" --seed "$Q" --seal "$SEAL" --out "$P/Apply" --decision Apply
python3 -IBu "$S/active.py" verify --binary "$BIN" --seed "$Q" --seal "$SEAL" --out "$P/Discard" --decision Discard
```

The verifier compares the original, rejected and corrected Git blobs, both
Editor log digests, the task checkpoint, SQLite decision, final input hashes
and the Git index. Apply additionally requires the exact ordered parents and
candidate tree. Discard requires the original project commit and removal of
the private checkouts and branches. Keep the native logs and SQLite database
private. Share only the path-free verified reports.
