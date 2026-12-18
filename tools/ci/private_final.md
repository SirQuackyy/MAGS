# Attended import of final MAGS applications

The manual `.github/workflows/private-native-final.yml` workflow accepts a
signed return from an independent signing operation. It checks the original
build, the approved return and all four native platforms before issuing
GitHub provenance for the **import**. It never rebuilds a binary, changes
a native signature, installs an app on a user's device or publishes a release.
The development workflow and any prior development attestations cannot qualify
as the final import.

## Set up the independent controls

Use the private `SirQuackyy/MAGS` repository, protect `main` and restrict the
`mags-native-final` GitHub environment to that protected branch. Require
independent human reviewers, prevent self-review and restrict administrative
bypass. These repository settings are operator prerequisites. The workflow
can test branch protection and the reviewed pins, but cannot create the
external signing lab or enforce repository administration settings itself.

Use these **environment variables** on the protected environment. Do not
accept them from the payload, a pull request, a workflow input or less
restricted repository-wide defaults. Keep all signing keys outside the
import system. A value described as a hash uses lower-case SHA-256 hex.

| Variable | Independently approved value |
| --- | --- |
| `MAGS_APPROVED_ORIGIN_SHA256` | Hash of the exact reviewed `origin.json`, rotated for each return |
| `MAGS_RETURN_WORKFLOW` | Same-repository attended return workflow path, such as `.github/workflows/attended-return.yml` |
| `MAGS_ORIGIN_KEY_SHA256` | Hash of the public PEM file used to verify the independent lineage review |
| `MAGS_RELEASE_KEY_SHA256` | Hash of the public PEM file for detached archive signatures |
| `MAGS_DEVICE_KEY_SHA256` | Hash of the separate physical-device lab public PEM file |
| `MAGS_APPLE_TEAM` | Approved ten-character Apple distribution team ID |
| `MAGS_WINDOWS_PUBLISHER_SHA256` | SHA-256 of the approved Windows signing certificate |

The three public keys must be different even after conversion to canonical DER.
The hash approval is an independent authorization of one specific return.
Revoke it when no longer needed. Recheck the exact source, signer identities,
hashes and release policy before approving subsequent jobs.

## Maintain a verifiable chain of custody

1. Run the private development workflow from the reviewed, protected client
   revision. Retain the successful run ID and its `MAGS-Private-Native`
   artifact. Each role must have the original package, descriptor, diagnostic
   and `<role>.jsonl` attestation. The import checks that original signed
   subject, source, workflow and run. Complete the return while the original
   artifact is retained.
2. In the independent attended signing process, verify the original subject,
   toolchain, client commit, component pins and reviewed build number. Produce
   the genuine release archives from the same source and components. Check
   all code and resource changes between development and distribution.
   Reviewers must reject unexplained differences. The lineage signer is
   responsible for that comparison. The importer checks its signed
   digests and the two sets of bytes. It cannot infer the build history
   of a signed binary from a filename or an embedded build number.
3. Follow [the native evidence contract](NATIVE_EVIDENCE.md) for release
   stamps, signatures, Apple distribution requirements, the signed Windows
   package and the physical iPhone launch, account bridge and recovery checks.
   Preserve the original component manifest in the desktop archives. The
   controlled release build creates a fresh production stamp for Windows
   and Linux before the archive is signed. Keep development output separate.
   The importer rejects reusing any development archive as a final archive.
4. Have the independent lineage reviewer produce and sign the origin index
   below. Verify its exact bytes and set the protected approval hash.
   The separate, pre-existing attended return workflow must finish successfully
   on the same protected client commit and provide the private
   `MAGS-Native-Signed-Return` artifact. It must run manually and use the path
   approved in `MAGS_RETURN_WORKFLOW`. No signing infrastructure, release
   credentials or generic file-upload endpoint is provisioned here.

## Return contract

The return contains only these files. Every leaf is a regular file.
Replace `N` with the build number. Each desktop role also carries its
own `archive.sig`. The iOS signature and signed device report are mandatory.

