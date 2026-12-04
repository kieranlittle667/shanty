//! Blocking client for the OpenSubsonic API and Navidrome's own REST API.
//!
//! Everything here blocks the calling thread, so call it from a worker thread.
//!
//! Security rules this crate enforces, and which changes must keep:
//!
//! * Credentials only go to the server the user configured. API requests never follow redirects.
//! * Plain `http` is refused unless the host is this computer or the user opted in.
//! * When the server supports `formPost`, credentials travel in the request body, not the URL.
//! * Errors never contain request URLs, parameters or tokens, so they are safe to log and show.
//! * Response bodies are size limited.

pub mod error;
pub mod events;
mod http;
pub mod models;
pub mod native;
pub mod public;
pub mod server_url;
pub mod subsonic;

pub use error::{Error, Result};
pub use server_url::{ServerUrl, safe_web_link};
pub use subsonic::{AlbumQuery, Auth, MediaResponse, Params, StreamOptions, Subsonic};
pub use zeroize::Zeroizing;

/// The client name sent to servers, which Navidrome shows in its player list.
pub const CLIENT_NAME: &str = "Shanty";
/// The Subsonic protocol version this client speaks.
pub const PROTOCOL_VERSION: &str = "1.16.1";
