//! Exercises every endpoint against a real server. It changes data, so only point it at a
//! throwaway one. Skipped unless these are set:
//!
//! * `SHANTY_TEST_URL`, such as `http://127.0.0.1:4533`
//! * `SHANTY_TEST_USER` and `SHANTY_TEST_PASSWORD`, an administrator. On a server with no users
//!   yet, they are created.

use std::{env, io::Read};

use serde_json::{Value, json};
use shanty_api::{
    AlbumQuery, Auth, Error, Result, ServerUrl, StreamOptions, Subsonic, Zeroizing,
    events::read_events,
    native::{Native, Page},
};

struct Report {
    failures: Vec<String>,
}

impl Report {
    /// Expects success.
    fn ok<T>(&mut self, name: &str, result: Result<T>) -> Option<T> {
        match result {
            Ok(value) => {
                println!("ok            {name}");
                Some(value)
            }
            Err(error) => {
                println!("FAILED        {name}: {error}");
                self.failures.push(format!("{name}: {error}"));
                None
            }
        }
    }

    /// For what this server may not have: success or a clean refusal both pass.
    fn optional<T>(&mut self, name: &str, result: Result<T>) {
        match result {
            Ok(_) => println!("ok            {name}"),
            Err(Error::NotSupported) => println!("not supported {name}"),
            Err(Error::Api { code, message }) => println!("refused       {name}: {message} ({code})"),
            Err(error) => {
                println!("FAILED        {name}: {error}");
                self.failures.push(format!("{name}: {error}"));
            }
        }
    }

    fn check(&mut self, name: &str, good: bool) {
        if good {
            println!("ok            {name}");
        } else {
            println!("FAILED        {name}");
            self.failures.push(name.to_owned());
        }
    }
}

fn read_all(media: shanty_api::MediaResponse) -> Result<usize> {
    let mut data = Vec::new();
    let mut reader = media.reader;
    reader.read_to_end(&mut data)?;
    Ok(data.len())
}

