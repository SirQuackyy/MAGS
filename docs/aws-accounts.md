# MAGS accounts and project sync

Use **Settings → MAGS account** in the desktop app or the welcome screen in Companion. Choose **Create account**, verify your email and set up an authenticator in the app. Use the same account on each device. Select an existing project from the list or create a private project after connecting GitHub. Check the account and repository before binding an existing folder. The account connection does not need a pairing file.

[Open the account portal](https://5nwp0td4pi.execute-api.us-east-1.amazonaws.com/login) to review devices, revoke sessions, configure encrypted provider keys, connect GitHub, create a private project repository or view jobs. A desktop browser login is a separate session from the native desktop grant. The desktop app can resume its own session from the OS credential store. On iPhone the account page also provides direct provider key entry. A stale save requires reviewing the latest change before retrying.

## Approve a Mac from Companion 71.2

For a Mac that already has a local MAGS project binding and needs its first device session, start the signed phone login helper on the Mac. On your signed-in iPhone, tap the computer icon, then **Approve Mac sign-in**. The same button is on the project picker. Enter the Mac’s 12-character code. Check the name and the account, then tap **Approve sign-in** and confirm with Face ID, Touch ID or the iPhone passcode. Deny any request you did not start.

The code expires in 14 minutes. The Mac must finish the exchange within 90 seconds of approval. The phone keeps its login. The Mac receives a separate, revocable Cognito session bound to this Mac through the Secure Enclave. A code cannot authorize a different computer, switch the project to another account or replace an existing session. After an explicit sign-out, use the normal sign-in screen.

To build and run the helper from this checkout, on the enrolled Mac run the following with a registered local project path.

```sh
folder="$(mktemp -d)"
tools/macos/build-phone-login.sh "$folder/mags-phone-login"
"$folder/mags-phone-login" "/absolute/path/to/project"
"/Applications/MAGS.app/Contents/MacOS/gamedev-studio" --mags-preflight "/absolute/path/to/project"
```

Once preflight succeeds, use **Settings → Updates → Continue in background** in the old desktop window. Leave it open while active tasks finish. The new process waits for the scheduler lock before picking up work.

## Connect GitHub

Make sure you choose the intended GitHub identity. The first link stays bound to your MAGS account even after you disconnect. After signing in to MAGS, choose **Sign in to GitHub** in the account portal. Use your own personal GitHub account and grant MAGS Studio Workspaces access to your project repositories. If GitHub asks you to install the app, select your personal account. Return to MAGS and choose **Check connection**. Your GitHub user ID is bound to one MAGS account. You can reconnect the same user after disconnecting.

The Multi-Agent-Game-Studio organization owns the sign-in app. Each project creates a private repository under your GitHub username. MAGS needs repository administration to create it and contents access to read and save files. Review GitHub’s installation scope carefully. You can manage access in GitHub Settings under Applications. Removing access prevents subsequent repository operations and new jobs. Job inputs, results and sync records stay in your MAGS account on AWS.

## Choose your models

Under **Models for new jobs**, save one OpenAI API model for cloud jobs and one Codex model for local jobs. Desktop accepts exact model IDs. Companion and the portal offer suggestions and a custom ID field. Choose a model supported by the credentials you use in that mode. The cloud starting value is `gpt-5.4-mini`. Use `default` locally to let the signed-in Codex CLI choose its default. The local setting runs Codex on the desktop and can still call OpenAI.

Changes apply to new jobs across this account’s projects. Save each field separately. If another device saves first, refresh and review its value before trying again. The job review shows the saved model. Existing jobs keep their submitted choices. Model access and pricing depend on your provider account. An unavailable model fails without switching providers.

## MAGS 0.5.0 · build 70

See [Computers and workflows](cloud-sync.md) to choose a Mac, work across projects and inspect live output.

Open a project to enter the original Companion workspace. Use **Account, models and keys** for account settings. GitHub authorization uses GitHub’s own page. Each desktop publishes on a separate feed. Select the intended desktop when responding to a prompt. A disconnected desktop must reconnect before accepting a live decision.

The original workflows, review, file and tool views use account-scoped requests. A listed tool can require an attached desktop, a Unity Editor, a specific provider or a cloud runtime. Check availability before submitting. A stale save requires reloading the current revision. If another device changed the project while a cloud job ran, review the retained result before merging it.

Save a personal **OpenAI** API key in account settings to enable cloud Codex, Generate image and Generate material. The API bills that account’s key. The Studio worker uses the saved cloud model. Image generation uses GPT Image 1.5 for PNG output and transparency. Image generation is available for Art & UI, 3D Modeling and Ideation. Material generation is available for Art & UI and 3D Modeling.

Cloud Codex can inspect project files, run selected project checks and propose text edits. A feature plan requires approval before execution. Review the staged changes and apply or discard them. A direct task can change project text files. Open Unity-specific operations from the tool shelf. The cloud worker cannot launch an arbitrary project shell. Changing or removing a key invalidates waiting jobs that were authorized with its prior revision.
 Use local Codex on the signed-in desktop for a local session. Hosted ChatGPT subscription execution remains disabled. No provider mode silently falls back to a shared credential.

Installing the iPhone version replaces the existing Companion. A project migration hold keeps the desktop scheduler and syncing paused until the cutover. Historical runs and receipts are read-only and never launch workers.

## Account sessions on Mac

Sign in from the Mac app. The desktop and its background workers share a rotating Cognito session on that Mac. An app update replaces the program and leaves this session in the signed-in macOS user's Application Support folder. No password, recovery code or MFA seed is saved by this feature.

The app uses a Secure Enclave key, P-256 key agreement, HKDF-SHA256 and AES-GCM. The private key stays bound to this Mac. The file includes the opaque device-key representation, an ephemeral public key and authenticated ciphertext. The directory is private to the OS user. This protects offline copies. A compromised logged-in user session remains a security risk. Keep FileVault on. The file is excluded from game repositories and project synchronization.

On first use, MAGS can import a legacy grant only when macOS already permits a silent read. If macOS denies that read, sign in once in MAGS. Normal operation after enrollment does not read or write Keychain items for this session. No credential is stored in cleartext when the Secure Enclave is unavailable. A different Mac, a revoked or expired session or a damaged file requires another sign-in.

Sign-out replaces the encrypted session with a signed-out marker. This prevents an old Keychain login from being silently restored. API keys and subscriptions are managed separately. To exercise encryption, rotation, file protection and recovery across two executable builds on supported hardware, run `tools/macos/test-device-session.sh`.
