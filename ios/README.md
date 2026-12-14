# MAGS for iPhone and iPad

The Level builder works offline without a service profile. It uses Studio’s Rust generators for rooms, caves, dungeons and 3D grayboxes. Export a validated layout as JSON or add it to a connected workspace. Studio can build the exported layout with its Unity level tools.

Install the repository Rust toolchain and run `rustup target add aarch64-apple-ios aarch64-apple-ios-sim x86_64-apple-ios` in this directory. Open `MAGSCompanion.xcodeproj` in Xcode and select the MAGSCompanion scheme. The minimum OS is iOS 17. The project is checked in. To regenerate the project after moving files, use `xcodegen generate` from this directory. A physical device requires Apple signing and provisioning for the bundle ID.

The two mobile release downloads serve different purposes. `MAGS-iPhone-Simulator.zip` contains an app for Xcode Simulator on a Mac. Unzip it, boot an iPhone simulator and drag the app onto its window. `MAGS-iOS-Source.zip` includes the Xcode project and shared Rust code. Build it with an Apple development team for a device. Verify downloads with `shasum -a 256 -c MAGS-iOS-SHA256SUMS` in a folder containing both ZIP files.

## Connect to a trusted service

1. Register the exact callback `mags-companion://auth/callback` for a dedicated mobile Cognito public client. Enable its client ID on the service alongside the desktop client. Keep the desktop callback. Enable authorization code flow with PKCE and the scopes `openid` and `mags/sync`. Confirm the service grants your account access to the project.
2. Import the operator-provided JSON profile in Files. It contains an HTTPS Worker origin in `api`, Cognito hosted login origin in `origin`, a mobile `clientId` (or `mobileClientId` in a shared desktop profile), a 40-character lowercase Git SHA in `commit`, optional service `project` and optional `mesh` flag. The default service project is staging. Never include a password, private key or token.
3. Check the displayed addresses and enter the exact pairing name used on your desktop. Sign in through the system browser. The first desktop checkpoint must be published before its files appear.

## What sync covers

The Studio tab reads jobs for the service project. Create layout previews with optional dressing and, where provisioned, block meshes. Review verified artifacts and approve a final review or request cancellation. Each hosted job can incur project charges. After approval, select Level layout and choose Add layout to project to publish a checkpoint. The Files tab reads the selected workspace and verifies its file chunks. View and share files up to 16 MiB. Edit existing Markdown and text notes under Docs and Design up to 256 KiB. Save uses the exact checkpoint you opened. If another device advances the checkpoint, copy your draft before reopening the file.

Refresh runs in the foreground, on return and on pull to refresh. The protected local journal stores job history and pending commands across restarts. Failed deliveries reuse the same identifier. Signing out removes the local Keychain credential. Queued commands remain scoped to the same account and project. iOS suspension can delay refresh. The service must be online to load file content, publish a note or run commands.

The companion does not run a local Unity Editor or Blender. The desktop and service determine which actions can be run remotely. The CI archive targets the iOS Simulator. It is unsigned for distribution and cannot be installed on an iPhone.

## Run the contract checks

```sh
swiftc MAGS/Project.swift MAGS/Transport.swift Tests/Contract.swift -o /tmp/mags-contract
/tmp/mags-contract
```

The checks use an injected HTTP transport. They cover a dropped acknowledgement, a journal restart, invalid event order, stale reviews, digest mismatches and a competing workspace edit. The iPhone workflow also builds for a generic device and verifies a generated level in the running iPhone Simulator app. These checks do not provision an identity provider or exercise a production account.
