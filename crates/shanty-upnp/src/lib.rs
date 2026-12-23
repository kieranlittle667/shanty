//! Playing on other devices, and browsing media servers.
//!
//! Players are UPnP and DLNA media renderers, which include HEOS, MusicCast and
//! most network speakers and televisions.
//!
//! A renderer plays audio it fetches itself from an address it is given. So [`Relay`] serves each
//! song from this computer, under an address that can't be guessed and only to that renderer. The
//! server's address and credentials never reach the device.
//!
//! Everything here is blocking, and only talks to addresses on the local network.

mod device;
mod didl;
mod error;
#[cfg(any(test, feature = "fake"))]
pub mod fake;
mod relay;
mod renderer;
mod server;
mod ssdp;
mod xml;

pub use didl::{Metadata, mime_for, stream_type};
pub use error::{Error, Result};
pub use relay::{Body, Open, Relay};
pub use renderer::{Position, Renderer, TransportState, format_time, parse_time};
pub use server::{Container, Entry, MediaItem, MediaServer, Page, Resource, Stream};
pub use ssdp::{discover, discover_servers};

use std::net::IpAddr;

/// Whether this address is one on a home or office network, where players live. Anything else is
/// refused, so a hostile description can't point Shanty at the internet.
pub fn is_local(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(a) => a.is_private() || a.is_link_local() || a.is_loopback(),
        IpAddr::V6(a) => {
            let first = a.segments()[0];
            a.is_loopback() || (first & 0xfe00) == 0xfc00 || (first & 0xffc0) == 0xfe80
        }
    }
}
