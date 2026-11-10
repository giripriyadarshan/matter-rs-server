# Outbound HTTP Client Factory and Thread Diagnostics Client Reuse

Status: closed
Type: task
Spec: [Shared Dependency Major Upgrades](../spec.md), ID 5 (Phase 1 part); US 13-15

Follow [Parallel Work in One Shared Working Tree](../../../docs/agents/parallel-work.md).

## What to build

- One HTTP client factory in `crates/rs-matter-ws-controller/src/http_client.rs`, the only place a `reqwest` client is built. It returns a typed `thiserror` error and never panics. Names follow [`GLOSSARY.md`](../../../GLOSSARY.md) and pass the forbidden-synonym guardrail.
- Replace the three `reqwest::Client::builder()` sites in `thread_diag.rs` (near lines 890, 955, and 1529 at d909e52).
- The Thread diagnostics service builds one client through the factory at construction and reuses it across probes, including its default fetcher's requests, with per-request timeouts (`RequestBuilder::timeout`).
- If the factory fails at service construction, the service logs once at error level, keeps the typed error, and every probe returns a typed `ThreadDiagError` variant carrying it (no silent `None`). `WebSocketControllerHandler::new` stays unchanged and infallible, so the Matter Server keeps starting (Chief of Staff, 2026-11-10).
- Phase 1 keeps `reqwest` 0.12 and its features (no manifest edits).
- Module docs say that Phase 2 sets the TLS provider and trust anchors here (ID 5).

## File ownership

- `crates/rs-matter-ws-controller/src/http_client.rs` (new)
- `crates/rs-matter-ws-controller/src/thread_diag.rs`
- `crates/rs-matter-ws-controller/src/lib.rs` (module declaration and re-exports only)
- `crates/rs-matter-ws-controller/tests/services_thread_testnodes_and_camera.rs`

If any other file must change (for example another caller of `probe_otbr_rest`, `fetch_otbr_active_dataset`, or `ThreadDiagnosticsService::new`), list it in Comments and edit it only if no other ticket owns it. `WebSocketControllerHandler::new` stays unchanged.

## Acceptance criteria

- [ ] No production source outside `http_client.rs` builds a `reqwest` client (guardrail 5 of ticket 02 passes).
- [ ] A mock Thread Border Router REST server observes several probes from one service instance over one reused TCP connection.
- [ ] Per-request timeouts still fire against a delayed mock.
- [ ] Factory errors are typed: tests cover each error variant reachable in Phase 1; if none is reachable, a compile-time assertion pins the typed signature (say so in Comments).
- [ ] After a factory failure at construction, the service logs once at error level and every probe returns a typed `ThreadDiagError` variant carrying the factory error; a test covers this path if a failure can be injected, otherwise Comments explain how it is guaranteed.
- [ ] Existing Thread diagnostics tests still pass.

## Verification

```sh
cargo test -p rs-matter-ws-controller --test services_thread_testnodes_and_camera
cargo test -p matter-rs-server --test e2e_matter_server
cargo clippy -p rs-matter-ws-controller -p matter-rs-server --all-targets -- -D warnings
```

## Notes and decisions

- Call sites and existing tests: [survey](../research/dep-usage-survey.md) sections 1.3 and 1.5 (F16 in section 3.2). The mock must keep HTTP/1.1 connections alive, or reuse cannot be observed.
- Rationale (Chief of Staff, 2026-11-10): Thread diagnostics is auxiliary, so a factory failure must not stop the Matter Server from starting; the typed error stays visible on every probe, and ticket 07 is the safety net. `WebSocketControllerHandler::new` in `handler.rs` is the only production caller of `ThreadDiagnosticsService::new` at d909e52, so the service and `DefaultThreadDiagnosticFetcher` keep the call shape it uses.
- Ticket 07's child helper builds a client through the factory and probes through the public Thread diagnostics API, so keep both public (re-exported from `lib.rs`).
- Ticket 08 refers to the factory only by its module path, so item names are this ticket's choice.

## Comments

On 2026-11-10, implemented the factory and Thread diagnostics client reuse; all acceptance criteria are met.

**Files changed** (all owned here; no other file needed a change, and `handler.rs` is untouched):

