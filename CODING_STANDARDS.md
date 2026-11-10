# Matter Controller Server (`matter-rs-server`) Coding Standards

This document defines the enforceable coding standards for the `matter-rs-server` workspace (`rs-matter-ws-client`, `rs-matter-ws-controller`, and `matter-rs-server`). All contributors, automated agents, and `/code-review` passes must verify compliance against these rules before merging changes.

## 1. Domain Vocabulary

- Every crate name, module, struct, enum variant, trait, function, configuration field, and test name must use the canonical terminology defined in `GLOSSARY.md` (all 31 canonical terms: the 18 inherited `rs-matter-controller` terms from `/home/gp/Projects/matter-rs/GLOSSARY.md` plus the 13 server and wire terms in `GLOSSARY.md`).
- Do not introduce forbidden synonyms listed under the `_Avoid_` clauses in `GLOSSARY.md`:
  1. **Controller** (`MatterController`): Never use `Server` (for the underlying Matter controller engine), `hub`, `bridge`, or `gateway` (`hub`, `bridge`, `gateway`).
  2. **Fabric** (`FabricIdentity`, `fabric_id`): Never use `Network`, `mesh`, or `group` (`network`, `mesh`, `group`) to refer to a Matter Fabric security domain.
  3. **Fabric Authority** (`FabricAuthority`, `SelfManagedAuthority`): Never use `Commissioner CA`, `PKI provider`, or `root signer` (`commissioner_ca`, `pki_provider`, `root_signer`).
  4. **Operational Certificate (NOC)** (`Noc`, `issue_controller_noc`, `issue_node_noc`): Never use `Device certificate`, `client cert`, or `operational credential` (`device_certificate`, `client_cert`, `operational_credential`).
  5. **Commissioned Node** (`CommissionedNode`, `CommissionedNodeRecord`, `MatterNodeData`): Never use `Accessory`, `peer`, `client`, or `thing` (`accessory`, `peer`, `client`, `thing`).
  6. **Commissionable Node** (`CommissionableAnnouncement`, `CommissionableTransport`): Never use `Unpaired device` or `candidate node` (`unpaired_device`, `candidate_node`).
  7. **Onboarding Payload** (`OnboardingPayload`, `OnboardingPayloadResult`): Never use `Pairing string` or `setup code` (`pairing_string`, `setup_code`).
  8. **Commissioning Session** (`CommissioningSession`, `CommissionStage`): Never use `Pairing flow` or `onboarding job` (`pairing_flow`, `onboarding_job`).
  9. **BTP (Bluetooth Transport Protocol)** (`BtpCentralTransport`, `BleCentral`, `BleGattConnection`, `BleBtpFrame`): Never use `BLE serial` or `GATT stream` (`ble_serial`, `gatt_stream`).
  10. **DCL (Distributed Compliance Ledger)** (`DclClient`, `CompositePaaTrustStore`): Never use `Certificate store` or `device database` (`certificate_store`, `device_database`).
  11. **OTA Provider** (`OtaProviderRegistry`, `OtaManager`, `OtaBlobStore`): Never use `Updater` or `firmware server` (`updater`, `firmware_server`).
  12. **Endpoint Tree** (`EndpointTree`, `EndpointRef`, `EndpointDescriptorRecord`): Never use `Device tree`, `object model`, or `schema` (`device_tree`, `object_model`, `schema`).
  13. **Thread Border Router** (`ThreadBorderRouter`, `BorderRouterRegistry`): Never use `Thread gateway` or `mesh router` (`thread_gateway`, `mesh_router`).
  14. **ICD (Intermittently Connected Device)** (`IcdClientRecord`, `IcdKey`, `IcdCommandQueue`): Never use `Sleepy node`, `low-power device`, or `SED` (`sleepy_node`, `low_power_device`, `sed`).
  15. **Exchange Actor** (`ExchangeActor`, `ExchangeCommand`): Never use `Event loop`, `IO thread`, or `protocol runner` (`event_loop`, `io_thread`, `protocol_runner`).
  16. **Node Subscription** (`NodeSubscription`, `SubscribeConfig`): Never use `Polling job`, `attribute watcher`, or `listener` (`polling_job`, `attribute_watcher`, `listener`).
  17. **Attribute Cache** (`AttributeCache`, `CachedAttributeRecord`, `AttributeCachePersistencePolicy`): Never use `State store`, `shadow`, or `property map` (`state_store`, `shadow`, `property_map`).
  18. **Fabric Topology** (`FabricTopology`, `FabricTopologySnapshot`, `NetworkTopologyService`): Never use `Network map` or `mesh view` (`network_map`, `mesh_view`).
  19. **Matter Server** (`MatterServer`, `WebServer`): Never use `Gateway daemon`, `bridge service`, or `coordinator server` (`gateway_daemon`, `bridge_service`, `coordinator_server`).
  20. **WebSocket Session** (`WebSocketSession`, `WebSocketControllerHandler`): Never use `Socket client`, `peer channel`, or `subscriber connection` (`socket_client`, `peer_channel`, `subscriber_connection`).
  21. **Server Info** (`ServerInfoMessage`): Never use `Handshake banner`, `hello packet`, or `server metadata` (`handshake_banner`, `hello_packet`, `server_metadata`).
  22. **Command Message** (`CommandMessage`, `SuccessResultMessage`, `ErrorResultMessage`, `APICommands`, `ServerErrorCode`): Never use `RPC call`, `action request`, or `packet` (`rpc_call`, `action_request`, `packet`).
  23. **Event Notification** (`EventMessage`): Never use `Push webhook`, `callback message`, or `alert` (`push_webhook`, `callback_message`, `alert`).
  24. **Attribute Path** (`AttributePath`, `AttributesData`): Never use `Property key`, `attribute URI`, or `cluster key` (`property_key`, `attribute_uri`, `cluster_key`).
  25. **Cluster Codec Registry** (`ClusterCodecRegistry`, `ClusterSchema`): Never use `TLV mapper`, `JSON converter`, or `attribute serializer` (`tlv_mapper`, `json_converter`, `attribute_serializer`).
  26. **BLE Proxy** (`BleProxyHandler`, `BleProxyConnection`, `WebSocketBleProxy`): Never use `Remote HCI tunnel`, `Bluetooth relay`, or `GATT forwarder` (`remote_hci_tunnel`, `bluetooth_relay`, `gatt_forwarder`).
  27. **OTA Upload Ticket** (`OtaUploadTicket`, `OtaUploadRegistry`, `OtaUploadHandler`): Never use `Upload token`, `firmware session`, or `staging handle` (`upload_token`, `firmware_session`, `staging_handle`).
  28. **Legacy Data Store** (`LegacyDataLoader`, `LegacyDataInjector`, `LegacyDataWriter`, `ChipConfigData`): Never use `Old database`, `v1 config`, or `Python state file` (`old_database`, `v1_config`, `python_state_file`).
  29. **Custom Cluster Poller** (`CustomClusterPoller`, `NodeProcessor`): Never use `Vendor scraper`, `attribute timer`, or `fallback reader` (`vendor_scraper`, `attribute_timer`, `fallback_reader`).
  30. **Test Node** (`TestNodeCommandHandler`, `TEST_NODE_START`): Never use `Mock device`, `dummy node`, or `fake accessory` (`mock_device`, `dummy_node`, `fake_accessory`).
  31. **Camera Stream Session** (`CameraStreamSession`, `CameraStreamSessionManager`): Never use `Video pipeline`, `RTSP stream`, or `media channel` (`video_pipeline`, `rtsp_stream`, `media_channel`).

