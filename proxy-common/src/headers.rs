use axum::http::{header::ACCEPT_ENCODING, HeaderMap, HeaderValue};

const SKIP_REQUEST_HEADERS: &[&str] = &[
    "x-target",
    "x-proxy-auth",
    "host",
    "accept-encoding",
    "connection",
    "keep-alive",
    "proxy-connection",
    "proxy-authenticate",
    "proxy-authorization",
    "transfer-encoding",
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

const SKIP_RESPONSE_HEADERS: &[&str] = &[
    "content-security-policy",
    "x-frame-options",
    "content-encoding",
    "content-length",
    "transfer-encoding",
];

fn connection_nominated_headers(headers: &HeaderMap) -> Vec<String> {
    let mut nominated = Vec::new();
    for value in headers.get_all("connection") {
        let Ok(raw) = value.to_str() else {
            continue;
        };
        for token in raw.split(',') {
            let trimmed = token.trim();
            if !trimmed.is_empty() {
                nominated.push(trimmed.to_ascii_lowercase());
            }
        }
    }
    nominated
}

fn is_allowed_te(value: &HeaderValue) -> bool {
    value
        .to_str()
        .ok()
        .map(str::trim)
        .is_some_and(|v| v.eq_ignore_ascii_case("trailers"))
}

pub fn filter_request_headers(headers: &HeaderMap) -> HeaderMap {
    let nominated = connection_nominated_headers(headers);
    let mut filtered = HeaderMap::new();
    for (name, value) in headers.iter() {
        let name_lower = name.as_str();
        if SKIP_REQUEST_HEADERS.contains(&name_lower) {
            continue;
        }
        if nominated.iter().any(|h| h == name_lower) {
            continue;
        }
        if name_lower == "te" && !is_allowed_te(value) {
            continue;
        }
        filtered.append(name.clone(), value.clone());
    }
    filtered.insert(ACCEPT_ENCODING, HeaderValue::from_static("identity"));
    filtered
}

pub fn filter_response_headers(headers: &HeaderMap) -> HeaderMap {
    let mut filtered = HeaderMap::new();
    for (name, value) in headers.iter() {
        let name_lower = name.as_str();
        if !SKIP_RESPONSE_HEADERS.contains(&name_lower) {
            filtered.append(name.clone(), value.clone());
        }
    }
    filtered
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::header::HeaderName;

    #[test]
    fn strips_host_proxy_and_hop_by_hop_headers() {
        let mut headers = HeaderMap::new();
        headers.insert("host", HeaderValue::from_static("proxy.internal"));
        headers.insert(
            "x-target",
            HeaderValue::from_static("aHR0cHM6Ly9leGFtcGxlLmNvbQ=="),
        );
        headers.insert("x-proxy-auth", HeaderValue::from_static("secret"));
        headers.insert(
            "connection",
            HeaderValue::from_static("keep-alive, X-Custom-Hop"),
        );
        headers.insert("keep-alive", HeaderValue::from_static("timeout=5"));
        headers.insert("proxy-connection", HeaderValue::from_static("keep-alive"));
        headers.insert("proxy-authorization", HeaderValue::from_static("Basic abc"));
        headers.insert("transfer-encoding", HeaderValue::from_static("chunked"));
        headers.insert("trailer", HeaderValue::from_static("Expires"));
        headers.insert("upgrade", HeaderValue::from_static("h2c"));
        headers.insert("x-custom-hop", HeaderValue::from_static("drop-me"));
        headers.insert("x-forwarded-host", HeaderValue::from_static("edge.example"));
        headers.insert("accept-encoding", HeaderValue::from_static("gzip, br"));
        headers.insert("content-type", HeaderValue::from_static("application/json"));
        headers.insert("user-agent", HeaderValue::from_static("TestAgent/1.0"));

        let filtered = filter_request_headers(&headers);

        for dropped in [
            "host",
            "x-target",
            "x-proxy-auth",
            "connection",
            "keep-alive",
            "proxy-connection",
            "proxy-authorization",
            "transfer-encoding",
            "trailer",
            "upgrade",
            "x-custom-hop",
            "x-forwarded-host",
        ] {
            assert!(
                !filtered.contains_key(dropped),
                "header {dropped} should have been stripped"
            );
        }
        assert_eq!(filtered.get("accept-encoding").unwrap(), "identity");
        assert_eq!(filtered.get("content-type").unwrap(), "application/json");
        assert_eq!(filtered.get("user-agent").unwrap(), "TestAgent/1.0");
    }

    #[test]
    fn te_header_allows_only_trailers() {
        let mut headers = HeaderMap::new();
        headers.append(
            HeaderName::from_static("te"),
            HeaderValue::from_static("trailers"),
        );
        let kept = filter_request_headers(&headers);
        assert_eq!(kept.get("te").unwrap(), "trailers");

        let mut mixed_case = HeaderMap::new();
        mixed_case.append(
            HeaderName::from_static("te"),
            HeaderValue::from_static(" Trailers "),
        );
        let kept_mixed = filter_request_headers(&mixed_case);
        assert_eq!(kept_mixed.get("te").unwrap(), " Trailers ");

        for invalid in ["gzip", "trailers, deflate", "chunked", ""] {
            let mut bad = HeaderMap::new();
            bad.insert("te", HeaderValue::from_str(invalid).unwrap());
            let filtered = filter_request_headers(&bad);
            assert!(
                !filtered.contains_key("te"),
                "te: {invalid:?} should have been stripped"
            );
        }
    }
}