```text
origin.json
origin.sig
origin.pem
release.pem
device.pem
macOS/MAGS-macOS-bN.zip
macOS/archive.sig
Windows/MAGS-Windows-bN.zip
Windows/archive.sig
Linux/MAGS-Linux-bN.tar.gz
Linux/archive.sig
iOS/MAGS-iOS-bN.ipa
iOS/archive.sig
iOS/device.json
iOS/device.sig
```

Each signature is detached RSA or ECDSA over SHA-256 of the exact file
bytes. The origin key authenticates `origin.json`, the release key
authenticates each archive, and the device key authenticates `iOS/device.json`.
The report schema and test requirements are in the native evidence guide.
No signing key or authentication material belongs in the return.

The UTF-8 origin object has exactly these fields.

| Name | Type and meaning |
| --- | --- |
| `format` | Integer 1 |
| `source` | Full 40-hex reviewed MAGS commit |
| `build` | Positive integer matching the checked-in Companion project |
| `preflightRun` | String holding the original decimal workflow run ID |
| `issuedAt`, `expiresAt` | Integer Unix seconds, current and valid for at most seven days |
| `roles` | Object containing just `macOS`, `Windows`, `Linux` and `iOS` |

Each role object contains exactly the following common and platform fields.

| Name | Reviewed value |
| --- | --- |
| `name` | Exact role archive basename from the return contract |
| `inputSha256` | Original development package digest |
| `inputAttestationSha256` | Digest of the original role's GitHub provenance bundle |
| `sha256` | Digest of the final distribution archive |
| `signatureSha256` | Digest of that archive's detached signature |
| `manifestSha256` | Desktop only. Digest of the original `AccountSync/manifest.json` carried into release |
| `deviceReportSha256`, `deviceSignatureSha256` | iOS only. Digests of the independently signed physical test report and its detached signature |

No two original or final archives can share a digest. All roles use protocol
versions 1 and 2. Return metadata is bounded and duplicate JSON keys are
rejected. The independent signing and verification systems should retain
their original logs and receipts beyond the lifetime of the Actions artifacts.

## Manual import and release assembly

Dispatch `private-native-final.yml` on the same protected commit. Supply its
`client_sha`, decimal `build`, `preflight_run`, `return_run` and exact approved
`origin_sha256`. Check both incoming run identities and the environment
approval before authorizing the verifiers. Use a new full run if any stage
fails or the approval expires. An old successful platform job cannot replace
a missing result in a later run attempt.

The lineage job uses the automatic, read-scoped GitHub job identity only
for same-repository inputs and provenance verification. Native verification
runs on hosted macOS, Windows and Linux runners with checkout credentials
disabled. The isolated provenance job checks the exact four hashes,
descriptors, current approval and matching verification reports again.
Only this job receives the GitHub identity and attestation write permissions.
It has no checkout and runs no package code. No job can publish a release.

Use outputs only from a single successful final workflow run. Download
`MAGS-Private-Native-Final` into the release assembler's `--native` directory.
Each role directory contains exactly `artifact.json`, `<role>.jsonl` and its
unchanged distribution archive. Download `MAGS-Private-Native-Checks` into
the separate `--native-checks` directory. It must contain exactly four
`<role>.check.json` files.

The external admission policy must pin the exact approved client commit,
repository `SirQuackyy/MAGS` and signer workflow
`SirQuackyy/MAGS/.github/workflows/private-native-final.yml` for these four
roles. This identity attests the verification and import of the returned
bytes. Keep the original build provenance and signed origin review for audit.
The assembler independently checks the desktop components and final
provenance. Remaining release evidence, trusted metadata and publication
controls are separate.

## Local validation

Run these offline fixture tests without credentials. They exercise the
workflow's isolated collection code with synthetic inputs, mock external
signature and SLSA verification, and test refusal of changed or stale inputs.

```sh
python3 -B -m unittest discover -s tools/ci -p test_native_evidence.py
python3 -B -m unittest discover -s tools/ci -p test_private_final.py
actionlint .github/workflows/private-native-final.yml
```