## 2. Workspace Lints, Typography Invariant, and Panic-Free Production Code

- The root `Cargo.toml` must declare workspace-wide lint rules inherited by every crate via `[lints] workspace = true`:
  ```toml
  [workspace.lints.rust]
  unsafe_code = "forbid"

  [workspace.lints.clippy]
  unwrap_used = "deny"
  expect_used = "deny"
  let_underscore_must_use = "deny"
  dbg_macro = "deny"
  todo = "deny"
  ```
- Production library and binary code under `crates/*/src/` must never call `.unwrap()`, `.expect()`, `dbg!()`, `todo!()`, `unimplemented!()`, `panic!()`, or `unreachable!()`, must never discard `#[must_use]` values via `let _ = ...`, and must never use `unsafe` blocks.
- Propagate recoverable failures via typed `thiserror` error enums (`WsClientError`, `CodecError`, `ServerCommandError`, `ConfigStorageError`, `LegacyMigrationError`, `BleProxyError`, `OtaUploadError`, `CameraStreamError`, `OutboundHttpClientError`, `ThreadDiagError`, `ServerError`).
  - When the outbound HTTP client factory fails, log the `OutboundHttpClientError` once at error level and return it as a typed error from every call that needs HTTP, as `ThreadDiagnosticsService` does with `ThreadDiagError::HttpClientUnavailable`, instead of panicking or silently returning nothing.
- Poisoned `std::sync::Mutex` / `RwLock` locks must be recovered explicitly via `.unwrap_or_else(PoisonError::into_inner)` or `.unwrap_or_else(|e| e.into_inner())` (or mapped to a typed error variant where appropriate) rather than `.unwrap()` or `.expect()`.
- Integration and unit tests (`crates/*/tests/` or `#[cfg(test)]` modules) may opt out of `clippy::unwrap_used` and `clippy::expect_used` using `#[allow(clippy::unwrap_used, clippy::expect_used)]` or `#![allow(clippy::unwrap_used, clippy::expect_used)]`.
- **Typography Invariant**: Never use em dashes (U+2014) or en dashes (U+2013) anywhere in documentation, ADRs, wiki entries, issues, comments, commit messages, or source strings. Use standard ASCII hyphens (`-`), colons, commas, or parentheses instead.

