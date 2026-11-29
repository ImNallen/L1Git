# Release L1 Git

L1 Git publishes a universal macOS DMG, Linux x86_64 AppImage and deb, and a Windows x64 NSIS installer to [GitHub Releases](https://github.com/ImNallen/L1Git/releases). Install Git separately and keep it available on `PATH`. Packaged macOS apps, Linux AppImages, and Windows NSIS installations support signed in-app updates. Windows installers install for the current user and bootstrap WebView2 when needed. Windows updater signatures authenticate downloads. When the Windows signing secrets are set, the installer, app executable and uninstaller are also Authenticode-signed with Azure Artifact Signing. Without them, Windows packages ship unsigned and the run logs a warning.

## Publish a nightly

The workflow checks main at minute 17 each hour and publishes a nightly when main has commits since the last published nightly. GitHub can delay scheduled runs.

To publish a nightly now, even without new commits, dispatch from main:

```sh
gh workflow run release.yml --repo ImNallen/L1Git --ref main -f channel=nightly
```

Nightly versions use the latest stable version with its patch increased, followed by `-nightly.YYYYMMDD.N`. Before the first stable, the checked-in version supplies the base. The date is UTC and `N` is the workflow run number. Nightlies are GitHub prereleases.

## Publish stable from the latest nightly

Dispatch from main to rebuild the exact commit recorded by the latest published nightly:

```sh
gh workflow run release.yml --repo ImNallen/L1Git --ref main -f channel=stable
```

The default version is that nightly's plain `X.Y.Z`. To override it:

```sh
gh workflow run release.yml --repo ImNallen/L1Git --ref main -f channel=stable -f version=0.2.0
```

Overrides accept plain `X.Y.Z`, without a leading `v`. Every stable version must exceed the highest published stable version. The nightly tag must still resolve to its recorded source SHA, and that commit must belong to main. Promotion reruns full CI on that source and builds new packages with the stable version.

The selected source must include Windows support. Nightlies and hand-picked commits from before the Windows port cannot be rebuilt by this all-platform workflow. Publish a nightly containing the port before promoting it to stable. CI rejects older sources before the Windows build.

## Publish a hand-picked stable commit

Push a plain stable tag to select a commit independently of main or the latest nightly:

```sh
git tag v0.2.1 <commit>
git push origin v0.2.1
```

The tagged commit must pass full CI. Its version must exceed the latest published stable version. Nightly tag pushes do not trigger publication.

## Configure signing

Real publication requires the first seven repository secrets. The six Windows secrets are optional, but set all of them or none. Missing or partial inputs stop the plan job before builds start. The preflight checks presence only.

| Secret                               | Value to provide                                                                 |
| ------------------------------------ | -------------------------------------------------------------------------------- |
| `TAURI_SIGNING_PRIVATE_KEY`          | Dedicated L1Git updater private key, stored as a repository secret.              |
| `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` | Password for the updater key.                                                    |
| `APPLE_CERTIFICATE`                  | Base64-encoded Developer ID Application `.p12` certificate with its private key. |
| `APPLE_CERTIFICATE_PASSWORD`         | Password for the `.p12` export.                                                  |
| `APPLE_ID`                           | Apple ID authorized to notarize.                                                 |
| `APPLE_PASSWORD`                     | App-specific password for that Apple ID.                                         |
| `APPLE_TEAM_ID`                      | Developer team ID associated with the certificate.                               |
| `AZURE_TENANT_ID`                    | Microsoft Entra tenant ID of the app registration that signs.                    |
| `AZURE_CLIENT_ID`                    | Application (client) ID of that app registration.                                |
| `AZURE_CLIENT_SECRET`                | Client secret value of that app registration.                                    |
| `ARTIFACT_SIGNING_ENDPOINT`          | Regional Artifact Signing endpoint, such as `https://weu.codesigning.azure.net`. |
| `ARTIFACT_SIGNING_ACCOUNT`           | Artifact Signing account name.                                                   |
| `ARTIFACT_SIGNING_PROFILE`           | Public trust certificate profile name in that account.                           |

Set them through the repository's Actions secret settings. The dedicated updater public key is `scripts/updater-public-key.txt`. Keep an offline backup of the private key and password. This implementation never reads the maintainer's private-key files.

The updater key never reaches a job that runs application code. Build jobs compile with no signing secrets, then bundle with a placeholder updater key generated in the job. Each `Sign <target>` job runs on a fresh runner, checks out only the workflow revision's `scripts` folder, installs no project dependencies, and downloads the Tauri CLI 2.12.2 release binary, which it checks against a pinned SHA-256. It replaces every placeholder signature using `signer sign --app-version`, which writes the same signature format as `tauri build`, then stages the bundles again. Verification rejects any bundle that still carries a placeholder signature.

Platform code signing must happen during bundling, because Tauri signs the inner binaries before it packages them. The Apple secrets therefore reach only the macOS bundling step, and the Windows Artifact Signing secrets reach only the Windows bundling step. Compilation, `beforeBuildCommand`, and every npm and Cargo build script run in an earlier step that holds no secrets. An earlier step can still tamper with the runner, so this keeps secrets out of ordinary build-script environments but does not stop a deliberately malicious dependency. Those identities can be revoked. The updater key cannot be replaced without breaking updates for existing installs.

Repository writers are trusted release maintainers. A stable tag can select an off-main commit, whose bundling step runs with the platform signing secrets. Repository-level Actions secrets do not isolate those keys from writers who can change workflows. Before granting write or tag-creation access to less-trusted collaborators, move signing secrets into a protected environment and restrict release workflows and source commits to the approved branch policy.

The release-only config enables `bundle.createUpdaterArtifacts` and supplies `plugins.updater.pubkey`. The native updater requires a valid signature that binds the downloaded bytes to the announced version. The desktop crate declares the workspace `serde_json` dependency because Tauri generates references to it when embedding plugin configuration.

For macOS publication, the temporary config sets `bundle.macOS.signingIdentity` to `null`, removing the checked-in ad hoc identity. Tauri imports the certificate and infers its signing identity. The workflow requires a Developer ID signature for the supplied team, validates the notarization staple on the app, submits the DMG for notarization, and staples and validates the DMG. Failure blocks publication. Development versions and signing settings stay unchanged.

## Configure browser sign-in

Published builds offer **Sign in with a browser** when the repository variable `L1GIT_GITHUB_CLIENT_ID` holds the client ID of a GitHub OAuth app that allows device flow. Without it, they offer only the [GitHub CLI](https://cli.github.com) sign-in.

1. Create an OAuth app under **Settings**, **Developer settings**, **OAuth Apps**, **New OAuth App**, on the account or organization that should own it. GitHub requires an authorization callback URL, but device flow never uses it, so the repository page will do.
2. In the app's settings, select **Enable Device Flow**. Without it, GitHub refuses every browser sign-in.
3. Copy the app's client ID. Device flow sends no client secret, so do not generate one.
4. In this repository, open **Settings**, **Secrets and variables**, **Actions**, **Variables**, and add a repository variable named `L1GIT_GITHUB_CLIENT_ID` with that client ID.

Use an OAuth app rather than a GitHub App. L1 Git asks for the `repo` scope when the sign-in starts, and reads what the token can reach from the `X-OAuth-Scopes` header GitHub returns with the account. A GitHub App ignores that scope. Its `ghu_` user token carries no OAuth scopes, so L1 Git would record it as reaching only the repositories the token allows, and it reaches only repositories where the app is installed. GitHub also expires such a token after 8 hours unless the app opts out. L1 Git keeps no refresh token, so it would forget the connection when the token expires, and you would sign in again.

The client ID is public. It ships inside every published binary, as OAuth intends for apps that cannot keep a secret, so it is a variable rather than a secret. The build job compiles it in at the **Compile without signing credentials** step, which still holds no secrets. Tauri CLI 2.12.2's `tauri bundle` does not run Cargo, but the variable is set for the whole build job so that no step that runs Cargo can build without it. Changing the variable changes only builds made afterwards. A rerun that restores a successful build keeps that build's sign-in.

Pull request dry runs never receive the client ID, so their bundles offer only the GitHub CLI sign-in, whether the pull request comes from this repository or a fork. A publication without the variable still ships, and its plan job logs a warning and adds a line to the run summary.

## Validate release changes in a pull request

Changes to the release workflow, CI, scripts, package inputs, Tauri sources, or this guide run packaging for all three platforms. PR jobs have read permissions, skip every repository-secret step, and never publish. macOS packages use ad hoc signing. The plan job generates a disposable updater key with the pinned Tauri CLI. Its `dry-run-signing` artifact is intentionally public test material, shared by all builds, sign jobs, and the verifier. Sign jobs replace the builds' placeholder signatures with this key, so PRs run the same signing path as publication. It is never trusted for publication and is retained only to recover this run. A full rerun restores that key instead of generating a different one.

Download the `bundles-macos-universal`, `bundles-linux-x86_64`, and `bundles-windows-x86_64` workflow artifacts. The `unsigned-*` artifacts hold the same bundles with placeholder updater signatures. The read-only verification job requires the DMG, app archive, AppImage, deb, Windows installer, and all three updater signatures. It also checks release metadata, sizes, and SHA-256 hashes. The app archive, AppImage, and Windows installer signatures must cryptographically bind both their bytes and the planned application version. The generated `latest.json` and checksum manifest are workflow artifacts. On publication, `release-manifest.json` is also a release download with source, version, workflow revision, run identity, promotion source, and hashes.

The macOS check inspects both the DMG and updater app archive. It requires arm64 and x86_64 executable slices, the planned app version, and identical app metadata and executable inside the mounted DMG. Linux checks deb version and architecture, extracts both packages, checks their ELF architecture, and starts each under Xvfb for 15 seconds. A successful smoke check means the process stays running without known loader or panic errors. It does not exercise every Git operation or prove behavior on every Linux distribution.

The Windows check silently installs the NSIS package into a temporary directory, verifies its version and x64 GUI executable, waits up to 60 seconds for the installed L1 Git window, because a cold WebView2 start on a fresh runner can take more than 15 seconds. The window must then stay open for 15 more seconds. It then stops and uninstalls that disposable app. This proves installation and startup. Windows core CI separately tests repository reads and writes, junction refusal, and process-tree cancellation. A full installed Windows update cycle is not covered by the macOS and Linux updater driver.

Run the policy and publication tests locally:

```sh
pnpm test:release
```

These tests also run in ordinary `pnpm test` and CI. CI accepts an optional `source_sha` input, and both CI jobs check out that source. Release scripts and their tests come from the workflow revision when checking or building older source. Existing checks and packaging use the selected source's application code and lockfiles.

## Read the updater feeds

Open **Settings**, then **General**, or choose **Open General settings** in the command palette. Under **About**, click **Check for updates**, or choose **Stable** or **Nightly** under **Release channel**. The saved channel survives restart. Without a saved preference, the channel follows the installed build. The app checks at startup and hourly. Download and restart each require an explicit action. Switching channels never offers an older version.

Before restart, the app asks for confirmation if any repository has an unsaved commit message or amend-aside message. Cancel preserves those messages. Installation refuses while repository work or draft tasks are running. The deb, browser preview, and development builds offer a manual download link.

| Channel | Feed                                                                      |
| ------- | ------------------------------------------------------------------------- |
| Stable  | `https://github.com/ImNallen/L1Git/releases/latest/download/latest.json`  |
| Nightly | `https://github.com/ImNallen/L1Git/releases/download/nightly/latest.json` |

Every versioned release includes `latest.json` with `darwin-aarch64`, `darwin-x86_64`, `linux-x86_64`, and `windows-x86_64`. Both macOS entries use the same universal `.app.tar.gz`. Linux uses the AppImage. Windows uses the NSIS `.exe`. Each entry includes the validated updater signature and a URL to an immutable versioned download. The deb and DMG remain manual installers.

A stable publication sets GitHub's latest release and updates the rolling nightly feed. A nightly publication updates only the nightly feed. The single publisher owns both. A matching retry performs no versioned asset writes and repairs an interrupted feed replacement if needed. Recovery reads the feed from the highest versioned release owned by this workflow, so an older retry cannot restore an older feed after an interrupted replacement. Different bytes for the same feed version fail. The rolling `nightly` release has a workflow ownership marker. A conflicting existing release is refused.

Feed replacement removes the old mutable asset, uploads the new one, and downloads it to verify exact bytes. A crash in that interval can temporarily leave the nightly feed unavailable. Rerun failed jobs to restore it. Empty `starter` assets left by failed GitHub uploads are deleted and retried only in an owned draft or the owned rolling feed. Uploaded versioned assets remain immutable. Versioned downloads and the stable feed remain available. The feed's date derives from the immutable plan. Its notes are the GitHub-generated change list from the release body, which is written once when the draft is created, so retries produce the same bytes. The `latest.json` workflow artifact has no notes, because the release does not exist yet when it is built.

## Resume an interrupted run

Use **Re-run failed jobs** on the original Actions run. Successful plan, build, and sign jobs retain their outputs and immutable artifacts. The publisher resumes its exact draft, verifies existing assets byte for byte, uploads only missing assets, and publishes after the complete set verifies. It accepts an already-published matching release, including when the previous runner lost the successful publish response. Conflicting tags, release identities, extra assets, or differing bytes fail without overwriting anything.

**Re-run all jobs** also works while the original artifacts remain available. The planner restores `release-plan/plan.json` before reading release history. It retains the original version and source even across UTC midnight or later publications. Build and sign jobs restore existing `bundles-*` artifacts and skip rebuilding and re-signing them. A missing `bundles-*` artifact for a previously successful sign job stops recovery. A missing disposable signing-key artifact also stops a PR rerun. Failed builds and sign jobs that never produced a `bundles-*` artifact can run again. A rebuild replaces its `unsigned-*` artifact, which is never published. The final verifier rechecks every restored bundle.

Artifacts have 30-day retention. If a plan, successful build, or disposable signing-key artifact expires or is deleted, this run cannot recover safely. Start a new dispatch after inspecting the existing release and tag. A new dispatch is a new plan, not a retry. A draft with different signed bytes cannot be repaired by overwriting its assets through this workflow. Resolve that draft manually before starting another attempt for the same stable version. Published releases remain immutable. An older stable draft cannot publish after a newer stable version ships. Verifying an older matching published release remains a successful retry.

All non-PR release runs share a workflow-level concurrency group before planning, with `cancel-in-progress: false` and `queue: max`. GitHub allows up to 100 pending runs. PRs use separate cancelable groups with a single pending run. See [GitHub concurrency documentation](https://docs.github.com/en/actions/how-tos/write-workflows/choose-when-workflows-run/control-workflow-concurrency). Actionlint 1.7.12 predates the `queue` key. For that version, validate with only its unsupported-key diagnostic suppressed:

```sh
actionlint -ignore 'unexpected key "queue" for "concurrency"' .github/workflows/ci.yml .github/workflows/release.yml
```

Every action is pinned to a full commit SHA, with its release tag in a comment. Each job declares its own token permissions. Build and sign jobs only upload workflow artifacts. The sole publisher has `contents: write` and runs after CI, all builds, and read-only completeness verification. No deployment or version-bump commits are produced. Versioned release assets are immutable. Only the rolling nightly feed asset is replaced.
