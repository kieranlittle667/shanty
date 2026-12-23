//! What players and media servers have in common: a description of themselves, and services that
//! take commands.

use std::{collections::HashMap, io::Read, net::IpAddr, time::Duration};

use ureq::Agent;
use url::Url;

use crate::{
    Error, Result, is_local,
    xml::{Node, elements, escape},
};

const DESCRIPTION_LIMIT: u64 = 256 * 1024;
pub const TIMEOUT: Duration = Duration::from_secs(6);

/// Something a device can be told to do things through.
#[derive(Clone)]
pub struct Service {
    pub kind: String,
    pub url: Url,
}

pub fn agent() -> Agent {
    agent_within(Some(TIMEOUT))
}

/// An agent whose requests may take this long altogether, or any time at all.
pub fn agent_within(whole: Option<Duration>) -> Agent {
    Agent::config_builder()
        .http_status_as_error(false)
        // Nothing here should ever be sent elsewhere.
        .max_redirects(0)
        .max_redirects_will_error(false)
        .timeout_connect(Some(TIMEOUT))
        .timeout_global(whole)
        .user_agent(concat!("Shanty/", env!("CARGO_PKG_VERSION"), " UPnP/1.1"))
        .build()
        .into()
}

pub fn network(error: &ureq::Error) -> Error {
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

/// What a device says about itself at its description's address.
pub struct Description {
    pub address: IpAddr,
    location: Url,
    nodes: Vec<Node>,
    services: Vec<(String, Option<String>)>,
}

impl Description {
    /// Reads the description at `location`, giving up after `connect` on an address where nothing
    /// is listening.
    pub fn read(agent: &Agent, location: &Url, connect: Duration) -> Result<Self> {
        let address: IpAddr = match location.host() {
            Some(url::Host::Ipv4(a)) => IpAddr::V4(a),
            Some(url::Host::Ipv6(a)) => IpAddr::V6(a),
            _ => return Err(Error::NotLocal),
        };
        if location.scheme() != "http" || !is_local(address) {
            return Err(Error::NotLocal);
        }
        let request = agent.get(location.as_str()).config().timeout_connect(Some(connect)).build();
        let response = request.call().map_err(|e| network(&e))?;
        if !response.status().is_success() {
            return Err(Error::Invalid(format!("the description gave HTTP {}", response.status().as_u16())));
        }
        let nodes = elements(&read(response, DESCRIPTION_LIMIT)?)?;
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
        Ok(Self { address, location: location.clone(), nodes, services })
    }

    /// A detail of the main device, such as its `friendlyName`.
    pub fn top(&self, name: &str) -> Option<String> {
        self.nodes
            .iter()
            .find(|n| n.path.len() == 3 && n.path[1] == "device" && n.name() == name)
            .map(|n| n.text.clone())
    }

    /// The first service whose type contains `needle`.
    pub fn service(&self, needle: &str) -> Result<Option<Service>> {
        let Some((kind, Some(path))) = self.services.iter().find(|(kind, _)| kind.contains(needle)).cloned() else {
            return Ok(None);
        };
        let url = self.location.join(&path).map_err(|_| Error::Invalid("a bad control address".into()))?;
        // A description may only send commands to the device that published it.
        if url.scheme() != "http" || url.host() != self.location.host() {
            return Err(Error::NotLocal);
        }
        Ok(Some(Service { kind, url }))
    }
}

/// Sends an action and returns the values the device answers with. `instance` is XML put before
/// the arguments.
pub fn send(
    agent: &Agent,
    service: &Service,
    action: &str,
    instance: &str,
    args: &[(&str, String)],
    limit: u64,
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
    let response = agent
        .post(service.url.as_str())
        .header("Content-Type", "text/xml; charset=\"utf-8\"")
        .header("SOAPACTION", format!("\"{}#{action}\"", service.kind))
        .send(body.as_str())
        .map_err(|e| network(&e))?;
    let status = response.status().as_u16();
    let nodes = elements(&read(response, limit)?);
    if !(200..300).contains(&status) {
        let nodes = nodes.unwrap_or_default();
        let find = |name: &str| nodes.iter().find(|n| n.name() == name).map(|n| n.text.clone());
        return match find("errorCode").and_then(|c| c.parse().ok()) {
            Some(code) => Err(Error::Rejected(code, find("errorDescription").unwrap_or_default())),
            None => Err(Error::Network(format!("HTTP {status}"))),
        };
    }
    // Envelope, Body, the response, then each value.
    let nodes = nodes.unwrap_or_default();
    Ok(nodes.into_iter().filter(|n| n.path.len() == 4).map(|n| (n.name().to_owned(), n.text)).collect())
}
