//! One player: reading its description and sending it commands.

use std::{collections::HashMap, net::IpAddr, time::Duration};

use ureq::Agent;
use url::Url;

use crate::{
    Error, Result,
    device::{self, Description, Service, TIMEOUT},
    xml,
};

const ANSWER_LIMIT: u64 = 256 * 1024;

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
        let agent = device::agent();
        let about = Description::read(&agent, location, connect)?;
        let transport =
            about.service(":AVTransport:")?.ok_or_else(|| Error::Invalid("it can't play audio sent to it".into()))?;
        let rendering = about.service(":RenderingControl:")?;
        let topology = about.service(":ZoneGroupTopology:")?;
        let address = about.address;
        // Sonos gives the room a speaker is in separately, and a friendly name that is mostly its
        // address and serial number.
        let name = about
            .top("roomName")
            .or_else(|| about.top("friendlyName"))
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| address.to_string());
        let id = about.top("UDN").unwrap_or_else(|| address.to_string());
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
        device::send(&self.agent, service, action, instance, args, ANSWER_LIMIT)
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
