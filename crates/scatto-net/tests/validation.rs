use scatto_net::{HttpError, MAX_BODY_BYTES, MAX_TIMEOUT_MS, MAX_URL_BYTES, RequestOptions, get};

#[test]
fn urls_and_options_fail_closed_before_network_access() {
    let valid = RequestOptions::default();
    for url in [
        "",
        "example.com",
        "http://example.com",
        "ftp://example.com",
        "https://",
        "https:///path",
        "https://user:secret@example.com",
        "https://example.com/a b",
    ] {
        assert_eq!(
            get(url, valid.clone()),
            Err(HttpError::InvalidUrl),
            "unexpected result for {url:?}"
        );
    }

    let oversized_url = format!("https://example.com/{}", "x".repeat(MAX_URL_BYTES));
    assert_eq!(
        get(&oversized_url, valid.clone()),
        Err(HttpError::InvalidUrl)
    );

    assert_eq!(
        get(
            "https://example.com",
            RequestOptions {
                timeout_ms: 0,
                ..valid.clone()
            }
        ),
        Err(HttpError::InvalidUrl)
    );
    assert_eq!(
        get(
            "https://example.com",
            RequestOptions {
                timeout_ms: MAX_TIMEOUT_MS + 1,
                ..valid.clone()
            }
        ),
        Err(HttpError::InvalidUrl)
    );
    assert_eq!(
        get(
            "https://example.com",
            RequestOptions {
                max_body_bytes: MAX_BODY_BYTES + 1,
                ..valid
            }
        ),
        Err(HttpError::BodyLimit)
    );
}

#[test]
fn custom_headers_reject_invalid_and_hop_by_hop_fields() {
    for name in [
        "bad name",
        "Content-Length",
        "Transfer-Encoding",
        "Connection",
        "Host",
        "Upgrade",
    ] {
        let options = RequestOptions {
            headers: vec![(name.to_owned(), "value".to_owned())],
            ..RequestOptions::default()
        };
        assert_eq!(
            get("https://example.com/", options),
            Err(HttpError::Protocol),
            "unexpected result for {name:?}"
        );
    }

    let options = RequestOptions {
        headers: vec![("X-Agent".to_owned(), "line\r\nInjected: yes".to_owned())],
        ..RequestOptions::default()
    };
    assert_eq!(
        get("https://example.com/", options),
        Err(HttpError::Protocol)
    );
}

#[test]
fn error_names_match_the_documented_variants() {
    for (error, name) in [
        (HttpError::InvalidUrl, "InvalidUrl"),
        (HttpError::Denied, "Denied"),
        (HttpError::Dns, "DNS"),
        (HttpError::Connect, "Connect"),
        (HttpError::Tls, "TLS"),
        (HttpError::Timeout, "Timeout"),
        (HttpError::Protocol, "Protocol"),
        (HttpError::BodyLimit, "BodyLimit"),
        (HttpError::InvalidUtf8, "InvalidUtf8"),
        (HttpError::Cancelled, "Cancelled"),
    ] {
        assert_eq!(error.name(), name);
    }
}
