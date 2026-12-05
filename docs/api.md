# Server API support

## Subsonic and OpenSubsonic

The `shanty-api` crate implements OpenSubsonic endpoints, including features that Navidrome doesn't provide. Having an API method does not mean a feature is supported by every server. It uses form posts where the server offers `formPost`, and API keys where you choose them.

Most features are available in the desktop app. The following endpoints are not directly exposed in the interface:

| Endpoint | Why the app doesn't call it |
|---|---|
| `getArtistInfo`, `getAlbumInfo`, `getSimilarSongs`, `getStarred`, `search2` | The folder-based forms of `getArtistInfo2` and the others the app uses. `getAlbumList` and `search` are used, as fallbacks |
| `getAvatar` | Shanty shows no pictures. It can save cover art |
| `getVideoInfo`, `getCaptions`, `hls` | Shanty has no video player. A video can be listened to |
| `getTranscodeStream` | Shanty asks `getTranscodeDecision` for information, and streams with `stream` |
| `getPodcastEpisode` | Episodes come with their channel |

## Navidrome's own API

For features not available through Subsonic, Shanty uses Navidrome's `/api` and `/auth`, which are not documented as a stable public interface and may change between server versions. It needs a password sign-in; an API key can't use it.

The app uses it for administration (users and their libraries, players and API keys, libraries, transcoding, plugins, missing files, tags, listening history, configuration), smart playlists, M3U import and export, moving songs within a playlist, uploading pictures, refreshing metadata, file tags, which playlists hold a song, Quick Connect, ListenBrainz and Last.fm links, creating the first administrator, and live library scan events.

The library also has calls for Navidrome's own queue, adding to and removing from playlists, and its keep-alive and insights status. The app uses the Subsonic equivalents, or has no use for them.

## Not covered

* Navidrome's new `/api/v1`, which is off unless a server sets a development option.
* Navidrome's Jellyfin-compatible API, which exists for Jellyfin apps.
* Linking a Last.fm account, which happens in a web browser. Shanty can show the link and remove it.
* Editing smart playlist rules other than as JSON.

## Testing

Navidrome 0.65.0 is the only server tried. Podcasts, chat, the jukebox and Subsonic user management are written from the specification and have not been run against a server that supports them, so compatibility is not confirmed. Please include your server version when reporting problems.

## Further reading

- [OpenSubsonic specification](https://opensubsonic.netlify.app/)
- [Navidrome documentation](https://www.navidrome.org/docs/)
- [User guide](guide.md)
