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
            get(url, valid),
            Err(HttpError::InvalidUrl),
            "unexpected result for {url:?}"
        );
    }

    let oversized_url = format!("https://example.com/{}", "x".repeat(MAX_URL_BYTES));
    assert_eq!(get(&oversized_url, valid), Err(HttpError::InvalidUrl));

    assert_eq!(
        get(
            "https://example.com",
            RequestOptions {
                timeout_ms: 0,
                ..valid
            }
        ),
        Err(HttpError::InvalidUrl)
    );
    assert_eq!(
        get(
            "https://example.com",
            RequestOptions {
                timeout_ms: MAX_TIMEOUT_MS + 1,
                ..valid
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
