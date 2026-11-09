# matter-rs-server Architecture & API Specification Map

## Destination

Produce a complete, decision-locked architecture and API specification (`spec.md`) for `matter-rs-server`, a Rust Matter 1.6 Controller Server workspace and daemon built strictly on top of `/home/gp/Projects/matter-rs` (`rs-matter-controller`) as a drop-in replacement for `matter-js/matterjs-server` and the Open Home Foundation Python Matter Server.

## Notes

- **Domain & glossary**: Consult and maintain [GLOSSARY.md](../../GLOSSARY.md) (and `/home/gp/Projects/matter-rs/GLOSSARY.md`) using the `domain-modeling` and `grilling` skills on every HITL ticket.
- **Issue tracker**: Local Markdown tracker in `.scratch/matter-rs-server/` (see `docs/agents/issue-tracker.md`).
- **Prose & typography**: Never use em dashes (U+2014) or en dashes (U+2013) in any markdown, specification, issue, comment, or source file.
- **Locked foundational constraints**:
  - Consumes `/home/gp/Projects/matter-rs` (`crates/rs-matter-controller`) directly as the underlying Tokio-based Matter 1.6 Controller engine without duplicating low-level Matter protocol state machines.
  - Wire-compatible drop-in replacement for `matter-js/matterjs-server` (WebSocket API schema version 11 on `/ws`, HTTP `/health`, HTTP `/ota-upload/:ticketId`, optional `/ble` WebSocket BLE Proxy, and static dashboard serving on default port `5580`).
  - Supports first-start migration from Python Matter Server and `matterjs-server` data directories (`chip.json`, `<fabric_id>.json`, `<server_id>.json`), offline/directory PAA certificates (`--certificates-dir`), revocation sets (`--revocation-sets-dir`), and local OTA directory import (`--ota-provider-dir`).
  - Enforces the same Pit-of-Success constrained types, `#[serde(try_from = "Raw...")]` + `#[serde(deny_unknown_fields)]` boundary validation, workspace lints (`unsafe_code = "forbid"`, `clippy::unwrap_used = "deny"`, `clippy::expect_used = "deny"`, `clippy::let_underscore_must_use = "deny"`, `clippy::dbg_macro = "deny"`, `clippy::todo = "deny"`), and point-in-time diagnostic snapshots established in `matter-rs`.

## Decisions so far

<!-- the index: one line per closed ticket, enough to judge relevance, then zoom the link for the detail the ticket holds -->

- [Survey matterjs-server WebSocket and HTTP Wire Contract](issues/01-survey-matterjs-server-websocket-and-http-contract.md): Documented `ServerInfoMessage` (schema 14 / min 11), `CommandMessage` / `ResultMessage` (`ServerErrorCode` `0..11` and OHF extensions `100..106`), all 16 `EventMessage` types, `MatterNodeData`, `"<endpoint>/<cluster>/<attribute>"` Attribute Path rules, all 44 `APICommands`, HTTP routes (`/ws`, `GET /health`, `POST /ota-upload/:ticketId`, `/ble`, static dashboard), and `WebSocketConnection` backpressure and invoke deduplication.
- [Survey BLE Proxy Protocol, Legacy Data Migration, and Custom Clusters in matterjs-server](issues/02-survey-ble-proxy-legacy-migration-and-custom-clusters.md): Documented the `/ble` WebSocket BLE Proxy v1 protocol (handshake, 12 JSON commands including atomic `write_and_subscribe`, 3-byte binary BTP frames `0x01..0x03`, and multi-proxy peripheral ownership), legacy `chip.json` and `<compressed_fabric_id>.json` migration schemas, 18 custom vendor cluster schemas, `CustomClusterPoller`, `TimeSyncManager`, `ThreadDiagnosticsService` (`_meshcop._udp` + `_trel._udp` + OTBR REST port 8081), and startup certificate/revocation/OTA directory loaders.
- [Audit rs-matter-controller Public Surface and Server Mapping Gaps](issues/03-audit-rs-matter-controller-integration-surface.md): Verified that `rs-matter-controller` (`matter-rs@5ab1ecc`) satisfies all core Controller, BTP (`BleCentral`), commissioning, attestation, DCL, OTA (`OtaBlobStore` / `OtaManager`), subscription, storage, administration, and `FabricTopology` primitives with zero upstream changes needed, isolating `ClusterCodecRegistry`, WebSocket Session multiplexing, `WebSocketBleProxy`, `OtaUploadRegistry`, Legacy Data Store migration, custom cluster polling, OTBR/TREL enrichment, `TestNodeCommandHandler`, and camera WebRTC orchestration cleanly in `matter-rs-server`.
- [Define Workspace Layout, CLI Contract, and HTTP/WebSocket Server Lifecycle](issues/04-workspace-layout-cli-and-http-server-lifecycle.md): Locked the 3-crate Cargo workspace (`rs-matter-ws-client`, `rs-matter-ws-controller`, `matter-rs-server` producing the drop-in `matter-server` binary), the complete 27-flag + env-var `CliOptions` contract (with interface IP/IPv6-scope expansion, stale Unix socket cleanup, and deprecated flag warnings), multi-listener `axum` HTTP/WebSocket routing (`/ws`, `/health`, `/ota-upload/:ticket_id`, `/ble`, static dashboard with `--production-mode` injection), live `get_loglevel`/`set_loglevel` reload + 7-day rotating file logs, and the deterministic startup and `SIGINT`/`SIGTERM`/`SIGUSR2` shutdown sequence.
- [Define Server Config Storage, Trust Store Seeding, and Legacy Data Migration](issues/05-storage-layout-and-legacy-python-migration.md): Locked `ServerIdResolver` (`"server-<hex(fabric_id)>-<hex(vendor_id)>"`), `ConfigStorage`, first-start `chip.json` and `<compressed_fabric_id>.json` migration (with ephemeral P-256 Controller NOC rotation and 30s debounced `LegacyDataWriter`), and startup `--revocation-sets-dir`, `--certificates-dir`, and `--ota-provider-dir` ingestion.
- [Prototype WebSocket Command Dispatcher and Cluster TLV-to-JSON Serialization](issues/06-websocket-protocol-and-tlv-json-serialization.md): Locked `rs-matter-ws-client` wire envelopes, `WebSocketSession` adaptive backpressure and concurrent `device_command` deduplication, `ClusterCodecRegistry` dual tag-based and name-based TLV <-> JSON conversion, and `TestNodeCommandHandler` (`TEST_NODE_START = 0xffff_fffe_0000_0000`).
- [Design WebSocket BLE Proxy Adapter, OTA Upload Tickets, and Background Services](issues/07-ble-proxy-ota-upload-and-background-services.md): Locked `BleProxyHandler` + `WebSocketBleProxy` (`BleCentral` + `BleGattConnection` over `/ble` v1), `OtaUploadRegistry` (`initiate_ota_upload` + `POST /ota-upload/:ticket_id`), 18 custom vendor clusters + `CustomClusterPoller`, `TimeSyncManager`, `ThreadDiagnosticsService` (`_meshcop._udp` + `_trel._udp` + OTBR REST port 8081), `NetworkTopologyService`, and `CameraStreamSessionManager`.
- [Design Dashboard Static Asset Packaging and End-to-End Integration Test Harness](issues/08-dashboard-static-assets-and-e2e-test-harness.md): Locked `StaticFileHandler` (`reserved_prefixes` and `--production-mode` injection) and the single-seam end-to-end integration test harness (`MatterServer` + `MatterWsClient` + `VirtualFabricNetwork`).

