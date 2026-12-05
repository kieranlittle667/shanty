# Shanty

Shanty is a desktop music player for [Navidrome](https://www.navidrome.org/) and other Subsonic and [OpenSubsonic](https://opensubsonic.netlify.app/) servers. It's designed to be used with a screen reader and a keyboard.

I've built it using Rust and [wxDragon](https://github.com/AllenDang/wxDragon). It uses native desktop controls rather than a web-based interface, with an accessible custom main list on Windows.

## Accessibility and platform support

Shanty is currently at version 0.1.0.

- Windows (64-bit): I've fully tested the app with NVDA.
- macOS (Apple silicon): testing is ongoing. I wouldn't consider VoiceOver support fully tested yet.
- Linux (64-bit): the app builds, passes automated tests and packages in CI, but hasn't been manually tested.

I haven't confirmed support for JAWS, Narrator or Orca. If you use any of these, or find something that doesn't work with NVDA or VoiceOver, please raise an issue with details of what happened.

Navidrome 0.65.0 is the server used for development testing. Other Subsonic servers may work, but features vary between implementations.

## Features

- Browse artists, albums, songs, playlists, genres, folders and starred music, or search your library.
- Gapless playback, ReplayGain, shuffle, repeat, a sleep timer and selectable audio output.
- Save your playback queue and position to the server so you can resume on another client.
- Ratings, favourites, bookmarks, lyrics (including spoken synced lyrics) and scrobbling.
- Create and edit playlists, including Navidrome smart playlists, and import or export playlist files.
- Downloads, sharing, internet radio, podcasts and jukebox playback, where supported by your server.
- Manage multiple servers and administer Navidrome without having to use its web interface for every task.
- Customisable keyboard shortcuts, media controls and Windows global shortcuts.

## Getting started

There are no published releases at the time of writing. To try Shanty now, follow the [build instructions](docs/building.md). Once releases are published, they will be available from [GitHub Releases](https://github.com/kieranlittle667/shanty/releases).

Open Shanty, press Ctrl+Shift+N (Command+Shift+N on macOS), choose **Sign in to a server**, and enter your server address and credentials.

Press F1 to open the user guide from within the app.

## Documentation

- [User guide](docs/guide.md) — connecting, navigating, playback, settings and troubleshooting.
- [Building and testing](docs/building.md) — dependencies, local builds and packaging.
- [Server API support](docs/api.md) — supported features and limitations.
- [Architecture](docs/architecture.md) — where to find things in the code.
- [Contributing](CONTRIBUTING.md) — reporting bugs and submitting changes.
- [Security](SECURITY.md) — credentials, connections, updates and reporting vulnerabilities.
- [Releasing](docs/releasing.md) — packaging, signing and publishing.
- [Credits](docs/credits.md) — the libraries and people behind the app.

## Privacy and security

Shanty doesn't collect telemetry. It connects to your music server, internet radio stations when you play them, and GitHub when checking for updates in builds that support them.

Passwords and API keys are stored in your operating system's credential store. HTTPS is the default, certificate verification cannot be disabled, and updates are checked against a built-in Minisign public key. See the [security documentation](SECURITY.md) for the limitations of these protections.

## About the project

I've co-authored Shanty with Anthropic's Claude Sonnet 5.5 using Claude Code. The documentation was rewritten with help from OpenAI's GPT-6.2.

AI has been used extensively during development, including writing code and tests. I've been testing the app myself, but that doesn't mean every line of code has been independently reviewed. Bug reports and contributions are welcome.

## Licence

Shanty is licensed under the [MIT licence](LICENSE). Its dependencies have their own licences, included in the packaged `THIRD-PARTY-LICENSES.txt` file. See [credits](docs/credits.md) for details.
