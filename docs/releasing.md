# Releasing

How to publish a version that installed copies of Shanty will update to. Nothing has been published yet, and until the two files in `update/` are filled in, builds have no updates at all.

## Once

**Choose where releases go.** The updater reads GitHub Releases without signing in, so it has to be a public repository. A repository that holds only releases works if the source stays private. Put its `owner/name` in `update/repository`.

**Make the signing key**, with [Minisign](https://jedisct1.github.io/minisign/) (`brew install minisign`):

```sh
mkdir -p ~/.minisign
minisign -G -s ~/.minisign/shanty.key -p ~/.minisign/shanty.pub
```

Choose a strong password. Put the second line of `shanty.pub` in `update/minisign.pub`, and commit both files in `update/`.

Whoever has the secret key and its password can send code to every copy of Shanty. Never put it in the repository, and keep a backup somewhere safe: if it is lost, installed copies can't be updated and people must download a new one by hand.

**On a Mac, make a signing certificate**:

```sh
sh scripts/mac-signing-setup.sh
```

## Each release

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

None of these has been run end to end, because nothing has been published. Try an update from one version to the next on each system before relying on it.
