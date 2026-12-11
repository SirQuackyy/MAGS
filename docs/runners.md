# Remote runners

A runner is another machine of yours, for example a desktop with a big GPU or a Mac for iOS builds. The studio can hand it three kinds of work:

- player builds;
- Unity test runs;
- the agent work of the Unity Systems and QA & Telemetry roles.

Set runners up in **Settings → Runners**.

## How it connects

The studio uses your **own OpenSSH client** (`ssh`, `scp`, and `git` over ssh). That means your keys, your ssh agent and your `~/.ssh/config` aliases all apply. It never asks for, stores or forwards passwords or private keys.

| Guarantee | How |
|---|---|
| Host keys are always verified | `StrictHostKeyChecking=yes` and `BatchMode=yes`. For an unknown host, **Check host key** shows its fingerprints. The key is added to `known_hosts` only after you compare them and click **trust**. You can also run `ssh <host>` once in a terminal instead. |
| No forwarding | `ClearAllForwardings=yes`, `ForwardAgent=no`, `ForwardX11=no`. |
| Nothing listens | Logs stream back over the ssh session's stdout. A remote `codex app-server` speaks JSON-RPC over that session's stdin and stdout. Neither side opens a port. |
| Fixed command set | Only these commands run: probe, prepare mirror, checkout, commit, Unity batch build, Unity tests, read a result file, codex app-server, and stop a process the studio started. |
| Validated input | Branch names, folders and ids are checked first, then quoted. Windows runners get `powershell -EncodedCommand` (base64), so cmd.exe never parses a script. |
| Off by default | A runner does nothing until you **enable** it. |
| Secrets stay local | Nothing from your secrets vault is sent. The runner's codex uses its own `codex login`. |

## Set up a runner

1. On the runner, install:
   - **git**;
   - the project's **Unity Editor**, through Unity Hub at its default location;
   - for agent work: the **Codex CLI**, then run `codex login` there;
   - optionally **gamedev-studio-mcp** on its PATH, which gives remote agents the studio's Unity tools.
2. Make sure `ssh <destination>` works from this machine with your key.
3. Add the runner: give it a name, an ssh destination (`user@host` or a config alias), an optional port, and an absolute working folder.
4. Click **Check host key**. If the host is new, compare the fingerprints and trust it.
5. Click **Probe**. This records the runner's OS, Unity Editors, codex, gamedev-studio-mcp and GPU.
6. **Enable** the runner.

## Where work runs

- **Builds run on:** with a runner chosen here, the Build button and the Ship tab build there ("builds always remote").
  - The studio pushes the integration branch, or your last commit, to a bare mirror under `<folder>/<project>/repo.git`.
  - It checks the branch out as `runner/<branch>` and runs Unity in batch mode with the bridge's `BatchEntry`, the same path as a local headless build. `-logFile -` streams the log into the studio.
  - It copies the player back with scp into your usual `Builds/<Platform>` folder.
  - The build is recorded in Performance history as `<target>@<runner>`.
  - Signed Android builds always stay local.
- **Remote tests run on:** sets the default runner for test runs, while the **Run EditMode tests here** button starts a run on its own runner. Either way the runner executes `-runTests` and reports the counts from the NUnit results.
- **Agent roles:** choose a runner per role, or per task under "Run on — tasks of the selected feature". Before the turn, the role branch is pushed and checked out on the runner. The agent then works there in a codex session over ssh. Afterwards the runner commits, and the result is fetched back and fast-forwarded (or merged) into the local role worktree, where the usual guard sweep and checks run.
  - Roles that submit assets to the review queue always stay local.
- **Cancel** under "Running on runners" closes the ssh session and stops the remote process by its pid.

## Limits

- Git LFS files are not synced, so LFS-tracked assets will be missing on the runner.
- The first build on a runner imports the whole project. Later builds reuse that checkout's `Library/`.
- Windows runners need Git for Windows. Git over ssh to a Windows OpenSSH server works best with PowerShell set as the default shell there.
