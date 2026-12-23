# Shanty

Shanty is an accessible music player for [Navidrome](https://www.navidrome.org/) and other Subsonic and OpenSubsonic servers. It runs on Windows, macOS and Linux and is written in Rust using [wxDragon](https://github.com/AllenDang/wxDragon).

I've tested Shanty with NVDA on Windows and VoiceOver on macOS.

## Features

- Browse and search your music library.
- Browse UPnP and DLNA media servers by folder.
- Gapless playback, optional crossfade, ReplayGain, shuffle, repeat and a sleep timer.
- Queue synchronisation, playlists, ratings, favourites and bookmarks.
- Lyrics, scrobbling, internet radio, podcasts, downloads and sharing.
- Multiple server profiles and Navidrome administration.
- Customisable keyboard shortcuts, media keys and global shortcuts on Windows.

Some features depend on your server. See [server API support](docs/api.md).

## Screenshots

These show Shanty on Windows with a made-up music library.

### Browsing albums

![Shanty's main window. On the left is a list of sections with Albums selected. On the right are four albums, each with its artist, year and number of songs. Below are the Now playing list, which says nothing is playing, and the Previous song, Play and Next song buttons.](docs/images/albums.png)

### Playing a song

![The six songs of an album, each with its number, title, artist, album and length. The second song, Lantern on the Quay, is playing. The Now playing list gives its title, artist and album, then says shuffle is off, repeat is off and the volume is 40.](docs/images/now-playing.png)

### Changing keyboard shortcuts

![The keyboard shortcuts window, with tabs for shortcuts in Shanty and from any program. A list pairs each command with its keys, such as Play or pause with Control P and Next song with Control Right. Below are buttons to set, clear or reset shortcuts.](docs/images/keyboard-shortcuts.png)

## Download and use

- [Releases](https://github.com/kieranlittle667/shanty/releases)
- [User guide](docs/guide.md) (also available by pressing F1 in Shanty)
- [Report a bug or request a feature](https://github.com/kieranlittle667/shanty/issues)

On Apple silicon, download `shanty-macos-arm64.dmg`. Open the disk image and copy Shanty to Applications.

## Development

- [Building and testing](docs/building.md)
- [Architecture](docs/architecture.md)
- [Contributing](CONTRIBUTING.md)
- [Releasing](docs/releasing.md)
- [Security](SECURITY.md)

## Credits and licence

Shanty was co-authored with Claude Sonnet 5.5. Documentation was written with help from GPT-6.2.

Thanks to the developers of the libraries used by Shanty. See [credits](docs/credits.md).

Licensed under the [MIT licence](LICENSE).
