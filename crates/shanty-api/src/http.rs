use std::{io::Read, time::Duration};

use ureq::{
    Agent, Body,
    http::Response,
    tls::{RootCerts, TlsConfig},
};
use url::Url;

use crate::{Error, Result};

/// The biggest API answer read into memory.
pub const MAX_API_BODY: u64 = 64 * 1024 * 1024;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const RESPONSE_TIMEOUT: Duration = Duration::from_secs(60);

fn builder() -> ureq::config::ConfigBuilder<ureq::typestate::AgentScope> {
    Agent::config_builder()
        .http_status_as_error(false)
        .timeout_connect(Some(CONNECT_TIMEOUT))
        .timeout_recv_response(Some(RESPONSE_TIMEOUT))
        // The operating system's trust store, so a certificate authority the user has installed
        // works. There is deliberately no way to turn verification off.
        .tls_config(TlsConfig::builder().root_certs(RootCerts::PlatformVerifier).build())
        .user_agent(concat!("Shanty/", env!("CARGO_PKG_VERSION")))
}

/// For API requests, which carry credentials: redirects are returned, not followed.
pub fn api_agent() -> Agent {
    builder().max_redirects(0).max_redirects_will_error(false).build().into()
}

/// For public addresses such as radio stations, which are sent no credentials.
pub fn public_agent() -> Agent {
    builder().max_redirects(5).build().into()
}

/// Turns a transport error into one with no URL in it.
pub fn transport_error(error: &ureq::Error) -> Error {
    use ureq::Error as U;
    match error {
        U::Timeout(_) => Error::Network("the connection timed out".into()),
        U::HostNotFound => Error::Network("the host name wasn't found".into()),
        U::ConnectionFailed => Error::Network("the connection was refused".into()),
        U::Io(e) => {
            let text = e.to_string();
            if text.contains("certificate") { Error::Certificate } else { Error::Network(e.kind().to_string()) }
        }
        U::Tls(_) | U::Rustls(_) => Error::Certificate,
        U::BodyExceedsLimit(_) => Error::TooLarge,
        U::TooManyRedirects => Error::Redirected(None),
        _ => Error::Network("the request failed".into()),
    }
}

/// Checks the HTTP status of an answer to an authenticated request.
pub fn check_status(url: &Url, response: &Response<Body>) -> Result<()> {
    let status = response.status().as_u16();
    match status {
        200..=299 => Ok(()),
        300..=399 => {
            let host = response
                .headers()
                .get("location")
                .and_then(|value| value.to_str().ok())
                .and_then(|location| url.join(location).ok())
                .and_then(|to| to.host_str().map(str::to_owned));
            Err(Error::Redirected(host))
        }
        401 => Err(Error::Unauthorized),
        403 => Err(Error::Forbidden),
        404 | 410 | 501 => Err(Error::NotSupported),
        429 => Err(Error::Busy),
        _ => Err(Error::Http(status)),
    }
}

/// Reads a whole body, refusing one over `limit` bytes.
pub fn read_limited(body: Body, limit: u64) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    body.into_reader().take(limit + 1).read_to_end(&mut data).map_err(|e| Error::Network(e.kind().to_string()))?;
    if data.len() as u64 > limit {
        return Err(Error::TooLarge);
    }
    Ok(data)
}
