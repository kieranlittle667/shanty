# Shanty

A music player for [Navidrome](https://www.navidrome.org/) and other [OpenSubsonic](https://opensubsonic.netlify.app/) servers, made for screen readers and the keyboard.

It is a native app written in Rust with [wxDragon](https://github.com/AllenDang/wxDragon). Lists, buttons and dialogs are the system's own controls, or in the case of the main list on Windows, one built to be read properly. There is no web view.

## Where it stands

This is version 0.1. It has had **only a short trial with NVDA on Windows**, which went well, and no trial with JAWS, Narrator, VoiceOver or Orca. Its controls were also checked through Windows UI Automation, which is not the same thing. Reports of what your screen reader actually says are the most useful thing you can send.

| System | State |
|---|---|
| Windows 11 (x64) | Built and exercised against Navidrome 0.65.0 |
| macOS (Apple silicon) | Builds, tests pass, app starts. Not yet used by a person |
| Linux (x64) | Builds, tests pass and packages in CI. Never run |

Also unconfirmed: sound judged by ear, media keys, global shortcuts, internet radio with a working station, and several of the administration forms.

## What it does

* Browse by artist, album, playlist, genre, folder or search
* Gapless playback, ReplayGain, shuffle, repeat, sleep timer, choice of sound output
* A queue shared with your other apps through the server
* Stars, ratings, bookmarks, lyrics (including spoken synced lyrics), scrobbling
* Playlists, including Navidrome smart playlists and M3U import and export
* Downloads, shares, internet radio, podcasts, jukebox
* Server and user administration, including Navidrome's own settings that the Subsonic API doesn't reach
* Several servers, media keys, and shortcuts you can change

Press F1 in the app, or read the [user guide](docs/guide.md). [What is covered of the server APIs](docs/api.md) lists the details, including what is left out.

## Security

* Passwords and API keys are kept in the operating system's credential store, never in Shanty's files.
* `https` is expected. Plain `http` to another computer has to be allowed for each server.
* Certificates are checked against the operating system's trust store, with no way to switch checking off.
* Requests that carry your sign-in don't follow redirects.
* Text, file names and links from the server are treated as untrusted.
* No telemetry. Shanty talks to your server, to a radio station's address when you play one, and, in builds with updates, to GitHub to look for a newer version (which you can turn off).
* Updates are installed only if their Minisign signature matches the key built into the app. No releases are published yet, so there is nothing to update to.

See [SECURITY.md](SECURITY.md) for what this does and doesn't protect against.

## Building

You need Rust 1.93 or later, CMake, Ninja and libclang. The first build compiles wxWidgets and takes a while.

* **Windows**: Visual Studio's C++ build tools (the finished program needs the Visual C++ runtime, which most PCs have). Run the build from a developer prompt, and set `LIBCLANG_PATH` if libclang isn't found.
* **macOS**: Xcode command line tools, then `brew install cmake ninja`.
* **Linux** (Debian and Ubuntu names):

```sh
sudo apt-get install cmake ninja-build pkg-config libclang-dev libgtk-3-dev libpng-dev libjpeg-dev \
    libgl1-mesa-dev libglu1-mesa-dev libxkbcommon-dev libexpat1-dev libtiff-dev \
    libasound2-dev libdbus-1-dev libssl-dev
```

Then:

```sh
cargo build --release
cargo test
```

### Making a package

[shipfitter](https://github.com/accessware/shipfitter) does the packaging:

```sh
cargo xtask release
```

This leaves a zip on Windows, an app bundle and disk image on macOS, or a `.tar.gz` on Linux, in `target/release`. It also takes your user and folder names out of the built program.

On Windows, `cargo xtask release --installer` also makes an installer. If Inno Setup isn't installed, shipfitter downloads it.

The Mac app is signed without a certificate unless `MACOS_SIGN_IDENTITY` names one in your keychain; `scripts/mac-signing-setup.sh` makes a self-signed one. [Releasing](docs/releasing.md) covers signing and publishing updates. A copy downloaded from elsewhere will be stopped by Gatekeeper until you allow it in System Settings, Privacy & Security. Nothing here is notarised.

### Testing against a server

One test talks to a real server and is skipped unless you name one. It creates and deletes playlists, stars and other things, so **use a throwaway server and account**:

```sh
SHANTY_TEST_URL=http://127.0.0.1:4533 SHANTY_TEST_USER=tester SHANTY_TEST_PASSWORD=... cargo test -p shanty-api --test live
```

## Layout

| Folder | Contents |
|---|---|
| `crates/shanty-api` | OpenSubsonic and Navidrome client |
| `crates/shanty-core` | Audio, queue, settings, credentials, downloads |
| `crates/shanty` | The interface |
| `crates/xtask` | Release packaging |

## Libraries from accessware

Much of the interface rests on [accessware](https://github.com/accessware)'s libraries: `quiet-list`, `live-region`, `wx-utils`, `key-chord`, `homeport`, `logkeeper`, `doorbell` and `shipfitter`. Everything Shanty is built on is named in [the credits](docs/credits.md), which are also under Help in the app.

## How this was made

Shanty was written with substantial help from an AI model (Anthropic's Claude, through Claude Code): the design, code, tests and documentation. A person set the goals and made the decisions it asked for, but has not reviewed every line. Treat it as you would any young project that hasn't had an independent review, and please report what you find.

## Contributing

Run `cargo fmt --all`, `cargo clippy --workspace --all-targets` and `cargo test` before sending a change. If it touches the interface, say which screen reader you tried it with, or that you didn't. If you used AI tools, say so.

Never put real server addresses, account names or passwords in code, tests, issues or logs.

## Licence

[MIT](LICENSE). The libraries Shanty is built from have their own licences; `deny.toml` lists the licences allowed. The Symphonia audio decoders are under the MPL 2.0, and wxWidgets is under the [wxWindows Library Licence](https://wxwidgets.org/about/licence/). Every package made by `cargo xtask release` carries those licence texts in `THIRD-PARTY-LICENSES.txt`.
