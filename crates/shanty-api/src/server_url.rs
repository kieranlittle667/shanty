use url::{Host, Url};

use crate::{Error, Result};

/// A checked server address, with any base path ending in `/`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerUrl(Url);

impl ServerUrl {
    /// Reads what the user typed. A bare host name gets `https://`.
    pub fn parse(input: &str, allow_insecure: bool) -> Result<Self> {
        let input = input.trim();
        if input.is_empty() {
            return Err(Error::BadAddress("it is empty"));
        }
        let with_scheme = if input.contains("://") { input.to_owned() } else { format!("https://{input}") };
        let mut url = Url::parse(&with_scheme).map_err(|_| Error::BadAddress("it isn't a web address"))?;
        if !matches!(url.scheme(), "http" | "https") {
            return Err(Error::BadAddress("only http and https work"));
        }
        if url.host().is_none() {
            return Err(Error::BadAddress("it has no host name"));
        }
        if !url.username().is_empty() || url.password().is_some() {
            return Err(Error::BadAddress("put the username and password in their own fields"));
        }
        if url.query().is_some() || url.fragment().is_some() {
            return Err(Error::BadAddress("remove everything from ? or # onwards"));
        }
        if url.scheme() == "http" && !allow_insecure && !is_loopback(&url) {
            return Err(Error::InsecureAddress);
        }
        if !url.path().ends_with('/') {
            let path = format!("{}/", url.path());
            url.set_path(&path);
        }
        Ok(Self(url))
    }

    /// The address of `path`, which is relative to the base path.
    pub(crate) fn join(&self, path: &str) -> Url {
        let mut url = self.0.clone();
        let full = format!("{}{}", url.path(), path.trim_start_matches('/'));
        url.set_path(&full);
        url
    }

    pub fn is_encrypted(&self) -> bool {
        self.0.scheme() == "https"
    }

    pub fn host(&self) -> &str {
        self.0.host_str().unwrap_or_default()
    }

    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

fn is_loopback(url: &Url) -> bool {
    match url.host() {
        Some(Host::Domain(name)) => name.eq_ignore_ascii_case("localhost"),
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    }
}

/// A link from the server that is safe to hand to the browser: only `http` and `https`, with no
/// embedded credentials. Anything else, such as `file:` or an app's own scheme, is refused.
pub fn safe_web_link(link: &str) -> Option<String> {
    let url = Url::parse(link.trim()).ok()?;
    let safe = matches!(url.scheme(), "http" | "https")
        && url.host().is_some()
        && url.username().is_empty()
        && url.password().is_none();
    safe.then(|| url.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bare_host_gets_https_and_trailing_slash() {
        let url = ServerUrl::parse("music.example.org/navidrome", false).unwrap();
        assert_eq!(url.as_str(), "https://music.example.org/navidrome/");
        assert_eq!(url.join("rest/ping").as_str(), "https://music.example.org/navidrome/rest/ping");
    }

    #[test]
    fn plain_http_needs_loopback_or_consent() {
        assert_eq!(ServerUrl::parse("http://music.example.org", false), Err(Error::InsecureAddress));
        assert!(ServerUrl::parse("http://music.example.org", true).is_ok());
        assert!(ServerUrl::parse("http://127.0.0.1:4533", false).is_ok());
        assert!(ServerUrl::parse("http://localhost:4533", false).is_ok());
        assert!(ServerUrl::parse("http://[::1]:4533", false).is_ok());
        // Looks local, isn't.
        assert!(ServerUrl::parse("http://localhost.example.org", false).is_err());
    }

    #[test]
    fn credentials_queries_and_other_schemes_are_refused() {
        assert!(ServerUrl::parse("https://user:pw@example.org", false).is_err());
        assert!(ServerUrl::parse("https://example.org/?u=a", false).is_err());
        assert!(ServerUrl::parse("ftp://example.org", false).is_err());
        assert!(ServerUrl::parse("file:///etc/passwd", true).is_err());
    }

    #[test]
    fn only_web_links_are_safe() {
        assert!(safe_web_link("https://example.org/a").is_some());
        for bad in ["file:///c:/windows", "javascript:alert(1)", "ms-settings:", "https://a@b.org", "calc.exe"] {
            assert!(safe_web_link(bad).is_none(), "{bad}");
        }
    }
}
