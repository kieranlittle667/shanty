# Shanty

Shanty is an accessible music player for [Navidrome](https://www.navidrome.org/) and other Subsonic and OpenSubsonic servers. It runs on Windows, macOS and Linux and is written in Rust using [wxDragon](https://github.com/AllenDang/wxDragon).

Shanty has been fully tested with NVDA on Windows. Testing on macOS is ongoing.

## Features

- Browse and search your music library.
- Gapless playback, ReplayGain, shuffle, repeat and a sleep timer.
- Queue synchronisation, playlists, ratings, favourites and bookmarks.
- Lyrics, scrobbling, internet radio, podcasts, downloads and sharing.
- Multiple server profiles and Navidrome administration.
- Customisable keyboard shortcuts, media keys and global shortcuts on Windows.

Some features depend on your server. See [server API support](docs/api.md).

## Download and use

- [Releases](https://github.com/kieranlittle667/shanty/releases)
- [User guide](docs/guide.md) (also available by pressing F1 in Shanty)
- [Report a bug or request a feature](https://github.com/kieranlittle667/shanty/issues)

If no release is available, you can [build Shanty from source](docs/building.md).

## Development

- [Building and testing](docs/building.md)
- [Architecture](docs/architecture.md)
- [Contributing](CONTRIBUTING.md)
- [Releasing](docs/releasing.md)
- [Security](SECURITY.md)

## Credits and licence

Shanty was co-authored by Kieran Little and Claude Sonnet 5.5. Documentation was written with help from GPT-6.2.

Thanks to the developers of the libraries used by Shanty. See [credits](docs/credits.md).

Licensed under the [MIT licence](LICENSE).