- `crates/rs-matter-ws-controller/src/http_client.rs` (new), the factory: `pub fn build_outbound_http_client() -> Result<OutboundHttpClient, OutboundHttpClientError>`. `OutboundHttpClient` is opaque (`Clone`, `Debug`, wraps `reqwest::Client`); the factory is its only constructor, and requests go through the crate-private `get(url, timeout)`, which always sets `RequestBuilder::timeout`, so no `reqwest` type is public. `OutboundHttpClientError` has one variant, `Build(String)` (`thiserror`, `Clone`, `PartialEq`, `Eq`), carrying the full error chain as text. The client has no client-wide timeout. Module docs say Phase 2 sets the TLS provider (`aws-lc-rs`) and trust anchors (`webpki-root-certs` through `tls_certs_only`) here (ID 5).
- `crates/rs-matter-ws-controller/src/lib.rs`: `pub mod http_client;` and the re-export of those three items.
- `crates/rs-matter-ws-controller/src/thread_diag.rs`: the three `reqwest::Client::builder()` sites are gone. The service holds one `Result<OutboundHttpClient, OutboundHttpClientError>`, built once through the factory by `new` and `with_clock` (clones share it). The new `with_http_client(config, border_routers, credentials, fetcher, http_client, clock_ms)` is the injection seam. `ThreadDiagnosticFetcher::fetch_otbr_rest` receives the service's `&OutboundHttpClient`, so the default fetcher reuses it; `DefaultThreadDiagnosticFetcher` stays a unit struct, so the `new(.., Arc::new(DefaultThreadDiagnosticFetcher))` call shape and the infallible `WebSocketControllerHandler::new` are unchanged. Per-request timeouts keep the old values and semantics (`rest_probe_timeout_ms` for probes and the dataset bootstrap, `max(window, 3 s)` for the default fetcher; reqwest 0.12.28 carries the per-request deadline through the response body, as the client-wide timeout did).
- `crates/rs-matter-ws-controller/tests/services_thread_testnodes_and_camera.rs`: the existing Thread test uses the new signatures; three new tests and compile-time pins (below).

**API for ticket 07** (also re-exported at the crate root): `rs_matter_ws_controller::http_client::build_outbound_http_client()`, then `rs_matter_ws_controller::thread_diag::probe_otbr_rest(&http, host, port, timeout) -> Option<OtbrRestCapability>` and `fetch_otbr_active_dataset(&http, base_url, timeout) -> Result<Option<String>, ThreadDiagError>`. `ThreadDiagnosticsService::new` builds through the factory.

**Factory failure:** `with_http_client` logs once (`tracing::error!`) and keeps the error. Every probe that would send an HTTP request returns the new `ThreadDiagError::HttpClientUnavailable(OutboundHttpClientError)`: `probe_br_for_rest` (the attempt is not recorded, so repeated calls keep returning it), the dataset bootstrap, and the REST diagnostics fetch, all propagated by `get_or_fetch`. The handler's existing wildcard arm turns it into `ServerCommandError::stack_error` for `get_thread_diagnostics`. No wire enum changed.

**Error reachability:** no `OutboundHttpClientError` variant is reachable through the public factory in Phase 1 (fixed configuration; reqwest 0.12.28 `ClientBuilder::build` fails only on caller-supplied TLS, certificate, or header settings). Compile-time assertions in the test file pin the factory's typed signature, the `ThreadDiagError::HttpClientUnavailable` constructor, and the error's `Error + Clone + PartialEq + Send + Sync + 'static` bounds. The unit test `http_client::tests::rejected_builder_configuration_maps_to_typed_build_error_with_error_chain` also drives the private builder seam with an invalid User-Agent: a real reqwest failure becomes `Build` with its source chain, without a panic. The failure path is injectable, so it has a test (below).

**Tests run** (all pass):

