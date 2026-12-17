# Qualifying native MAGS packages

Use `native_evidence.py` from the protected client checkout on a clean native
runner. It takes an existing package and produces a local result. It cannot
sign an archive, install a service, deploy software or publish a release.
Use Python 3.11 or newer. Run the unit tests from the client root.

```sh
python3 -B -m unittest discover -s tools/ci -p test_native_evidence.py
```

## Development inventory

The manual preflight workflow checks source and component pins and builds
development packages. Keep these distinct from trusted release packages.
An inventory result never grants release eligibility. It does not require a
signing identity or run untrusted binaries. Use a new diagnostic file.

```sh
python3 tools/ci/native_evidence.py preflight --role iOS --build "$BUILD" \
  --package "$IPA" --output native/iOS/iOS.preflight.json
```

For desktop archives add `--companion-digest "$MAGS_COMPANION_DIGEST"`.
The pin comes from the approved component manifest. Windows and Linux must
also compile the pin into the host. Mac packages made before the portable
manifest can omit that flag. Their runtime, account module closure, app
identity and build still have to match.

The Mac ZIP must contain `MAGS.app`. A device IPA must contain
`Payload/MAGSCompanion.app`. The Windows ZIP is flat or uses the single
directory `gamedev-studio-windows-x64`. The Linux tarball uses
`gamedev-studio-linux-x64`. On portable platforms generate the inventory
stamp after staging the adapter and finishing native executable signing,
before creating the archive. Keep the build number tied to the reviewed
source and original build run.

```sh
python3 tools/ci/native_evidence.py stamp --role Linux --build "$BUILD" \
  --root "$PACKAGE_ROOT" --companion-digest "$MAGS_COMPANION_DIGEST"
```

The default stamp records a development build. Only a protected release
builder uses `stamp --production` on fresh release outputs. It binds the
host hash and manifest hash to the build number. Never restamp a development
archive. The signed archive, original workflow provenance and source/build
checks remain required.

## Private release verification

Supply the final, immutable package as built and signed for distribution.
Keep its exact bytes with the provenance and `artifact.json` under
`native/<role>/`. Keep independently verified reports under `native-checks/`.
The paths must be fresh. No step in the development workflow creates a
`<role>.check.json` file.

Every release needs a detached RSA or ECDSA SHA-256 signature over the
complete original archive, verifiable with `openssl dgst -sha256 -verify`.
Obtain the SHA-256 of the public PEM file, team ID, publisher certificate
fingerprint and component pins from protected policy independent of the
archive and untrusted build input. A pin computed from a key accompanying an
untrusted package establishes no signer identity. Never supply a private key.

```sh
python3 tools/ci/native_evidence.py verify --role Linux --build "$BUILD" \
  --package "$FINAL_TARBALL" --companion-digest "$MAGS_COMPANION_DIGEST" \
  --release-key "$APPROVED_PUBLIC_PEM" --release-key-sha256 "$RELEASE_KEY_PIN" \
  --release-signature "$ARCHIVE_SIGNATURE" --output native-checks/Linux.check.json
```

Change the role, package, result filename and platform options together.

| Role | Additional checks |
| --- | --- |
| Linux | A pinned release signature over the tarball, a release stamp, x64 ELF and the exact compiled adapter pin. |
| Windows | Add `--publisher-sha256` for the reviewed leaf certificate, lower-case SHA-256. PowerShell 7 must validate Authenticode for the host, MCP executable and Node. Both MAGS executables must match the publisher. |
| macOS | Add `--team` for the approved Apple team. Require a Developer ID Application signature, hardened runtime, no debugger entitlement and a valid stapled ticket. The final Mac signature can change the original Node bytes. A staged manifest pin still verifies the exact script closure and licence. |
| iOS | Use a Mac with Xcode and `--team`. Require an Apple Distribution signature, the expected application identifier, no debugger entitlement, and no development, ad hoc or enterprise provisioning profile. Omit the desktop adapter pin and supply the physical test evidence below. |

For desktops the verifier extracts the original package into a disposable
directory and executes its native host and bridge with an isolated, empty
profile. The host must preserve the incumbent writer and all task attempts.
The bridge must accept a matching synthetic binding, refuse a different
account and a held project, and reject invalid pickup identity before login.
An altered application tree or changed source archive invalidates the run.
The inventory preflight is available separately for local development.

### Device test evidence

Require a separate trusted physical-device runner to install and launch
the exact candidate IPA, exercise the account bridge and workflow recovery,
and retain the detailed test log. That runner signs the following exact
JSON object only after successful tests. Use integer build and exit values.
The two digests refer to the complete IPA and to the executable extracted
from it. A simulator log or differently signed application cannot substitute.

```json
{
  "role": "iOS",
  "build": 76,
  "sha256": "<IPA SHA-256>",
  "bundleId": "studio.mags.companion",
  "executableSha256": "<MAGSCompanion SHA-256>",
  "runner": "physical-iPhone",
  "launch": "passed",
  "accountBridge": "passed",
  "workflowRecovery": "passed",
  "exitCode": 0
}
```

Pass `--device-report`, `--device-signature`, `--device-key` and
`--device-key-sha256`. The detached signature covers the report bytes
exactly. The approved lab key must differ from the archive verification
key. A lab without the ability to exercise the exact package cannot
produce a release result.

## Assembly

Follow [the attended final import procedure](private_final.md) for the signed
origin index, approved source run, trusted return and isolated import provenance.

A successful verification produces only the five fields expected by the
release gate, `role`, `build`, `sha256`, `smoke` and `signature`. Preserve
the original archives, build attestations and independently protected reports.
Supply the two directories separately to the release assembler through
`--native` and `--native-checks`. Archive provenance, trusted release metadata
and final admission are independent checks. A missing or stale report blocks
assembly. Never fabricate a passing report from a preflight diagnostic.
