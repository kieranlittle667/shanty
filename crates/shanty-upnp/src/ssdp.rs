//! Finding players: a multicast search, then each answer's description.

use std::{
    net::{SocketAddr, UdpSocket},
    thread,
    time::{Duration, Instant},
};

use url::Url;

use crate::{Renderer, is_local};

const MAX_PLAYERS: usize = 64;
/// The address searches go to.
const GROUP: ([u8; 4], u16) = ([239, 255, 255, 250], 1900);

/// Where players say their description is, from answers that came from the local network.
fn locations(wait: Duration) -> Vec<Url> {
    let Ok(socket) = UdpSocket::bind("0.0.0.0:0") else {
        return Vec::new();
    };
    let _ = socket.set_multicast_ttl_v4(2);
    let search = "M-SEARCH * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\nMAN: \"ssdp:discover\"\r\nMX: 2\r\n\
                  ST: urn:schemas-upnp-org:device:MediaRenderer:1\r\nUSER-AGENT: Shanty UPnP/1.1\r\n\r\n";
    let start = Instant::now();
    let end = start + wait;
    let mut found: Vec<Url> = Vec::new();
    let mut sent = 0u64;
    let mut buffer = [0u8; 2048];
    while Instant::now() < end && found.len() < MAX_PLAYERS {
        // Searches are repeated, since a single datagram is easily lost.
        if sent < 3 && start.elapsed() >= Duration::from_millis(600 * sent) {
            let _ = socket.send_to(search.as_bytes(), SocketAddr::from(GROUP));
            sent += 1;
        }
        let _ = socket.set_read_timeout(Some(Duration::from_millis(200)));
        let Ok((length, from)) = socket.recv_from(&mut buffer) else {
            continue;
        };
        if !is_local(from.ip()) {
            continue;
        }
        let text = String::from_utf8_lossy(&buffer[..length]);
        let location = text.lines().find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.trim().eq_ignore_ascii_case("location").then(|| value.trim().to_owned())
        });
        if let Some(url) = location.and_then(|l| Url::parse(&l).ok())
            && !found.contains(&url)
        {
            found.push(url);
        }
    }
    found
}

/// The media renderers on the local network, found within `wait`. A player that doesn't describe
/// itself properly, or isn't on the local network, is left out.
pub fn discover(wait: Duration) -> Vec<Renderer> {
    let searches: Vec<_> = locations(wait)
        .into_iter()
        .map(|location| {
            thread::spawn(move || match Renderer::from_location(&location) {
                Ok(renderer) => Some(renderer),
                Err(error) => {
                    tracing::debug!(%error, "ignoring a device");
                    None
                }
            })
        })
        .collect();
    let mut renderers: Vec<Renderer> = searches.into_iter().filter_map(|t| t.join().ok().flatten()).collect();
    // One device can answer on several addresses.
    renderers.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then(a.id.cmp(&b.id)));
    renderers.dedup_by(|a, b| a.id == b.id);
    renderers
}
