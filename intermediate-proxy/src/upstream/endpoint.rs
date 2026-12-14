use axum::http::{HeaderMap, Method};
use bytes::Bytes;
use wreq::Client;

/// Hop-by-hop + connection-scoped headers we must NOT forward to the
/// upstream worker endpoint. In particular, leaking the client's `host`
/// causes Cloudflare workers.dev to reject the request with 421
/// ("Misdirected Request") because the SNI doesn't match the Host header.
const SKIP_HEADERS: &[&str] = &[
    "host",
    "accept-encoding",
    "content-length",
    "transfer-encoding",
    "connection",
    "keep-alive",
    "proxy-connection",
    "te",
    "trailer",
    "upgrade",
    "cf-connecting-ip",
    "cf-ipcountry",
    "cf-ray",
    "cf-visitor",
    "x-forwarded-for",
    "x-forwarded-proto",
    "x-forwarded-host",
    "x-real-ip",
];

pub async fn forward(
    client: &Client,
    endpoint_url: &str,
    method: &Method,
    headers: &HeaderMap,
    body: Bytes,
    extra_headers: Option<&HeaderMap>,
) -> Result<wreq::Response, wreq::Error> {
    let mut req_headers = wreq::header::HeaderMap::new();

    for (name, value) in headers.iter() {
        if SKIP_HEADERS.contains(&name.as_str()) {
            continue;
        }
        if let (Ok(n), Ok(v)) = (
            wreq::header::HeaderName::from_bytes(name.as_str().as_bytes()),
            wreq::header::HeaderValue::from_bytes(value.as_bytes()),
        ) {
            req_headers.append(n, v);
        }
    }

    if let Some(extra) = extra_headers {
        for (name, value) in extra.iter() {
            if let (Ok(n), Ok(v)) = (
                wreq::header::HeaderName::from_bytes(name.as_str().as_bytes()),
                wreq::header::HeaderValue::from_bytes(value.as_bytes()),
            ) {
                req_headers.insert(n, v);
            }
        }
    }

    req_headers.insert(
        wreq::header::ACCEPT_ENCODING,
        wreq::header::HeaderValue::from_static("identity"),
    );

    let wreq_method =
        wreq::Method::from_bytes(method.as_str().as_bytes()).unwrap_or(wreq::Method::GET);
    let mut req_builder = client.request(wreq_method, endpoint_url).headers(req_headers);

    if *method != Method::GET && *method != Method::HEAD && !body.is_empty() {
        req_builder = req_builder.body(body);
    }

    req_builder.send().await
}
