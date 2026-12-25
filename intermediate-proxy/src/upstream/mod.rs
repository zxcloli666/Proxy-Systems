pub mod endpoint;
pub mod http_proxy;
pub mod socks;

use dashmap::DashMap;
use std::sync::Arc;
use std::time::Duration;
use wreq::Client;

pub const DEFAULT_EMULATION: &str = "chrome_137";

#[derive(Clone)]
pub enum UpstreamKind {
    Endpoint {
        url: String,
        client: Client,
    },
    HttpProxy {
        proxy_url: String,
        clients: Arc<DashMap<String, Client>>,
    },
    Socks5 {
        proxy_url: String,
        clients: Arc<DashMap<String, Client>>,
    },
}

impl std::fmt::Debug for UpstreamKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Endpoint { url, .. } => f.debug_struct("Endpoint").field("url", url).finish(),
            Self::HttpProxy { proxy_url, clients } => f
                .debug_struct("HttpProxy")
                .field("proxy_url", proxy_url)
                .field("clients", &clients.len())
                .finish(),
            Self::Socks5 { proxy_url, clients } => f
                .debug_struct("Socks5")
                .field("proxy_url", proxy_url)
                .field("clients", &clients.len())
                .finish(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Upstream {
    pub kind: UpstreamKind,
}

pub fn is_known_emulation(name: &str) -> bool {
    parse_emulation_value(name.trim()).is_some()
}

fn parse_emulation_value(name: &str) -> Option<wreq_util::Emulation> {
    let profile: wreq_util::Profile =
        serde_json::from_value(serde_json::Value::String(name.to_string())).ok()?;
    Some(wreq_util::Emulation::builder().profile(profile).build())
}

pub fn resolve_emulation(requested: Option<&str>) -> (String, wreq_util::Emulation) {
    let name = requested
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .unwrap_or(DEFAULT_EMULATION);

    if let Some(e) = parse_emulation_value(name) {
        return (name.to_string(), e);
    }

    tracing::warn!(
        requested = name,
        fallback = DEFAULT_EMULATION,
        "unknown emulation profile, falling back to default"
    );
    let fallback = parse_emulation_value(DEFAULT_EMULATION)
        .expect("built-in default emulation profile must parse");
    (DEFAULT_EMULATION.to_string(), fallback)
}

fn build_endpoint_client() -> Client {
    Client::builder()
        .http1_only()
        .no_proxy()
        .connect_timeout(Duration::from_secs(5))
        .pool_max_idle_per_host(256)
        .pool_idle_timeout(Duration::from_secs(90))
        .tcp_keepalive(Duration::from_secs(30))
        .tcp_nodelay(true)
        .redirect(wreq::redirect::Policy::none())
        .build()
        .expect("failed to build endpoint client")
}

fn build_proxy_client(proxy_url: &str, emulation: wreq_util::Emulation) -> Client {
    Client::builder()
        .emulation(emulation)
        .proxy(wreq::Proxy::all(proxy_url).expect("invalid proxy URL"))
        .connect_timeout(Duration::from_secs(5))
        .pool_max_idle_per_host(256)
        .pool_idle_timeout(Duration::from_secs(90))
        .tcp_keepalive(Duration::from_secs(30))
        .tcp_nodelay(true)
        .redirect(wreq::redirect::Policy::none())
        .build()
        .expect("failed to build proxied client")
}

impl Upstream {
    pub fn proxied_client(
        proxy_url: &str,
        clients: &DashMap<String, Client>,
        requested: Option<&str>,
    ) -> Client {
        let (profile, emulation) = resolve_emulation(requested);
        if let Some(existing) = clients.get(&profile) {
            return existing.clone();
        }
        clients
            .entry(profile)
            .or_insert_with(|| build_proxy_client(proxy_url, emulation))
            .clone()
    }
}

pub fn parse_upstream(url: &str) -> Upstream {
    let url_trimmed = url.trim();

    if url_trimmed.starts_with("socks5://") || url_trimmed.starts_with("socks5h://") {
        let proxy_url = url_trimmed.to_string();
        let clients = Arc::new(DashMap::new());
        let (profile, emulation) = resolve_emulation(None);
        clients.insert(profile, build_proxy_client(&proxy_url, emulation));
        Upstream {
            kind: UpstreamKind::Socks5 { proxy_url, clients },
        }
    } else if url_trimmed.starts_with("forward://") {
        let proxy_url = url_trimmed.replacen("forward://", "http://", 1);
        let clients = Arc::new(DashMap::new());
        let (profile, emulation) = resolve_emulation(None);
        clients.insert(profile, build_proxy_client(&proxy_url, emulation));
        Upstream {
            kind: UpstreamKind::HttpProxy { proxy_url, clients },
        }
    } else {
        Upstream {
            kind: UpstreamKind::Endpoint {
                url: url_trimmed.to_string(),
                client: build_endpoint_client(),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::{HeaderMap, HeaderValue, Method};
    use bytes::Bytes;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn emulation_profiles_parse_and_fallback() {
        assert!(is_known_emulation("okhttp_5"));
        assert!(is_known_emulation("chrome_137"));
        assert!(!is_known_emulation("not_a_real_browser"));

        let (name, _) = resolve_emulation(Some("okhttp_5"));
        assert_eq!(name, "okhttp_5");

        let (fallback, _) = resolve_emulation(Some("unknown_profile"));
        assert_eq!(fallback, DEFAULT_EMULATION);
    }

    #[test]
    fn socks5_upstream_caches_clients_per_profile() {
        let up = parse_upstream("socks5://127.0.0.1:1080");
        match &up.kind {
            UpstreamKind::Socks5 { proxy_url, clients } => {
                assert_eq!(clients.len(), 1);
                let _ = Upstream::proxied_client(proxy_url, clients, Some("okhttp_5"));
                assert_eq!(clients.len(), 2);
                let _ = Upstream::proxied_client(proxy_url, clients, Some("okhttp_5"));
                assert_eq!(clients.len(), 2);
            }
            other => panic!("expected Socks5, got {other:?}"),
        }
    }

    #[test]
    fn socks5h_parses_as_socks5() {
        let up = parse_upstream("socks5h://127.0.0.1:1080");
        assert!(matches!(up.kind, UpstreamKind::Socks5 { .. }));
    }

    async fn read_request_head(listener: TcpListener) -> String {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut head = Vec::new();
        let mut buf = [0u8; 4096];
        while !head.windows(4).any(|w| w == b"\r\n\r\n") {
            let n = socket.read(&mut buf).await.unwrap();
            if n == 0 {
                break;
            }
            head.extend_from_slice(&buf[..n]);
        }
        socket
            .write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\nok")
            .await
            .unwrap();
        String::from_utf8_lossy(&head).into_owned()
    }

    #[tokio::test]
    async fn okhttp5_proxied_request_keeps_caller_headers_without_duplicates() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(read_request_head(listener));

        let up = parse_upstream(&format!("forward://{addr}"));
        let UpstreamKind::HttpProxy { proxy_url, clients } = &up.kind else {
            panic!("expected HttpProxy");
        };
        let client = Upstream::proxied_client(proxy_url, clients, Some("okhttp_5"));

        let mut headers = HeaderMap::new();
        headers.insert(
            "user-agent",
            HeaderValue::from_static("SoundCloud/2026.11.05"),
        );
        headers.insert(
            "accept",
            HeaderValue::from_static("application/json; charset=utf-8"),
        );
        headers.insert("authorization", HeaderValue::from_static("OAuth test"));
        headers.insert("udid", HeaderValue::from_static("dev-123"));

        let resp = http_proxy::forward(
            &client,
            "http://api-mobile.soundcloud.com/me",
            &Method::GET,
            &headers,
            Bytes::new(),
            None,
        )
        .await
        .unwrap();
        assert_eq!(resp.status().as_u16(), 200);

        let raw = server.await.unwrap();
        let lower = raw.to_ascii_lowercase();
        assert!(lower.contains("user-agent: soundcloud/2026.11.05\r\n"), "{raw}");
        assert_eq!(lower.matches("\r\nuser-agent:").count(), 1, "{raw}");
        assert!(
            lower.contains("accept: application/json; charset=utf-8\r\n"),
            "{raw}"
        );
        assert!(lower.contains("authorization: oauth test\r\n"), "{raw}");
        assert!(lower.contains("udid: dev-123\r\n"), "{raw}");
        assert!(lower.contains("host: api-mobile.soundcloud.com\r\n"), "{raw}");
    }

    #[tokio::test]
    async fn endpoint_request_uses_http1_and_strips_client_host() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(read_request_head(listener));

        let up = parse_upstream(&format!("http://{addr}/proxy"));
        let UpstreamKind::Endpoint { url, client } = &up.kind else {
            panic!("expected Endpoint");
        };

        let mut headers = HeaderMap::new();
        headers.insert("host", HeaderValue::from_static("wrong.example"));
        headers.insert("x-target", HeaderValue::from_static("aHR0cHM6Ly9leGFtcGxlLmNvbQ=="));

        let resp = endpoint::forward(client, url, &Method::GET, &headers, Bytes::new(), None)
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 200);

        let raw = server.await.unwrap();
        assert!(raw.starts_with("GET /proxy HTTP/1.1\r\n"), "{raw}");
        let lower = raw.to_ascii_lowercase();
        assert!(!lower.contains("wrong.example"), "{raw}");
        assert!(lower.contains("accept-encoding: identity\r\n"), "{raw}");
    }

    #[tokio::test]
    async fn proxied_request_strips_hop_by_hop_and_derives_host_from_target() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(read_request_head(listener));

        let up = parse_upstream(&format!("forward://{addr}"));
        let UpstreamKind::HttpProxy { proxy_url, clients } = &up.kind else {
            panic!("expected HttpProxy");
        };
        let client = Upstream::proxied_client(proxy_url, clients, None);

        let mut headers = HeaderMap::new();
        headers.insert("host", HeaderValue::from_static("proxy.internal:8080"));
        headers.insert("connection", HeaderValue::from_static("keep-alive, x-hop"));
        headers.insert("x-hop", HeaderValue::from_static("secret"));
        headers.insert("keep-alive", HeaderValue::from_static("timeout=5"));
        headers.insert("proxy-connection", HeaderValue::from_static("keep-alive"));
        headers.insert("transfer-encoding", HeaderValue::from_static("chunked"));
        headers.insert("upgrade", HeaderValue::from_static("h2c"));
        headers.insert("te", HeaderValue::from_static("gzip"));
        headers.insert("content-length", HeaderValue::from_static("11"));
        headers.insert("content-type", HeaderValue::from_static("application/json"));

        let resp = http_proxy::forward(
            &client,
            "http://example.com:8080/api",
            &Method::POST,
            &headers,
            Bytes::from_static(b"{\"ok\":true}"),
            None,
        )
        .await
        .unwrap();
        assert_eq!(resp.status().as_u16(), 200);

        let raw = server.await.unwrap();
        let lower = raw.to_ascii_lowercase();
        assert!(lower.contains("host: example.com:8080\r\n"), "{raw}");
        assert_eq!(lower.matches("\r\nhost:").count(), 1, "{raw}");
        assert!(!lower.contains("proxy.internal"), "{raw}");
        assert!(!lower.contains("\r\nconnection:"), "{raw}");
        assert!(!lower.contains("\r\nx-hop:"), "{raw}");
        assert!(!lower.contains("\r\nkeep-alive:"), "{raw}");
        assert!(!lower.contains("\r\nproxy-connection:"), "{raw}");
        assert!(!lower.contains("\r\ntransfer-encoding:"), "{raw}");
        assert!(!lower.contains("\r\nupgrade:"), "{raw}");
        assert!(!lower.contains("\r\nte:"), "{raw}");
        assert!(
            lower.contains("content-type: application/json\r\n"),
            "{raw}"
        );
        assert!(lower.contains("content-length: 11\r\n"), "{raw}");
        assert_eq!(lower.matches("\r\ncontent-length:").count(), 1, "{raw}");
    }
}
