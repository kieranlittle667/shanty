# Shanty user guide

Shanty is an accessible music player for Navidrome and other Subsonic and OpenSubsonic servers.

## Contents

- [Getting started](#getting-started)
- [Server settings](#server-settings)
- [Media servers](#media-servers)
- [Main window](#main-window)
- [Keyboard shortcuts](#keyboard-shortcuts)
- [Playing music](#playing-music)
- [Playing on other devices](#playing-on-other-devices)
- [Queue](#queue)
- [Playlists](#playlists)
- [Library and item commands](#library-and-item-commands)
- [Downloads and shares](#downloads-and-shares)
- [Internet radio, podcasts and jukebox](#internet-radio-podcasts-and-jukebox)
- [Server administration](#server-administration)
- [Controlling Shanty from outside](#controlling-shanty-from-outside)
- [Settings](#settings)
- [Global shortcuts](#global-shortcuts)
- [macOS notes](#macos-notes)
- [Updates](#updates)
- [Application files](#application-files)
- [Troubleshooting](#troubleshooting)
- [Reporting a problem](#reporting-a-problem)

## Getting started

1. Open Shanty.
2. Press Ctrl+Shift+N (Command+Shift+N on Mac) or open File > Servers.
3. Choose **Sign in to a server** and enter your server address, username and password or API key.
4. Confirm the dialog to connect.
5. Press Ctrl+Shift+T to open Artists, choose an artist and press Enter. Choose an album and press Enter to view its songs.
6. Select a song and press Enter to start playback, or press Ctrl+Enter on the album to play it directly.
7. Press Ctrl+P to pause or resume, Ctrl+I to hear the current song, or Ctrl+Shift+K to open the queue.

Use Tab and Shift+Tab to move between controls, F6 to move between panes, and Shift+F10 or the Item menu for commands available on the selected item.

## Server settings

Open File > Servers (Ctrl+Shift+N). Choose **Add a server** if you already have a server configured, then **Sign in to a server**. The fields are:

* **Name for this server** is only for you. Leave it empty to use the host name.
* **Address** is what you would type into a browser, such as `music.example.com`. Shanty adds `https://`. If your server is under a path, include it: `example.com/music`.
* **Sign in with** is normally **Password**. Choose **API key** if your server gave you one. **Password sent as it is** is for the few servers that can't check a normal sign-in, such as some LDAP setups, and needs `https`.
* **User name**: enter the username you normally use to sign in to your music server. This is not required when using an API key.
* **Password or API key**: enter the credential for the sign-in method you've selected. When editing an existing server, leave this blank to keep the saved credential unless the address or sign-in method has changed.
* **Allow an unencrypted connection** permits plain `http` to another computer. Anyone on the network between you and the server can then read your sign-in and see what you play. An address on your own computer, such as `http://localhost:4533`, doesn't need it.

Confirm the dialog to save the profile and connect.

Your password or key is kept by the operating system: Windows Credential Manager, the macOS Keychain, or the Secret Service on Linux. It is not written to Shanty's settings.

You can add several servers. Press Ctrl+Shift+N, select a saved server, then choose Connect, Edit or Remove. Removing a server from Shanty does not delete anything on the server.

### Switching between servers

1. Press Ctrl+Shift+E (Command+Shift+E on Mac), or open File > Switch server.
2. Choose a server and press Enter. The list starts on the server after the one in use, so with two servers you only need to press Enter.

Switching stops the music and clears the queue. If **Keep the queue on the server** is on in Settings, a Navidrome or Subsonic queue comes back when you return to that server. A media server can't keep a queue.

### New Navidrome servers

For a new Navidrome installation with no users, choose **Set up a brand new Navidrome server** to create its administrator.

## Media servers

Shanty can browse a UPnP or DLNA media server on your network by folder, such as Media Server on a Synology NAS. This helps when tags are wrong or missing, as an album stays together if its files are in one folder.

To add one:

1. Press Ctrl+Shift+N (Command+Shift+N on Mac). Choose **Add a server** if you already have one.
2. Choose **Find a media server on this network**. Shanty looks for a few seconds.
3. Choose the server and press Enter. There is no sign-in.

The sections are:

* **Queue** and **History**, as for other servers.
* **Folders**: your music folders. Press Enter to open a folder and Backspace to go back. You can also go back by pressing Enter on **.. up a level**, above the first item in a folder. Press Ctrl+Enter on a folder to play everything in it, including the folders inside it.
* **Random albums**: up to 50 albums picked at random. Press F5 for another 50.
* **Whole server**: everything the server lists, such as its own lists of artists and genres.

You can play on this computer or [on another device](#playing-on-other-devices), and use the queue, shuffle, downloads and Mix into the queue as usual.

Search (Ctrl+F) finds folders by name and songs by title, artist or album. Media servers can't search or pick at random themselves, so Shanty reads the folders when you first connect and again once a day. It takes about half a minute for 50,000 songs on a wired network. To read them again after adding music, choose Server > Scan the library.

For random albums, an album is a folder with at least three songs and no other albums inside it. Folders named CD1, Disc 2 and so on count as part of the album they're in.

Limitations:

* Stars, ratings, playlists, lyrics, scrobbling and cover art aren't available.
* Shanty plays the original files, as a media server can't convert them. A format it can't play, such as WMA, may still work on another device.
* Folders, Random albums and Search need a server that has a list of folders, with "folder" in its name. Otherwise, Folders shows everything the server lists, and the other two don't work.

## Main window

The main window contains:

1. **Sections**: Queue, History, Artists, Albums, Playlists, Songs, Genres, Starred, Folders, Internet radio, Podcasts, Bookmarks, Shares, Now playing and Jukebox. Administrators also get Administration.
2. **The list**: whatever is open in the chosen section.
3. **Now playing**: the song, artist, album, and the shuffle, repeat and volume settings, one per line.
4. **Previous song**, **Play** and **Next song** buttons, and the **Volume** slider.

The window title shows the current song, and messages also appear in the status bar. The status bar also gives the playing song's format, such as "FLAC, 44.1 kHz, 16-bit, stereo, 920 kbps", and says when the server is converting it. With NVDA, press NVDA+End to hear the status bar. Internet radio shows no format.

"Now playing" has two meanings. The lines under the list are what *you* are playing. The Now playing *section* shows what everyone on the server is listening to.

## Keyboard shortcuts

These are the default shortcuts. Change them from File > Keyboard shortcuts. On Mac, use Command instead of Ctrl and Option instead of Alt unless noted. See [macOS notes](#macos-notes).

### Navigation

| Action | Windows / Linux | Mac |
|---|---|---|
| Move between controls | Tab / Shift+Tab | Tab / Shift+Tab |
| Next pane | F6 | F6 |
| Move in a list | Arrow keys, Home, End, Page Up, Page Down | Same |
| Jump to a matching item | Type letters | Same |
| Open selected item | Enter | Return |
| Go back | Backspace / Alt+Left | Delete / Command+Left Bracket / Option+Left |
| Copy songs | Ctrl+C | Command+C |
| Paste songs | Ctrl+V | Command+V |
| Item context menu | Applications key / Shift+F10 | Shift+F10 or Item menu |
| Refresh | F5 | F5 |
| Search | Ctrl+F | Command+F |
| Focus the list | Ctrl+Shift+L | Command+Shift+L |
| Queue | Ctrl+Shift+K | Command+Shift+K |
| Go to the playing song | Ctrl+Shift+G | Command+Shift+G |
| Artists | Ctrl+Shift+T | Command+Shift+T |
| Albums | Ctrl+Shift+U | Command+Shift+U |
| Playlists | Ctrl+Shift+P | Command+Shift+P |
| Choose a library | Ctrl+Shift+F | Command+Shift+F |
| Switch server | Ctrl+Shift+E | Command+Shift+E |

### Playback

| Action | Windows / Linux | Mac |
|---|---|---|
| Play or pause | Space / Ctrl+P | Space / Command+P |
| Stop | Ctrl+. | Command+. |
| Previous song | Ctrl+Left | Command+Left |
| Next song | Ctrl+Right | Command+Right |
| Seek back | Ctrl+Shift+Left | Command+Shift+Left |
| Seek forward | Ctrl+Shift+Right | Command+Shift+Right |
| Go to time | Ctrl+J | Command+J |
| Volume up / down | Ctrl+Up / Down | Command+Up / Down |
| Mute | Ctrl+0 | Command+0 |
| Shuffle | Ctrl+U | Command+U |
| Play a random album | Ctrl+Shift+Y | Command+Shift+Y |
| Repeat | Ctrl+R | Command+R |
| Say what is playing | Ctrl+I | Command+I |
| Say elapsed and remaining time | Ctrl+T | Command+T |
| Lyrics | Ctrl+L | Command+L |
| Bookmark current position | Ctrl+B | Command+B |
| Play on another device | Ctrl+Shift+O | Command+Shift+O |

### Item commands

| Action | Windows / Linux | Mac |
|---|---|---|
| Play selected item | Ctrl+Enter | Command+Return |
| Play next | Ctrl+Shift+Enter | Command+Shift+Return |
| Add to queue | Ctrl+E | Command+E |
| Add to playlist | Ctrl+Shift+A | Command+Shift+A |
| Star or unstar | Ctrl+S | Command+S |
| Rate 1–5 stars | Ctrl+1–5 | Command+1–5 |
| Remove rating | Ctrl+Shift+0 | Command+Shift+0 |
| Go to artist | Ctrl+Shift+R | Command+Shift+R |
| Go to album | Ctrl+Shift+B | Command+Shift+B |
| Similar songs | Ctrl+Shift+M | Command+Shift+M |
| Add to jukebox | Ctrl+Shift+J | Command+Shift+J |
| Download | Ctrl+Shift+D | Command+Shift+D |
| Share | Ctrl+Shift+S | Command+Shift+S |
| Copy link | Ctrl+Shift+C | Command+Shift+C |
| Properties | Alt+Enter | Option+Return |
| Information from the web | Ctrl+Shift+I | Command+Shift+I |
| New item | Ctrl+N | Command+N |
| Edit | F2 | F2 |
| Delete or remove | Delete | Command+Delete |
| Move up / down | Alt+Up / Down | Option+Up / Down |

### Application commands

| Action | Windows / Linux | Mac |
|---|---|---|
| Servers | Ctrl+Shift+N | Command+Shift+N |
| Settings | Ctrl+, | Command+, |
| User guide | F1 | F1 |
| Check for updates | Shift+F1 | Shift+F1 |
| Exit | Ctrl+Q | Command+Q |

## Playing music

Press Enter on a song to play it and queue the remaining songs in the current list. Press Ctrl+Enter on an album, artist, genre or playlist to play it without opening it.

Previous song restarts the current song if more than three seconds have elapsed. Use Ctrl+J to enter a position such as `1:30`. Repeat cycles between off, the queue and the current song.

Shanty supports gapless playback and system media controls. MP3, AAC, ALAC, FLAC, Vorbis and PCM are decoded locally. Other formats, including Opus, require server-side transcoding to MP3.

### Sleep timer

Open Playback > Sleep timer and choose Off, 15, 30, 45, 60 or 90 minutes, or At the end of this song.

## Playing on other devices

Shanty can send music to a network speaker, receiver or television that supports UPnP or DLNA. This includes HEOS, MusicCast and many others. AirPlay and Google Cast are not supported yet.

1. Press Ctrl+Shift+O (Command+Shift+O on Mac), or open Playback > Play on another device. Shanty looks for a few seconds.
2. Choose a player and press Enter. What is playing carries on from the same place on that player.
3. To come back, open the same dialog and choose **This computer**. Shanty also returns to this computer each time it starts.

The Now playing list says "playing on" and the player's name while this is on.

How it works: the player cannot sign in to your server, so Shanty fetches each song and serves it to that one player over your local network. The server's address and your sign-in details never reach the player. Songs are served at addresses that can't be guessed, only to the player's own address, and only while they are needed. This computer therefore has to stay on and connected while the music plays.

- The first time, Windows or your firewall may ask whether to let Shanty accept connections. Allow it on private networks. Without that the player can't fetch songs.
- The player and this computer must be on the same network. Players on another network or VLAN won't be found. With a VPN, such as a Tailscale exit node, allow local network access. Shanty can still find Sonos, Denon and Marantz players, and any that answer a broadcast search, but others may be missed.
- Pausing, playing or stopping on the player itself is followed. If a song is stopped part way through, Shanty waits instead of moving to the next one. Press Ctrl+P to carry on from the same place.
- Volume changes (Ctrl+Up and Ctrl+Down) change the player's own volume. ReplayGain, making songs the same volume, crossfade and the sound output setting don't apply, because the player does the playing.
- If the player accepts the next song in advance, albums play without gaps. Otherwise there may be a short pause between songs.
- Skipping within a song works with original files. For files the server converts, Shanty asks the server to start from the new position, which takes a moment.
- Players differ in the formats they accept. If a song won't play, Shanty tries once more with a converted copy, as it does on this computer.
- A player in standby can take a while to wake, and Shanty waits up to half a minute for it. If it never responds, Shanty stays on that song. Press Play to try again.

## Queue

- Press Ctrl+E on an item to add it to the end of the queue, or Ctrl+Shift+Enter to play it next.
- To play a playlist in random order, select it and choose Play shuffled from the context menu or the Item menu. Shanty turns shuffle on and starts from a random song. It works on albums, artists, genres and folders too, and on a song it shuffles the whole list the song is in. It has no keyboard shortcut unless you set one in Keyboard shortcuts.
- To weave another playlist into what is queued, select it and open Item > Mix into the queue. Shanty asks how many songs, picks that many at random and spreads them evenly through the songs still waiting, leaving the playing song and the order of the rest alone. Songs already in the queue aren't added again. It works on albums, artists and genres too, and has no keyboard shortcut unless you set one in Keyboard shortcuts.
- Press Ctrl+Shift+K to open the queue. It lists the playing song, then what comes next. Select a song and use Delete to remove it or Alt+Up and Alt+Down to change its position. After removing a song, Shanty says which one you're now on.
- Press Ctrl+Shift+G to go to the playing song from anywhere.
- **History**, below Queue in the sections list, lists what you've played, most recent first. Press Enter to play one again without losing the queue. It's cleared when you close Shanty.
- The queue shows 100 songs and says how many more follow. All of them still play. Change the number with **Songs shown in the queue** in Settings.
- Shuffle (Ctrl+U) reorders the queue, as Apple Music does: the song playing stays first and the rest follow at random, so the queue lists the songs in the order they will play. Turning it off puts the songs back in their original order. Songs you add while it is on are put back in their place too.
- Open Playback > Clear the queue to remove all queued songs, or Playback > Save the queue as a playlist to keep it as a playlist.

With **Keep the queue on the server** enabled, Shanty saves the queue and playback position and restores them on connection. Press Space to resume. Use Playback > Fetch the queue saved on the server to retrieve a queue saved by another client.

## Playlists

To copy songs from one place to another:

1. Select a song, album, artist or playlist and press Ctrl+C (Command+C on a Mac).
2. Open the queue or a playlist and select the row the songs should follow.
3. Press Ctrl+V (Command+V).

On an empty queue or playlist, the songs are simply added. Copied songs are only pasted within Shanty.

In the Playlists section, Ctrl+N makes a playlist, F2 renames it or makes it public, and Delete removes it. Inside a playlist, Delete removes a song and Alt+Up or Alt+Down moves it.

On Navidrome you can also make a **smart playlist** by entering rules as JSON when you create it. For example, songs rated four or more:

```
{"all": [{"gt": {"rating": 3}}], "sort": "title"}
```

The fields and operators are described in [Navidrome's documentation](https://www.navidrome.org/docs/usage/smartplaylists/). **Import a playlist file** in the Server menu takes M3U and Navidrome's `.nsp` files.

## Library and item commands

Use Ctrl+F to search, or choose a section to browse. Each section remembers its position. Press Enter on a section in the sections list to start again at its top. For long lists, select **More results** and press Enter to load the next 500 rows. Use Go > Albums by year to filter albums.

### Choosing a library

If your account can use more than one library on the server, Go > Choose a library (Ctrl+Shift+F, or Command+Shift+F on a Mac) lets you browse just one of them, or all of them together. The command only appears in the Go menu when there's more than one library.

The choice applies to Artists, Albums, Starred, random songs, a genre's songs, Search and Folders, and the list heading says which library you're in, for example "Artists in Audiobooks". Playing a whole genre keeps to the chosen library too. Playlists, internet radio and podcasts aren't tied to a library, so they always show everything. Shanty remembers the choice for each server.

The Item menu and context menu provide actions for the selected item. Depending on the item and server, these include starring, rating, similar songs, artist information, file tags, streaming information, playlist membership, cover art, uploading or removing pictures and refreshing metadata.

## Downloads and shares

Press Ctrl+Shift+D to download the selected item. Downloads go to the Shanty folder in your Downloads folder unless changed in Settings. Existing files are not overwritten. Non-audio and non-video files receive a .download extension. Use File > Cancel downloads to cancel.

Press Ctrl+Shift+S to share an item and copy its link. Anyone with the link can listen without signing in. To have it stop working, enter a number of days under **Expires after this many days**. In Shares, select a share and press Ctrl+Shift+C to copy its link.

## Internet radio, podcasts and jukebox

Open the relevant section. Ctrl+N creates a station or podcast subscription, F2 edits an item where available, and Delete removes it. Use the Item menu for available actions. HLS radio streams are not supported.

Use Ctrl+Shift+J to send an item to the jukebox. The Server menu contains jukebox playback, shuffle, clear and volume commands, and podcast refresh. Jukebox audio plays through the server's speakers.

Podcasts, chat and jukebox support depend on the server. Navidrome does not implement podcasts or chat, and jukebox must be enabled by its administrator.

## Server administration

The **Server** menu has server information, library scans, changing your password, and, for Navidrome, creating API keys, approving a Quick Connect code and linking ListenBrainz.

**Quick Connect** lets another device sign in as you. Only approve a code you started yourself.

Administrators on Navidrome get an **Administration** section for users, players, libraries, transcoding, plugins, missing files, tags and listening history. F2 edits, Ctrl+N creates, Delete removes, and Ctrl+F filters by name.

## Controlling Shanty from outside

Media keys and the system's now-playing panel (Control Centre on a Mac) show what is playing and control it.

With Airfoil on a Mac, start Shanty once, then restart Airfoil and choose Shanty as the source. Airfoil gets the title, artist, album and cover, and Airfoil Satellite on another device can play, pause and skip. The first time, macOS may ask whether to let Airfoil control or read from other things: allow it.

You can also control a running copy from a terminal or over SSH:

```
/Applications/Shanty.app/Contents/MacOS/Shanty --play-pause
```

The options are `--play-pause`, `--play`, `--pause`, `--next`, `--previous`, `--stop`, `--volume-up` and `--volume-down`.

## Settings

Open File > Settings (Ctrl+,). The available settings are:

* **Highest bit rate**: have the server convert to MP3 to save data.
* **Even out loudness with ReplayGain**, by song or by album. This needs ReplayGain tags in your files.
* **Make all songs the same volume**: off, Quiet, Medium or Loud. Shanty measures how loud each song is and plays them all at that level, so a badly recorded quiet song is brought up to match the rest. Quiet and loud are about 4 dB either side of Medium. It doesn't change the sound of a song, only its volume, but a quiet recording that would have to be raised past full scale has its loudest peaks eased down so it can't distort. A song is measured the first time it plays, which can delay it for a moment, and the result is remembered in `loudness.jsonl` in Shanty's settings folder. The setting takes effect from the next song and replaces ReplayGain while it is on. It doesn't apply to radio, or to players on the network.
* **Crossfade between songs**: off, or 2 to 12 seconds. With it on, the next song fades in as the current one fades out, so albums meant to play gapless will blend instead. It needs the song's length from the server, so it is skipped for radio and anything without one, and when you skip or pick a song yourself the change is immediate.
* **Scrobble**: record what you listen to.
* **Keep the queue on the server**: save and restore the queue and playback position. On by default.
* **Announce each new song**: speak track changes. Off by default.
* **Speak synced lyrics as they are sung**: announce timed lyrics during playback.
* **Ask before deleting**: request confirmation before deletion.
* **Check for updates when Shanty starts**, shown only in copies that can update.
* **Seek step in seconds**: defaults to 10 seconds; valid values are 1–600.
* **Volume step in percent**: how far Ctrl+Up and Ctrl+Down move; defaults to 5%, valid values are 1–50. The **Volume** slider next to the playback buttons moves in steps of 1% with the arrow keys and 10% with Page Up and Page Down.
* **Songs shown in the queue**: 25 to 1000, or all of them. Defaults to 100.
* **Download folder**: leave blank to use the Shanty folder in Downloads.
* **Log detail**: Off, Errors, Warnings, Information or Debugging.
* **Use keyboard shortcuts from any program**: Windows only; enables the global shortcuts described below.

**Sound output**, also in the File menu, chooses which device plays.

## Global shortcuts

Open File > Keyboard shortcuts. The In Shanty tab lets you change menu command shortcuts. The menus show the shortcuts currently assigned.

On Windows there is a second tab, **From any program**, for shortcuts that work while you are doing something else. Turn them on in Settings first. They start as:

| Key | What it does |
|---|---|
| Ctrl+Alt+Shift+P | Play or pause |
| Ctrl+Alt+Shift+Left, Right | Previous or next song |
| Ctrl+Alt+Shift+Up, Down | Volume |
| Ctrl+Alt+Shift+I | Say what is playing |

## macOS notes

Shanty has been tested with VoiceOver on macOS. Use the menus if a keyboard shortcut does not work as expected.

Hold Fn with F1, F2, F5 and F6 unless your keyboard is set to use them as ordinary function keys.

The key labelled Delete goes **back**, as Backspace does elsewhere. Use Command+Delete to delete or remove something.

The Queue shortcut is Command+Shift+K. Quitting is Command+Q.

## Updates

**Help, Check for updates** (Shift+F1) looks for a newer version. If there is one, a window shows what's new and asks whether to install it. The download is checked against Shanty's signing key before anything is changed. Shanty then closes, updates and starts again.

On a Mac, Shanty also checks that the update has the right version and a Developer ID signature from Shanty's Apple developer team. When Shanty reopens, it tells you which version you now have. Keep Shanty in Applications or your own Applications folder. A copy running from a disk image or a temporary location can't update itself.

Copies built without a releases address say that they can't check.

**Help, Credits and licences** names what Shanty is built from.

## Application files

| How you run it | Settings and log folder |
|---|---|
| Unpacked from the Windows zip or Linux archive | Beside the program |
| Installed with the Windows installer | `%APPDATA%\Shanty` |
| Mac app | `~/Library/Application Support/Shanty` |

**Help, Open the settings and log folder** opens it. To keep settings somewhere else, set the `SHANTY_CONFIG_DIR` environment variable.

Passwords and keys are never written to the log. It can include error messages from your server and file paths on your computer, so read one through before you send it to someone.

## Troubleshooting

**The certificate wasn't accepted.** Shanty trusts what your operating system trusts, and there is no option to ignore a bad certificate. If your server uses your own certificate authority, install its certificate on this computer.

**The server redirected.** Enter the address it redirects to. Shanty doesn't follow redirects when signing in, so that your password isn't sent somewhere you didn't choose.

**Sign-in failed with a server that works elsewhere.** Check the username, password and server address. If it uses LDAP or a similar system, try **Password sent as it is** over HTTPS only.

**Shanty says it couldn't read its settings.** Another program may have the file open, or it may be damaged. Close Shanty and open it again. If you add a server or change a setting instead, Shanty keeps the old file as `settings.old.json` in the settings folder and starts a new one. To go back to it, close Shanty, delete `settings.json` and rename the old file to `settings.json`.

**A station won't play.** Stations that use HLS aren't supported.

**Play on another device finds nothing, or a player is found but stays silent.** Check that the player is on and on the same network, that your firewall allows Shanty on private networks, and that any VPN allows local network access.

**Administration is missing on Navidrome.** You need an administrator account. Sign in with a password rather than an API key: an API key only gives access to the Subsonic API.

## Reporting a problem

If something isn't working, please [raise an issue on GitHub](https://github.com/kieranlittle667/shanty/issues). Include your Shanty version (Help > About Shanty), operating system, screen reader and server version where relevant. Explain what you were doing, the keys you pressed and what your screen reader announced. If you include logs, remove personal information and credentials first.
