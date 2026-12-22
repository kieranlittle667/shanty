//! Checks that a real server keeps to one library when asked, the way the library switcher asks.
//! It only reads from the server. Skipped unless `SHANTY_LIVE_CONFIG_DIR` names a settings folder
//! that has a server with its password saved.

use std::{collections::HashSet, env, path::PathBuf};

use shanty_api::{AlbumQuery, Auth, ServerUrl, Subsonic, Zeroizing};
use shanty_core::{
    config::{AuthKind, Settings},
    secrets,
};

fn sign_in() -> Option<Subsonic> {
    let dir = PathBuf::from(env::var_os("SHANTY_LIVE_CONFIG_DIR")?);
    let settings = Settings::load(&dir).expect("the settings");
    let server = settings.active().expect("a server in the settings").clone();
    let secret = secrets::load(&server.id).expect("the keychain").expect("a saved password");
    let url = ServerUrl::parse(&server.url, server.allow_insecure).expect("the server address");
    let username = server.username.clone();
    let auth = match server.auth {
        AuthKind::Token => Auth::Token { username, password: Zeroizing::new(secret.to_string()) },
        AuthKind::LegacyPassword => Auth::Password { username, password: Zeroizing::new(secret.to_string()) },
        AuthKind::ApiKey => Auth::ApiKey(Zeroizing::new(secret.to_string())),
    };
    let api = Subsonic::new(url, auth).expect("a client");
    api.connect().expect("signing in");
    Some(api)
}

fn albums(api: &Subsonic, library: Option<&str>) -> HashSet<String> {
    let mut found = HashSet::new();
    for page in 0..400 {
        let query = AlbumQuery {
            kind: "alphabeticalByName".into(),
            size: 500,
            offset: page * 500,
            music_folder: library.map(str::to_owned),
            ..AlbumQuery::default()
        };
        let list = api.get_album_list2(&query).expect("albums");
        let last = list.len() < 500;
        found.extend(list.into_iter().map(|a| a.id));
        if last {
            break;
        }
    }
    found
}

#[test]
fn each_library_shows_only_its_own() {
    let Some(api) = sign_in() else {
        eprintln!("SHANTY_LIVE_CONFIG_DIR isn't set; skipped");
        return;
    };
    let libraries = api.get_music_folders().expect("the libraries");
    eprintln!("{} libraries", libraries.len());
    let all_artists: HashSet<String> = api.get_artists(None).expect("artists").into_iter().map(|a| a.id).collect();
    let all_albums = albums(&api, None);
    let everywhere = api.search3("love", [20, 20, 20], [0, 0, 0], None).expect("search");
    eprintln!(
        "all: {} artists, {} albums, search {} albums",
        all_artists.len(),
        all_albums.len(),
        everywhere.album.len()
    );
    let mut album_total = 0;
    for library in &libraries {
        let id = Some(library.id.as_str());
        let artists: HashSet<String> = api.get_artists(id).expect("artists").into_iter().map(|a| a.id).collect();
        let library_albums = albums(&api, id);
        let random = api.get_random_songs(50, None, None, None, id).expect("random songs");
        let starred = api.get_starred2(id).expect("starred");
        let found = api.search3("love", [20, 20, 20], [0, 0, 0], id).expect("search");
        eprintln!(
            "{}: {} artists, {} albums, {} random songs, {} starred albums, search {} albums",
            library.name,
            artists.len(),
            library_albums.len(),
            random.len(),
            starred.album.len(),
            found.album.len()
        );
        assert!(artists.is_subset(&all_artists), "{}'s artists aren't all in the whole list", library.name);
        assert!(library_albums.is_subset(&all_albums), "{}'s albums aren't all in the whole list", library.name);
        // Everything the library hands back must be its own.
        for album in starred.album.iter().chain(&found.album) {
            assert!(library_albums.contains(&album.id), "an album from another library came back in {}", library.name);
        }
        for song in &random {
            assert!(
                song.album_id.is_empty() || library_albums.contains(&song.album_id),
                "a random song from another library came back in {}",
                library.name
            );
        }
        album_total += library_albums.len();
    }
    if libraries.len() > 1 {
        // An album belongs to one library, so the libraries' albums add up to the whole.
        assert_eq!(album_total, all_albums.len(), "the libraries' albums don't add up to all of them");
    }
}
