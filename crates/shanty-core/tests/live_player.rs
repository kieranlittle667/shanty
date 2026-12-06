//! Plays one real song from the real server on a real player for a few seconds, then stops it.
//! It makes sound. Needs `SHANTY_LIVE_CONFIG_DIR` (a settings folder with a saved sign-in) and
//! `SHANTY_LIVE_PLAYER` (part of the player's name). The player's volume is left alone.

use std::{env, path::Path, sync::Arc, thread, time::Duration};

use shanty_api::{Auth, ServerUrl, StreamOptions, Subsonic, Zeroizing};
use shanty_core::{
    audio::{About, Event, Playback, State, Track, remote::RemoteEngine},
    config::{AuthKind, Settings},
    secrets,
};

fn sign_in(dir: &Path) -> Arc<Subsonic> {
    let settings = Settings::load(dir);
    let server = settings.active().expect("a server").clone();
    let secret = secrets::load(&server.id).expect("the keychain").expect("a saved password");
    let url = ServerUrl::parse(&server.url, server.allow_insecure).expect("the address");
    let password = Zeroizing::new(secret.to_string());
    let auth = match server.auth {
        AuthKind::Token => Auth::Token { username: server.username.clone(), password },
        AuthKind::LegacyPassword => Auth::Password { username: server.username.clone(), password },
        AuthKind::ApiKey => Auth::ApiKey(password),
    };
    let api = Subsonic::new(url, auth).expect("a client");
    api.connect().expect("signing in");
    Arc::new(api)
}

#[test]
#[ignore = "makes sound on a real player"]
fn a_real_song_plays_on_a_real_player() {
    let (Ok(dir), Ok(wanted)) = (env::var("SHANTY_LIVE_CONFIG_DIR"), env::var("SHANTY_LIVE_PLAYER")) else {
        println!("SHANTY_LIVE_CONFIG_DIR and SHANTY_LIVE_PLAYER aren't set; skipping");
        return;
    };
    let player = shanty_upnp::discover(Duration::from_secs(5))
        .into_iter()
        .find(|p| p.name.to_lowercase().contains(&wanted.to_lowercase()))
        .expect("the player was found");
    println!("before: {:?}, volume {:?}", player.state(), player.volume());
    let api = sign_in(Path::new(&dir));
    let song = api
        .get_random_songs(40, None, None, None, None)
        .expect("songs")
        .into_iter()
        .filter(|s| s.duration.is_some_and(|d| d > 30) && matches!(s.suffix.as_str(), "mp3" | "flac" | "m4a"))
        .min_by_key(|s| s.size.unwrap_or(i64::MAX))
        .expect("a song");
    println!("playing a {} file", song.suffix);
    let (client, id) = (Arc::clone(&api), song.id.clone());
    let track = Track {
        token: 1,
        open: Arc::new(move |_| client.stream(&id, &StreamOptions { format: Some("raw".into()), ..Default::default() })),
        gain: 1.0,
        live: false,
        server_seek: false,
        start_ms: 0,
        duration_ms: song.duration.and_then(|d| u64::try_from(d).ok()).map(|d| d * 1000),
        about: About {
            title: song.title.clone(),
            artist: song.artist.clone(),
            album: song.album.clone(),
            suffix: song.suffix.clone(),
        },
    };
    let engine = RemoteEngine::connect(player.clone()).expect("connect");
    engine.load(track);
    let mut started = false;
    for second in 0..20 {
        for event in engine.events() {
            println!("  event: {event:?}");
            started |= event == Event::Started(1);
        }
        let status = engine.status();
        println!("  {second:2}s {:?} at {} ms; player says {:?}", status.state, status.position_ms, player.state());
        thread::sleep(Duration::from_secs(1));
    }
    engine.stop();
    thread::sleep(Duration::from_secs(1));
    println!("after: {:?}, volume {:?}", player.state(), player.volume());
    assert!(started, "the player never started the song");
    assert_eq!(engine.status().state, State::Stopped);
}