## 3. Constrained APIs (Pit of Success)

Guarded architectural invariants from `.scratch/matter-rs-server/spec.md` and `docs/adr/0001..0004.md` must be enforced by the Rust type system so invalid states cannot be constructed or deserialized:

- **Strict Crate Layering and Zero Upstream Modifications (`ADR-0001`)**:
  - `rs-matter-ws-client` must have zero dependency on `rs-matter` or `rs-matter-controller`; it is a standalone wire-protocol and async WebSocket client crate.
  - `rs-matter-ws-controller` and `matter-rs-server` consume `/home/gp/Projects/matter-rs/crates/rs-matter-controller` directly as a downstream library with zero modifications to `rs-matter` or `rs-matter-controller`.
- **Floats in Upstream `TlvValue` (`ADR-0002`)**:
  - Only `crates/rs-matter-ws-controller/src/codec/float.rs` converts a float to or from `TlvValue`, which has no float variant: the registry's typed `Float32` and `Float64` bit patterns, and the schema-less float marker for every float without a schema.
  - No other production source calls `.to_bits()`, `f32::from_bits`, or `f64::from_bits`; the Section 5 guardrail `float_bit_patterns_only_in_codec_float_module` enforces it.
- **Validated Constructors (`try_new` / `validate`) and `#[serde(try_from = "Raw...")]` + `#[serde(deny_unknown_fields)]` Boundary Structs**:
  - **`AttributePath` (`ADR-0002`)**:
    - Keeps its parsed endpoint, cluster, and attribute segment coordinates private and validates via `AttributePath::try_new`, `AttributePath::parse`, `AttributePath::validate`, and `#[serde(try_from = "RawAttributePath", into = "String")]`.
    - Enforces `"<endpoint_id>/<cluster_id>/<attribute_id>"` slash-delimited syntax, rejecting empty segments, extra slashes, or wildcards (`"*"` / `0xFFFF` / `0xFFFF_FFFF`) in concrete `AttributesData` map keys while explicitly typing wildcard-capable read/subscribe path selectors.
  - **WebSocket Wire Envelopes (`ServerInfoMessage`, `CommandMessage`, `SuccessResultMessage`, `ErrorResultMessage`, `MatterNodeData`, `ADR-0002`)**:
    - `ServerInfoMessage` (`ServerInfoMessage::try_new` / `ServerInfoMessage::validate`, `#[serde(try_from = "RawServerInfoMessage")]`, `#[serde(deny_unknown_fields)]`): enforces non-zero `fabric_id`, `fabric_index` in `1..=254`, `schema_version >= min_supported_schema_version` (`schema_version = 14`, `min_supported_schema_version = 11`), non-empty `sdk_version`, and operational `controller_node_id`.
    - `CommandMessage` (`CommandMessage::try_new` / `CommandMessage::validate`, `#[serde(try_from = "RawCommandMessage")]`, `#[serde(deny_unknown_fields)]`): enforces non-empty `message_id` and `command`, normalizing omitted or `null` `args` to `{}` and rejecting non-object `args` payloads with `ServerErrorCode::InvalidArguments` (`8`).
    - `SuccessResultMessage` (`SuccessResultMessage::try_new` / `SuccessResultMessage::validate`, `#[serde(try_from = "RawSuccessResultMessage")]`, `#[serde(deny_unknown_fields)]`) and `ErrorResultMessage` (`ErrorResultMessage::try_new` / `ErrorResultMessage::validate`, `#[serde(try_from = "RawErrorResultMessage")]`, `#[serde(deny_unknown_fields)]`): enforce non-empty `message_id`, valid `ServerErrorCode` (`0..=11` and `100..=106`), and valid `CommissionFailureReason` (`"not-discovered"`, `"passcode-mismatch"`, `"invalid-payload"`, `"attestation-rejected"`, `"timeout"`, `"other"`).
    - `MatterNodeData` (`MatterNodeData::try_new` / `MatterNodeData::validate`, `#[serde(try_from = "RawMatterNodeData")]`, `#[serde(deny_unknown_fields)]`): enforces non-zero `node_id`, `interview_version == 6`, and validated concrete `AttributePath` keys in `attributes`.
  - **BLE Proxy Wire Protocol (`BleHelloMessage`, `BleBtpFrame`, `ADR-0004`)**:
    - `BleHelloMessage` (`BleHelloMessage::try_new` / `BleHelloMessage::validate`, `#[serde(try_from = "RawBleHelloMessage")]`, `#[serde(deny_unknown_fields)]`): validates `"type": "hello"` and `version == 1` (mapping unsupported versions to close code `4003` and non-hello initial frames to `4002`).
    - `BleBtpFrame` (`BleBtpFrame::try_new` / `BleBtpFrame::decode` / `BleBtpFrame::validate`): validates the 3-byte binary header (`[opcode: u8, connection_handle: u16 BE, payload..]`), restricting `opcode` to `0x01` (`WriteData`), `0x02` (`Notification`), or `0x03` (`ReadResponse`) and rejecting frames shorter than 3 bytes or with empty BTP payloads.
  - **OTA Upload Tickets (`OtaUploadTicket`, `ADR-0004`)**:
    - `OtaUploadTicket` (`OtaUploadTicket::try_new` / `OtaUploadTicket::validate`, `#[serde(try_from = "RawOtaUploadTicket")]`, `#[serde(deny_unknown_fields)]`): enforces a 32-character lowercase hexadecimal `upload_id`, non-empty normalized `peer_ip` (`"loopback"` for `127.0.0.1`, `::1`, `::ffff:127.0.0.1`, and Unix domain sockets), `expires_in_secs == 60`, `max_size_bytes > 0`, and single-use `consumed` state transitions.
  - **Persistent Server Configuration (`ServerConfigRecord`, `NamedCredentialEntry`, `ADR-0003`)**:
    - `ServerConfigRecord` (`ServerConfigRecord::try_new` / `ServerConfigRecord::validate`, `#[serde(try_from = "RawServerConfigRecord")]`, `#[serde(deny_unknown_fields)]`): enforces non-empty `fabric_label` (`<= 32` UTF-8 characters), operational `next_node_id >= 1`, and sealed default Wi-Fi/Thread credentials (`SealedSecret`).
    - `NamedCredentialEntry` (`NamedCredentialEntry::try_new` / `NamedCredentialEntry::validate`, `#[serde(try_from = "RawNamedCredentialEntry")]`, `#[serde(deny_unknown_fields)]`): rejects empty credential IDs and the reserved IDs `"default"` and `"delete"`, and enforces Matter Spec Section 11.8 SSID (`1..=32` bytes), Wi-Fi password (`<= 64` bytes), and Thread operational dataset TLV (`1..=254` bytes) bounds.
  - **CLI Options (`CliOptions`, `ADR-0001`)**:
    - `CliOptions` (`CliOptions::try_new` / `CliOptions::validate`, `#[serde(try_from = "RawCliOptions")]`, `#[serde(deny_unknown_fields)]`): enforces non-empty `storage_path`, non-zero `vendor_id` and `fabric_id`, `ota_upload_max_in_flight > 0`, `ota_upload_max_size_mb > 0`, `thread_rest_probe_port > 0`, `custom_cluster_poll_interval` in `5..=86_400`, and non-empty `listen_address` entries when specified.
  - **Diagnostic Snapshot Structs (`WebSocketSessionSnapshot`, `WebSocketControllerSnapshot`, `BleProxyHubSnapshot`, `OtaUploadRegistrySnapshot`, `ClusterCodecRegistrySnapshot`, `ConfigStorageSnapshot`, `MatterServerSnapshot`)**:
    - All diagnostic snapshot structs must enforce `::validate` (`#[serde(try_from = "Raw...")]`) and `#[serde(deny_unknown_fields)]` so serialized telemetry and `SIGUSR2` dumps fail closed on schema drift or invalid counter bounds (such as `high_water_bytes` outside `1 MiB..=50 MiB` or `active_in_flight_uploads > max_in_flight`).