#[test]
fn every_endpoint() {
    let (Ok(url), Ok(user), Ok(password)) =
        (env::var("SHANTY_TEST_URL"), env::var("SHANTY_TEST_USER"), env::var("SHANTY_TEST_PASSWORD"))
    else {
        println!("SHANTY_TEST_URL, SHANTY_TEST_USER and SHANTY_TEST_PASSWORD aren't set; skipping");
        return;
    };
    let server = ServerUrl::parse(&url, false).expect("test address");
    let mut r = Report { failures: Vec::new() };

    let native = match Native::login(server.clone(), &user, &password) {
        Ok(native) => native,
        Err(_) => Native::create_admin(server.clone(), &user, &password).expect("sign in or create"),
    };
    let api = Subsonic::new(
        server.clone(),
        Auth::Token { username: user.clone(), password: Zeroizing::new(password.clone()) },
    )
    .expect("client");

    r.ok("connect", api.connect());
    r.check("formPost is used", api.supports("formPost"));
    let bad =
        Subsonic::new(server.clone(), Auth::Token { username: user.clone(), password: Zeroizing::new("wrong".into()) })
            .expect("client");
    r.check("wrong password is refused", bad.ping() == Err(Error::Unauthorized));

    r.ok("getLicense", api.get_license());
    r.ok("getOpenSubsonicExtensions", api.get_open_subsonic_extensions());
    r.optional("tokenInfo", api.token_info());
    let folders = r.ok("getMusicFolders", api.get_music_folders()).unwrap_or_default();
    let scan = r.ok("startScan", api.start_scan(true));
    drop(scan);
    for _ in 0..100 {
        std::thread::sleep(std::time::Duration::from_millis(200));
        if !api.get_scan_status().map(|s| s.scanning).unwrap_or(false) {
            break;
        }
    }
    r.ok("getScanStatus", api.get_scan_status());

    let artists = r.ok("getArtists", api.get_artists(None)).unwrap_or_default();
    r.check("artists were scanned", artists.len() >= 2);
    r.ok("getIndexes", api.get_indexes(folders.first().map(|f| f.id.as_str()), None));
    let artist_id = artists.first().map(|a| a.id.clone()).unwrap_or_default();
    let artist = r.ok("getArtist", api.get_artist(&artist_id)).unwrap_or_default();
    r.ok("getMusicDirectory", api.get_music_directory(&artist_id));
    let albums = r
        .ok(
            "getAlbumList2",
            api.get_album_list2(&AlbumQuery { kind: "alphabeticalByName".into(), size: 50, ..AlbumQuery::default() }),
        )
        .unwrap_or_default();
    for kind in ["random", "newest", "highest", "frequent", "recent", "alphabeticalByArtist", "starred"] {
        r.ok(
            &format!("getAlbumList2 {kind}"),
            api.get_album_list2(&AlbumQuery { kind: kind.into(), size: 10, ..AlbumQuery::default() }),
        );
    }
    r.ok(
        "getAlbumList byYear",
        api.get_album_list(&AlbumQuery {
            kind: "byYear".into(),
            size: 10,
            from_year: Some(1900),
            to_year: Some(2100),
            ..AlbumQuery::default()
        }),
    );
    r.ok(
        "getAlbumList byGenre",
        api.get_album_list(&AlbumQuery {
            kind: "byGenre".into(),
            size: 10,
            genre: Some("Pop".into()),
            ..AlbumQuery::default()
        }),
    );
    let album_id = albums.first().map(|a| a.id.clone()).unwrap_or_default();
    r.ok("getAlbum", api.get_album(&album_id));
    let found = r.ok("search3", api.search3("Tone", [10, 10, 20], [0, 0, 0], None)).unwrap_or_default();
    r.check("search finds songs", found.song.len() >= 5);
    r.ok("search2", api.search2("Tone", [10, 10, 20], [0, 0, 0], None));
    r.optional("search", api.search(None, None, Some("Tone"), None, 5, 0, None));
    let all_songs = api.search3("", [0, 0, 100], [0, 0, 0], None).map(|s| s.song).unwrap_or_default();
    r.check("empty search lists every song", all_songs.len() == 9);
    let by_title = |t: &str| all_songs.iter().find(|s| s.title == t).map(|s| s.id.clone()).unwrap_or_default();
    let low = by_title("Low Tone");
    let middle = by_title("Middle Tone");
    let high = by_title("High Tone");
    r.ok("getSong", api.get_song(&low));
    r.ok("getGenres", api.get_genres());
    r.ok("getRandomSongs", api.get_random_songs(5, None, None, None, None));
    r.ok("getSongsByGenre", api.get_songs_by_genre("Pop", 10, 0, None));
    r.ok("getNowPlaying", api.get_now_playing());
    r.ok("getArtistInfo", api.get_artist_info(&artist_id, Some(5), false));
    r.ok("getArtistInfo2", api.get_artist_info2(&artist_id, Some(5), false));
    r.optional("getAlbumInfo", api.get_album_info(&album_id));
    r.optional("getAlbumInfo2", api.get_album_info2(&album_id));
    r.ok("getSimilarSongs", api.get_similar_songs(&artist_id, 5));
    r.ok("getSimilarSongs2", api.get_similar_songs2(&artist_id, 5));
    r.ok("getTopSongs", api.get_top_songs(&artist.name, Some(&artist_id), 5));
    r.optional("getSonicSimilarTracks", api.get_sonic_similar_tracks(&low, 5));
    r.optional("findSonicPath", api.find_sonic_path(&low, &high, 5));
    r.optional("getVideos", api.get_videos());
    r.optional("getVideoInfo", api.get_video_info(&low));

    r.ok(
        "star",
        api.star(std::slice::from_ref(&low), std::slice::from_ref(&album_id), std::slice::from_ref(&artist_id)),
    );
    let starred = r.ok("getStarred2", api.get_starred2(None)).unwrap_or_default();
    r.check("starred things come back", !starred.song.is_empty() && !starred.album.is_empty());
    r.ok("getStarred", api.get_starred(None));
    r.ok(
        "unstar",
        api.unstar(std::slice::from_ref(&low), std::slice::from_ref(&album_id), std::slice::from_ref(&artist_id)),
    );
    r.ok("setRating", api.set_rating(&low, 4));
    r.check("rating is stored", api.get_song(&low).map(|s| s.user_rating) == Ok(Some(4)));
    r.ok("scrobble now playing", api.scrobble(&low, None, false));
    r.ok("scrobble", api.scrobble(&low, Some(1_700_000_000_000), true));
    r.optional("reportPlayback", api.report_playback(&low, "song", 1000, "playing", 1.0, true));

    let ids = vec![low.clone(), middle.clone(), high.clone()];
    let playlist = r.ok("createPlaylist", api.create_playlist(None, Some("Test list"), &ids)).unwrap_or_default();
    r.ok("getPlaylists", api.get_playlists(None));
    r.ok(
        "updatePlaylist",
        api.update_playlist(
            &playlist.id,
            Some("Renamed"),
            Some("A comment"),
            Some(true),
            std::slice::from_ref(&low),
            &[1],
        ),
    );
    let after = r.ok("getPlaylist", api.get_playlist(&playlist.id)).unwrap_or_default();
    r.check("playlist changed", after.name == "Renamed" && after.entry.len() == 3);

    let raw =
        r.ok("stream raw", api.stream(&low, &StreamOptions { format: Some("raw".into()), ..StreamOptions::default() }));
    if let Some(media) = raw {
        r.check("raw stream has a length", media.content_length.is_some());
        r.check("raw stream is audio", read_all(media).is_ok_and(|n| n > 10_000));
    }
    let opus = by_title("Opus Tone");
    let converted = r.ok(
        "stream as mp3",
        api.stream(
            &opus,
            &StreamOptions {
                format: Some("mp3".into()),
                max_bit_rate: Some(128),
                time_offset: Some(2),
                ..StreamOptions::default()
            },
        ),
    );
    if let Some(media) = converted {
        println!("              converted type {}", media.content_type);
        r.check("converted stream is audio", read_all(media).is_ok_and(|n| n > 1000));
    }
    let download = r.ok("download", api.download(&low));
    if let Some(media) = download {
        r.check("download names the file", media.file_name.is_some());
    }
    r.ok("getCoverArt", api.get_cover_art(&album_id, Some(100)).and_then(read_all));
    r.optional("getAvatar", api.get_avatar(&user).and_then(read_all));
    r.optional("hls", api.hls(&low, &[128], None));
    r.optional("getCaptions", api.get_captions(&low, None).and_then(read_all));
    r.ok("getLyrics", api.get_lyrics("Test Quartet", "Low Tone"));
    let lyrics = r.ok("getLyricsBySongId", api.get_lyrics_by_song_id(&low, true)).unwrap_or_default();
    r.check("synced lyrics are read", lyrics.first().is_some_and(|l| l.synced && l.line.len() == 3));
    let client_info = json!({
        "name": "Shanty", "platform": "test",
        "directPlayProfiles": [{"containers": ["mp3"], "audioCodecs": ["mp3"], "protocols": ["http"]}],
        "transcodingProfiles": [{"container": "mp3", "audioCodec": "mp3", "protocol": "http"}],
    });
    let decision = r.ok("getTranscodeDecision", api.get_transcode_decision(&opus, "song", &client_info));
    if let Some(decision) = decision.filter(|d| d.can_transcode) {
        r.ok(
            "getTranscodeStream",
            api.get_transcode_stream(&opus, "song", &decision.transcode_params, None).and_then(read_all),
        );
    }

    r.ok("createBookmark", api.create_bookmark(&low, 5000, Some("here")));
    let bookmarks = r.ok("getBookmarks", api.get_bookmarks()).unwrap_or_default();
    r.check("bookmark is stored", bookmarks.iter().any(|b| b.entry.id == low && b.position == 5000));
    r.ok("deleteBookmark", api.delete_bookmark(&low));
    r.ok("savePlayQueue", api.save_play_queue(&ids, Some(1), 2500));
    let queue = r.ok("getPlayQueue", api.get_play_queue()).unwrap_or_default();
    r.check("queue round trips", queue.entry.len() == 3 && queue.position == Some(2500));
    r.ok("savePlayQueue empty", api.save_play_queue(&[], None, 0));

    r.ok(
        "createInternetRadioStation",
        api.create_internet_radio_station("https://radio.example/stream", "Test radio", None),
    );
    let stations = r.ok("getInternetRadioStations", api.get_internet_radio_stations()).unwrap_or_default();
    if let Some(station) = stations.first() {
        r.ok(
            "updateInternetRadioStation",
            api.update_internet_radio_station(
                &station.id,
                &station.stream_url,
                "Renamed radio",
                Some("https://radio.example/"),
            ),
        );
        r.ok("deleteInternetRadioStation", api.delete_internet_radio_station(&station.id));
    }

    let shares =
        r.ok("createShare", api.create_share(std::slice::from_ref(&low), Some("test share"), None)).unwrap_or_default();
    r.ok("getShares", api.get_shares());
    if let Some(share) = shares.first() {
        r.ok("updateShare", api.update_share(&share.id, Some("changed"), None));
        r.ok("deleteShare", api.delete_share(&share.id));
    }

    r.optional("getPodcasts", api.get_podcasts(None, true));
    r.optional("getNewestPodcasts", api.get_newest_podcasts(5));
    r.optional("getPodcastEpisode", api.get_podcast_episode("x"));
    r.optional("refreshPodcasts", api.refresh_podcasts());
    r.optional("createPodcastChannel", api.create_podcast_channel("https://example.org/feed"));
    r.optional("deletePodcastChannel", api.delete_podcast_channel("x"));
    r.optional("deletePodcastEpisode", api.delete_podcast_episode("x"));
    r.optional("downloadPodcastEpisode", api.download_podcast_episode("x"));
    r.optional("jukeboxControl", api.jukebox_control("status", None, None, &[], None));
    r.optional("getChatMessages", api.get_chat_messages(None));
    r.optional("addChatMessage", api.add_chat_message("x"));
    r.ok("getUser", api.get_user(&user));
    r.ok("getUsers", api.get_users());
    r.optional("createUser", api.create_user("x", "xxxxxxxx", "x@example.org", &Vec::new()));
    r.optional("updateUser", api.update_user("x", &Vec::new()));
    r.optional("changePassword", api.change_password("x", "yyyyyyyy"));
    r.optional("deleteUser", api.delete_user("x"));

    // Navidrome's own API.
    r.check("signed in as administrator", native.session().is_admin);
    let page = Page::new(0, 50, "name");
    for resource in [
        "song",
        "album",
        "artist",
        "genre",
        "tag",
        "user",
        "player",
        "transcoding",
        "radio",
        "share",
        "playlist",
        "library",
        "translation",
        "missing",
        "scrobble",
        "plugin",
    ] {
        let page = if matches!(resource, "song" | "missing" | "share" | "scrobble") {
            Page::new(0, 50, "")
        } else {
            page.clone()
        };
        r.optional(&format!("GET api/{resource}"), native.list(resource, &page));
    }
    let songs = native.list("song", &Page::new(0, 2, "title")).unwrap_or_default();
    r.check("song count header is read", songs.total == Some(9) && songs.items.len() == 2);
    r.ok("GET api/song/id", native.item("song", &low));
    r.ok("filtered album list", native.list("album", &Page::new(0, 10, "name").filter("name", "Studies")));
    r.ok("add to playlist", native.add_to_playlist(&playlist.id, &[], std::slice::from_ref(&album_id), &[], &[]));
    let tracks =
        r.ok("playlist tracks", native.playlist_tracks(&playlist.id, &Page::new(0, 100, "id"))).unwrap_or_default();
    r.ok("playlist track", native.playlist_track(&playlist.id, "1"));
    r.ok("move in playlist", native.move_in_playlist(&playlist.id, 1, 2));
    r.ok("remove from playlist", native.remove_from_playlist(&playlist.id, &["1".into(), "2".into()]));
    let fewer = native.playlist_tracks(&playlist.id, &Page::new(0, 100, "id")).unwrap_or_default();
    r.check("tracks were removed", fewer.items.len() + 2 == tracks.items.len());
    let m3u = r.ok("export M3U", native.export_m3u(&playlist.id)).unwrap_or_default();
    r.check("M3U looks right", m3u.starts_with(b"#EXTM3U"));
    r.ok("import M3U", native.import_m3u(&m3u));
    r.ok("song playlists", native.song_playlists(&low));
    // A 1x1 PNG.
    let png: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 0x0D, 0x49, 0x48, 0x44, 0x52, 0, 0, 0, 1, 0, 0, 0, 1,
        8, 6, 0, 0, 0, 0x1F, 0x15, 0xC4, 0x89, 0, 0, 0, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0, 1, 0, 0, 5,
        0, 1, 0x0D, 0x0A, 0x2D, 0xB4, 0, 0, 0, 0, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];
    r.optional("upload playlist image", native.upload_image("playlist", &playlist.id, "a.png", png));
    r.optional("delete playlist image", native.delete_image("playlist", &playlist.id));
    r.optional("upload artist image", native.upload_image("artist", &artist_id, "a.png", png));
    r.optional("delete artist image", native.delete_image("artist", &artist_id));
    // A smart playlist.
    let smart = r.ok(
        "create smart playlist",
        native.create(
            "playlist",
            &json!({"name": "Smart", "rules": {"all": [{"is": {"genre": "Pop"}}], "sort": "title"}}),
        ),
    );
    if let Some(id) = smart.as_ref().and_then(|v| v["id"].as_str()) {
        let found = native.playlist_tracks(id, &Page::new(0, 100, "id")).unwrap_or_default();
        r.check("smart playlist fills itself", found.items.len() == 4);
        r.ok(
            "update playlist",
            native.update("playlist", id, &json!({"name": "Smart 2", "rules": {"all": [{"is": {"genre": "Pop"}}]}})),
        );
        r.ok("delete smart playlist", native.delete("playlist", id));
    }

    r.ok("save native queue", native.save_queue(&ids, 0, 100));
    r.ok("update native queue", native.update_queue(None, Some(2), None));
    let saved = r.ok("get native queue", native.queue()).unwrap_or_default();
    r.check("native queue changed", saved["current"] == 2);
    r.ok("clear native queue", native.clear_queue());

    let radio =
        r.ok("create radio", native.create("radio", &json!({"name": "R", "streamUrl": "https://radio.example/s"})));
    if let Some(id) = radio.as_ref().and_then(|v| v["id"].as_str()) {
        r.optional("upload radio image", native.upload_image("radio", id, "a.png", png));
        r.optional("delete radio image", native.delete_image("radio", id));
        r.ok("delete radio", native.delete("radio", id));
    }
    let new_user = r.ok(
        "create user",
        native.create(
            "user",
            &json!({"userName": "second", "name": "Second", "password": "throwaway-pass-1", "isAdmin": false}),
        ),
    );
    if let Some(id) = new_user.as_ref().and_then(|v| v["id"].as_str()) {
        r.ok("user libraries", native.user_libraries(id));
        r.ok("set user libraries", native.set_user_libraries(id, &[1]));
        r.ok("update user", native.update("user", id, &json!({"userName": "second", "name": "Renamed"})));
        r.ok("delete user", native.delete("user", id));
    }
    let transcoding = r.ok(
        "create transcoding",
        native.create(
            "transcoding",
            &json!({"name": "t", "targetFormat": "tst", "command": "ffmpeg -i %s -f mp3 -", "defaultBitRate": 128}),
        ),
    );
    if let Some(id) = transcoding.as_ref().and_then(|v| v["id"].as_str()) {
        r.optional("delete transcoding", native.delete("transcoding", id));
    }
    // Navidrome's own API key for this account.
    let key = format!("nds_{}", "A1b2C3d4E5f6G7h8I9j0Kl");
    let player = r.ok("create API key", native.create("player", &json!({"name": "key test", "apiKey": key})));
    if let Some(id) = player.as_ref().and_then(|v| v["id"].as_str()) {
        let keyed = Subsonic::new(server.clone(), Auth::ApiKey(Zeroizing::new(key.clone()))).expect("client");
        r.ok("sign in with API key", keyed.connect());
        r.check("tokenInfo names the user", keyed.token_info().as_deref() == Ok(user.as_str()));
        r.ok("delete player", native.delete("player", id));
    }

    r.ok("keepalive", native.keep_alive());
    r.ok("insights", native.insights());
    r.optional("inspect", native.inspect(&low));
    r.optional("config", native.config());
    r.optional("refresh metadata", native.refresh_metadata("ar", &artist_id));
    r.optional("rescan plugins", native.rescan_plugins());
    r.optional("delete missing", native.delete_missing(&["nothing".into()]));
    r.optional("quick connect lookup", native.quick_connect_lookup("000000"));
    r.optional("quick connect authorize", native.quick_connect_authorize("000000"));
    r.optional("lastfm link status", native.scrobbler_link_status("lastfm"));
    r.optional("listenbrainz link status", native.scrobbler_link_status("listenbrainz"));

    let mut first = Value::Null;
    let mut name = String::new();
    // Starting a scan makes the server send events at once.
    let scanner = std::thread::spawn({
        let api = Subsonic::new(server.clone(), api.auth().clone()).expect("client");
        move || {
            std::thread::sleep(std::time::Duration::from_secs(1));
            api.connect().and_then(|_| api.start_scan(false)).map(drop)
        }
    });
    r.ok(
        "event stream",
        read_events(&native, |event| {
            name = event.name;
            first = event.data;
            name != "scanStatus"
        }),
    );
    r.check("an event arrived", !name.is_empty() && !first.is_null());
    let _ = scanner.join();

    r.ok("delete playlist", api.delete_playlist(&playlist.id));
    assert!(r.failures.is_empty(), "failed:\n{}", r.failures.join("\n"));
}
