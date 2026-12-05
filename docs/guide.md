# Shanty user guide

Shanty plays music from a Navidrome server, or any other server that speaks the Subsonic or OpenSubsonic API. It's designed to be used with a screen reader and a keyboard. I've fully tested Shanty with NVDA on Windows. Testing on macOS is ongoing; JAWS, Narrator and Orca have not been confirmed.

The shortcuts in this guide are the defaults. On macOS, use Command in place of Ctrl and Option in place of Alt unless stated otherwise. See [Using a Mac](#using-a-mac). You can also use the menus if a shortcut conflicts with your screen reader.

## Connecting to your server

You'll need an existing Subsonic-compatible server and an account on it. Shanty is a client, not a music server.

1. Open Shanty.
2. Press Ctrl+Shift+N (File > Servers).
3. Choose **Sign in to a server**. If you've already added a server, choose **Add a server** first.
4. Fill in the following fields, using Tab and Shift+Tab to move between them.

* **Name for this server** is only for you. Leave it empty to use the host name.
* **Address** is what you would type into a browser, such as `music.example.com`. Shanty adds `https://`. If your server is under a path, include it: `example.com/music`.
* **Sign in with** is normally **Password**. Choose **API key** if your server gave you one. **Password sent as it is** is for the few servers that can't check a normal sign-in, such as some LDAP setups, and needs `https`.
* **User name**: enter the username you normally use to sign in to your music server. This is not required when using an API key.
* **Password or API key**: enter the credential for the sign-in method you've selected. When editing an existing server, leave this blank to keep the saved credential unless the address or sign-in method has changed.
* **Allow an unencrypted connection** permits plain `http` to another computer. Anyone on the network between you and the server can then read your sign-in and see what you play. An address on your own computer, such as `http://localhost:4533`, doesn't need it.

5. Confirm the dialog. Shanty saves the profile and attempts to connect.

Your password or key is kept by the operating system: Windows Credential Manager, the macOS Keychain, or the Secret Service on Linux. It is not written to Shanty's settings.

You can add several servers. Press Ctrl+Shift+N, select a saved server, then choose Connect, Edit or Remove. Removing a server from Shanty does not delete anything on the server.

For a new Navidrome installation with no users, choose **Set up a brand new Navidrome server** to create its administrator.

## Getting around the main window

You don't need to use a mouse. Tab and Shift+Tab move between controls. F6 cycles between the main panes. The main controls are:

1. **Sections**: Queue, Artists, Albums, Playlists, Songs, Genres, Starred, Folders, Internet radio, Podcasts, Bookmarks, Shares, Now playing and Jukebox. Administrators also get Administration.
2. **The list**: whatever is open in the chosen section.
3. **Now playing**: the song, artist, album, and the shuffle, repeat and volume settings, one per line.
4. **Previous song**, **Play** and **Next song** buttons.

The window title shows the current song, and messages also appear in the status bar.

"Now playing" has two meanings. The lines under the list are what *you* are playing. The Now playing *section* shows what everyone on the server is listening to.

## Browsing your library

| Key | What it does |
|---|---|
| Up, Down, Home, End, Page Up, Page Down | Move in a list |
| Letters | Jump to a matching row |
| Enter | Open an artist, album, playlist or folder, or play a song |
| Backspace or Alt+Left | Go back |
| Applications key or Shift+F10 | Menu of everything you can do with the row |
| F5 | Fetch the list again |
| Ctrl+Shift+L | Go to the list |
| Ctrl+Shift+K, T, U, P | Queue, Artists, Albums, Playlists |

Each section remembers where you were. Long lists are fetched 500 rows at a time; press Enter on **More results** at the end for the next 500.

To find and play an album, press Ctrl+Shift+T, select an artist and press Enter. Select an album and press Enter to browse its songs, or Ctrl+Enter to play the album directly. Press Alt+Left to go back. Use Ctrl+F to search instead.

## Playing music

Pressing Enter on a song plays it and queues the rest of the list after it. To play an album, artist, playlist or genre without opening it, use Ctrl+Enter.

| Key | What it does |
|---|---|
| Space | Play or pause (also Ctrl+P) |
| Ctrl+. | Stop |
| Ctrl+Left, Ctrl+Right | Previous or next song. Previous restarts the song if it is more than 3 seconds in |
| Ctrl+Shift+Left, Ctrl+Shift+Right | Seek back or forward |
| Ctrl+J | Go to a time, such as `1:30` |
| Ctrl+Up, Ctrl+Down | Volume |
| Ctrl+0 | Mute |
| Ctrl+U | Shuffle |
| Ctrl+R | Repeat: off, the queue, or the current song |
| Ctrl+I | Say what is playing |
| Ctrl+T | Say the time played and left |
| Ctrl+L | Lyrics |
| Ctrl+B | Bookmark this position |

Shanty supports gapless playback, media keys and the operating system's media controls. These features can behave differently depending on your platform and audio setup.

Shanty plays MP3, AAC, ALAC, FLAC, Vorbis and PCM audio itself. Other formats, including Opus, are converted by the server to MP3 as they play. Your server needs to have transcoding available for that, which Navidrome does when FFmpeg is installed.

### The queue

| Key | What it does |
|---|---|
| Ctrl+E | Add the selected item to the end |
| Ctrl+Shift+Enter | Play it next |
| Delete | Remove the selected song from the queue |
| Alt+Up, Alt+Down | Move it |

The Playback menu can clear the queue or save it as a playlist.

With **Keep the queue on the server** turned on, Shanty saves the queue and your place in it, and restores it when you connect. Press Space to carry on. **Fetch the queue saved on the server** picks up what another app saved.

### Sleep timer

In the Playback menu. It pauses after 15 to 90 minutes, or at the end of the current song.

## Working with songs, albums and other items

| Key | What it does |
|---|---|
| Ctrl+S | Star or unstar |
| Ctrl+1 to Ctrl+5 | Rate. Ctrl+Shift+0 removes the rating |
| Ctrl+Shift+A | Add to a playlist |
| Ctrl+Shift+R, Ctrl+Shift+B | Go to the artist or the album |
| Ctrl+Shift+M | Similar songs |
| Ctrl+Shift+J | Add to the jukebox |
| Ctrl+Shift+D | Download |
| Ctrl+Shift+S | Share, and copy the link |
| Ctrl+Shift+C | Copy the link of a share, station or podcast |
| Alt+Enter | Properties |
| Ctrl+Shift+I | Biography or notes from the web |
| Ctrl+N | New playlist, station, podcast or bookmark, depending on where you are |
| F2 | Edit |
| Delete | Delete or remove |
| Ctrl+F | Search |

Anyone who has a share's link can listen without signing in. Give shares an expiry date if that matters.

The Item menu also has, where your server supports them: top songs by an artist, songs that sound similar, a sonic path from one song to another, which playlists hold a song, a file's tags, how a song would be streamed, saving cover art, changing pictures, and exporting a playlist as M3U.

### Downloads

Downloads go to a `Shanty` folder in your Downloads folder, unless you choose another in Settings. Existing files are never replaced. A file the server offers that isn't audio or video gets `.download` added to its name, so that it can't be run by accident. **Cancel downloads** is in the File menu.

## Playlists

In the Playlists section, Ctrl+N makes a playlist, F2 renames it or makes it public, and Delete removes it. Inside a playlist, Delete removes a song and Alt+Up or Alt+Down moves it.

On Navidrome you can also make a **smart playlist** by entering rules as JSON when you create it. For example, songs rated four or more:

```
{"all": [{"gt": {"rating": 3}}], "sort": "title"}
```

The fields and operators are described in [Navidrome's documentation](https://www.navidrome.org/docs/usage/smartplaylists/). **Import a playlist file** in the Server menu takes M3U and Navidrome's `.nsp` files.

## Managing your server

The **Server** menu has server information, library scans, changing your password, and, for Navidrome, creating API keys, approving a Quick Connect code and linking ListenBrainz.

**Quick Connect** lets another device sign in as you. Only approve a code you started yourself.

Administrators on Navidrome get an **Administration** section for users, players, libraries, transcoding, plugins, missing files, tags and listening history. F2 edits, Ctrl+N creates, Delete removes, and Ctrl+F filters by name.

Podcasts, chat and the jukebox depend on the server. Navidrome has no podcasts or chat, and its jukebox, which plays through the server's own speakers, is off unless the administrator turns it on. Shanty says so when you try one that isn't there.

## Settings

Open File > Settings (Ctrl+,). The available settings are:

* **Highest bit rate**: have the server convert to MP3 to save data.
* **Even out loudness with ReplayGain**, by song or by album. This needs ReplayGain tags in your files.
* **Scrobble**: record what you listen to.
* **Keep the queue on the server**.
* **Announce each new song**.
* **Speak synced lyrics as they are sung**.
* **Ask before deleting**.
* **Check for updates when Shanty starts**, shown only in copies that can update.
* **Seek step in seconds**: defaults to 10 seconds; valid values are 1–600.
* **Volume step in percent**: defaults to 5%; valid values are 1–50.
* **Download folder**.
* **Log detail**: Off, Errors, Warnings, Information or Debugging.
* **Use keyboard shortcuts from any program**: Windows only; enables the global shortcuts described below.

**Sound output**, also in the File menu, chooses which device plays.

## Keyboard shortcuts

Open File > Keyboard shortcuts. The In Shanty tab lets you change menu command shortcuts. The menus show the shortcuts currently assigned.

On Windows there is a second tab, **From any program**, for shortcuts that work while you are doing something else. Turn them on in Settings first. They start as:

| Key | What it does |
|---|---|
| Ctrl+Alt+Shift+P | Play or pause |
| Ctrl+Alt+Shift+Left, Right | Previous or next song |
| Ctrl+Alt+Shift+Up, Down | Volume |
| Ctrl+Alt+Shift+I | Say what is playing |

## Using a Mac

Testing on macOS is ongoing. Use the menus if a keyboard shortcut does not work as expected.

Hold Fn with F1, F2, F5 and F6 unless your keyboard is set to use them as ordinary function keys.

The key labelled Delete goes **back**, as Backspace does elsewhere. Use Command+Delete to delete or remove something.

The Queue shortcut is Command+Shift+K. Quitting is Command+Q.

## Updates

**Help, Check for updates** looks for a newer version. If there is one, a window shows what's new and asks whether to install it. The download is checked against Shanty's signing key before anything is changed. On Windows and Linux, Shanty then closes, updates and starts again. On a Mac, it opens the disk image: quit Shanty and drag the new version over the old one.

Copies built without a releases address say that they can't check.

**Help, Credits and licences** names what Shanty is built from.

## Where your files are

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

**A station won't play.** Stations that use HLS aren't supported.

**Administration is missing on Navidrome.** You need an administrator account. Sign in with a password rather than an API key: an API key only gives access to the Subsonic API.

## Reporting a problem

If something isn't working, please [raise an issue on GitHub](https://github.com/kieranlittle667/shanty/issues). Include your Shanty version (Help > About Shanty), operating system, screen reader and server version where relevant. Explain what you were doing, the keys you pressed and what your screen reader announced. If you include logs, remove personal information and credentials first.
