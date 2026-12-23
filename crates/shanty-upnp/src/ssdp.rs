//! Finding players, then reading each one's description.
//!
//! The search UPnP defines is multicast, which some VPNs drop even when they allow the local
//! network. So the search is broadcast as well, and if no multicast answer arrives, the players
//! that answer neither are asked for their description directly. They get a whole request rather
//! than a port check, as some don't cope with connections that are opened and dropped.

use std::{
    net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use url::Url;

use crate::{MediaServer, Renderer, Result, device::TIMEOUT, is_local};

const MAX_PLAYERS: usize = 64;
/// The address searches go to.
const GROUP: ([u8; 4], u16) = ([239, 255, 255, 250], 1900);
/// Reaches the players that also listen for a broadcast search, such as Sonos.
const BROADCAST: ([u8; 4], u16) = ([255, 255, 255, 255], 1900);
/// Where Sonos and HEOS (Denon and Marantz) players keep their descriptions.
const KNOWN_PLAYERS: Kind = Kind {
    name: "urn:schemas-upnp-org:device:MediaRenderer:1",
    descriptions: &[(1400, "/xml/device_description.xml"), (60006, "/upnp/desc/aios_device/aios_device.xml")],
};
/// Where Synology and MiniDLNA media servers keep theirs.
const KNOWN_SERVERS: Kind = Kind {
    name: "urn:schemas-upnp-org:device:MediaServer:1",
    descriptions: &[(50001, "/desc/device.xml"), (8200, "/rootDesc.xml")],
};
const PROBES_AT_ONCE: usize = 256;
/// Long enough for a lost connection request to be sent again.
const PROBE_TIMEOUT: Duration = Duration::from_millis(1500);
/// How long a multicast search has to be answered before players are asked directly.
const MULTICAST_PATIENCE: Duration = Duration::from_millis(2500);

/// What is searched for.
#[derive(Clone, Copy)]
struct Kind {
    name: &'static str,
    /// The usual ports and paths of descriptions, for asking directly.
    descriptions: &'static [(u16, &'static str)],
}

/// Reads the description at an address, giving up after a time if nothing is listening.
type ReadDescription<T> = fn(&Url, Duration) -> Result<T>;

/// The addresses of this computer on home or office networks. A search is sent from each, since
/// one sent from no address in particular leaves by whichever network the system prefers, which
/// may be a virtual one or a VPN.
fn own_addresses() -> Vec<Ipv4Addr> {
    let mut found: Vec<Ipv4Addr> = if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|interface| match interface.ip() {
            IpAddr::V4(a) if !a.is_loopback() && (a.is_private() || a.is_link_local()) => Some(a),
            _ => None,
        })
        .collect();
    found.sort();
    found.dedup();
    found
}

/// Where players say their description is, from answers that came from the local network, and the
/// devices that had to be asked directly.
fn search<T: Send + 'static>(wait: Duration, kind: Kind, read: ReadDescription<T>) -> (Vec<Url>, Vec<T>) {
    let addresses = own_addresses();
    let from = if addresses.is_empty() { vec![Ipv4Addr::UNSPECIFIED] } else { addresses.clone() };
    // Set once another computer answers a multicast search.
    let multicast_works = Arc::new(AtomicBool::new(false));
    let searches: Vec<_> = from
        .into_iter()
        .flat_map(|own| [GROUP, BROADCAST].map(|to| (own, to)))
        .map(|(own, to)| {
            // A player on this computer hears multicast even when nothing else can.
            let heard = (to == GROUP).then(|| (Arc::clone(&multicast_works), addresses.clone()));
            thread::spawn(move || {
                search_from(own, SocketAddr::from(to), kind.name, wait, |answered| {
                    if let Some((works, own)) = &heard
                        && !own.iter().any(|&a| answered == IpAddr::V4(a))
                    {
                        works.store(true, Ordering::Relaxed);
                    }
                })
            })
        })
        .collect();
    let asked = thread::spawn(move || {
        thread::sleep(MULTICAST_PATIENCE.min(wait));
        if multicast_works.load(Ordering::Relaxed) {
            return Vec::new();
        }
        let targets: Vec<_> = addresses
            .iter()
            .flat_map(|&own| neighbours(own))
            .flat_map(|host| kind.descriptions.iter().map(move |(port, path)| format!("http://{host}:{port}{path}")))
            .filter_map(|address| Url::parse(&address).ok())
            .collect();
        probe(&targets, read)
    });
    let mut found: Vec<Url> = Vec::new();
    let answers = searches.into_iter().filter_map(|t| t.join().ok()).flatten();
    for url in answers {
        if !found.contains(&url) && found.len() < MAX_PLAYERS {
            found.push(url);
        }
    }
    (found, asked.join().unwrap_or_default())
}

/// The other addresses that share the first three parts of `own`, if it is a private one.
fn neighbours(own: Ipv4Addr) -> impl Iterator<Item = Ipv4Addr> {
    let [a, b, c, d] = own.octets();
    let last = if own.is_private() { 1..255 } else { 0..0 };
    last.filter(move |&n| n != d).map(move |n| Ipv4Addr::new(a, b, c, n))
}

