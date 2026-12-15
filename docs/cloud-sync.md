# Using MAGS across desktop, iPhone and cloud

This guide covers the cloud project branch. It requires the matching desktop adapter, a provisioned service and a signed iPhone build. Downloaded v0.4.0 build 5 has different controls. A simulator archive only runs on a Mac.

## Start from either device

**Phone only.** Import a trusted mobile profile from the service operator. Use an existing workspace name or choose **Create a new cloud workspace** to start with a project note. New workspaces need Unity project files before opening an Editor. In **Tools**, refresh available tools and choose an enabled operation. Once Studio shows the job was accepted, the phone can close. Cloud execution does not need a connected desktop.

**Desktop first.** Follow the setup below when you have a local project or want a desktop copy of a cloud project.

1. Install the matching desktop release. In the extracted service adapter folder, run `bash MAGS.command install` on Apple Silicon or Linux x64, or `MAGS.cmd install` on Windows x64. Leave the folder in place and restart Studio.
2. In **Setup → Project sync**, open your project, select **Import profile** and choose the trusted service JSON. The same panel is in Settings. Start with a disposable copy when testing.
3. Enter a unique pairing name such as `harbor-demo`. Choose **Test connection** and sign in through the browser. The test reads your event feed and checks the workspace, without sending your files. An empty workspace is expected for the first upload.
4. For a game that starts on the Mac, choose a new workspace name and **Pair local first**. For a game already in the cloud, open a separate empty folder or a checkout whose project files exactly match its checkpoint, then choose **Pair cloud project**. Check the displayed folder and workspace, then choose **Confirm pairing**. After pairing, both modes sync edits in both directions. Use **Reconnect** after a restart.

   The adapter creates `.mags-workspace.json` in the project root. It records the workspace name and service scope. The Mac also remembers the signed-in account, folder identity and branch. An established checkout from an earlier build can keep its verified checkpoint. If a first pairing would combine different projects, the adapter stops before transferring their files. Open the intended folder or use a separate empty folder to download a cloud project. **Disconnect** stops live sync and keeps the folder’s binding.
5. Select **Export iPhone profile** and save outside your project. Transfer the JSON privately to Files on the phone. This file contains the service addresses, mobile app ID, pairing name, project and enabled options. Keep passwords and tokens out of it.
6. On the iPhone welcome screen, import that JSON. Check the addresses and pairing name, then choose **Sign in and verify workspace**. Use the same service account. For an existing project, the first cloud checkpoint must exist. To change workspaces later, tap **Switch workspace** in **Studio** or **Sync**. Open one by its exact pairing name, pick a recently opened workspace, or confirm creation of a new one.
7. Choose **Test iPhone** on desktop. In **Sync → Test both directions** on the phone, enter the 16 characters and tap **Verify with desktop**. Keep both apps open. The desktop should confirm both replies at test checkpoint 4. This uses a separate test workspace and leaves the game alone. It creates small test objects on the service.

A missing mobile client means the service operator still needs to register the mobile callback and enable the phone client. A desktop sign-in alone cannot do that. The [companion setup guide](../ios/README.md) lists the required profile fields.

## Where each part runs

```mermaid
flowchart TD
    I["iPhone · Studio, Tools, Files, Sync"] --> G["Cloud service · check account and project"]
    D["Desktop · project folder and adapter"] <--> G
    D --> L["Local tools for local projects"]
    L --> D
    G --> J["Durable job history and ownership"]
    G <--> F["Versioned files and output storage"]
    J --> R["Cloud controller claims a job"]
    R --> W["Isolated tool, Editor or Codex runtime"]
    F --> W
    W --> R
    R --> F
    R --> J
    G --> A["Built-in sprite and C# templates"]
    A --> I
    J --> I
    F --> I
```

The **service project** owns a job feed. The **pairing name** selects one workspace within that project. Two workspaces in the same service project can see the same jobs. A pairing name does not restrict access. Verify the destination before adding an output.

The **adapter** is a small program installed alongside Studio. It signs in, checks the project identity and branch, syncs allowed files and routes supported tool calls. The **cloud controller** claims a task and copies the selected version into a new work directory. A dedicated container runs the approved operation. The controller checks file changes and commits them with the job receipt. The phone and computer are clients. Neither serves as a cloud worker. The **checkpoint** records which file versions belong together. Preview jobs require review before adding files. Project tasks can publish changes as soon as they pass their version checks.

