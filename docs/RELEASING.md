# Releasing MAGS

Releases are built by [`.github/workflows/release.yml`](../.github/workflows/release.yml)
when a `v*` tag is pushed. It builds and tests on Windows, macOS and Linux, signs when the
signing secrets exist, writes `SHA256SUMS` and publishes a GitHub release with:

| Asset | Contents |
|---|---|
| `gamedev-studio-windows-x64.zip` | `gamedev-studio.exe`, `gamedev-studio-mcp.exe`, `README.md`, `SETUP.md` |
| `gamedev-studio-macos-arm64.zip` | `MAGS.app` (both binaries inside `Contents/MacOS`) |
| `gamedev-studio-linux-x64.tar.gz` | `gamedev-studio-linux-x64/`: both binaries, `gamedev-studio.desktop`, `install.sh`, docs |
| `SHA256SUMS` | `sha256sum` lines for the three archives |

The in-app updater (Settings → Updates) depends on exactly these names: it reads
`GET /repos/<owner>/<repo>/releases/latest` (the newest **non-prerelease, non-draft** release),
downloads the archive for its platform and refuses it unless it matches `SHA256SUMS`. Don't
rename the assets and don't publish a release without `SHA256SUMS`.

## Optional Windows and Linux Companion adapter

The release packages the local editor if neither the adapter URL nor its digest is configured for the platform. Provide both values to include a verified adapter. Partial or invalid configuration fails the release build.

## Stable v0.4.0

Verify all three platform jobs, the managed Editor matrix, the licensed Editor workflow and staging before promoting the build. Use `Release MAGS v0.4.0` as the exact merge title. Never publish staging credentials, account identifiers or private service configuration. Verify the companion against the published MCP binary digests before enabling it for an upgrade.

## Release during a merge

To publish a stable version in one step, update the workspace version, lockfile and changelog in the PR. Wait for the platform checks. Set the merge commit title on `main` to exactly `Release MAGS vX.Y.Z` with the new numeric version. The release workflow checks the title and version, rejects existing tags and builds the exact merge commit on every platform. Only the publish job creates the matching tag and release, after all three builds pass. Use the tag procedure below for prereleases or ordinary merges.

## Cut a release

1. Bump the version in the root `Cargo.toml` (`[workspace.package] version = "0.2.0"`) and
   merge that to `main`. The workflow fails if the tag and this version differ — otherwise the
   new build would report the old version and the updater would keep offering it.
2. Tag the merge commit and push the tag:

   ```sh
   git checkout main && git pull
   git tag v0.2.0
   git push origin v0.2.0
   ```

3. Watch **Actions → release**. Each platform job writes its signing status to the run
   summary; the release body lists it too.

* **Prereleases:** a tag with a hyphen (`v0.3.0-rc.1`, version `0.3.0-rc.1` in `Cargo.toml`)
  is published as a *prerelease*; the updater's stable channel ignores it.
* **Re-run / build an existing tag:** Actions → release → *Run workflow*, enter the tag. An
  existing release for that tag gets the assets uploaded again.
* The everyday `windows.yml` / `macos.yml` / `linux.yml` workflows still build CI artifacts for
  pushes and pull requests; they no longer touch releases.

## Signing secrets

Add them under **GitHub → repository → Settings → Secrets and variables → Actions → New
repository secret** (or `gh secret set NAME < file`). They are passed only to the signing
steps (never to build or test steps) and never printed. Each platform signs only when *all*
of its secrets are present; otherwise it falls back to today's behavior and says so in the
job summary.

| Secret | What to put in it |
|---|---|
| `MACOS_CERT_P12_BASE64` | Your **Developer ID Application** certificate *with its private key*, exported as `.p12`, base64-encoded: `base64 -i DeveloperID.p12 \| pbcopy` |
| `MACOS_CERT_PASSWORD` | The password you chose when exporting that `.p12` |
| `APPLE_ID` | The Apple Account e-mail of the developer team member that notarizes |
| `APPLE_TEAM_ID` | The 10-character Team ID (developer.apple.com → Account → Membership details) |
| `APPLE_APP_PASSWORD` | An **app-specific password** for that Apple Account (account.apple.com → Sign-In and Security → App-Specific Passwords) — not your account password |
| `WINDOWS_CERT_PFX_BASE64` | A code-signing certificate with private key as `.pfx`, base64-encoded: `[Convert]::ToBase64String([IO.File]::ReadAllBytes("cert.pfx")) \| Set-Clipboard` |
| `WINDOWS_CERT_PASSWORD` | The `.pfx` password |

