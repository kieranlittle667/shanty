# Building and publishing releases

For development builds, see [building and testing](building.md). The updater reads public releases from the repository in `update/repository`. Keep the existing Minisign public key in `update/minisign.pub`. Changing it would stop installed copies accepting updates.

## Mac updates

Use one disk image, `shanty-macos-arm64.dmg`. Version 0.7.1 looks for that name and checks the Minisign signature. Keep the same filename and update key for the notarised Developer ID image. Never replace an existing release's files or reuse its version.

## GitHub Actions setup

The release workflow reads its secrets from these environments under **Settings, Environments**. Allow only the `main` branch in each. They don't need reviewers.

| Environment | Variables | Secrets |
|---|---|---|
| `macos-signing` | `APPLE_TEAM_ID` (`2C88QC6Q3G`), `DEVELOPER_ID_SHA1` (uppercase fingerprint of the Actions certificate) | `DEVELOPER_ID_P12_BASE64`, `DEVELOPER_ID_P12_PASSWORD` |
| `macos-notarisation` | `APPLE_TEAM_ID` (`2C88QC6Q3G`) | `NOTARY_APPLE_ID`, `NOTARY_APP_PASSWORD` |
| `release-approval` | None | `MINISIGN_KEY`, `MINISIGN_PASSWORD` |

Export only the Actions Developer ID Application identity as a password-protected PKCS#12 file. Store it as Base64 in `DEVELOPER_ID_P12_BASE64`. Use an app-specific password for Apple's notary service. `MINISIGN_KEY` is the contents of the existing secret key file. Keep encrypted backups of the signing identity and the update key.

## Making a release

1. Raise the workspace version in `Cargo.toml` and run `cargo build` to update `Cargo.lock`.
2. Write the release notes in `docs/release-notes/<version>.md`, for example `docs/release-notes/0.7.4.md`. They're shown to people before they update.
3. Commit both to `main`.
4. Choose **Actions, Release, Run workflow** on `main`.

The workflow stops straight away if the notes are missing or the version is already released. It then builds all three systems, signs and notarises the Mac image, checks it, signs every file with the update key and publishes `v<version>` as the latest release.

| Platform | Files, each with a matching `.minisig` |
|---|---|
| Windows | `shanty-windows-x64.zip`, `shanty_setup-x64.exe` |
| macOS | `shanty-macos-arm64.dmg` |
| Linux | `shanty-linux-x64.tar.gz` |

If a job fails, nothing is published. Fix the problem and run the workflow again, or use **Re-run failed jobs**.

## How updates are installed

| System | What happens |
|---|---|
| Windows | The new installer runs, or the zip is unpacked over the program's folder, and Shanty restarts |
| macOS | Shanty checks the copy in the disk image, quits and swaps the apps. The update log is in `~/Library/Logs/Shanty/update.log` |
| Linux | The archive is unpacked over the program's folder and Shanty restarts |
