use std::fmt;
use tokio_tungstenite::tungstenite::http::HeaderValue;

/// A key for one backend. Debug output and errors never contain it.
#[derive(Clone, Debug)]
pub struct ApiKey(HeaderValue);

/// The key is empty or has characters that no key contains.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidApiKey;

impl fmt::Display for InvalidApiKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the API key is empty or has invalid characters")
    }
}

impl std::error::Error for InvalidApiKey {}

impl ApiKey {
    /// Ignores surrounding whitespace, which often comes along when pasting.
    pub fn new(secret: &str) -> Result<Self, InvalidApiKey> {
        let secret = secret.trim();
        if secret.is_empty() || !secret.bytes().all(|byte| byte.is_ascii_graphic()) {
            return Err(InvalidApiKey);
        }
        let mut header =
            HeaderValue::from_str(&format!("Bearer {secret}")).map_err(|_| InvalidApiKey)?;
        header.set_sensitive(true);
        Ok(Self(header))
    }

    pub(crate) fn bearer(&self) -> HeaderValue {
        self.0.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pasted_whitespace_is_ignored_and_unusable_keys_are_refused() {
        assert_eq!(ApiKey::new(" abc\n").unwrap().bearer(), "Bearer abc");
        for key in ["", " \n", "a b", "a\r\nX-Other: b", "clé"] {
            assert_eq!(ApiKey::new(key).err(), Some(InvalidApiKey), "{key:?}");
        }
    }

    #[test]
    fn debug_output_hides_the_key() {
        let debug = format!("{:?}", ApiKey::new("abc").unwrap());
        assert!(!debug.contains("abc"), "{debug}");
    }
}
