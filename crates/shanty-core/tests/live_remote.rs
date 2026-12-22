//! Plays songs from a real server on a pretend player, through the relay: the server's audio goes
//! all the way out, with Shanty's own sign-in. It only reads from the server (it plays nothing out
//! loud and records nothing). Skipped unless `SHANTY_LIVE_CONFIG_DIR` names a settings folder that
//! has a server with its password saved.

use std::{
    env,
    path::{Path, PathBuf},
    sync::Arc,
    thread,
    time::Duration,
};

use shanty_api::{Auth, ServerUrl, StreamOptions, Subsonic, Zeroizing, models::Song};
use shanty_core::{
    audio::{About, Event, Playback, State, Track, remote::RemoteEngine},
    config::{AuthKind, Settings},
    secrets,
};
use shanty_upnp::{
    Renderer,
    fake::{Config, Fake},
};

fn sign_in(dir: &Path) -> Arc<Subsonic> {
    let settings = Settings::load(dir).expect("the settings");
    let server = settings.active().expect("a server in the settings").clone();
    let secret = secrets::load(&server.id).expect("the keychain").expect("a saved password");
    let url = ServerUrl::parse(&server.url, server.allow_insecure).expect("the server address");
    let auth = match server.auth {
        AuthKind::Token => {
            Auth::Token { username: server.username.clone(), password: Zeroizing::new(secret.to_string()) }
        }
        AuthKind::LegacyPassword => {
            Auth::Password { username: server.username.clone(), password: Zeroizing::new(secret.to_string()) }
        }
        AuthKind::ApiKey => Auth::ApiKey(Zeroizing::new(secret.to_string())),
    };
    let api = Subsonic::new(url, auth).expect("a client");
    api.connect().expect("signing in");
    Arc::new(api)
}

fn track_for(api: &Arc<Subsonic>, song: &Song, token: u64, convert: bool) -> Track {
    let options = if convert {
        StreamOptions { format: Some("mp3".into()), max_bit_rate: Some(128), ..StreamOptions::default() }
    } else {
        StreamOptions { format: Some("raw".into()), ..StreamOptions::default() }
    };
    let (api, id) = (Arc::clone(api), song.id.clone());
    Track {
        token,
        open: Arc::new(move |offset| {
            let mut options = options.clone();
            options.time_offset = (offset > 0).then_some(offset);
            api.stream(&id, &options)
        }),
        gain: 1.0,
        level: None,
        live: false,
        server_seek: convert,
        start_ms: 0,
        duration_ms: song.duration.and_then(|d| u64::try_from(d).ok()).map(|d| d * 1000),
        about: About {
            title: song.title.clone(),
            artist: song.artist.clone(),
            album: song.album.clone(),
            suffix: song.suffix.clone(),
        },
    }
}

fn play_through(api: &Arc<Subsonic>, song: &Song, convert: bool) -> (u64, Vec<(String, u64)>) {
    let fake = Fake::start(Config { supports_next: true, play_ms: 2500 });
    let engine = RemoteEngine::connect(Renderer::from_location(&fake.location).unwrap()).unwrap();
    engine.load(track_for(api, song, 1, convert));
    let mut seen = Vec::new();
    for _ in 0..600 {
        seen.extend(engine.events());
        if seen.contains(&Event::Ended(1)) {
            break;
        }
        assert!(!seen.iter().any(|e| matches!(e, Event::Failed(..))), "failed: {seen:?}");
        thread::sleep(Duration::from_millis(100));
    }
    assert!(seen.contains(&Event::Started(1)) && seen.contains(&Event::Ended(1)), "{seen:?}");
    assert_eq!(engine.status().state, State::Stopped);
    // Give the pretend player a moment to finish reading what it was sent.
    for _ in 0..200 {
        if !fake.fetched().is_empty() {
            break;
        }
        thread::sleep(Duration::from_millis(100));
    }
    let size = api
        .stream(&song.id, &StreamOptions { format: Some("raw".into()), ..StreamOptions::default() })
        .ok()
        .and_then(|m| m.content_length)
        .unwrap_or(0);
    (size, fake.fetched())
}

#[test]
fn songs_from_the_real_server_reach_a_player() {
    let Ok(dir) = env::var("SHANTY_LIVE_CONFIG_DIR") else {
        println!("SHANTY_LIVE_CONFIG_DIR isn't set; skipping");
        return;
    };
    let api = sign_in(&PathBuf::from(dir));
    let songs = api.get_random_songs(40, None, None, None, None).expect("some songs");
    // A short one, so the test is quick, and one with a length known.
    let song = songs
        .iter()
        .filter(|s| s.duration.is_some_and(|d| d > 10) && s.suffix != "opus")
        .min_by_key(|s| s.size.unwrap_or(i64::MAX))
        .expect("a song");
    println!("a {} file of {} bytes", song.suffix, song.size.unwrap_or(0));

    let (size, fetched) = play_through(&api, song, false);
    println!("original: the player fetched {fetched:?}, the server says {size}");
    assert_eq!(fetched.len(), 1);
    assert!(fetched[0].1 > 0 && fetched[0].1 == size, "the whole original arrived");

    // Converting only changes anything for a file that isn't already MP3.
    let other = songs
        .iter()
        .filter(|s| s.duration.is_some_and(|d| d > 10) && !matches!(s.suffix.as_str(), "mp3" | "opus"))
        .min_by_key(|s| s.size.unwrap_or(i64::MAX))
        .unwrap_or(song);
    println!("converting a {} file of {} bytes", other.suffix, other.size.unwrap_or(0));
    let (_, converted) = play_through(&api, other, true);
    println!("converted: the player fetched {} bytes", converted.first().map_or(0, |f| f.1));
    assert_eq!(converted.len(), 1);
    assert!(converted[0].1 > 10_000, "converted audio arrived");
}