## Not yet specified

All architectural and API decisions are locked and synthesized in [spec.md](spec.md).

## Implementation Tickets

- **Active Frontier**:
  - [09: Implement Workspace Lints, Wire Models, and Async WebSocket Client (`rs-matter-ws-client`)](issues/09-workspace-lints-wire-models-and-async-ws-client.md) (`Type: task`, `Status: ready-for-agent`, `Blocked by: none`)
- **Tracer-Bullet Implementation Slices**:
  - [09: Implement Workspace Lints, Wire Models, and Async WebSocket Client (`rs-matter-ws-client`)](issues/09-workspace-lints-wire-models-and-async-ws-client.md) (`Type: task`, `Status: ready-for-agent`, `Blocked by: none`)
  - [10: Implement ClusterCodecRegistry and Custom Vendor Clusters (`rs-matter-ws-controller`)](issues/10-cluster-codec-registry-and-custom-vendor-clusters.md) (`Type: task`, `Status: ready-for-agent`, `Blocked by: 09`)
  - [11: Implement ConfigStorage, Legacy Python Migration, and Startup Directory Loaders (`rs-matter-ws-controller`)](issues/11-config-storage-legacy-python-migration-and-startup-loaders.md) (`Type: task`, `Status: ready-for-agent`, `Blocked by: 09, 10`)
  - [12: Implement WebSocket BLE Proxy Adapter and Two-Step OTA Upload Registry (`rs-matter-ws-controller`)](issues/12-websocket-ble-proxy-and-ota-upload-registry.md) (`Type: task`, `Status: ready-for-agent`, `Blocked by: 09`)
  - [13: Implement Background Services, Thread Diagnostics, Test Nodes, and Camera Stream Sessions (`rs-matter-ws-controller`)](issues/13-background-services-thread-diagnostics-test-nodes-and-camera-sessions.md) (`Type: task`, `Status: ready-for-agent`, `Blocked by: 09, 10`)
  - [14: Implement WebSocket Session Engine and 44-Command Dispatcher (`rs-matter-ws-controller`)](issues/14-websocket-session-engine-and-44-api-command-dispatcher.md) (`Type: task`, `Status: ready-for-agent`, `Blocked by: 09, 10, 11, 12, 13`)
  - [15: Implement CLI, Multi-Listener HTTP/WebSocket Server, Dashboard Packaging, and E2E Harness (`matter-rs-server`)](issues/15-cli-multi-listener-http-server-dashboard-and-e2e-harness.md) (`Type: task`, `Status: ready-for-agent`, `Blocked by: 09, 10, 11, 12, 13, 14`)

## Out of scope

- Rewriting the `@matter-server/dashboard` Lit/Material Web frontend UI in Rust/WASM: `matter-rs-server` serves the static dashboard bundle over HTTP and drives it via the standard `/ws` WebSocket API.
- Modifying `project-chip/rs-matter` or re-implementing Matter 1.6 protocol primitives already provided by `rs-matter-controller` in `/home/gp/Projects/matter-rs`.
