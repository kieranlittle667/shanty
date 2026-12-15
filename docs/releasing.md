# Building and publishing releases

For development builds, see [building and testing](building.md). The updater reads public releases from the repository in `update/repository`. Keep the existing Minisign public key in `update/minisign.pub`. Changing it would stop installed copies accepting updates.

## Mac updates

Use one disk image, `shanty-macos-arm64.dmg`. Version 0.7.1 looks for that name and checks the Minisign signature. Keep the same filename and update key for the notarised Developer ID image. Never replace an existing release's files or reuse its version.

## GitHub Actions setup

Protect `main` and review workflow and signing script changes. Create these environments under **Settings, Environments** before running a release. For each, allow only the `main` branch, exclude tags, require a reviewer and disable bypass. Use a reviewer who can approve the run.

| Environment | Variables | Secrets |
|---|---|---|
| `macos-signing` | `APPLE_TEAM_ID` (`2C88QC6Q3G`), `DEVELOPER_ID_SHA1` (uppercase fingerprint of the Actions certificate) | `DEVELOPER_ID_P12_BASE64`, `DEVELOPER_ID_P12_PASSWORD` |
| `macos-notarisation` | `APPLE_TEAM_ID` (`2C88QC6Q3G`) | `NOTARY_APPLE_ID`, `NOTARY_APP_PASSWORD` |
| `release-approval` | None | `MINISIGN_KEY`, `MINISIGN_PASSWORD` |

Export only the Actions Developer ID Application identity as a password-protected PKCS#12 file. Store it as Base64 in `DEVELOPER_ID_P12_BASE64`. Use an app-specific password for Apple's notary service.

`MINISIGN_KEY` is the contents of the existing secret key file. Keep encrypted backups of the signing identity and the update key. When moving secrets into environments, use the originals from secure storage. Remove repository-wide copies once you've confirmed the protected secrets work.

## Release checklist

1. Raise the workspace version in `Cargo.toml`, run `cargo build` to update `Cargo.lock` and commit both files. Use the same reviewed commit on `main` for both workflows.
2. Run `developer-id.yml` and review the signing request. Before approving `macos-notarisation`, inspect the DMG in `review-before-notarisation-arm64` and check its SHA-256. Approval sends that image to Apple.
3. After the run succeeds, record its run ID and the lowercase SHA-256 of the **stapled DMG** in `notarised-arm64`. Stapling changes the file. Don't use the earlier digest or the digest of GitHub's archive.
4. Choose **Actions, Release build, Run workflow**. Enter the run ID and final digest. Leave **draft** off for a rehearsal. The workflow checks the source run, the image and app signatures, the app version and architecture and Apple's ticket. Check the run and commit before approving the Minisign step.
5. Download the `release` artefact within 14 days. Check the four files below, their four `.minisig` files and the hashes in the job summary. Test updates from the last public release on each platform and from an older Mac release that skips a version. Check saved settings and accounts survive the upgrade.
6. If you requested a draft, review the exact files and destination before approving the draft job. It creates a draft in this repository for `v<version>`, targeting the reviewed commit. Check the tag, replace the placeholder notes and point Mac downloads to the Developer ID image. Publish manually after testing. The updater shows the release notes to people before they update.

| Platform | Required files, each with a matching `.minisig` |
|---|---|
| Windows | `shanty-windows-x64.zip`, `shanty_setup-x64.exe` |
| macOS | `shanty-macos-arm64.dmg` |
| Linux | `shanty-linux-x64.tar.gz` |

If a check fails, leave the previous release in place. A missing certificate, update key or approval is a reason to stop the release. Don't upload an unsigned replacement.

## How updates are installed

| System | What happens |
|---|---|
| Windows | The new installer runs, or the zip is unpacked over the program's folder, and Shanty restarts |
| macOS | Shanty checks the copy in the disk image, quits and swaps the apps. The update log is in `~/Library/Logs/Shanty/update.log` |
| Linux | The archive is unpacked over the program's folder and Shanty restarts |