## 4. Point-in-Time Diagnostic Snapshots

Expose deterministic, non-mutating point-in-time diagnostic snapshots across all server and subsystem boundaries so integration tests, health monitors, and `SIGUSR2` dumps can inspect internal state without log scraping:

- **`MatterServer::diagnostic_snapshot() -> MatterServerSnapshot`**:
  - Aggregates `server_id`, `listen_endpoints`, `shutting_down`, `controller: MatterControllerSnapshot` (via `MatterController::diagnostic_snapshot()`), `ws_controller: WebSocketControllerSnapshot`, `ble_proxy: Option<BleProxyHubSnapshot>`, and `ota_uploads: Option<OtaUploadRegistrySnapshot>`.
  - From 2026-11-10 on, runtime snapshots stay point-in-time when the Fabric Topology cannot load: `diagnostic_snapshot()` (and so the `SIGUSR2` dump) and the final snapshot of `stop()`, like startup step 5, capture the `controller` part through the one shared helper `controller_snapshot_tolerating_topology`, which replaces only an unloadable Fabric Topology with an empty `FabricTopologySnapshot` (`ADR-0001` amendment of 2026-11-10).
  - Never serve a silently stale snapshot: when the `controller` part cannot be refreshed for any other reason, log the error before serving the last captured one.
- **`WebSocketControllerHandler::diagnostic_snapshot() -> WebSocketControllerSnapshot`**:
  - Reports active session count, `auto_subscription_enabled`, `test_node_count`, pending `node_updated` debounce count, background service states (`custom_cluster_poller`, `time_sync`, `thread_diagnostics`, `network_topology`, `active_camera_sessions`), and `sessions: Vec<WebSocketSessionSnapshot>` (where each `WebSocketSessionSnapshot` reports `session_id`, `listening`, `backpressure_mode` `Direct | Queued`, `buffered_bytes`, `high_water_bytes`, `outbox_len`, `dropped_event_count`, `coalesced_event_count`, `in_flight_dedup_keys`, and `active_raw_subscriptions`).
