use std::fmt;
use url::{Host, Url};

const DEFAULT_PATH: &str = "/v1/realtime";

/// The server address the user chose, checked before anything connects to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoint(Url);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndpointError {
    Malformed,
    /// Only `ws`, `wss`, `http` and `https` addresses can be used.
    UnsupportedScheme,
    /// Unencrypted connections are limited to this device, since they would
    /// expose the conversation to the network.
    InsecureRemote,
    /// The address is shown on screen, so it must not hold a password.
    ContainsCredentials,
}

impl Endpoint {
    /// Accepts a full address, or a server root such as `https://host:8099`.
    pub fn parse(address: &str) -> Result<Self, EndpointError> {
        let mut url = Url::parse(address.trim()).map_err(|_| EndpointError::Malformed)?;
        let scheme = match url.scheme() {
            "ws" | "http" => "ws",
            "wss" | "https" => "wss",
            _ => return Err(EndpointError::UnsupportedScheme),
        };
        url.set_scheme(scheme)
            .map_err(|()| EndpointError::UnsupportedScheme)?;
        if !url.username().is_empty() || url.password().is_some() {
            return Err(EndpointError::ContainsCredentials);
        }
        let is_local = match url.host().ok_or(EndpointError::Malformed)? {
            Host::Domain(name) => name == "localhost",
            Host::Ipv4(ip) => ip.is_loopback(),
            Host::Ipv6(ip) => ip.is_loopback(),
        };
        if scheme == "ws" && !is_local {
            return Err(EndpointError::InsecureRemote);
        }
        if url.path() == "/" {
            url.set_path(DEFAULT_PATH);
        }
        url.set_fragment(None);
        Ok(Self(url))
    }

    /// Adds the profile's query, replacing any parameter it sets itself.
    pub(crate) fn with_query(&self, query: &[(&str, &str)]) -> Url {
        let kept: Vec<(String, String)> = self
            .0
            .query_pairs()
            .filter(|(key, _)| query.iter().all(|(name, _)| name != key))
            .map(|(key, value)| (key.into_owned(), value.into_owned()))
            .collect();
        let mut url = self.0.clone();
        url.query_pairs_mut()
            .clear()
            .extend_pairs(kept)
            .extend_pairs(query);
        url
    }
}

impl fmt::Display for Endpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(address: &str) -> Result<String, EndpointError> {
        Endpoint::parse(address).map(|endpoint| endpoint.to_string())
    }

    #[test]
    fn server_roots_get_the_realtime_path() {
        for (address, expected) in [
            ("https://host:8099", "wss://host:8099/v1/realtime"),
            (
                " http://localhost:8099/ ",
                "ws://localhost:8099/v1/realtime",
            ),
            ("ws://[::1]:8099", "ws://[::1]:8099/v1/realtime"),
            (
                "wss://host/proxy/v1/realtime",
                "wss://host/proxy/v1/realtime",
            ),
        ] {
            assert_eq!(parsed(address).as_deref(), Ok(expected));
        }
    }

    #[test]
    fn unsafe_or_unusable_addresses_are_refused() {
        for (address, error) in [
            ("ws://192.168.1.20:8099", EndpointError::InsecureRemote),
            (
                "http://localhost.example.com",
                EndpointError::InsecureRemote,
            ),
            ("wss://user:secret@host", EndpointError::ContainsCredentials),
            ("ftp://host", EndpointError::UnsupportedScheme),
            ("localhost:8099", EndpointError::UnsupportedScheme),
            ("", EndpointError::Malformed),
        ] {
            assert_eq!(parsed(address), Err(error), "{address}");
        }
    }

    #[test]
    fn profile_parameters_replace_the_users() {
        let endpoint = Endpoint::parse("wss://host/v1/realtime?autostart=1&route=a").unwrap();
        assert_eq!(
            endpoint.with_query(&[("autostart", "0")]).as_str(),
            "wss://host/v1/realtime?route=a&autostart=0"
        );
    }
}
