# MAGS for iPhone and iPad

## Companion 1.0 · build 137

Use this checkout to build Companion in Xcode. Source, shared level generators and
the host tool inventory are bundled in the repository. Installing on an iPhone or
iPad requires Apple signing and provisioning. The 1.0 release includes the Companion
source.

Offline graybox and route playtesting can run on the device. The project's hosted
AWS deployment is being retired. Account sign-in, synced files, remote tool jobs
and desktop merge review require a compatible running service. For a self-managed
deployment, see the [account setup](../docs/aws-accounts.md) and the [sync protocol
and workspace guide](../docs/cloud-sync.md). Sign in separately on each device and
open **Computers** to check the availability of connected desktops.

## Historical release notes

## Companion 48 on engine-redesign

This development build includes build 47 and its narration correction, along with the shared review and tool changes. It keeps the same application identifier. No signing or distribution is implied.

Open **Review → iPhone → Review merge** for proposals from a paired desktop. Use **Review changed files** for the diff, **Checks and revisions** for the checked commits and **QA summaries** for the review record. Read the changed files and select **Approve and merge…** to confirm the Mac and target. This creates a local merge on the paired Mac. It does not push. **Review → Waiting** lists blocked checks and work waiting for the desktop. Reopen a changed offer and check **Recent requests** after an uncertain response.

Use **Tools → Studio panels** to find the desktop workflow, browse related files at the current checkpoint, open an offered tool for a specific role, or draft a plan. Drafting does not submit work. Verify the worker, attachments, scope and cost in the composer. The shared map lists 66 destinations and 191 tool IDs. A mapping by itself cannot grant tool access. See the [coverage and verification matrix](../docs/editor/phone-parity.md).

The Xcode project needs the shared level generators and panel map outside this directory. From a committed checkout use `bash ios/export-source.sh /path/to/new-package.zip` to export those inputs with the iOS sources at HEAD. Extract the entire package before opening the project. This local exporter does not run a build, sign or publish anything.

## Mobile editor in build 39

Install over your existing MAGS app. Leave it installed to keep local drafts and pairing. Check the workspace name at the top before submitting work. Tap the name to switch workspaces, the branch to open Git, the cloud for sync and account settings, or the bell for notifications.

### Start work in Agent

1. Choose **Plan** for a blueprint that you can review before implementation. Select **Task** for a direct cloud instruction that may change files or spend provider credits immediately.
2. Choose **Cloud** or a ready Mac. A Mac request starts a workflow on that computer through the MAGS service. That Mac must be online in the same workspace. Cloud jobs can continue with the Mac off.
3. Use **+** to reference a synced file. You can also select it in **Files** and tap **Ask Codex**. The worker gets the project path at the reviewed checkpoint. For new uploads, use the file or media fields in **Tools**.
4. Tap the arrow. Review the prompt, workspace, revision and destination before confirming. If delivery to a Mac is uncertain, check the Mac’s recent requests before resending.
5. Open **Blueprint** for plans, **Activity** for running agents, or **Changes** for staged work. Tap a task in a graph to inspect it.

### Review and follow up

- **Workflows** filters active, review, failed and finished runs. Open a run to see available recovery actions. **Backlog** lists shared work and priorities.
- **Review** groups decisions you can make on this iPhone, pending responses, actions that require a Mac and recent decisions. **Review next** opens a request for inspection. Approving a plan can start real work. Merging staged changes is a separate decision.
- **Tools** searches the service directory by tool or discipline. Use **Ready to run only** to hide tools with missing prerequisites. Open **Jobs & artifacts** for results and previews.
- **Files** searches the synced checkpoint and offers grid and list views. Use **Changes**, **History**, **Pull requests** or **Git** for repository work. Confirm each conflict choice against the current revision. A Git branch you are browsing may differ from the workspace checkpoint.

Available actions depend on the server, workspace permissions, reviewer eligibility, provider setup and connected devices. A green sync indicator and a connected Mac are separate signals. If the Mac is missing, check that its desktop app has the same workspace open and is offering remote control.

### Local checks

Run the Agent request and repository editor checks from the iOS directory.

```sh
swiftc MAGS/Project.swift MAGS/AgentRequest.swift Tests/AgentContract.swift -o /tmp/mags-agent-request-check
/tmp/mags-agent-request-check
node --test Tests/RepositoryEditor.test.mjs Tests/ToolRouting.test.mjs
```