- **`BleProxyHandler::diagnostic_snapshot() -> BleProxyHubSnapshot`**:
  - Reports connected proxy client count, `scan_active`, `owned_peripherals_count`, `active_btp_connections`, `handshake_timeouts`, `liveness_drops`, and `failover_count`.
- **`OtaUploadRegistry::diagnostic_snapshot() -> OtaUploadRegistrySnapshot`**:
  - Reports `active_reservations`, `active_in_flight_uploads`, `max_in_flight`, `max_size_bytes`, `total_committed_uploads`, `total_rejected_uploads`, and `expired_tickets_swept`.
- **`ClusterCodecRegistry::diagnostic_snapshot() -> ClusterCodecRegistrySnapshot`**:
  - Reports `standard_cluster_count`, `custom_vendor_cluster_count`, `wago_window_covering_extension_registered`, and `total_registered_clusters`.
- **`ConfigStorage::diagnostic_snapshot() -> ConfigStorageSnapshot`**:
  - Reports `server_id`, `config_path`, `fabric_label`, `fabric_label_locked`, `next_node_id`, `wifi_ssid`, `has_default_wifi_credentials`, `has_default_thread_credentials`, `named_wifi_ids`, `named_thread_ids`, and `peer_settings_repaired_for`.

## 5. Primary Testing Seam

- **Single Highest Testing Seam (`MatterServer` + `MatterWsClient` + `VirtualFabricNetwork` In-Process Harness)**:
  - Integration tests must exercise observable external behavior through an in-process `MatterServer` bound to an ephemeral TCP port (`--port 0`) or temporary Unix domain socket (`--listen-address <temp_dir>/matter.sock`; in the `matter-rs-server` suites, a path from `ShortSocketDir::socket_path` in `crates/matter-rs-server/tests/support/mod.rs`, never one under `target/`, whose paths grow with the workspace path and can exceed `SUN_LEN`), backed by `rs-matter-controller`'s `VirtualFabricNetwork` (`VirtualCommissionableDevice`, `VirtualBorderRouter`), `MemoryControllerStore` / `RedbControllerStore`, and `FsOtaBlobStore`, and driven by `rs-matter-ws-client::MatterWsClient`, HTTP requests (`/health`, `/ota-upload/:ticket_id`, `/`), and a simulated `/ble` WebSocket **BLE Proxy** client.
  - Every test runs completely in-process with zero physical Matter hardware, root privileges, or external internet access. The one process-level exception is the empty-CA smoke test (`crates/matter-rs-server/tests/compat_empty_ca_smoke.rs`, Section 7), which runs the built `matter-server` binary and a self-re-executed test helper as child processes, because the empty CA environment it needs can be set only on a child `Command` (`std::env::set_var` is `unsafe` in edition 2024).
  - Suites in `crates/matter-rs-server/tests/` include the shared harness `crates/matter-rs-server/tests/support/mod.rs` with `mod support;` and take their scratch directories (`ScopedScratchDir`), recursive copies (`copy_dir_recursive`), golden storage copies (`prepare_scratch_storage` with a `SealKey`), node file edits (`edit_node_file`), local options (`local_options`, `local_options_with`), Commissionable Nodes (`add_commissionable_device`), and started `LocalMatterServer` from it instead of redefining them. Its helpers write only under `target/`, except `ShortSocketDir`, which creates a private directory under `std::env::temp_dir()` for Unix domain sockets.
  - Keep repository guardrail tests (`tests/repo_guardrails.rs`) passing in `cargo test --workspace` to enforce zero em/en dashes, zero production `.unwrap()` / `.expect()` / `unsafe`, zero forbidden `GLOSSARY.md` synonyms, constrained `#[serde(try_from = "Raw...")]` + `#[serde(deny_unknown_fields)]` coverage, the Schedule 1 Wiki Lint & Link Check (the wiki lint of `.scratch/wiki/*.md` in `schedule_1_wiki_lint_and_link_check`, the relative Markdown link check of every `*.md` outside `target/` and `.git/` in `schedule_1_markdown_relative_links_resolve_across_repository`, and the match of the Chief-of-Staff Schedules list in `AGENTS.md` with the schedule headings of `.scratch/wiki/schedules.md`, by number and name, in `schedule_1_agents_md_schedule_list_matches_wiki_schedule_headings`), zero float bit conversions (`.to_bits()`, `f32::from_bits`, `f64::from_bits`) in production sources outside `crates/rs-matter-ws-controller/src/codec/float.rs` (`float_bit_patterns_only_in_codec_float_module`, Section 3), the reuse of the shared test harness `crates/matter-rs-server/tests/support/mod.rs` by every suite directly in `crates/matter-rs-server/tests/` (`matter_rs_server_suites_reuse_the_shared_test_support_helpers`), and the Section 6 toolchain, edition, and MSRV invariants.
  - Keep the dependency guardrail tests (`crates/rs-matter-ws-client/tests/dependency_guardrails.rs`) passing in `cargo test --workspace` to enforce the Section 7 dependency policy: `dependency_no_unused_or_misplaced_direct_dependencies`, `dependency_versions_inherited_from_workspace`, `dependency_shared_crates_in_lockstep_with_rs_matter_controller`, `dependency_single_tls_crypto_provider`, `dependency_outbound_http_clients_built_only_by_factory`, `dependency_compat_fixtures_pinned_and_never_changed_with_lockfile`, and `dependency_rs_matter_controller_built_from_clean_upstream_main`.
