//! Drives a pretend player over HTTP, as the real thing would be driven.

use std::{io::Cursor, net::IpAddr, sync::Arc, thread, time::Duration};

use shanty_upnp::{
    Body, Error, Metadata, Open, Relay, Renderer, TransportState,
    fake::{Config, Fake},
};

fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
    for _ in 0..100 {
        if done() {
            return;
        }
        thread::sleep(Duration::from_millis(50));
    }
    panic!("timed out waiting for {what}");
}

#[test]
fn a_song_goes_from_the_relay_to_the_player_and_plays() {
    let fake = Fake::start(Config { supports_next: true, play_ms: 600 });
    let renderer = Renderer::from_location(&fake.location).expect("describes itself");
    assert!(renderer.name.starts_with("Fake player"));
    assert_eq!(renderer.volume(), Some(30));

    let relay = Relay::start(renderer.address).expect("relay");
    let audio: &'static [u8] = &[7u8; 5000];
    let open: Open =
        Arc::new(move || Ok(Body { reader: Box::new(Cursor::new(audio)), length: Some(audio.len() as u64) }));
    let url = relay.publish("audio/flac", "flac", open).unwrap();
    let meta = Metadata { title: "Song & Dance".into(), content_type: "audio/flac".into(), ..Metadata::default() };

    renderer.set_uri(&url, &meta.didl(&url)).expect("set");
    renderer.play().expect("play");
    assert_eq!(renderer.state().unwrap(), TransportState::Playing);
    assert_eq!(renderer.position().unwrap().uri, url);
    renderer.seek(100).expect("seek");
    renderer.set_volume(55).expect("volume");
    assert_eq!(fake.volume(), 55);
    // It fetched every byte through the relay, and finished by itself.
    wait_for("the song to finish", || renderer.state().unwrap() == TransportState::Stopped);
    wait_for("the fetch to finish", || !fake.fetched().is_empty());
    assert_eq!(fake.fetched(), [(url.clone(), 5000)]);
    assert_eq!(fake.calls()[0], "SetAVTransportURI true");
    assert!(fake.calls().contains(&"Seek 0:00:00".to_owned()));
}

#[test]
fn a_player_without_next_song_support_says_so() {
    let fake = Fake::start(Config { supports_next: false, play_ms: 600 });
    let renderer = Renderer::from_location(&fake.location).unwrap();
    match renderer.set_next_uri("http://127.0.0.1:1/x", "") {
        Err(Error::Rejected(401, _)) => {}
        other => panic!("{other:?}"),
    }
}

#[test]
fn players_off_the_local_network_are_refused() {
    for address in ["http://8.8.8.8/d.xml", "https://192.168.1.5/d.xml", "http://example.com/d.xml"] {
        let url = url::Url::parse(address).unwrap();
        assert!(matches!(Renderer::from_location(&url), Err(Error::NotLocal)), "{address}");
    }
    assert!(!shanty_upnp::is_local("1.1.1.1".parse::<IpAddr>().unwrap()));
    assert!(shanty_upnp::is_local("192.168.1.9".parse::<IpAddr>().unwrap()));
}