/// The devices that describe themselves at any of these addresses.
fn probe<T: Send>(targets: &[Url], read: ReadDescription<T>) -> Vec<T> {
    let next = AtomicUsize::new(0);
    thread::scope(|scope| {
        let workers: Vec<_> = (0..PROBES_AT_ONCE.min(targets.len()))
            .map(|_| {
                scope.spawn(|| {
                    let mut found = Vec::new();
                    while let Some(url) = targets.get(next.fetch_add(1, Ordering::Relaxed)) {
                        found.extend(read(url, PROBE_TIMEOUT).ok());
                    }
                    found
                })
            })
            .collect();
        workers.into_iter().filter_map(|w| w.join().ok()).flatten().collect()
    })
}

fn search_from(own: Ipv4Addr, to: SocketAddr, kind: &str, wait: Duration, heard: impl Fn(IpAddr)) -> Vec<Url> {
    let Ok(socket) = UdpSocket::bind(SocketAddr::from((own, 0))) else {
        return Vec::new();
    };
    let _ = socket.set_multicast_ttl_v4(2);
    let _ = socket.set_broadcast(true);
    let search = format!(
        "M-SEARCH * HTTP/1.1\r\nHOST: {to}\r\nMAN: \"ssdp:discover\"\r\nMX: 2\r\n\
         ST: {kind}\r\nUSER-AGENT: Shanty UPnP/1.1\r\n\r\n"
    );
    let start = Instant::now();
    let end = start + wait;
    let mut found: Vec<Url> = Vec::new();
    let mut sent = 0u64;
    let mut buffer = [0u8; 2048];
    while Instant::now() < end && found.len() < MAX_PLAYERS {
        // Searches are repeated, since a single datagram is easily lost.
        if sent < 3 && start.elapsed() >= Duration::from_millis(600 * sent) {
            let _ = socket.send_to(search.as_bytes(), to);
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
            heard(from.ip());
            found.push(url);
        }
    }
    found
}

/// Everything of a kind on the local network, found within `wait`. A device that doesn't describe
/// itself properly, or isn't on the local network, is left out.
fn find<T: Send + 'static>(wait: Duration, kind: Kind, read: ReadDescription<T>) -> Vec<T> {
    let (locations, asked) = search(wait, kind, read);
    let searches: Vec<_> = locations
        .into_iter()
        .map(|location| {
            thread::spawn(move || {
                read(&location, TIMEOUT).inspect_err(|error| tracing::debug!(%error, "ignoring a device")).ok()
            })
        })
        .collect();
    let mut found: Vec<T> = searches.into_iter().filter_map(|t| t.join().ok().flatten()).collect();
    found.extend(asked);
    found
}

/// The media renderers on the local network, found within `wait`.
pub fn discover(wait: Duration) -> Vec<Renderer> {
    let mut renderers = find(wait, KNOWN_PLAYERS, Renderer::from_location_within);
    // One device can answer on several addresses.
    renderers.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then(a.id.cmp(&b.id)));
    renderers.dedup_by(|a, b| a.id == b.id);
    leave_out_hidden(&mut renderers);
    renderers
}

/// The media servers on the local network, found within `wait`.
pub fn discover_servers(wait: Duration) -> Vec<MediaServer> {
    let mut servers = find(wait, KNOWN_SERVERS, MediaServer::from_location_within);
    servers.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then(a.id.cmp(&b.id)));
    servers.dedup_by(|a, b| a.id == b.id);
    servers
}

/// Takes out Sonos speakers that are part of another, such as the second of a stereo pair, which
/// can't be played on by themselves.
fn leave_out_hidden(renderers: &mut Vec<Renderer>) {
    let mut members: Vec<(String, bool)> = Vec::new();
    for renderer in renderers.iter() {
        // One speaker accounts for its whole system, so most needn't be asked.
        if !members.iter().any(|(id, _)| id == renderer.uuid()) {
            members.extend(renderer.group_members().unwrap_or_default());
        }
    }
    renderers.retain(|r| !members.iter().any(|(id, hidden)| *hidden && id == r.uuid()));
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;

    use super::*;
    use crate::fake::{Config, Fake};

    #[test]
    fn neighbours_are_the_rest_of_a_private_network() {
        let found: Vec<_> = neighbours(Ipv4Addr::new(192, 168, 100, 167)).collect();
        assert_eq!(found.len(), 253);
        assert!(found.contains(&Ipv4Addr::new(192, 168, 100, 1)));
        assert!(!found.contains(&Ipv4Addr::new(192, 168, 100, 167)));
        assert_eq!(neighbours(Ipv4Addr::new(100, 111, 141, 22)).count(), 0);
        assert_eq!(neighbours(Ipv4Addr::new(169, 254, 1, 20)).count(), 0);
    }

    #[test]
    fn probe_finds_a_player_and_skips_an_address_with_none() {
        let fake = Fake::start(Config { supports_next: true, play_ms: 100 });
        let closed = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let nothing = Url::parse(&format!("http://{closed}/description.xml")).unwrap();
        let found = probe(&[nothing, fake.location.clone()], Renderer::from_location_within);
        assert_eq!(found.len(), 1);
        assert!(found[0].name.starts_with("Fake player"));
    }
}