- **Guardrail Design Rule (Pure Checkers and Permanent Bite Tests)**:
  - Write every guardrail added from 2026-11-10 on, starting with the six dependency guardrails, as a pure checker function over its inputs (manifest text, source text, `cargo metadata` JSON, digests, or per-commit file lists) that returns violation messages, and have its test run that checker over the live repository.
  - Prove each such guardrail with at least one permanent synthetic-violation test whose name starts with `bite_`, asserting the violation and every part its message must name, plus one synthetic passing case, so no check is vacuous.
  - Bite-test any guardrail, old or new, through synthetic inputs and leave the working tree untouched. When a live bite run is truly needed, use an isolated `git worktree`, as rule 5 of [Parallel Work in One Shared Working Tree](docs/agents/parallel-work.md) describes.
- **Known Answers from Independent Sources**:
  - Every test that asserts a persisted format, wire format, encoding, digest, or key derivation must take its expected values from committed literals or committed fixture bytes, never computing them with the code under test at test time.
  - Check every committed value that encodes a format, encoding, digest, or key derivation once against an independent source (a published specification or RFC example, or an independent tool such as Python, `sha256sum`, or `openssl`), and record the derivation in a comment next to the value or in the fixture set's `README.md`. Until then, a value the code under test produced proves only self-consistency.
  - The rule dates from 2026-11-10, when the independent known-answer tests added in Phase 1 of the shared dependency major upgrades surfaced production defects and a real-data validation gap (tracked as `matter-rs-server` tickets 18 through 24) that the 81 existing self-consistent tests had missed.

## 6. Toolchain, Edition 2024, and MSRV

- **Workspace Manifest as Single Source of Truth**:
  - The root `Cargo.toml` is the only place that declares the dependency resolver, edition, and MSRV:
    ```toml
    [workspace]
    resolver = "3"

    [workspace.package]
    edition = "2024"
    rust-version = "1.92"
    ```
  - Every member crate (`rs-matter-ws-client`, `rs-matter-ws-controller`, and `matter-rs-server`) inherits the edition, MSRV, and workspace lints via `edition.workspace = true`, `rust-version.workspace = true`, and `[lints] workspace = true`, and declares no `edition` or `rust-version` of its own in any table. The guardrail test `workspace_toolchain_edition_and_msrv_invariants` in `crates/rs-matter-ws-client/tests/repo_guardrails.rs` enforces both rules across the root manifest and every workspace member manifest reported by `cargo metadata`, including that the root declares `resolver = "3"` and a non-empty `edition` and `rust-version` in `[workspace.package]` and nowhere else.
