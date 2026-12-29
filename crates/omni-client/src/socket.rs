use crate::ApiKey;
use rustls::pki_types::ServerName;
use rustls::{ClientConfig, crypto::aws_lc_rs};
use rustls_platform_verifier::BuilderVerifierExt;
use std::sync::Arc;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::header::AUTHORIZATION;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::{WebSocketStream, client_async_with_config};
use url::{Host, Url};

/// The WebSocket library traces the request, key included, and every message.
/// Trace logging is therefore compiled out through a feature of `log`.
const _: () = assert!(log::STATIC_MAX_LEVEL as usize <= log::LevelFilter::Debug as usize);

/// Matches the official Python client. Audio arrives in large single frames.
const MAX_MESSAGE: usize = 64 << 20;

pub trait Stream: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Stream for T {}

/// Opens a WebSocket. The error describes the failure without the address or
/// the key.
pub async fn connect(
    url: &Url,
    api_key: Option<&ApiKey>,
) -> Result<WebSocketStream<Box<dyn Stream>>, String> {
    let tls = tls_config().map_err(|error| error.to_string())?;
    connect_trusting(tls, url, api_key).await
}

async fn connect_trusting(
    tls: ClientConfig,
    url: &Url,
    api_key: Option<&ApiKey>,
) -> Result<WebSocketStream<Box<dyn Stream>>, String> {
    let mut request = url
        .as_str()
        .into_client_request()
        .map_err(|error| error.to_string())?;
    if let Some(key) = api_key {
        if url.scheme() != "wss" {
            return Err("an API key needs an encrypted connection".into());
        }
        request.headers_mut().insert(AUTHORIZATION, key.bearer());
    }
    let host = match url.host().ok_or("the address has no host")? {
        Host::Domain(name) => name.to_owned(),
        Host::Ipv4(ip) => ip.to_string(),
        Host::Ipv6(ip) => ip.to_string(),
    };
    let port = url
        .port_or_known_default()
        .ok_or("the address has no port")?;
    let tcp = TcpStream::connect((host.as_str(), port))
        .await
        .map_err(|error| error.to_string())?;
    // Small events such as a stop must not wait for more data to fill a packet.
    tcp.set_nodelay(true).map_err(|error| error.to_string())?;

    let stream: Box<dyn Stream> = if url.scheme() == "wss" {
        let name = ServerName::try_from(host).map_err(|error| error.to_string())?;
        let stream = TlsConnector::from(Arc::new(tls)).connect(name, tcp).await;
        Box::new(stream.map_err(|error| error.to_string())?)
    } else {
        Box::new(tcp)
    };
    let config = WebSocketConfig::default()
        .max_message_size(Some(MAX_MESSAGE))
        .max_frame_size(Some(MAX_MESSAGE));
    let (socket, _) = client_async_with_config(request, stream, Some(config))
        .await
        .map_err(|error| error.to_string())?;
    Ok(socket)
}

/// Trusts what the operating system trusts, including certificates the user
/// installed for their own server.
fn tls_config() -> Result<ClientConfig, rustls::Error> {
    Ok(
        ClientConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
            .with_safe_default_protocol_versions()?
            .with_platform_verifier()?
            .with_no_client_auth(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustls::pki_types::PrivateKeyDer;
    use rustls::{RootCertStore, ServerConfig};
    use tokio::net::TcpListener;
    use tokio_rustls::TlsAcceptor;
    use tokio_tungstenite::accept_hdr_async;
    use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};

    const SECRET: &str = "sk-test-123";

    /// A server's TLS settings, and a client's that trust only that server.
    fn trusted_pair() -> (ServerConfig, ClientConfig) {
        let key = rcgen::generate_simple_self_signed(["localhost".to_owned()]).unwrap();
        let provider = Arc::new(aws_lc_rs::default_provider());
        let mut roots = RootCertStore::empty();
        roots.add(key.cert.der().clone()).unwrap();
        let client = ClientConfig::builder_with_provider(provider.clone())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
        let server = ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![key.cert.der().clone()],
                PrivateKeyDer::try_from(key.signing_key.serialize_der()).unwrap(),
            )
            .unwrap();
        (server, client)
    }

    /// The `Authorization` header and request line that reach the server.
    async fn received(api_key: Option<&ApiKey>) -> (Option<String>, String) {
        let (server, client) = trusted_pair();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let url = Url::parse(&format!("wss://localhost:{port}/v1/realtime?model=m")).unwrap();

        let mut seen = None;
        let accept = async {
            let (tcp, _) = listener.accept().await.unwrap();
            let tls = TlsAcceptor::from(Arc::new(server)).accept(tcp).await;
            #[allow(clippy::result_large_err)] // The callback's signature is fixed.
            let record = |request: &Request, response: Response| {
                let header = request.headers().get(AUTHORIZATION);
                let header = header.map(|value| value.to_str().unwrap().to_owned());
                seen = Some((header, request.uri().to_string()));
                Ok(response)
            };
            accept_hdr_async(tls.unwrap(), record).await.unwrap()
        };
        let (_server, client) = tokio::join!(accept, connect_trusting(client, &url, api_key));
        client.unwrap();
        seen.unwrap()
    }

    #[tokio::test]
    async fn the_key_travels_only_in_its_header() {
        let key = ApiKey::new(SECRET).unwrap();
        let path = "/v1/realtime?model=m".to_owned();
        assert_eq!(
            received(Some(&key)).await,
            (Some(format!("Bearer {SECRET}")), path.clone())
        );
        assert_eq!(received(None).await, (None, path));
    }

    #[tokio::test]
    async fn the_key_is_never_sent_unencrypted() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let url = Url::parse(&format!("ws://localhost:{port}/")).unwrap();
        let key = ApiKey::new(SECRET).unwrap();

        let error = connect(&url, Some(&key)).await.err().unwrap();
        assert!(error.contains("encrypted"), "{error}");
        assert!(!error.contains(SECRET));
        // Refused before connecting at all.
        let waiting =
            tokio::time::timeout(std::time::Duration::from_millis(100), listener.accept());
        assert!(waiting.await.is_err());
    }
}