## Starting work on a paired Mac

Open the paired project in the Mac app and check **Setup → Project sync**. Choose **Reconnect** if needed. Both devices sign in to the same service account and select the same workspace. You can use different networks. The Mac makes outbound requests to the service. The phone needs no inbound port or remote desktop software.

1. Open **Studio → Desktop** on the phone. Each Mac has a name and a short identifier. **Connected** means the service recently heard from the running Studio adapter after a successful sync. A saved workflow list alone cannot establish that the Mac is awake.
2. Pick **Start workflow on Mac**, check the workspace, and describe the feature. Tap **Start planning on Mac → Send to Mac**. Sent means the service has the request. The Mac confirms startup separately. Keep Studio running and the Mac awake.
3. Follow **Live workflows and agent output**. When the Mac publishes the blueprint, open **Workflows and backlog** and select it under the named Mac. Read the plan, dependencies, risks and complete blueprint. Select **Approve and run on Mac** and confirm to start implementation. A changed blueprint requires a fresh review. If the entire plan cannot be safely shared, use Studio on the Mac.
4. Desktop agents use project branches from the last local Git commit. Save and commit the input changes you need. Worktree results still follow the desktop review and merge process.

New starts and approvals target one active desktop session. They expire after 75 seconds without delivery. After an uncertain confirmation, check existing workflows before resending. If the Mac disconnects, reconnect that project and wait for a fresh status. Previously queued legacy retries can still resume on reconnect. A sync conflict pauses new desktop starts until the copies are reconciled. The cloud worker is available independently through **Ask Codex**.

## Cloud Unity edits

The cloud Editor opens an isolated copy of the selected checkpoint using the project's pinned version and embedded AgentBridge. Provide the path to the saved scene or prefab. The worker saves changes through Unity, collects changed project files and necessary metadata, and checks the original file hashes before applying the result. A successful project task publishes a Git checkpoint for the paired workspace. A connected desktop syncs that checkpoint subject to conflict checks. Save local Editor work before syncing. Unsaved changes and transient Play Mode state cannot move between devices. Workspace checkpoints and merges to the main development branch are separate operations.

## How a tool is chosen

```mermaid
flowchart TD
    S["Start a request"] --> P{"Where did it start?"}
    P -->|"Phone or cloud project"| C{"Supported hosted operation?"}
    P -->|"Local-first desktop"| L{"Local tool ready?"}
    L -->|"Yes"| E["Run locally"]
    L -->|"Recognized availability failure"| C
    L -->|"Denied or uncertain change"| H["Pause for review"]
    C -->|"Yes, authorized and in budget"| W["Run the cloud operation"]
    C -->|"No"| H
    W --> V["Verify output and destination"]
    E --> V
    V --> F["Save to the intended workspace"]
    F --> U["Other devices fetch the next checkpoint"]
```

The route setting covers the adapter's tool calls. Desktop UI actions and ordinary local editing stay on desktop. Use **Independent cloud task** to send a prompt or explicit tool request to the cloud, including from a local-first project. A cloud-only project can use an isolated Editor even if Unity is absent from the laptop, once the matching cloud runtime and license are provisioned. Mobile sends generation requests through the cloud. It can display cached results, hold drafts and play verified layouts on the phone. An unsupported cloud tool stops. A failed or denied paid action needs review before retrying.

| Work | Phone or hosted path | What reaches the project |
| --- | --- | --- |
| Level layout and dressing | Studio → New preview. BSP is the default. Extra layouts and dressing depend on the runner. | Approve the verified result, select Level layout and choose Add layout to project. The JSON goes into `Assets/_Project/Levels`. Dressing stays a separate job result. |
| Block model | Enable the mesh worker and profile option. Queue dimensions and review the FBX. | After approval choose Save verified FBX to Art. The desktop can import it into Unity. |
| Pixel art | Tools → Pixel gem. Choose a hue and generate a 32 × 32 PNG. | Preview and save to `Art`. Desktop adapter tool `mags_gem_sprite` uses the same generator. |
| C# template | Tools → Unity spin component. Choose degrees per second. | Save a readable draft under `Docs`. On desktop review it, then create `MagsSpin.cs` under Assets to compile it. |
| Subscription-backed coding and generation | Select Codex on the phone or use `studio/codex` in desktop Project sync. The cloud needs its own signed-in Codex environment. | A job receipt, the response and changes to shared files. |
| Unity Editor, modeling, art and other native tools | Pick a listed role and tool on the phone. On desktop, enter its `role/tool` identifier and a JSON object. | The runtime must provide the corresponding binary, Editor version, license, graphics and provider capabilities. Only enabled operations are admitted. |