- **MSRV and Edition Lockstep with Upstream `rs-matter-controller` (`ADR-0001` amendment of 2026-11-09)**:
  - `edition` and `rust-version` always equal the values of the workspace that owns the `rs-matter-controller` path dependency (`/home/gp/Projects/matter-rs/Cargo.toml`: `edition = "2024"`, `rust-version = "1.92"`). Upstream's `rust-version` in turn matches `project-chip/rs-matter@14baec0`. From 2026-11-10 on, the path dependency is declared once, in the root `[workspace.dependencies]` table (Section 7), and members inherit it with `rs-matter-controller = { workspace = true }`. The same guardrail test therefore locates upstream through `cargo metadata` instead of parsing `path` entries: it takes the package `manifest_path` of every `rs-matter-controller` package that a member depends on, resolves that package's effective `edition` and `rust-version` the way Cargo does (the package's own value, or the `[workspace.package]` value of the nearest `Cargo.toml` at or above it that declares `[workspace]`), fails while they differ from ours, and fails loudly when the upstream manifest or either value cannot be resolved.
  - A downstream crate cannot honestly declare a lower MSRV than its path dependency, and one shared edition keeps one set of language and formatting rules across both repositories.
  - Raising either value is a deliberate change made after upstream moves: edit `[workspace.package]` (plus `rustfmt.toml` for an edition change), verify with `cargo +<msrv> check --workspace --all-targets --locked`, update the pins in this section, `AGENTS.md`, and `.scratch/matter-rs-server/spec.md` in the same commit, and record the change as a new dated amendment to `ADR-0001`.
  - `clippy::incompatible_msrv` rejects std APIs newer than the declared MSRV (an error under `-D warnings`), and resolver `3` prefers MSRV-compatible dependency versions on `cargo update`. Neither catches newly stabilized language features or a dependency that still needs a newer compiler, so the verification gate below adds an explicit MSRV check.
- **Edition 2024 Language Rules**:
  - Prefer let chains over nested `if` blocks (`if let Some(x) = a && cond { .. }`); `clippy::collapsible_if` enforces this under edition 2024.
  - Edition 2024 drops `if let` scrutinee temporaries before the `else` block and tail-expression temporaries before the block's locals. When a lock guard or borrow must outlive a branch, bind it with `let` first instead of relying on one created in an `if let` scrutinee to survive into `else`.
  - `gen` is a reserved keyword, so name identifiers descriptively (for example `generator`) and never `gen` or `r#gen`. The only exception is importing upstream's `rs_matter_controller::rs_matter::cert::r#gen` (`CertBuilder`, `MatterCertType`): upstream dictates that path, and Section 3 forbids modifying upstream to rename it. The guardrail test scans every `.rs` file under each workspace member's directory (as reported by `cargo metadata`) and accepts `r#gen` only as part of `cert::r#gen`, written directly or as an item of a `cert::{ .. }` import group.
  - `macro_rules!` fragments use plain `expr` (edition 2024 semantics, which also match `const { .. }` blocks and `_`). The guardrail test rejects any `expr_2021` fragment specifier in the `.rs` files under any workspace member's directory.
  - Pass configuration explicitly instead of mutating the process environment, for example as an environment map to `CliOptions::parse_from_with_env(args, env)` or as a `tracing_subscriber::EnvFilter::new(..)` value. `std::env::set_var` and `std::env::remove_var` are `unsafe` in edition 2024, so they cannot compile under `unsafe_code = "forbid"`.
- **Formatting and Blame Hygiene**:
  - `rustfmt.toml` pins both `edition` and `style_edition` to `"2024"` (the guardrail test requires both to equal the workspace edition), so a direct `rustfmt` call from an editor or hook formats exactly like `cargo fmt`.
  - Land every mass reformat as a format-only commit and list it in `.git-blame-ignore-revs` as its full 40-character lowercase hex SHA, directly preceded by a `# <commit subject>` comment line. The guardrail test requires at least one entry, resolves each SHA to a commit with `git rev-parse --verify`, and checks that the comment line above it matches that commit's subject exactly. The first entry is the commit `style: reformat workspace with rustfmt style_edition 2024`. Enable the file locally with `git config blame.ignoreRevsFile .git-blame-ignore-revs`.
- **Verification Gate**:
  - Every ticket must pass `cargo test --workspace`, `cargo clippy --workspace --all-targets -- -D warnings`, and `cargo fmt --all -- --check`. The workspace defines no Cargo features, so upstream's `--all-features` variants do not apply here.
  - Also run the MSRV check `cargo +1.92 check --workspace --all-targets --locked` whenever a `Cargo.toml` or `Cargo.lock` changes or a change uses newly stabilized language features or std APIs. Schedule 4 always runs it.
  - Schedule 5 (Toolchain, Edition, and MSRV Drift Audit) audits toolchain, edition, and MSRV drift against the latest stable Rust release, upstream `rs-matter-controller`, and `project-chip/rs-matter`, and its dependency review checks the Section 7 lockstep and records each crate left behind latest with the dependent crate that blocks it.

## 7. Dependency Policy and Compatibility Fixtures

[ADR-0005](docs/adr/0005-dependency-policy-upstream-lockstep-tls-and-compat-fixtures.md) records these rules and their rationale, from Implementation Decision 9 of [Shared Dependency Major Upgrades](.scratch/dependency-major-upgrades/spec.md). They hold from Phase 1 (2026-11-10) on. Until Phase 2, the TLS crypto provider is `ring` and the trust anchors are the Mozilla root set that the `rustls-tls` feature of `reqwest` 0.12 bundles (`webpki-roots`); Phase 2, which waits for the upstream bump, switches them to `aws-lc-rs` and `webpki-root-certs` and changes no rule. Each rule names the Section 5 dependency guardrail that enforces it.

- **Workspace Dependencies as the Single Source of Truth (`dependency_versions_inherited_from_workspace`)**:
  - Declare every external crate used by more than one member, and the path dependencies `rs-matter-ws-client` and upstream `rs-matter-controller`, exactly once in the root `[workspace.dependencies]` table. Members inherit each of them with `workspace = true` and may add `features`, never a version or a path. A crate used by a single member may keep its version in that member's manifest.
  - Every root `[workspace.dependencies]` entry must be inherited with `workspace = true` by at least one member, in any dependency table; remove the entry when the last member stops inheriting it.
- **No Unused or Misplaced Dependencies (`dependency_no_unused_or_misplaced_direct_dependencies`)**:
  - Every `[dependencies]` entry is used by its member's non-test sources, every `[dev-dependencies]` entry by its tests, benches, or examples, and a crate used only by tests, benches, or examples sits in `[dev-dependencies]`. Hyphenated package names count through their underscore crate names, and renamed dependencies through the name in use.
  - There is no allowlist: remove a declaration together with its last use, and remove rather than upgrade a crate the sources no longer use.
- **Upstream-First Lockstep for Shared Crates (`dependency_shared_crates_in_lockstep_with_rs_matter_controller`)**:
  - A crate is shared when this workspace and the `rs-matter-controller` package both declare it directly. Keep every shared crate on upstream's semver-compatible release line: the same major version from 1.0 on, and the same minor version below 1.0. Crates that only this workspace declares are outside the lockstep.
  - Follow upstream: move a shared crate to a new release line only after the upstream manifest has moved it, in a change scheduled right after the upstream bump. Until that change lands, the guardrail fails by design.
- **One TLS Crypto Provider (`dependency_single_tls_crypto_provider`)**:
  - The resolved dependency graph holds at most one of `ring` and `aws-lc-rs`. Declare `reqwest` with `default-features = false` and only the features a call site needs, and check that a new dependency brings no second provider.
- **One Outbound HTTP Client Factory (`dependency_outbound_http_clients_built_only_by_factory`)**:
  - Build every `reqwest` client through the factory in `crates/rs-matter-ws-controller/src/http_client.rs`, the only production source that calls `Client::new`, `Client::builder`, or `ClientBuilder`. The factory returns a typed `thiserror` error instead of panicking, and it alone configures the TLS crypto provider and the trust anchors: the Mozilla root set bundled into the binary, never the system CA store (from Phase 2 on, `webpki-root-certs` applied with `tls_certs_only`).
  - Build a client once per service and reuse it, setting timeouts per request.
- **Known-Answer Fixtures as the Compatibility Contract (`dependency_compat_fixtures_pinned_and_never_changed_with_lockfile`)**:
  - Committed known-answer fixtures live in sets under `fixtures/compat/<set>/` (`golden-storage/` and `ota/`). Each set lists every file except `SHA256SUMS` and `README.md` in its `SHA256SUMS` (`sha256sum` format, paths relative to the set directory) and records its provenance (generator, commit, and date) in its `README.md`; `fixtures/compat/README.md` states the rules for all sets. Fixtures hold only synthetic keys and dummy credentials, and their certificates use the Matter "no well-defined expiration" validity.
  - Tests copy fixtures into a scratch directory (by convention under `target/test-scratch/`) and leave `fixtures/` byte-identical. Expected values follow Section 5 (Known Answers from Independent Sources), and each set's `README.md` records how its committed values were checked against an independent source. Verify ECDSA signatures instead of pinning their bytes.
  - Never regenerate, edit, or delete a fixture in a change that changes a dependency version: commit `fixtures/compat/` changes and `Cargo.lock` changes separately, because the guardrail fails on any commit that touches both. A fixture failure after a dependency change is a format drift: it blocks the change until the bytes match again, and it is never resolved by refreshing the fixture or migrating data.
- **Build Upstream Only from a Clean Checkout of Upstream `main` (`dependency_rs_matter_controller_built_from_clean_upstream_main`)**:
  - The upstream checkout that the `rs-matter-controller` path dependency resolves to is a git checkout that tracks the package, holds no uncommitted change (staged, unstaged, or untracked) under the directory of any package that `cargo metadata` resolves from it or in any of its `Cargo.toml` and `Cargo.lock` files, and has a HEAD that is reachable from its `main` and, when `MATTER_RS_UPSTREAM_COMMIT` is set, is that commit. Changes elsewhere upstream, such as its `.scratch/` notes, pass, because no build reads them, and the guardrail fails closed when git cannot describe the checkout.
  - Verify against a pinned clone of upstream with `scripts/run-with-pinned-upstream.sh`, which gives every copy of the workspace its own target dir and sets `MATTER_RS_UPSTREAM_COMMIT` to the pin, as rules 10 to 12 of [Parallel Work in One Shared Working Tree](docs/agents/parallel-work.md) describe. [Ticket 38](.scratch/matter-rs-server/issues/38-upstream-checkout-clean-main-guardrail.md) records why: on 2026-11-10, builds of this workspace silently compiled uncommitted upstream edits and work-in-progress commits that no upstream branch kept.
- **Build and Deployment**:
  - The TLS crypto provider sets the native build requirements (a C compiler for `ring`; a C and a C++ compiler for `aws-lc-rs`), and outbound HTTP needs no CA bundle at runtime; [Deployment Notes](docs/deployment.md) holds the details for each phase.
