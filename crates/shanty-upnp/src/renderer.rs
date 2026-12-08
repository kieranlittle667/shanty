//! One player: reading its description and sending it commands.

use std::{collections::HashMap, io::Read, net::IpAddr, time::Duration};

use ureq::Agent;
use url::Url;

use crate::{
    Error, Result, is_local,
    xml::{self, elements, escape},
};

const DESCRIPTION_LIMIT: u64 = 256 * 1024;
const ANSWER_LIMIT: u64 = 256 * 1024;
const TIMEOUT: Duration = Duration::from_secs(6);

#[derive(Clone)]
struct Service {
    kind: String,
    url: Url,
}

/// A player that can be sent songs to play.
#[derive(Clone)]
pub struct Renderer {
    /// What the player calls itself, such as "Kitchen".
    pub name: String,
    /// The player's unique name, which stays the same between searches.
    pub id: String,
    pub address: IpAddr,
    transport: Service,
    rendering: Option<Service>,
    /// Sonos only: how its speakers are grouped.
    topology: Option<Service>,
    agent: Agent,
}

impl std::fmt::Debug for Renderer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Renderer").field("name", &self.name).field("address", &self.address).finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransportState {
    Playing,
    Paused,
    /// Loading, or between songs.
    Transitioning,
    /// Stopped, or with nothing loaded.
    Stopped,
}

#[derive(Debug, Clone, Default)]
pub struct Position {
    /// The address of the song the player is on.
    pub uri: String,
    pub position_ms: Option<u64>,
    pub duration_ms: Option<u64>,
}

fn agent() -> Agent {
    Agent::config_builder()
        .http_status_as_error(false)
        // Nothing here should ever be sent elsewhere.
        .max_redirects(0)
        .max_redirects_will_error(false)
        .timeout_global(Some(TIMEOUT))
        .user_agent(concat!("Shanty/", env!("CARGO_PKG_VERSION"), " UPnP/1.1"))
        .build()
        .into()
}

fn network(error: &ureq::Error) -> Error {
    Error::Network(match error {
        ureq::Error::Timeout(_) => "it didn't answer in time".to_owned(),
        ureq::Error::ConnectionFailed => "the connection was refused".to_owned(),
        _ => "the request failed".to_owned(),
    })
}

fn read(response: ureq::http::Response<ureq::Body>, limit: u64) -> Result<String> {
    let mut data = Vec::new();
    response.into_body().into_reader().take(limit + 1).read_to_end(&mut data)?;
    if data.len() as u64 > limit {
        return Err(Error::Invalid("the answer was too large".into()));
    }
    Ok(String::from_utf8_lossy(&data).into_owned())
}

/// `H:MM:SS` for a length of time.
pub fn format_time(ms: u64) -> String {
    let seconds = ms / 1000;
    format!("{}:{:02}:{:02}", seconds / 3600, seconds / 60 % 60, seconds % 60)
}

/// Reads `H:MM:SS` with optional fractions. Players say `NOT_IMPLEMENTED` when they don't know.
pub fn parse_time(text: &str) -> Option<u64> {
    let text = text.trim();
    let mut parts = text.split(':');
    let (h, m, s) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() {
        return None;
    }
    let (seconds, fraction) = s.split_once('.').unwrap_or((s, ""));
    let fraction: String = fraction.chars().take(3).collect();
    let millis =
        if fraction.is_empty() { 0 } else { fraction.parse::<u64>().ok()? * 10u64.pow(3 - fraction.len() as u32) };
    let total = h.parse::<u64>().ok()? * 3600 + m.parse::<u64>().ok()? * 60 + seconds.parse::<u64>().ok()?;
    Some(total * 1000 + millis)
}

impl Renderer {
    /// Reads the description a player published at `location`.
    pub fn from_location(location: &Url) -> Result<Self> {
        Self::from_location_within(location, TIMEOUT)
    }