## Submit a cloud project task

On iPhone use **Tools → Cloud project tasks**. On desktop open **Project sync → Independent cloud task** while connected. Use a current checkpoint. Try `unity-systems/level_generate` with the following arguments when the operator has enabled it.

```json
{"kind":"bsp","width":48,"height":32,"seed":42,"save":"Assets/_Project/Levels/Harbor.level.json"}
```

The cloud worker checks out that exact version and runs the native tool. A completed task publishes the JSON and a receipt. A later checkout should find a reachable goal in the level. Check Studio for the result, or open the layout in Files. An existing file may require review.

**Codex and Unity are separate runtime configurations.** The cloud Codex service uses a dedicated sign-in with ChatGPT and checks the login mode before generation. Desktop credentials never travel in a sync request. Unity operations require a licensed matching Editor in the cloud, and graphics-intensive operations need a compatible GPU. Image providers have separate billing and credentials. A catalog entry describes operator configuration. Only a completed run verifies a functioning runtime.

If neither the mobile catalog nor a cloud runtime has been provisioned, only the available simple generators and sync functions can work. An unavailable remote operation never creates a task for your laptop. The desktop may be fully offline after a cloud submission is acknowledged.

## Follow a change end to end

```mermaid
sequenceDiagram
    participant M as Desktop
    participant C as Cloud
    participant I as iPhone
    M->>C: Upload changed file chunks and publish checkpoint 1
    I->>C: Read latest checkpoint and verify files
    I->>C: Save a note against checkpoint 1
    C-->>I: Confirm checkpoint 2
    M->>C: Check the latest revision
    C-->>M: Send only missing content
    M->>C: Publish a reviewed change as checkpoint 3
    C-->>I: Return the new version on refresh
```

**Example.** From the phone, queue generation of a layout while the computer is off. The cloud fetches the pinned files, runs the generator and commits the result. With a licensed cloud Editor, submit the enabled scene builder, compile and test actions in sequence against their new checkpoints. Read each job result before proceeding. The Mac fetches the finished changes when it reconnects. Changes in a linked worktree stay separate until merged. The phone does not stream the live Editor viewport.

- Foreground clients check for remote changes roughly every four seconds between completed requests. The connected desktop performs a full local scan about every 16 seconds and checks earlier when a remote revision changes. Transfers and retries add time. Backgrounded iOS catches up when reopened.
- File contents are checked by digest. A checkpoint includes its expected parent. If a response is lost, the client checks the committed version before retrying. A stale decision, conflicting edit or changed checkout can pause publication. Preserve both versions and reconcile the affected file before reconnecting.
- Shared roots include `Assets`, `Packages`, `ProjectSettings`, `Docs`, `Design`, `Art`, `_Staging` and `Tests`. Generated caches, hidden paths, credentials and local settings are excluded. Keep credentials outside the project. The phone opens files up to 16 MiB and edits existing Markdown and text notes in Docs or Design up to 256 KiB.

## What proves it works

| Test | Evidence to look for |
| --- | --- |
| Sign-in | Test connection verifies the event feed and intended checkpoint. |
| Two-way sync | Desktop confirms the fourth test checkpoint. Edit a second disposable note on both devices and verify conflicts preserve the drafts. |
| Hosted execution | A real job advances through processing and review. Verify the output digest, approve the displayed revision and check the file on desktop. |
| Local-first fallback | Run a supported operation with the local tool available, then with it absent in a test checkout. Check the backend and output bytes. A denied operation must stay denied. |
| Subscription and Editor | Verify the cloud login and submit a cloud-only edit with the Mac off. Review its diff, then collect the Editor compile result, Console and nonzero passing test counts. |
| Recovery | Background and reopen the signed phone, then disconnect and reconnect desktop. Confirm no duplicate jobs, missing files or overwritten changes. |

A simulator run, an isolated service test and a released client are different checks. Before shipping, repeat this list on the signed device, actual computer and deployed service.
