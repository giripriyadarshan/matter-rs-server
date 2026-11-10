//! Outbound HTTP client factory ([`build_outbound_http_client`]): the only place in this workspace
//! that builds a `reqwest` client (`ADR-0005`, `.scratch/dependency-major-upgrades/spec.md`
//! Implementation Decision 5).
//!
//! The factory returns an [`OutboundHttpClient`] or a typed [`OutboundHttpClientError`] and never
//! panics. A service builds one client when it is constructed and reuses it, together with its
//! keep-alive connection pool, for every request. Each request carries its own timeout instead of
//! a client-wide one, so one client serves requests with different deadlines.
//! [`ThreadDiagnosticsService`](crate::thread_diag::ThreadDiagnosticsService) uses it for the
//! OpenThread Border Router REST probes (default port `8081`, plain HTTP).
//!
//! Phase 1 of the shared dependency major upgrades keeps `reqwest` 0.12 with its `rustls-tls`
//! feature, which selects the `ring` crypto provider and the bundled `webpki-roots` Mozilla root
//! set. Phase 2 (spec Implementation Decision 5) sets the TLS crypto provider (`aws-lc-rs`) and the
//! trust anchors (the bundled Mozilla root set from `webpki-root-certs`, applied with
//! `tls_certs_only`) here and nowhere else, so building a client never consults the system CA
//! store and keeps working in container images without a CA bundle, even for plain HTTP.

use std::error::Error as StdError;
use std::time::Duration;

/// Errors raised by [`build_outbound_http_client`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum OutboundHttpClientError {
    /// The HTTP stack rejected the client configuration, for example because its TLS backend or
    /// trust anchors could not be initialized. Carries the full error chain as text.
    #[error("outbound HTTP client could not be built: {0}")]
    Build(String),
}

/// Outbound HTTP client built by [`build_outbound_http_client`].
///
/// The factory is its only constructor, so every holder uses the workspace's TLS and trust-anchor
/// policy. Cloning is cheap and shares one connection pool. Requests are issued inside this crate
/// through the Thread Border Router REST functions, such as
/// [`probe_otbr_rest`](crate::thread_diag::probe_otbr_rest), and each one carries its own timeout.
#[derive(Debug, Clone)]
pub struct OutboundHttpClient {
    inner: reqwest::Client,
}

impl OutboundHttpClient {
    /// Start a `GET` request for `url` with a per-request `timeout` (`RequestBuilder::timeout`)
    /// that covers the whole exchange, from connecting until the response body has been read.
    pub(crate) fn get(&self, url: &str, timeout: Duration) -> reqwest::RequestBuilder {
        self.inner.get(url).timeout(timeout)
    }
}

/// Build an [`OutboundHttpClient`] with the workspace's outbound HTTP policy.
///
/// The client has no client-wide timeout (callers set one per request) and keeps idle HTTP/1.1
/// connections alive for reuse.
///
/// # Errors
///
/// Returns [`OutboundHttpClientError::Build`] when the HTTP stack cannot build a client. With
/// Phase 1's fixed configuration `reqwest` 0.12 has no failing input; Phase 2 can fail here only
/// while setting up the TLS crypto provider or the trust anchors.
pub fn build_outbound_http_client() -> Result<OutboundHttpClient, OutboundHttpClientError> {
    finish_outbound_http_client(reqwest::Client::builder())
}

fn finish_outbound_http_client(
    builder: reqwest::ClientBuilder,
) -> Result<OutboundHttpClient, OutboundHttpClientError> {
    builder
        .build()
        .map(|inner| OutboundHttpClient { inner })
        .map_err(|err| OutboundHttpClientError::Build(error_chain_text(&err)))
}

fn error_chain_text(err: &dyn StdError) -> String {
    let mut text = err.to_string();
    let mut source = err.source();
    while let Some(cause) = source {
        text.push_str(": ");
        text.push_str(&cause.to_string());
        source = cause.source();
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejected_builder_configuration_maps_to_typed_build_error_with_error_chain() {
        let result =
            finish_outbound_http_client(reqwest::Client::builder().user_agent("invalid\nagent"));
        let Err(OutboundHttpClientError::Build(reason)) = result else {
            unreachable!("an invalid User-Agent header must fail the build with a typed error");
        };
        assert!(
            reason.starts_with("builder error: "),
            "the reason must carry the reqwest error and its source chain, got `{reason}`"
        );
    }
}
