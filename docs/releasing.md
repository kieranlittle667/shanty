# Building and publishing releases

This guide is for maintainers publishing signed Shanty releases. No releases have been published at the time of writing. For ordinary development builds, see [building and testing](building.md).

## Initial setup

### Release repository

 The updater reads the releases of the repository named in `update/repository`, which is this one. It doesn't sign in, so nothing is found until the repository is public: until then **Check for updates** reports an error, and the check at startup says nothing. Before making it public, look through the history for anything that shouldn't be seen.

### Update signing key

Generate a key with [Minisign](https://jedisct1.github.io/minisign/) (`brew install minisign`):

```sh
mkdir -p ~/.minisign
minisign -G -s ~/.minisign/shanty.key -p ~/.minisign/shanty.pub
```

Choose a strong password. Put the second line of `shanty.pub` in `update/minisign.pub`, and commit it. (This has been done. Making a new key stops existing copies accepting updates.)

Whoever has the secret key and its password can send code to every copy of Shanty. Never put it in the repository, and keep a backup somewhere safe: if it is lost, installed copies can't be updated and people must download a new one by hand.

### macOS signing certificate

To create a local signing certificate:

```sh
sh scripts/mac-signing-setup.sh
```

## Building with GitHub Actions

The **Release build** workflow does all of the steps under "Release checklist" except the first and the publishing, so no Mac is needed. It reads four secrets. Setting them copies your signing keys to GitHub: anyone who can change the workflows, or take over an account that can, could sign with them. Leave out the `MINISIGN` pair to keep the update key to yourself and sign with `scripts/sign-release.sh`.

Run these in Terminal on the Mac that has the keys. If `gh auth status` says you aren't signed in, run `gh auth login` first.

1. Export the certificate. Open Keychain Access (`open -a "Keychain Access"`), choose the **login** keychain and **My Certificates**, select **Shanty Local Code Signing** only, and choose **File, Export Items**. Save it as `shanty.p12` in your home folder (not one that syncs to iCloud) and give it a new password. Don't use `security export`, which takes every identity in the keychain.
2. Store the certificate, then delete the exported file:

   ```sh
   base64 -i ~/shanty.p12 | gh secret set MACOS_CERTIFICATE --repo kieranlittle667/shanty
   gh secret set MACOS_CERTIFICATE_PASSWORD --repo kieranlittle667/shanty
   rm ~/shanty.p12
   ```

3. Store the update key, if you want GitHub to sign updates:

   ```sh
   gh secret set MINISIGN_KEY --repo kieranlittle667/shanty < ~/.minisign/shanty.key
   gh secret set MINISIGN_PASSWORD --repo kieranlittle667/shanty
   ```

The commands that name no file ask for the value; type the password there.

To build, choose **Actions, Release build, Run workflow** on GitHub, or:

```sh
gh workflow run release.yml --repo kieranlittle667/shanty -f draft=true
```

With `draft`, the signed files are attached to a draft release for the version in `Cargo.toml`, which you check and publish yourself. Without it they are only downloadable from the workflow run, for 14 days. While the repository is private these runs use your Actions minutes, and macOS minutes count ten times.

Check the workflow result and generated artifacts before publishing. The workflow has been run without `draft`, and the files it signed verified. Making a draft release has not been tried. If the Mac job fails with `MAC verification failed`, the stored certificate password doesn't match the exported file: export it again and set both secrets.

## Release checklist

1. Raise `version` in the root `Cargo.toml`, run `cargo build` to update `Cargo.lock`, and commit.
2. Build on each system:

   | System | Command | Files in `target/release` |
   |---|---|---|
   | Windows | `cargo xtask release --installer` | `shanty-windows-x64.zip`, `shanty_setup-x64.exe` |
   | macOS | `MACOS_SIGN_IDENTITY="Shanty Local Code Signing" cargo xtask release` | `shanty-macos-arm64.dmg` |
   | Linux | `cargo xtask release` | `shanty-linux-x64.tar.gz` |

3. Gather the files on the computer that has the key and sign them:

   ```sh
   sh scripts/sign-release.sh shanty-windows-x64.zip shanty_setup-x64.exe shanty-macos-arm64.dmg shanty-linux-x64.tar.gz
   ```

4. Make a GitHub release in the releases repository, tagged with the version (`v0.2.0`). Attach every file **and** its `.minisig`. Don't rename them. The release notes are what people are shown before they update.

If `MINISIGN_KEY` and `MINISIGN_PASSWORD` are set, `cargo xtask release` signs the packages itself, which suits an automated build. `MINISIGN_KEY` holds the contents of the secret key file, not its path.

A build for Apple's notarisation would need a Developer ID certificate, which this project doesn't have. With one, name it in `MACOS_SIGN_IDENTITY`.

## What updating does on each system

| System | What happens |
|---|---|
| Windows | The new installer runs, or the zip is unpacked over the program's folder, and Shanty restarts |
| macOS | The disk image opens; you quit Shanty and drag the new app over the old one. Replacing it automatically needs an Apple developer certificate |
| Linux | The archive is unpacked over the program's folder and Shanty restarts |

End-to-end updating has not been confirmed. Test an upgrade between versions on each supported platform before relying on automatic updates.
