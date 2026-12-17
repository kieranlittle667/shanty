# Building and testing Shanty

## Requirements

You'll need Rust 1.93 or later, CMake, Ninja and libclang. The first build compiles wxWidgets, so it can take considerably longer than subsequent builds.

### Windows

Install Visual Studio C++ build tools and run the build from a developer command prompt. Set `LIBCLANG_PATH` if libclang cannot be found. The compiled application requires the Visual C++ runtime.

### macOS

Install the Xcode command line tools and then install the build dependencies with Homebrew:

```sh
xcode-select --install
brew install cmake ninja
```

### Linux

On Debian or Ubuntu:

```sh
sudo apt-get install cmake ninja-build pkg-config libclang-dev libgtk-3-dev libpng-dev libjpeg-dev \
    libgl1-mesa-dev libglu1-mesa-dev libxkbcommon-dev libexpat1-dev libtiff-dev \
    libasound2-dev libdbus-1-dev libssl-dev
```

## Build and run

From the repository root:

```sh
cargo build --locked --release
cargo run --locked --release -p shanty
```

## Run the tests

```sh
cargo fmt --all --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
```

CI runs the build, tests, packaging and dependency audit on Linux, Windows and macOS for every pull request and push to `main`, so you don't need a machine of each kind. Automated tests do not replace testing with a screen reader or listening to the audio output.

### Live server tests

The live API tests are skipped unless a test server is configured. Use a disposable server and account: the tests modify server data, including playlists and stars.

On macOS or Linux:

```sh
SHANTY_TEST_URL=http://127.0.0.1:4533 SHANTY_TEST_USER=tester SHANTY_TEST_PASSWORD=example cargo test -p shanty-api --test live
```

On PowerShell:

```powershell
$env:SHANTY_TEST_URL = 'http://127.0.0.1:4533'
$env:SHANTY_TEST_USER = 'tester'
$env:SHANTY_TEST_PASSWORD = 'example'
cargo test -p shanty-api --test live
Remove-Item Env:SHANTY_TEST_PASSWORD
```

Replace the example credentials with those of your disposable account.

## Packaging

```sh
cargo xtask release
```

Packages are produced in `target/release`: a Windows ZIP, macOS app bundle and DMG, or Linux tar.gz. On Windows, add `--installer` to build an Inno Setup installer as well. The packaging tool downloads Inno Setup if needed.

Local macOS builds use an ad hoc signature unless you set `MACOS_SIGN_IDENTITY`. They're identified as `org.shanty.player.test`, so macOS keeps their permissions, such as local network access, apart from the installed app's. Only the release workflow sets `SHANTY_RELEASE_BUILD`, which gives the app its real identifier. A test build can't install updates, which check for the real identifier. See [Releasing](releasing.md) for signing and notarisation.

[Back to README](../README.md)