- `cargo test -p rs-matter-ws-controller --test services_thread_testnodes_and_camera`: 16 passed (13 existing plus 3 new). `thread_diagnostics_service_reuses_one_keep_alive_connection_across_otbr_rest_probes`: a keep-alive mock (no `Connection: close`) serves 10 requests (three forced probes, the dataset bootstrap, the default fetcher's REST diagnostics, and a probe from a service clone) over exactly one accepted TCP connection. `otbr_rest_per_request_timeouts_fire_against_delayed_mock_on_one_shared_client`: stalled and 400 ms-delayed routes; 200 ms and 100 ms timeouts fire, the same client then completes the delayed request with a 10 s timeout, the service probe returns `Ok(None)`, and the default fetcher's 3 s timeout yields a `rest_unreachable` partial batch. `thread_diagnostics_service_factory_failure_logs_once_and_every_probe_returns_typed_error`: an injected `Err` gives exactly one error-level event (a minimal `tracing::Subscriber` in the test, since `tracing-subscriber` is not a dependency here) and the typed error on four probe paths. Stress: 24 more full-suite runs on 4 concurrent workers, 0 failures.
- `cargo test -p rs-matter-ws-controller --lib http_client`: 1 passed. `cargo test -p rs-matter-ws-controller` (every target, including tickets 05 and 06 suites): all passed.
- `cargo test -p matter-rs-server --test e2e_matter_server`: 7 passed.
- `cargo clippy -p rs-matter-ws-controller -p matter-rs-server --all-targets -- -D warnings`: clean.
- `repo_guardrails` dash, panic-free, and glossary-synonym tests: 3 passed. `cargo doc -p rs-matter-ws-controller --no-deps`: 0 warnings. `rustfmt --edition 2024 --check` on the four files: clean.
- Guardrail 5 (ticket 02's suite did not exist yet): by grep, `reqwest`, `Client::new`, `Client::builder`, and `ClientBuilder` appear in `crates/*/src/` only in `http_client.rs`.

**Deviations:**

- Public signatures changed, with every caller in owned files: `probe_otbr_rest` and `fetch_otbr_active_dataset` take a leading `&OutboundHttpClient`, `ThreadDiagnosticFetcher::fetch_otbr_rest` takes `http` first, and `probe_br_for_rest` returns `Result<Option<OtbrRestCapability>, ThreadDiagError>`.
- `probe_otbr_rest` now reads the `/api/diagnostics` and `/diagnostics` capability-check bodies to the end (within the same per-request timeout) instead of dropping them unread, so the connection returns to the pool. Detection results are unchanged.

**Open questions:**

- `CODING_STANDARDS.md` Section 2 lists the typed error enums; ticket 08 or the Chief of Staff may add `OutboundHttpClientError` (and `ThreadDiagError`, also absent today).
- reqwest's `stream` feature still has no call site; ticket 09 drops it per ID 5.
- Ticket 16 (`--thread-rest-probe-port` wiring) can start from this result: the `ThreadDiagnosticsService::new` call shape is unchanged.

On 2026-11-10, addressed the Chief of Staff standards review in the two owned files, with no behavior change:

- Repeated Switches: the new `OtbrDiagnosticsApi::path() -> Option<&'static str>` holds the flavor-to-path mapping. `probe_otbr_rest` walks `[Collection, Legacy]` through it, and the default fetcher's `fetch_otbr_rest` uses it. Paths, probe order, and the `RestProtocol("OTBR diagnostics API is none")` error are unchanged.
- Duplicated Code: the services suite gained `ThreadDiagnosticsWithMockOtbr` and `mock_otbr_rest_capability(base_url)`. `ThreadDiagnosticsWithMockOtbr::new(config)` builds through `ThreadDiagnosticsService::new`, so the factory runs as in production, and `with_http_client(config, http_client)` injects the factory outcome; both share one registry, advertisement, and credential-store setup. The helpers replace the three flagged setups, the identical setup in the older `thread_diagnostics_service_probes_mock_otbr_8081_bootstraps_dataset_and_serializes_batch`, and both capability literals. The failure test's seeded capability now says `Pascal` instead of `Camel`, a field that test never reads.
- Checks: `rustfmt --edition 2024` on the two files only; `cargo test -p rs-matter-ws-controller --test services_thread_testnodes_and_camera` 16 passed; `cargo clippy -p rs-matter-ws-controller --all-targets -- -D warnings` clean on a forced re-check.
