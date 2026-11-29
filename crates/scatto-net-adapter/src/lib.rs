//! Opt-in native network adapter for `std.http` (M4.3a, packaging option 2).
//!
//! The builder links this static library only when a checked program uses the
//! `Network` effect, so the default `libscatto_runtime.a` stays TLS-free
//! (ADR 0066). Adapter-owned symbols use the `scatto_net_` prefix and are not
//! part of the base runtime ABI inventory.
//!
//! [ADR 0067]: the reactor dispatch, the runtime `Response` layout and the
//! generated-code entry points are later M4.3a slices; this crate fixes the
//! adapter artifact, its ABI handshake and its verified transport entry point.

use scatto_net::{HttpError, RequestOptions, Response};

/// Adapter ABI version understood by the builder/runtime handshake.
#[unsafe(no_mangle)]
pub extern "C" fn scatto_net_adapter_abi() -> u64 {
    scatto_abi::NET_ADAPTER_ABI_VERSION
}

/// Maximum accepted URL length, delegating to the transport constant.
#[unsafe(no_mangle)]
pub extern "C" fn scatto_net_adapter_max_url_bytes() -> usize {
    scatto_net::MAX_URL_BYTES
}

/// Performs one bounded HTTPS GET through the verified transport.
///
/// This is the adapter's transport entry point; the reactor dispatch and the
/// runtime `Response` layout that call it are a later M4.3a slice.
pub fn get(url: &str, options: RequestOptions) -> Result<Response, HttpError> {
    scatto_net::Client::system().get(url, options)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handshake_reports_the_adapter_abi_and_limits() {
        assert_eq!(
            scatto_net_adapter_abi(),
            scatto_abi::NET_ADAPTER_ABI_VERSION
        );
        assert_eq!(
            scatto_net_adapter_max_url_bytes(),
            scatto_net::MAX_URL_BYTES
        );
    }

    #[test]
    fn rejects_a_non_https_url_before_network_access() {
        assert_eq!(
            get("http://example.com/", RequestOptions::default()),
            Err(HttpError::InvalidUrl)
        );
    }
}