### macOS: getting the Developer ID certificate

1. Join the **Apple Developer Program** (individual or organization).
2. On the Mac: Keychain Access → Certificate Assistant → *Request a Certificate From a
   Certificate Authority* → save the CSR to disk.
3. developer.apple.com → Certificates → **+** → *Developer ID Application* → upload the CSR →
   download the certificate and double-click it (it lands in the login keychain next to its key).
4. Keychain Access → *My Certificates* → right-click **Developer ID Application: …** →
   *Export* → `.p12` with a password → base64 it into `MACOS_CERT_P12_BASE64`.

What the workflow does with it (`tools/macos/sign.sh`, `tools/macos/notarize.sh`): import the
`.p12` into a temporary keychain, `codesign --force --options runtime --timestamp` the
`gamedev-studio-mcp` and `gamedev-studio` binaries and then the `.app`, submit the zipped app
with `xcrun notarytool submit --wait`, fail unless Apple answers *Accepted* (the notary log is
printed otherwise), `xcrun stapler staple` the ticket into the app, check it with
`spctl --assess`, and delete the keychain. Signed without the three `APPLE_*` secrets, the app
is Developer ID-signed but not notarized, which Gatekeeper still blocks when downloaded.

### Windows: the certificate

`signtool sign /fd SHA256 /tr http://timestamp.digicert.com /td SHA256` is run on both
`.exe` files with the `.pfx`, followed by `signtool verify /pa`.

> **Before you buy:** since June 2023, publicly trusted code-signing certificates (OV and EV)
> must keep their private key on a hardware token or cloud HSM, so CAs no longer hand out
> exportable `.pfx` files for new certificates. The `.pfx` path in this workflow works for an
> existing exportable certificate (or an internal/self-signed one, which SmartScreen does not
> trust). For a new public certificate the usual CI-friendly choices are **Azure Trusted
> Signing** or a CA's cloud-signing service (e.g. DigiCert KeyLocker, SSL.com eSigner); each
> needs its own signing step instead of the `.pfx` import — the rest of the release workflow
> stays the same.

Signed or not, SmartScreen reputation builds up over downloads; an unsigned build shows
*Windows protected your PC* → **More info** → **Run anyway**.

## Costs

| Item | Cost (check current prices) |
|---|---|
| Apple Developer Program (Developer ID signing + notarization) | **US$99 / year** |
| Windows code-signing certificate (OV / EV, from a CA) | roughly US$200–700 / year depending on CA and type; hardware token or cloud signing required |
| Azure Trusted Signing (alternative to a CA certificate) | from about US$10 / month; eligibility depends on country / organization verification |
| GitHub Actions | free for public repositories; macOS minutes count 10× on private ones |

Without any of these, releases still work: Windows is unsigned, macOS is ad-hoc signed and
not notarized (right-click → Open the first time, or `xattr -dr com.apple.quarantine`), Linux
is a plain tarball — and every archive is covered by `SHA256SUMS`.

## Verify a release by hand

```sh
sha256sum -c SHA256SUMS --ignore-missing                       # Linux / macOS (shasum -a 256 -c on older macOS)
codesign -dv --verbose=2 "MAGS.app"            # macOS: Authority=Developer ID Application …
spctl --assess --type execute -vv "MAGS.app"   # macOS: accepted, source=Notarized Developer ID
```

```powershell
Get-FileHash gamedev-studio-windows-x64.zip -Algorithm SHA256  # compare with SHA256SUMS
Get-AuthenticodeSignature .\gamedev-studio.exe                 # Status: Valid when signed
```