## Building locally

Install the repository Rust toolchain and run `rustup target add aarch64-apple-ios aarch64-apple-ios-sim x86_64-apple-ios` in this directory. Open `MAGSCompanion.xcodeproj` in Xcode and select the MAGSCompanion scheme. The minimum OS is iOS 17. The project is checked in. To regenerate the project after moving files, use `xcodegen generate` from this directory. A physical device requires Apple signing and provisioning for the bundle ID.

For v0.4.0 build 5 use [Xcode source](https://github.com/SirQuackyy/MAGS/releases/download/v0.4.0/MAGS-iOS-Source-b5.zip), [Simulator](https://github.com/SirQuackyy/MAGS/releases/download/v0.4.0/MAGS-iPhone-Simulator-b5.zip) and [checksums](https://github.com/SirQuackyy/MAGS/releases/download/v0.4.0/MAGS-iOS-SHA256SUMS-b5). The original unnumbered files are build 1. `MAGS-iPhone-Simulator-b5.zip` contains an app for Xcode Simulator on a Mac. Unzip it, boot an iPhone simulator and drag the app onto its window. `MAGS-iOS-Source-b5.zip` includes the Xcode project and shared Rust code. Build it with an Apple development team for a device. Verify downloads with `shasum -a 256 -c MAGS-iOS-SHA256SUMS-b5` in a folder containing both ZIP files.

## Review results offline

In Studio, open a job and choose a verified output. Tap **Save for offline review**. Up to eight distinct outputs per account and service project stay in protected local storage, including after sign-out. Use **Done** to find completed jobs. Reopening a saved output checks its SHA-256 before display, even offline. A changed output needs its own download. Only the latest verified result can be approved. Pending decisions sync when the service is reachable and may conflict with a newer desktop revision. Remove a copy from the job or clear the project's copies in Sync. This leaves the server and pending decisions untouched.

Graybox generation in build 5 tries up to 32 deterministic arrangements. It keeps the first valid result, preserving every layout that previously succeeded. For example, a 68 × 40 graybox with seed `1704009461` and 120% enemies now finds a 116-step route. The original desktop v0.4.0 binaries have a lower default limit. To use this layout there, export the JSON or publish the checkpoint from the companion.

## Playtest a level

Open a verified layout in Files or a completed preview and tap **Playtest route**. Swipe or hold the arrows to move. Zoom out for the full map. Hint draws a shortest route from your position. Walk follows it until you pause or reach the goal. A green disc marks your position. The yellow square is the goal. Cyan pickups and pink or orange risk markers count once per tile. Ramps have two traversable ends. The preview verifies its route against the layout before enabling movement. It tests traversal and marker placement. Unity game logic runs on the desktop.

You can also play verified layouts from Files or a preview's Level layout artifact. The route check runs locally. No hosted job is needed to play a layout.

## Connect to a trusted service

1. Register the exact callback `mags-companion://auth/callback` for a dedicated mobile Cognito public client. Enable its client ID on the service alongside the desktop client. Keep the desktop callback. Enable authorization code flow with PKCE and the scopes `openid` and `mags/sync`. Confirm the service grants your account access to the project.
2. Import the operator-provided JSON profile in Files. It contains an HTTPS Worker origin in `api`, Cognito hosted login origin in `origin`, a mobile `clientId` (or `mobileClientId` in a shared desktop profile), a 40-character lowercase Git SHA in `commit`, optional service `project` and optional `mesh` and `extraLayouts` flags. The default service project is staging. Never include a password, private key or token.
3. Check the displayed addresses and pairing name. A profile exported from desktop supplies the name. Select an existing checkpoint or choose **Create a new cloud workspace** to start without a computer. The app verifies cloud access before it saves the pairing.
   After sign-in, choose **Studio → Switch workspace** to open another workspace on the same service. Enter the exact name or choose a recent workspace.
4. In Sync, choose **Test connection** for a read-only check. To test writes in a separate workspace, choose **Test iPhone** on desktop and enter the temporary code under **Test both directions** on the phone. Check desktop for the final receipt.

## Cloud tasks

Choose **Tools → Refresh available tools** to see the operations enabled for your service account. Select Codex for a prompt or a native action for JSON arguments. The job is bound to your current checkpoint. Wait for a server acknowledgement in Studio before closing the app. A project job runs on the cloud worker and publishes verified changes without connecting to a desktop. Sign-in, Unity licensing, graphics and provider accounts are provisioned separately on that worker.

## Reading a Mac workflow

Open **Workflows → All** and select the workflow under the paired Mac. The task count and the merge result are tracked separately. **Tasks complete** means every assignment finished. **Merge blocked** means the Mac has a check to resolve. **Ready to merge** means integration checks passed. **Merged** includes the recorded project commit. A disconnected Mac can leave the last synced result on screen. Check the update time and reconnect the Mac in **Settings → Project sync** for new changes.

Use **Live workflows and agent output** to see the latest published tasks and messages. A live update can arrive before the matching project files. On older builds, the completed workflow title also carries the merge result. A blocked merge can be checked again on the Mac without retrying completed tasks.

## What sync covers

The Studio tab reads jobs for the service project. Hosted previews default to BSP rooms. A service profile with `extraLayouts` enabled also offers caves, WFC dungeons and 3D grayboxes. Sync pauses previously queued unsupported previews and continues delivering eligible requests. You can discard a paused item or sign out and import an updated profile. Each side can be 24–128 cells, or 24–64 for WFC. Switching to WFC clamps larger dimensions to 64. Furniture is optional. Block mesh previews require a provisioned service. Review the destination project and settings before choosing **Queue preview**. Review verified artifacts and approve a final review or request cancellation. Each hosted job can incur project charges. After approval, select Level layout and choose Add layout to project to publish a checkpoint. The Files tab reads the selected workspace and verifies its file chunks. View and share files up to 16 MiB. Edit existing Markdown and text notes under Docs and Design up to 256 KiB.

## Work on a note offline in build 6

Open the note once while connected. Choose **Keep draft on device** to save it privately in Files under **On this device**. You can reopen and edit up to eight saved notes per workspace without a connection. Save before leaving the editor. Local drafts stay on the device after sign-out and reappear with the same account, service project and pairing name.

**Save and sync** saves the text on the device first and queues it for delivery. The app retries while open and upon return. If a reply is lost, the app verifies the saved bytes before removing the draft. Changes to unrelated files are preserved. A different version of the same note or a deletion stops that note from being published. Other notes can still sync.

For **Review changes**, choose **Pause sync and keep draft**, reopen the draft and select **Compare workspace copy**. Merge the text you want into your draft, choose **Use reviewed version as base**, then **Save and sync**. Another change during publication stops the write. If the file was deleted, share the text or keep a local copy. Discarding a draft leaves any changes that already reached the service in place.

Refresh runs in the foreground, on return and on pull to refresh. The app checks the latest checkpoint pointer and reuses the verified manifest when unchanged. A decision the server explicitly rejects as stale stays in Sync for review, even after restart; other jobs can still sync. Remove that request before deciding on the latest result. An unclassified conflict still pauses command delivery while files and job events refresh. If a network interruption hides a successful file save, the app checks the exact revision and digest before reporting success. The protected local journal stores job history and pending commands across restarts. Failed deliveries reuse the same identifier. Signing out removes the local Keychain credential. Queued commands remain scoped to the same account and project. iOS suspension can delay refresh. The service must be online to load file content, publish a note or run commands.

The companion does not run a local Unity Editor or Blender. The desktop and service determine which actions can be run remotely. The CI archive targets the iOS Simulator. It is unsigned for distribution and cannot be installed on an iPhone.

## Run the contract checks

```sh
swiftc MAGS/Project.swift MAGS/Transport.swift Tests/Contract.swift -o /tmp/mags-contract
/tmp/mags-contract
swiftc -D COMPANION_TEST -D ACTIVITY_REDUCER_TEST MAGS/Project.swift MAGS/Transport.swift MAGS/AgentRequest.swift MAGS/DeliveryLedger.swift MAGS/LiveWorkflows.swift MAGS/Studio.swift Tests/Sync.swift -o /tmp/mags-sync
/tmp/mags-sync
```

The checks use an injected HTTP transport. They cover a dropped acknowledgement, a journal restart, invalid event order, stale reviews, digest mismatches and a competing workspace edit. The iPhone workflow also builds for a generic device and verifies a generated level in the running iPhone Simulator app. These checks do not provision an identity provider or exercise a production account.
