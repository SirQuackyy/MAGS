# Using MAGS across Mac, iPhone and cloud

## Sign in and select a project

1. Choose **Sign in** or **Create account** in MAGS on each device. Use the same account on every device that should share your work.
2. [Connect your own GitHub account](aws-accounts.md#connect-github). GitHub asks for authorization on its own page. Each new project gets its own private repository.
3. Select a project from the project picker or create one. On each Mac that should execute work, connect the corresponding local checkout. A folder with the same name is insufficient.
4. Tap the computer icon on iPhone. **Account computers** includes your other online Macs even if they are displaying different projects. **Connected** means this project has a live feed. **No local copy** means that computer cannot take the request. Connect the correct folder on that Mac or choose another computer. **Connecting** means the Mac has a local copy but has yet to report readiness.

## Run a workflow

Choose **Agent**, enter a brief and select the destination. A cloud task can run when your Mac is asleep. A desktop request requires a current session for that exact project and computer. The request keeps its ID across retries. If delivery is uncertain, check the receipt under **Devices** before submitting again.

When another project is running or in Auto mode, review its name and active workflows. You can run both projects, pause the listed work first, or cancel. If a pause is only partially acknowledged, review the other projects before trying again. MAGS leaves the new request unsent. Changing the displayed account project leaves running engines alone.

Each Mac has a user-level supervisor. In a packaged account build, install it once for the signed-in macOS user with `bash tools/macos/account-runner.sh install /Applications/MAGS.app`. Check it with `bash tools/macos/account-runner.sh status`. It supervises registered, account-bound folders and defers to their existing scheduler locks. A sleeping Mac or a signed-out macOS session cannot execute tasks. A login session can host several projects concurrently.

## Inspect progress on iPhone

Open **Workflows** and tap a desktop workflow. **Graph** shows dependencies and recorded results. **Timeline** orders the activity. **Output** includes agent messages and tool results, newest first. Select a task to filter the output, then choose **Show all output** to return to the full run. A workflow still in planning may have messages before its first graph. Older runs only show details that were recorded.

Open **Workflow details and actions** for saved reviews, retries and merge checks. **Review** separates pending decisions from history. **Tools** can filter by role and readiness. **Files** browses the project checkpoint and links to repository history.

```mermaid
flowchart LR
    I[iPhones] --> C[Cognito]
    M[Macs] --> C
    C --> A[Account API]
    A --> D[Device and project directory]
    A --> Q[Project requests and receipts]
    Q --> R[Chosen Mac runner]
    R --> P[Local project engine]
    P --> H[Activity and checkpoints]
    A --> S[SQS]
    S --> E[ECS Fargate jobs]
    E --> H
    H --> O[Encrypted S3 objects]
    H --> G[User GitHub repository]
    H --> I
```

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
| Block model | Choose an available mesh worker. Queue dimensions and review the FBX. | After approval choose Save verified FBX to Art. The desktop can import it into Unity. |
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

**Codex and Unity are separate runtime configurations.** Cloud Codex uses the OpenAI API key and model saved to your MAGS account. Desktop credentials never travel in a sync request. Unity operations require a licensed matching Editor in the cloud, and graphics-intensive operations need a compatible GPU. Image providers have separate billing and credentials. A catalog entry describes operator configuration. Only a completed run verifies a functioning runtime.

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
| Two-way sync | Confirm the same checkpoint digest on both devices. Edit a second disposable note on both devices and verify conflicts preserve the drafts. |
| Hosted execution | A real job advances through processing and review. Verify the output digest, approve the displayed revision and check the file on desktop. |
| Local-first fallback | Run a supported operation with the local tool available, then with it absent in a test checkout. Check the backend and output bytes. A denied operation must stay denied. |
| Provider and Editor | Verify the cloud login and submit a cloud-only edit with the Mac off. Review its diff, then collect the Editor compile result, Console and nonzero passing test counts. |
| Recovery | Background and reopen the signed phone, then disconnect and reconnect desktop. Confirm no duplicate jobs, missing files or overwritten changes. |

A simulator run, an isolated service test and a released client are different checks. Before shipping, repeat this list on the signed device, actual computer and deployed service.