    /// As [`Self::from_location`], giving up sooner on an address where nothing is listening.
    pub(crate) fn from_location_within(location: &Url, connect: Duration) -> Result<Self> {
        let address: IpAddr = match location.host() {
            Some(url::Host::Ipv4(a)) => IpAddr::V4(a),
            Some(url::Host::Ipv6(a)) => IpAddr::V6(a),
            _ => return Err(Error::NotLocal),
        };
        if location.scheme() != "http" || !is_local(address) {
            return Err(Error::NotLocal);
        }
        let agent = agent();
        let request = agent.get(location.as_str()).config().timeout_connect(Some(connect)).build();
        let response = request.call().map_err(|e| network(&e))?;
        if !response.status().is_success() {
            return Err(Error::Invalid(format!("the description gave HTTP {}", response.status().as_u16())));
        }
        let nodes = elements(&read(response, DESCRIPTION_LIMIT)?)?;
        let top = |name: &str| {
            nodes
                .iter()
                .find(|n| n.path.len() == 3 && n.path[1] == "device" && n.name() == name)
                .map(|n| n.text.clone())
        };
        let mut services: Vec<(String, Option<String>)> = Vec::new();
        for node in nodes.iter().filter(|n| n.path.iter().any(|p| p == "service")) {
            match node.name() {
                "serviceType" => services.push((node.text.clone(), None)),
                "controlURL" => {
                    if let Some(last) = services.last_mut() {
                        last.1 = Some(node.text.clone());
                    }
                }
                _ => {}
            }
        }
        let find = |needle: &str| -> Result<Option<Service>> {
            let Some((kind, Some(path))) = services.iter().find(|(kind, _)| kind.contains(needle)).cloned() else {
                return Ok(None);
            };
            let url = location.join(&path).map_err(|_| Error::Invalid("a bad control address".into()))?;
            // A description may only send commands to the player that published it.
            if url.scheme() != "http" || url.host() != location.host() {
                return Err(Error::NotLocal);
            }
            Ok(Some(Service { kind, url }))
        };
        let transport =
            find(":AVTransport:")?.ok_or_else(|| Error::Invalid("it can't play audio sent to it".into()))?;
        let rendering = find(":RenderingControl:")?;
        let topology = find(":ZoneGroupTopology:")?;
        // Sonos gives the room a speaker is in separately, and a friendly name that is mostly its
        // address and serial number.
        let name = top("roomName")
            .or_else(|| top("friendlyName"))
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| address.to_string());
        let id = top("UDN").unwrap_or_else(|| address.to_string());
        Ok(Self { name, id, address, transport, rendering, topology, agent })
    }

    /// The id without its `uuid:` prefix, as Sonos lists its speakers.
    pub(crate) fn uuid(&self) -> &str {
        self.id.strip_prefix("uuid:").unwrap_or(&self.id)
    }

    /// Every speaker in the Sonos system this one belongs to, and whether each is hidden. Nothing
    /// for other makes.
    pub(crate) fn group_members(&self) -> Option<Vec<(String, bool)>> {
        let answer = self.send(self.topology.as_ref()?, "GetZoneGroupState", "", &[]).ok()?;
        xml::group_members(answer.get("ZoneGroupState")?).ok()
    }

    /// Sends an action to the player's first (and only) instance.
    fn call(&self, service: &Service, action: &str, args: &[(&str, String)]) -> Result<HashMap<String, String>> {
        self.send(service, action, "<InstanceID>0</InstanceID>", args)
    }

    /// Sends an action and returns the values the player answers with.
    fn send(
        &self,
        service: &Service,
        action: &str,
        instance: &str,
        args: &[(&str, String)],
    ) -> Result<HashMap<String, String>> {
        let mut body = format!(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?><s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" \
             s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\"><s:Body><u:{action} xmlns:u=\"{}\">\
             {instance}",
            escape(&service.kind)
        );
        for (name, value) in args {
            body += &format!("<{name}>{}</{name}>", escape(value));
        }
        body += &format!("</u:{action}></s:Body></s:Envelope>");
        let response = self
            .agent
            .post(service.url.as_str())
            .header("Content-Type", "text/xml; charset=\"utf-8\"")
            .header("SOAPACTION", format!("\"{}#{action}\"", service.kind))
            .send(body.as_str())
            .map_err(|e| network(&e))?;
        let status = response.status().as_u16();
        let text = read(response, ANSWER_LIMIT)?;
        let nodes = xml::elements(&text).unwrap_or_default();
        if !(200..300).contains(&status) {
            let find = |name: &str| nodes.iter().find(|n| n.name() == name).map(|n| n.text.clone());
            return match find("errorCode").and_then(|c| c.parse().ok()) {
                Some(code) => Err(Error::Rejected(code, find("errorDescription").unwrap_or_default())),
                None => Err(Error::Network(format!("HTTP {status}"))),
            };
        }
        // Envelope, Body, the response, then each value.
        Ok(nodes.into_iter().filter(|n| n.path.len() == 4).map(|n| (n.name().to_owned(), n.text)).collect())
    }

    fn av(&self, action: &str, args: &[(&str, String)]) -> Result<HashMap<String, String>> {
        self.call(&self.transport, action, args)
    }

    /// Loads a song, to play when told to. `metadata` is its DIDL-Lite description.
    pub fn set_uri(&self, uri: &str, metadata: &str) -> Result<()> {
        self.av("SetAVTransportURI", &[("CurrentURI", uri.to_owned()), ("CurrentURIMetaData", metadata.to_owned())])
            .map(drop)
    }

    /// Readies the song to follow, so the player can move on without a gap.
    pub fn set_next_uri(&self, uri: &str, metadata: &str) -> Result<()> {
        self.av("SetNextAVTransportURI", &[("NextURI", uri.to_owned()), ("NextURIMetaData", metadata.to_owned())])
            .map(drop)
    }

    pub fn play(&self) -> Result<()> {
        self.av("Play", &[("Speed", "1".into())]).map(drop)
    }

    pub fn pause(&self) -> Result<()> {
        self.av("Pause", &[]).map(drop)
    }

    pub fn stop(&self) -> Result<()> {
        self.av("Stop", &[]).map(drop)
    }

    pub fn seek(&self, ms: u64) -> Result<()> {
        self.av("Seek", &[("Unit", "REL_TIME".into()), ("Target", format_time(ms))]).map(drop)
    }

    pub fn state(&self) -> Result<TransportState> {
        let answer = self.av("GetTransportInfo", &[])?;
        Ok(match answer.get("CurrentTransportState").map(String::as_str) {
            Some("PLAYING") => TransportState::Playing,
            Some("PAUSED_PLAYBACK" | "PAUSED_RECORDING") => TransportState::Paused,
            Some("TRANSITIONING") => TransportState::Transitioning,
            _ => TransportState::Stopped,
        })
    }

    pub fn position(&self) -> Result<Position> {
        let answer = self.av("GetPositionInfo", &[])?;
        let time = |name: &str| answer.get(name).and_then(|t| parse_time(t));
        Ok(Position {
            uri: answer.get("TrackURI").cloned().unwrap_or_default(),
            position_ms: time("RelTime"),
            duration_ms: time("TrackDuration"),
        })
    }

    /// The volume from 0 to 100, if the player has one that can be read.
    pub fn volume(&self) -> Option<u8> {
        let service = self.rendering.as_ref()?;
        let answer = self.call(service, "GetVolume", &[("Channel", "Master".into())]).ok()?;
        answer.get("CurrentVolume")?.trim().parse::<u32>().ok().map(|v| v.min(100) as u8)
    }

    pub fn set_volume(&self, volume: u8) -> Result<()> {
        let service = self.rendering.as_ref().ok_or_else(|| Error::Invalid("it has no volume control".into()))?;
        self.call(service, "SetVolume", &[("Channel", "Master".into()), ("DesiredVolume", volume.min(100).to_string())])
            .map(drop)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_round_trip() {
        assert_eq!(format_time(201_500), "0:03:21");
        assert_eq!(parse_time("0:03:21.500"), Some(201_500));
        assert_eq!(parse_time("1:00:00"), Some(3_600_000));
        assert_eq!(parse_time("0:00:01.5"), Some(1500));
        assert_eq!(parse_time("NOT_IMPLEMENTED"), None);
        assert_eq!(parse_time("0:03"), None);
    }
}
