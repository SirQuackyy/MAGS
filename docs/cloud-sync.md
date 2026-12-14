# Using MAGS across desktop, iPhone and cloud

This guide covers the cloud project branch. It requires the matching desktop adapter, a provisioned service and a signed iPhone build. Downloaded v0.4.0 build 5 has different controls. A simulator archive only runs on a Mac.

## Connect once

1. Install the matching desktop release. In the extracted service adapter folder, run `bash MAGS.command install` on Apple Silicon or Linux x64, or `MAGS.cmd install` on Windows x64. Leave the folder in place and restart Studio.
2. In **Setup → Project sync**, open your project, select **Import profile** and choose the trusted service JSON. The same panel is in Settings. Start with a disposable copy when testing.
3. Enter a unique pairing name such as `harbor-demo`. Choose **Test connection** and sign in through the browser. The test reads your event feed and checks the workspace, without sending your files. An empty workspace is expected for the first upload.
4. Choose **Pair local first** to start from a folder on the computer. Choose **Pair cloud project** to connect a matching checkout to an existing checkpoint. Both modes exchange project files, including local additions. Use a separate checkout for an unrelated game. After a restart, choose **Reconnect**. Disconnect before switching modes.
5. Select **Export iPhone profile** and save outside your project. Transfer the JSON privately to Files on the phone. This file contains the service addresses, mobile app ID, pairing name, project and enabled options. Keep passwords and tokens out of it.
6. On the iPhone welcome screen, import that JSON. Check the addresses and pairing name, then choose **Sign in and verify workspace**. Use the same service account. The first desktop checkpoint must exist. To change workspaces later, sign out in **Sync** and import the other profile.
7. Choose **Test iPhone** on desktop. In **Sync → Test both directions** on the phone, enter the 16 characters and tap **Verify with desktop**. Keep both apps open. The desktop should confirm both replies at test checkpoint 4. This uses a separate test workspace and leaves the game alone. It creates small test objects on the service.

A missing mobile client means the service operator still needs to register the mobile callback and enable the phone client. A desktop sign-in alone cannot do that. The [companion setup guide](../ios/README.md) lists the required profile fields.

## Where each part runs

```mermaid
flowchart TD
    I["iPhone · Studio, Tools, Files, Sync"] --> G["Cloud service · check account and project"]
    D["Desktop · project folder and adapter"] <--> G
    D --> L["Local tools, Codex and Unity Editor"]
    L --> D
    G --> J["Job history and review decisions"]
    G <--> F["Versioned project files and outputs"]
    J --> R["Enabled preview or modeling worker"]
    R --> F
    R --> J
    G --> A["Built-in sprite and C# templates"]
    A --> I
    J --> I
    F --> I
```

The **service project** owns a job feed. The **pairing name** selects one workspace within that project. Two workspaces in the same service project can see the same jobs. A pairing name does not restrict access. Verify the destination before adding an output.

The **adapter** is a small program installed alongside Studio. It signs in, checks the project identity and branch, syncs allowed files and routes supported tool calls. The **worker** performs a bounded operation. The **checkpoint** records which file versions belong together. A job approval and a file checkpoint are separate actions.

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

The route setting covers the adapter's tool calls. Desktop UI actions, ordinary file editing and the signed-in Codex process still run on desktop. Mobile sends generation requests through the cloud. It can display cached results, hold drafts and play verified layouts on the phone. An unsupported cloud tool stops. A failed or denied paid action needs review before retrying.

| Work | Phone or hosted path | What reaches the project |
| --- | --- | --- |
| Level layout and dressing | Studio → New preview. BSP is the default. Extra layouts and dressing depend on the runner. | Approve the verified result, select Level layout and choose Add layout to project. The JSON goes into `Assets/_Project/Levels`. Dressing stays a separate job result. |
| Block model | Enable the mesh worker and profile option. Queue dimensions and review the FBX. | After approval choose Save verified FBX to Art. The desktop can import it into Unity. |
| Pixel art | Tools → Pixel gem. Choose a hue and generate a 32 × 32 PNG. | Preview and save to `Art`. Desktop adapter tool `mags_gem_sprite` uses the same generator. |
| C# template | Tools → Unity spin component. Choose degrees per second. | Save a readable draft under `Docs`. On desktop review it, then create `MagsSpin.cs` under Assets to compile it. |
| New code, Codex work, broader models or art, Editor actions | Tools → Request desktop work. Select a category and send the brief. | A document arrives in `Docs/Requests`. Open Project sync → Review in New request. Inspect it before submitting. The brief never starts execution on its own. |

Codex uses the account signed in under desktop **Setup → Codex account**. Sign in with ChatGPT there and check the model list. The sync service has its own login. It does not receive the Codex session. Provider credits, licenses, cloud budget and account permissions apply independently. A synced brief alone does not show that Codex ran or a Unity test passed.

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

**Example.** Start a level on the phone, review the result and save its layout. The desktop receives the JSON. Use the local Editor to build a scene, check the Console, run EditMode and PlayMode tests, then review and merge the changes. Publish a short test report in `Docs` if you want to read it from the phone. Changes in a linked worktree stay separate until merged. The phone does not stream the live Editor viewport.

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
| Subscription and Editor | Check the actual desktop login, review a generated diff, then collect the Editor compile result, Console and nonzero passing test counts. |
| Recovery | Background and reopen the signed phone, then disconnect and reconnect desktop. Confirm no duplicate jobs, missing files or overwritten changes. |

A simulator run, an isolated service test and a released client are different checks. Before shipping, repeat this list on the signed device, actual computer and deployed service.
