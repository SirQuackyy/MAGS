# Windows and Linux Companion packages

Both platforms use the desktop executable for the UI, supervisor (`--mags-host`),
worker (`--mags-worker`) and read-only preflight (`--mags-preflight`). The updater
expects the runtime and `AccountSync` alongside the desktop and MCP binaries.

## Prepare a release input

Use a reviewed MAGS-Infra revision and the corresponding standalone x64 Node
distribution with its license on each target OS. Build in a new, empty directory.
The infrastructure packager checks the Node version and follows the adapter imports.
From the client checkout, replace the sample paths with the selected inputs.

```sh
mkdir adapter-input
python ../MAGS-Infra/infra/accounts/package_companion.py adapter-input /path/to/node
python tools/portable/companion.py pack adapter-input --archive adapter.zip
```

Use `node.exe` on Windows. The printed SHA-256 is the digest of
`AccountSync/manifest.json`. It protects the exact runtime, license, sync and local pickup entrypoints,
and imported modules. Record the source revision, runtime version and manifest
digest with the release review. Publish only the approved archive at an immutable
HTTPS location. Use an address without credentials or query tokens.

Store the following repository variables on the release repository. Keep
permission to change the expected digest restricted to release maintainers.

| Windows | Linux | Value |
| --- | --- | --- |
| `MAGS_COMPANION_WINDOWS_URL` | `MAGS_COMPANION_LINUX_URL` | HTTPS ZIP address |
| `MAGS_COMPANION_WINDOWS_DIGEST` | `MAGS_COMPANION_LINUX_DIGEST` | Reviewed 64-character lowercase manifest digest |

The release jobs reject absent inputs, incomplete or mixed-platform packages,
changed files, and extra archive members. Each job sets `MAGS_COMPANION_DIGEST`
before compilation, executes the Rust verifier, and tests the extracted or installed
package using temporary projects. Linux additionally checks the runtime glibc
baseline. A changed runtime or imported module requires a new manifest and desktop
build. Never update the adapter alone in an active installation.

## Local and source-only builds

To test an approved archive offline, set `MAGS_COMPANION_DIGEST` in the same
environment used for Cargo. Use a clean target directory and set the matching
release directory if `CARGO_TARGET_DIR` is customized.

```sh
python tools/portable/companion.py stage target/release --archive adapter.zip
python tools/portable/companion.py verify target/release
```

Then build with the normal desktop command. Run
`python tools/portable/smoke.py target/release` on the target OS. The smoke test
uses a disposable local profile, cancels its standby transfer and checks the
database contents. It also exercises a valid binding, a mismatched account and
a migration hold directly against the pinned adapter. It checks that local pickup
rejects an invalid identity before login. It never submits a task.

For source-only builds, leave the digest unset and use a clean target directory
with no adapter files. Ordinary Windows and Linux CI runs the isolated host
checks with `--offline` and `python tools/portable/test_companion.py`.
Only the release jobs consume approved runtime archives. A source-only artifact
cannot run authenticated Companion sync.
