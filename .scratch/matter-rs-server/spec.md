# Matter Controller Server (`matter-rs-server`) Specification

Status: ready-for-agent

## Problem Statement

Smart home platforms, Home Assistant installations, container appliances, and IoT operators currently rely on either the Open Home Foundation Python Matter Server (wrapping the C++ CHIP SDK via Python bindings) or `matter-js/matterjs-server` (running on Node.js) to expose a Matter Controller over a WebSocket and HTTP API. Both deployments present operational challenges for resource-constrained gateways and production home automation hubs:

1. **Runtime Footprint and Toolchain Complexity**: The Python Matter Server requires a full Python runtime plus native C++ CHIP SDK shared libraries, while `matterjs-server` requires a Node.js runtime and V8 heap. Operators targeting embedded Linux gateways, single-binary container images, or tight memory budgets need a native, memory-safe Rust daemon with deterministic resource usage and zero garbage-collection pauses.
2. **Transport-Only Gap Above `rs-matter-controller`**: While `rs-matter-controller` provides a complete, panic-free (`unsafe_code = "forbid"`) Tokio-based Rust Matter 1.6 **Controller** library (`ExchangeActor`, 11-stage **Commissioning Session**, **BTP (Bluetooth Transport Protocol)** central engine, **DCL (Distributed Compliance Ledger)** client, **OTA Provider** with BDX streaming, **Node Subscription** manager, **Attribute Cache**, and **Fabric Topology**), it is a library crate rather than an Open Home Foundation wire-compatible **Matter Server** daemon.
3. **Wire Protocol and TLV-to-JSON Translation Complexity**: Existing clients (`@matter-server/ws-client`, Home Assistant's Matter integration, and the `@matter-server/dashboard` web UI) require exact compatibility with the Open Home Foundation WebSocket API (schema version 14, minimum supported schema version 11) on `/ws`:
   - Initial **Server Info** (`ServerInfoMessage`) greeting, `message_id`-correlated **Command Messages** across all 44 `APICommands`, structured `ServerErrorCode` responses (`0..11` and Open Home Foundation extensions `100..106` with `status`, `cluster_status`, and `CommissionFailureReason`), and 16 asynchronous **Event Notification** types with adaptive backpressure and coalescing.
   - Bidirectional translation via a **Cluster Codec Registry** between Matter TLV (`OwnedTlv` / `TlvValue`) and the Python/OHF JSON wire format: tag-keyed JSON objects for **Attribute Path** maps (`"<endpoint_id>/<cluster_id>/<attribute_id>"`) versus camelCase name-keyed JSON objects for command payloads, responses, and node events, Matter-to-Unix epoch timestamp offsets, packed 32-bit bitmaps, base64/hex byte strings, unquoted 64-bit/128-bit integers, and 18 custom vendor clusters (Aqara, Eve, Heiman, IKEA, Inovelli, Neo, TCL, ThirdReality, WAGO, Yeelight, draft electrical measurement, and CHIP unit testing).
4. **Drop-In Migration and Auxiliary Endpoint Requirements**: Replacing an existing `matterjs-server` or Python Matter Server installation in place requires seamless first-start migration of the **Legacy Data Store** (`chip.json`, `<compressed_fabric_id>.json`, `<server_id>.json`), remote Bluetooth commissioning via the `/ble` WebSocket **BLE Proxy** v1 protocol, two-step HTTP firmware staging via **OTA Upload Tickets** (`POST /ota-upload/<ticket_id>`), background **Custom Cluster Poller** and `TimeSyncManager` schedulers, `_trel._udp` and OpenThread Border Router (OTBR) REST diagnostics enrichment, synthetic **Test Node** injection (`import_test_node`), Matter 1.6 **Camera Stream Session** WebRTC orchestration, and static web dashboard serving on default port `5580`.

## Solution

Build `matter-rs-server`, a 3-crate Rust Cargo workspace layered strictly as a downstream consumer of `rs-matter-controller` with zero upstream changes to `rs-matter` or `rs-matter-controller`, producing a drop-in `matter-server` binary replacement for `matter-js/matterjs-server` and the Open Home Foundation Python Matter Server:

- **`rs-matter-ws-client` (Wire Models & Async Rust WebSocket Client)**: A lightweight crate (with zero dependency on `rs-matter` or `rs-matter-controller`) defining all canonical wire envelopes (`ServerInfoMessage`, `CommandMessage`, `SuccessResultMessage`, `ErrorResultMessage`, `ServerErrorCode`, `CommissionFailureReason`, all 16 `EventMessage` variants, `MatterNodeData`, `AttributePath`, `AttributesData`, all 44 `APICommands` request/response models, and `/ble` **BLE Proxy** v1 JSON/binary frames) with strict boundary validation (`#[serde(try_from = "Raw...")]` and `#[serde(deny_unknown_fields)]`), BigInt-safe JSON serialization, and an async `MatterWsClient`.
- **`rs-matter-ws-controller` (Controller Server Engine)**: Bridges `rs-matter-controller` to the Open Home Foundation server contract, housing:
  - **`ClusterCodecRegistry`**: Bidirectional Matter 1.6 TLV (`OwnedTlv` / `TlvValue`) and typed cluster conversion to/from tag-based and name-based JSON, plus all 18 custom vendor/draft cluster schemas and WAGO's `WindowCovering` extension.
  - **`WebSocketControllerHandler` & `WebSocketSession`**: Multi-client `/ws` session manager implementing all 44 `APICommands`, `start_listening`, per-connection raw `subscribe`/`unsubscribe` (`--disable-auto-subscription`), adaptive backpressure (`send_reliable`, `send_ordered` pinned/droppable, `send_coalescable`), 30-second keepalive pings, 5-minute flush watchdog, `node_updated` 2-second debounce / 10-second max deferral coalescing, and per-connection concurrent `device_command` invoke deduplication.
  - **`ConfigStorage` & `LegacyDataLoader` / `LegacyDataWriter`**: Persistent server configuration (`fabric_label`, `fabric_label_locked`, `next_node_id`, default and named Wi-Fi/Thread credentials) and automatic first-start migration from Python Matter Server (`chip.json` + `<compressed_fabric_id>.json`) and `matterjs-server` (`<server_id>.json`), including ephemeral P-256 **Operational Certificate (NOC)** rotation under the migrated **Fabric Authority** and 30-second debounced legacy file write-backs.
  - **`BleProxyHandler` & `WebSocketBleProxy`**: Multi-client `/ble` WebSocket **BLE Proxy** v1 hub implementing `rs-matter-controller`'s `BleCentral` and `BleGattConnection` traits with 10-second `hello` handshake, 15-second ping / 45-second liveness detection, broadcast scanning, 15-minute peripheral ownership with connected-seer failover, atomic `write_and_subscribe` BTP C1/C2 setup, and 3-byte binary BTP frames (`0x01..0x03`).
  - **`OtaUploadRegistry`**: Single-use 32-hex **OTA Upload Ticket** reservations (`initiate_ota_upload`, 60-second TTL, normalized peer IP binding, configurable in-flight and byte-size caps) staged via `O_CREAT | O_EXCL` into `OtaBlobStore`.
  - **Background Services & Special Handlers**: `CustomClusterPoller` (serial 2-second inter-node pacing + deferred LIT **ICD** batching for Eve energy attributes), `TimeSyncManager` (`SetUtcTime`, `SetTimeZone`, `SetDstOffset` with IANA transition scanning), `ThreadDiagnosticsService` (`_meshcop._udp` + `_trel._udp` + OTBR REST port 8081 probing, active dataset bootstrap, and MeshCoP/REST hybrid collection), `NetworkTopologyService`, `TestNodeCommandHandler` (`TEST_NODE_START = 0xffff_fffe_0000_0000` and legacy `>= 900_000`), and `CameraStreamSessionManager` (Matter 1.6 Camera AV Stream Management `0x0551` and WebRTC Transport Provider `0x0553`).
- **`matter-rs-server` (CLI Binary & HTTP/WebSocket Daemon)**: Produces the `matter-server` binary (and `matter-rs-server` alias) implementing all 27 CLI flags and environment variables (plus 4 deprecated compatibility flags), interface IP and IPv6 link-local scope expansion, stale Unix socket cleanup, `axum` HTTP/WebSocket routing (`/ws`, `GET /health`, `POST /ota-upload/:ticket_id`, `GET /ble`, and `StaticFileHandler` dashboard serving with `--production-mode` injection), startup `--revocation-sets-dir` / `--certificates-dir` / `--ota-provider-dir` ingestion, live `get_loglevel`/`set_loglevel` reload with 7-day `RotatingFileLogger`, `SIGUSR2` diagnostic dumps, and deterministic `SIGINT`/`SIGTERM` shutdown.

## User Stories

1. As a Home Assistant or Docker operator, I want to launch the `matter-server` binary with the exact same CLI flags and environment variables as `matterjs-server` (`--vendorid`, `--fabricid`, `--storage-path`, `--port`, `--listen-address`, `--primary-interface`, `--default-fabric-label`, `--log-level`, `--log-file`, `--bluetooth-adapter`, `--ble-proxy`, `--disable-ota`, `--ota-provider-dir`, `--enable-time-sync`, `--disable-dashboard`, `--production-mode`, `--disable-thread-diagnostics`, `--custom-cluster-poll-interval`, `--disable-auto-subscription`), so that I can swap the binary into existing containers, systemd units, and Home Assistant add-ons without changing startup scripts.
2. As an operator passing boolean CLI flags or environment variables, I want every boolean option to accept bare flags (`--ble-proxy`) as well as case-insensitive `"true"`, `"1"`, `"yes"`, `"on"`, `""`, `"false"`, `"0"`, `"no"`, and `"off"` values, rejecting invalid strings with a clear error message, so that shell scripts and container templates behave identically to `matterjs-server`.
3. As an operator upgrading from older Python Matter Server scripts that pass deprecated flags (`--log-level-sdk`, `--log-node-ids`, `--paa-root-cert-dir`, `--disable-server-interactions`), I want `matter-server` to print a deprecation warning to stderr and continue starting rather than failing with an unknown-flag error.
4. As a network administrator configuring `--listen-address` (or `LISTEN_ADDRESS`), I want to specify IPv4 literals, IPv6 literals, network interface names (such as `eth0` or `end0` expanded automatically to all assigned IPv4/IPv6 addresses with `fe80::` link-local `%<iface>` scope IDs), or Unix domain socket paths starting with `/`, with automatic deduplication and stale Unix socket cleanup (removing a leftover socket file only when `connect` returns `ECONNREFUSED`), so that the **Matter Server** binds cleanly across container and host networks.
5. As an operator upgrading an existing Python Matter Server or `matterjs-server` installation at `--storage-path`, I want `matter-server` to automatically detect and parse `chip.json`, `<compressed_fabric_id>.json` (falling back to `<compressed_fabric_id>.json.backup`), and `<server_id>.json` on first boot, migrate the **Fabric Authority** CA keypair (`ExampleOpCredsCAKey1`, `ExampleCARootCert1`, optional `ExampleOpCredsICAKey1` / `ExampleCAIntermediateCert1`, and `"temporary ipk 01"` default IPK), rotate the Controller's ephemeral P-256 **Operational Certificate (NOC)** under the existing Root CA, and import all **Commissioned Nodes**, **Endpoint Trees**, and cached attributes into `ControllerStore`, so that all paired devices continue working without re-commissioning.
6. As an operator who may roll back to a previous server version after migrating, I want `LegacyDataWriter` to update `<compressed_fabric_id>.json` (rotating `<compressed_fabric_id>.json.backup` when the main file was loaded cleanly) with a 30-second debounce whenever nodes are added or decommissioned, and flush pending updates on shutdown.
7. As a security administrator deploying offline or air-gapped hubs, I want `--revocation-sets-dir` to load all `*.json` revocation sets into memory before the HTTP/WebSocket server starts accepting connections, `--certificates-dir` to asynchronously validate and import `*.paa.der` and `*.paa.pem` Product Attestation Authority certificates into the trust store (upgrading `test` to `prod` when `.prod.paa.*` is imported and unlinking each valid file after import), and `--ota-provider-dir` (when `--enable-test-net-dcl` is enabled) to import local `.ota` files into `OtaBlobStore` and unlink them upon success.
8. As a client connecting to `GET /ws`, I want to immediately receive a **Server Info** (`ServerInfoMessage`) greeting containing `fabric_id`, `compressed_fabric_id`, `fabric_index`, `schema_version` (`14`), `min_supported_schema_version` (`11`), `sdk_version`, `wifi_credentials_set`, `wifi_ssid`, `thread_credentials_set`, `bluetooth_enabled`, `ble_proxy_enabled`, and `controller_node_id`, so that I can verify protocol compatibility and server readiness before issuing commands.
9. As a WebSocket client sending `start_listening`, I want to receive a `SuccessResultMessage` containing the complete `MatterNodeData[]` array for all real **Commissioned Nodes** and imported **Test Nodes** (with `node_id`, `date_commissioned`, `last_interview`, `interview_version: 6`, `available`, `is_bridge`, `attributes` keyed by **Attribute Path**, `attribute_subscriptions: []`, `matter_version`, and `endpoint_parents`), and only receive `node_added`, `node_updated`, `node_removed`, `attribute_updated`, `node_event`, `endpoint_added`, and `endpoint_removed` **Event Notifications** after that response has been sent.
10. As a client reading cached or live node state via `start_listening`, `get_nodes`, `get_node`, `read_attribute`, `read`, or `subscribe`, I want the **Cluster Codec Registry** to serialize struct values in `AttributesData` and `attribute_updated` using tag-based JSON keys (numeric TLV field tag strings such as `{"0": 14, "1": 1}`), convert Matter `epoch-s` and `epoch-us` values to Unix epoch timestamps by adding `MATTER_EPOCH_OFFSET_S` (`946684800`) / `MATTER_EPOCH_OFFSET_US`, pack bitmaps into unsigned 32-bit integers, encode byte buffers as base64 strings, and emit 64-bit/128-bit integers as unquoted JSON numbers.
11. As a client invoking `device_command`, `batched_device_commands`, `send_webrtc_provider_command`, or receiving `node_event` notifications, I want the **Cluster Codec Registry** to serialize and deserialize struct payloads using name-based JSON keys (acronym-preserving camelCase with `FIELD_NAME_OVERRIDES`, emitting both `wireName` and `propertyName` when they differ on outgoing objects) and accept both base64 and `"hex:<hex>"` byte strings on incoming writes and commands.
12. As a Home Assistant user with Aqara, Eve, Heiman, IKEA, Inovelli, Neo, TCL, ThirdReality, WAGO, or Yeelight Matter devices, I want all 18 custom vendor/draft clusters and WAGO's `WindowCovering` extension registered in the **Cluster Codec Registry**, so that vendor-specific attributes, commands, and events serialize with full type fidelity.
13. As a user with legacy Eve Energy plugs that expose vendor cluster `0x130afc01` (`319486977`) without standard `ElectricalPowerMeasurement` (`0x0090`), I want the **Custom Cluster Poller** to periodically read `watt` (`0x130a000a`), `wattAccumulated` (`0x130a000b`), `voltage` (`0x130a0008`), and `current` (`0x130a0009`) at `--custom-cluster-poll-interval` (default 60s, after a 30..60s random initial delay, with 2-second serial inter-node pacing and deferred concurrent LIT **ICD** batching) and broadcast `attribute_updated` events.
14. As a user managing Wi-Fi and Thread commissioning credentials over WebSocket, I want to call `set_wifi_credentials`, `set_thread_dataset`, `remove_wifi_credentials`, `remove_thread_dataset`, and `get_all_credentials` supporting both `"default"` and named credential profiles (rejecting reserved IDs `"default"` and `"delete"` for named entries, keeping the existing Wi-Fi password when updating `"default"` with the same SSID and a blank password, and broadcasting `server_info_updated` whenever default credential readiness changes).
15. As a user commissioning a new Matter device, I want to call `commission_with_code` (supporting QR codes, 11/21-digit manual codes, `network_only`, `wifi_credentials_id`, `thread_dataset_id`, `discovery_timeout_s`, and up to 5 Node ID collision retries) or `commission_on_network` (supporting `setup_pin_code`, `filter_type`, `filter`, `ip_addr` direct `ip:5540` probe before mDNS fallback, and `discovery_timeout_s`), receiving `MatterNodeData` on success or an `ErrorResultMessage` with `ServerErrorCode::NodeCommissionFailed` (`1`) and a structured `CommissionFailureReason` (`"not-discovered"`, `"passcode-mismatch"`, `"invalid-payload"`, `"attestation-rejected"`, `"timeout"`, `"other"`) on failure.
16. As a user validating a pairing code in the UI before commissioning, I want to call `parse_onboarding_payload` with a single QR code, concatenated multi-payload QR code, or manual pairing code and receive the decoded `OnboardingPayloadResult` without contacting any device.
17. As a user sharing a device or discovering nearby devices, I want to call `open_commissioning_window` (returning `setup_pin_code`, `setup_manual_code`, `setup_qr_code`, and `discriminator`), `discover` / `discover_commissionable_nodes` (running a 3-second mDNS scan), `get_matter_fabrics`, and `remove_matter_fabric`.
18. As a client reading, writing, or invoking clusters on a **Commissioned Node**, I want `read_attribute` (batched in groups of 9 paths with wildcard `"*"` expansion and `fabric_filtered` defaulting to `false`), `write_attribute` (supporting concrete or `"*"` endpoint, group node writes, and optional `timed_request_timeout_ms`), `device_command` (with per-connection in-flight deduplication for identical concurrent unicast invokes), and `batched_device_commands` (sending multiple commands in one `InvokeRequest` with `commandRef` correlation and `0xCC` fallback status) to work identically to `matterjs-server`.
19. As an advanced client running with `--disable-auto-subscription`, I want automatic node subscriptions, custom cluster polling, time sync, fabric label push, automatic OTA checks, and unsolicited Border Router discovery disabled, and I want raw `read`, `subscribe` (returning the priming `InteractionReportData` plus `subscription_id`, then streaming `subscription_report` and `subscription_ended` **Event Notifications** to the owning **WebSocket Session**), `unsubscribe`, `enable_auto_subscription`, and `disable_auto_subscription` enabled.
20. As a user configuring device access control, bindings, and sleepy **ICD** devices, I want `set_acl_entry` (stripping self-node subjects and writing `AccessControl.acl` `0/31/0`), `set_node_binding` (writing `Binding.binding` `<ep>/30/0`), `get_icd_state`, `register_icd` (enforcing multi-admin vendor checks and returning `ServerErrorCode::IcdMultiAdmin` `100` with `admin_vendor_ids` unless `allow_multi_admin: true`), `unregister_icd`, and `resync_icd` to manage device state and emit `node_updated`.
21. As a user updating device firmware over WebSocket and HTTP, I want to call `check_node_update` and `update_node` to query and apply DCL or local OTA updates (tracking progress via `"0/42/2"` `UpdateState` and `"0/42/3"` `UpdateStateProgress` `attribute_updated` events), and call `initiate_ota_upload` to reserve a single-use 32-hex **OTA Upload Ticket** (`expires_in: 60`, bound to my normalized peer IP) and stream a `.ota` binary to `POST /ota-upload/<upload_id>` (enforcing `--ota-upload-max-in-flight` default 5 and `--ota-upload-max-size-mb` default 64 MiB) to stage and commit local firmware into `OtaBlobStore`.
22. As a user running `matter-server --ble-proxy` in a container or VM without local Bluetooth hardware, I want one or more remote BLE proxy clients to connect to `GET /ble`, complete the v1 `hello` / `hello_response` handshake within 10 seconds, maintain 15-second ping / 45-second liveness checks, receive broadcast `start_scan` / `stop_scan` commands, report `device_discovered` advertisements with 15-minute first-reporter peripheral ownership and automatic connected-seer failover on disconnect, and execute `connect`, `discover_services`, `discover_characteristics`, optional C3 `read_characteristic`, atomic `write_and_subscribe` for the BTP handshake, and 3-byte binary BTP frames (`0x01` C1 write, `0x02` C2 notification, `0x03` C3 read response) so `rs-matter-controller` commissions BLE devices transparently.
23. As a user operating `--enable-time-sync`, I want `TimeSyncManager` to synchronize `TimeSynchronization` (`0x0038`) on eligible nodes after a startup window (`3m + 10s * node_count`), every 24 hours (accelerated to 1 minute after any upcoming host time zone / DST transition), on node reconnect (with a 24h cooldown and 1m guard), on `timeFailure` event (`0/56/3` with a 1m cooldown), and automatically when a `stuns:`/`turns:` WebRTC offer fails with `INVALID_IN_STATE`, pushing `setUtcTime`, `setTimeZone` (computed via binary search across host IANA transitions), and `setDstOffset`.
24. As a network administrator inspecting Thread and Wi-Fi health, I want `get_thread_border_routers`, `get_thread_diagnostics`, and `get_network_topology` to combine `_meshcop._udp` and `_trel._udp` mDNS discovery, OTBR REST port 8081 probing (including automatic active dataset credential bootstrap from `GET /node/dataset/active`), MeshCoP CoAP/DTLS and REST hybrid diagnostic collection (`serializeBatch`), and 24-hour `ThreadDetailsPoller` refreshes, streaming `thread_diagnostics_updated` and `network_topology_updated` **Event Notifications** to opted-in **WebSocket Sessions**.
25. As a developer or QA engineer testing dashboards and client integrations without physical Matter hardware, I want `import_test_node` to import Home Assistant or Python Matter Server diagnostic JSON dumps (`data.node`, `data.server.nodes`, or `data.nodes`) as synthetic **Test Nodes** starting at `TEST_NODE_START = 0xffff_fffe_0000_0000` (and routing any `node_id >= 900_000` to `TestNodeCommandHandler`), supporting `get_nodes`, `get_node`, `read_attribute`, `write_attribute`, `device_command`, `interview_node`, `ping_node`, `get_node_ip_addresses`, and `remove_node` completely in memory.
26. As a user viewing Matter 1.6 cameras in Home Assistant or the dashboard, I want `camera_get_capabilities`, `camera_start_stream`, `camera_stop_stream`, `camera_provide_answer`, `camera_provide_ice_candidates`, `camera_snapshot`, `camera_release_stream`, and `send_webrtc_provider_command` to orchestrate **Camera Stream Sessions** over `CameraAVStreamManagement` (`0x0551`) and `WebRTCTransportProvider` (`0x0553`), validate SDP/codec/level/privacy constraints (`ServerErrorCode` `102..106`), queue early ICE candidates (`MAX_QUEUED_ICE_CANDIDATES = 64`, flushed in 1104-byte UDP batches), and route `webrtc_callback`, `camera_session_ended`, and `camera_stream_evicted` events to opted-in sessions.
27. As an operator accessing the **Matter Server** in a browser or monitoring it in production, I want `GET /` and `GET /index.html` to serve the static `@matter-server/dashboard` web bundle (injecting `<script>window.__MATTERJS_PRODUCTION_MODE__ = true;</script>` before `</head>` when `--production-mode` is set), `GET /health` to return `{"version": "<version>", "node_count": <real + test>}`, `get_loglevel` and `set_loglevel` to dynamically adjust console and 7-day rotating file log levels at runtime, `SIGUSR2` to dump point-in-time diagnostics without stopping the server, and `SIGINT`/`SIGTERM` to broadcast `server_shutdown` and flush all stores cleanly.
28. As a Rust developer building custom automation services or CLI tools, I want to depend on `rs-matter-ws-client` to connect to any Matter Server over `/ws` using `MatterWsClient`, receive strongly-typed `ServerInfoMessage` and `EventMessage` streams, and invoke typed `APICommands`.

## Implementation Decisions

### 1. Cargo Workspace Layout and Strict Downstream Layering

- The repository is organized as a 3-crate Cargo workspace (`resolver = "3"`, `edition = "2024"`, `rust-version = "1.92"`, `license = "MIT OR Apache-2.0"`) enforcing the same workspace-wide safety and Pit-of-Success lints as `matter-rs`:
  - `unsafe_code = "forbid"`
  - `clippy::unwrap_used = "deny"`
  - `clippy::expect_used = "deny"`
  - `clippy::let_underscore_must_use = "deny"`
  - `clippy::dbg_macro = "deny"`
  - `clippy::todo = "deny"`
- **Toolchain Lockstep (amended 2026-11-09)**: On 2026-11-09 these toolchain values replaced the original `resolver = "2"` and `edition = "2021"` so that `edition` and `rust-version` stay equal to those of the upstream workspace that owns the `rs-matter-controller` path dependency; see the amendment at the end of `docs/adr/0001-three-crate-workspace-cli-lifecycle-and-multi-listener-http-server.md`.
- **Crate Responsibilities**:
  1. **`rs-matter-ws-client`**:
     - Pure wire-protocol model and client crate with zero dependency on `rs-matter` or `rs-matter-controller`.
     - Defines `ServerInfoMessage`, `CommandMessage`, `SuccessResultMessage`, `ErrorResultMessage`, `ServerErrorCode` (`0..=11` and `100..=106`), `CommissionFailureReason`, all 16 `EventMessage` variants, `MatterNodeData`, `AttributePath`, `AttributesData`, request/response types for all 44 `APICommands`, and `/ble` **BLE Proxy** v1 JSON messages and 3-byte binary frame codecs (`0x01` WriteData, `0x02` Notification, `0x03` ReadResponse).
     - Enforces inbound boundary validation via `#[serde(try_from = "Raw...")]` and `#[serde(deny_unknown_fields)]` where strict argument schemas apply, and implements BigInt-aware JSON serialization/deserialization so 64-bit and 128-bit integers exceeding `Number.MAX_SAFE_INTEGER` are emitted and parsed as unquoted JSON numbers.
     - Provides `MatterWsClient` (`tokio-tungstenite`) for connecting to `/ws`, capturing the initial `ServerInfoMessage`, correlating `CommandMessage` calls by `message_id`, and subscribing to `EventMessage` notifications.
  2. **`rs-matter-ws-controller`**:
     - Depends on `rs-matter-controller` (from `/home/gp/Projects/matter-rs/crates/rs-matter-controller`) and `rs-matter-ws-client`.
     - Consolidates the responsibilities of `@matter-server/ws-controller`, `@matter-server/ble-proxy`, and `@matter-server/custom-clusters` into cohesive modules:
       - `codec`: `ClusterCodecRegistry` and `custom_clusters` (18 vendor/draft clusters + WAGO `WindowCovering` extension).
       - `session`: `WebSocketControllerHandler`, `WebSocketSession`, adaptive backpressure queue, keepalive/watchdog timers, `node_updated` debouncer, and per-connection invoke deduplicator.
       - `config` & `legacy`: `ConfigStorage`, `ServerIdResolver`, `ChipConfigData`, `LegacyDataLoader`, `LegacyDataInjector`, and `LegacyDataWriter`.
       - `ble_proxy`: `BleProxyHandler`, `BleProxyConnection`, and `WebSocketBleProxy` implementing `rs_matter_controller::btp::{BleCentral, BleGattConnection}`.
       - `ota_upload`: `OtaUploadRegistry`.
       - `services`: `NodeProcessor`, `CustomClusterPoller`, `TimeSyncManager`, `ThreadDiagnosticsService`, `ThreadDetailsPoller`, `NetworkTopologyService`, `TestNodeCommandHandler`, and `CameraStreamSessionManager`.
  3. **`matter-rs-server`**:
     - Binary and daemon crate producing the `matter-server` executable (and `matter-rs-server` alias) plus a library entrypoint (`MatterServer`) for in-process integration testing.
     - Owns `CliOptions`, `RotatingFileLogger` + dynamic `tracing_subscriber::reload` log-level control, `WebServer` (`axum` + `hyper-util` + `tokio-tungstenite` over TCP and Unix domain sockets), `HealthHandler`, `OtaUploadHandler`, `StaticFileHandler`, startup directory loaders (`revocation_sets`, `certificates`, `ota`), and `SIGINT`/`SIGTERM`/`SIGUSR2` signal handling.

### 2. CLI Flag and Environment Variable Contract (`CliOptions`)

- Binary help name is `matter-server` (`"Matter Controller Server using WebSockets."`).
- Every boolean flag accepting an optional `[value]` parses bare presence as `true`, case-insensitive `"true" | "1" | "yes" | "on"` as `true`, and `"" | "false" | "0" | "no" | "off"` as `false`, rejecting any other value with `Invalid boolean value: "<value>". Use true/false, 1/0, yes/no, or on/off.`.
- **Supported Options (27 Active + 4 Deprecated)**:
  - `--vendorid <id>` (`VENDOR_ID`, default `0xfff1` / `65521`), `--fabricid <id>` (`FABRIC_ID`, default `1`), `--storage-path <path>` (`STORAGE_PATH`, default `~/.matter_server`).
  - `--port <port>` (`PORT`, default `5580`; `0` binds an OS-assigned port on the first TCP listener and reuses it across remaining TCP listeners), `--listen-address <address>` (`LISTEN_ADDRESS`, repeatable on CLI or comma-separated in env; expands interface names via `getifaddrs` with IPv6 `fe80:` `%<iface>` scope IDs, accepts Unix socket paths starting with `/`, and deduplicates preserving first-seen order), `--primary-interface <interface>` (`PRIMARY_INTERFACE`).
  - `--log-level <level>` (`LOG_LEVEL`, default `"info"`, accepting `"fatal" | "critical" | "error" | "warning" | "warn" | "notice" | "info" | "debug" | "verbose"`), `--log-file <path>` (`LOG_FILE`, must include a filename).
  - `--default-fabric-label <label>` (`DEFAULT_FABRIC_LABEL`, trimmed, truncated to 32 UTF-8 chars, persisted via `ConfigStorage::lock_fabric_label`, blocking WebSocket `set_default_fabric_label`).
  - `--enable-test-net-dcl [value]` (`ENABLE_TEST_NET_DCL`, default `false`), `--disable-dcl-seed [value]` (`DISABLE_DCL_SEED`, default `false`), `--dcl-offline [value]` (`DCL_OFFLINE`, default `false`; combining `--dcl-offline` and `--disable-dcl-seed` exits with `"error: --dcl-offline needs the DCL seed, so it cannot be combined with --disable-dcl-seed"`).
  - `--revocation-sets-dir <path>` (`REVOCATION_SETS_DIR`), `--certificates-dir <path>` (`CERTIFICATES_DIR`).
  - `--bluetooth-adapter [id]` (`BLUETOOTH_ADAPTER`; integer HCI ID or boolean; bare flag/`true` resolves to `Some(0)` on macOS/Windows and fails on Linux with `"--bluetooth-adapter needs the HCI ID of the adapter (e.g. 0 for hci0). Only Windows and macOS accept it without an ID"`), `--ble-proxy [value]` (`BLE_PROXY`, default `false`; if both `--ble-proxy` and `--bluetooth-adapter` are set, logs `"--ble-proxy and --bluetooth-adapter are mutually exclusive. Using --ble-proxy."` and uses `--ble-proxy`).
  - `--disable-ota [value]` (`DISABLE_OTA`, default `false`), `--ota-provider-dir <path>` (`OTA_PROVIDER_DIR`), `--ota-upload-max-in-flight <count>` (`OTA_UPLOAD_MAX_IN_FLIGHT`, default `5`), `--ota-upload-max-size-mb <size>` (`OTA_UPLOAD_MAX_SIZE_MB`, default `64`).
  - `--enable-time-sync [value]` (`ENABLE_TIME_SYNC`, default `false`), `--disable-dashboard [value]` (`DISABLE_DASHBOARD`, default `false`), `--production-mode [value]` (`PRODUCTION_MODE`, default `false`), `--disable-thread-diagnostics [value]` (`DISABLE_THREAD_DIAGNOSTICS`, default `false`), `--thread-rest-probe-port <port>` (`THREAD_REST_PROBE_PORT`, default `8081`), `--custom-cluster-poll-interval <seconds>` (`CUSTOM_CLUSTER_POLL_INTERVAL`, `60..=86400`, default `60`), `--disable-auto-subscription [value]` (`DISABLE_AUTO_SUBSCRIPTION`, default `false`).
  - Deprecated flags (`--log-level-sdk`, `--log-node-ids`, `--paa-root-cert-dir`, `--disable-server-interactions`) emit `Warning: <flag> is deprecated and no longer supported. This option will be ignored.` to stderr.

### 3. WebSocket Wire Envelopes, Backpressure, and Invoke Deduplication

- **Wire Envelopes (`rs-matter-ws-client`)**:
  - `ServerInfoMessage` advertises `schema_version = 14` and `min_supported_schema_version = 11` (with `fabric_id`, `compressed_fabric_id`, `fabric_index`, `sdk_version: "matter-server/<server_version> (rs-matter-controller/<controller_version>)"`, `wifi_credentials_set`, `wifi_ssid`, `thread_credentials_set`, `bluetooth_enabled`, `ble_proxy_enabled`, and `controller_node_id`).
  - `CommandMessage`: `{ message_id: String, command: String, args: Option<serde_json::Value> }`. Omitted or `null` `args` normalizes to `{}`; any non-object `args` returns `ErrorResultMessage` with `ServerErrorCode::InvalidArguments` (`8`).
  - `ErrorResultMessage`: `{ message_id: String, error_code: ServerErrorCode, details: Option<String>, status: Option<u8>, cluster_status: Option<u8>, reason: Option<CommissionFailureReason> }`. When an underlying `ControllerError::Protocol` carries a peer Matter status code, `status` and `cluster_status` are populated on the wire.
- **Adaptive Per-Session Backpressure (`WebSocketSession`)**:
  - Starts in `Direct` mode with a dynamic high-water mark (`high_water` floor `1 MiB`, ceiling `50 MiB`, ratcheted to `min(50 MiB, 2 * frame_bytes)` so a large `start_listening` payload does not self-trip backpressure). Transitions to `Queued` mode when buffered outbound bytes exceed `high_water`.
  - Outbox capacity is `max(1000, node_count * 20)` entries across three delivery policies:
    1. `send_reliable(frame)`: Sent immediately bypassing the outbox (`ServerInfoMessage`, command responses, `server_info_updated`, `subscription_ended`, `webrtc_callback`, `camera_session_ended`, `camera_stream_evicted`).
    2. `send_ordered(frame, droppable)`:
       - `droppable: false` (pinned: `node_added`, `node_removed`, `endpoint_added`, `endpoint_removed`): Never dropped; if pinned entries exceed capacity, the WebSocket is terminated so the client reconnects and resyncs via `start_listening`.
       - `droppable: true` (`node_event`, `subscription_report`): Evicted oldest-first when the outbox exceeds capacity.
    3. `send_coalescable(key, build_fn)`: Latest-wins per key (`"attr:<node_id>/<path>"`, `"node:<node_id>"`, `"thread:<ext_pan_id_hex>"`, `"network_topology"`), preserving first-seen map order and evaluating `build_fn()` lazily when drained.
  - Enforces a 5-minute flush watchdog while frames are in flight and a 30-second WebSocket control ping keepalive (terminating after 3 unanswered pings when not in `Queued` mode).
- **`node_updated` Coalescing & `endpoint_added` Ordering**:
  - Node structure and BasicInformation updates are debounced per node by `2 seconds` (up to a `10 second` maximum deferral while subscription reports stream in).
  - If `endpoint_added` fires for a node with a pending `node_updated`, `flush_node_updated_for(node_id)` flushes `node_updated` immediately before sending `endpoint_added` so the client's `MatterNodeData` already contains the new endpoint.
- **Per-Connection Concurrent Invoke Deduplication**:
  - Unicast `device_command` calls on the same `WebSocketSession` construct `dedup_key = "{node_id}:{endpoint_id}:{cluster_id}:{command_name}:{timed_timeout_ms}:{interaction_timeout_ms}:{canonical_json_payload}"`. If an identical invoke is already in flight on that session, the duplicate call awaits and shares the in-flight result. Separate WebSocket sessions, groupcasts, and `batched_device_commands` are never coalesced across each other.

### 4. `ClusterCodecRegistry` and Custom Vendor Clusters

- **Attribute Path Syntax & Wildcards**:
  - Concrete **Attribute Paths** use `"<endpoint_id>/<cluster_id>/<attribute_id>"` in decimal (for example, `"0/40/1"`).
  - In `read_attribute`, `read`, `subscribe`, and `write_attribute`, `"*"` and numeric `65535` (`0xffff` for endpoint) / `4294967295` (`0xffffffff` for cluster/attribute/event) are normalized as wildcards.
  - `data_version_filters` validate 2-segment `"<endpoint_id>/<cluster_id>"` paths where neither segment is a wildcard.
- **Dual Serialization Modes (`ClusterCodecRegistry`)**:
  ```rust
  pub struct ClusterCodecRegistry {
      clusters_by_id: HashMap<u32, ClusterSchema>,
      clusters_by_name: HashMap<String, u32>,
  }

  impl ClusterCodecRegistry {
      pub fn decode_attribute_tag_based(
          &self,
          cluster_id: u32,
          attr_id: u32,
          tlv: &TlvValue,
      ) -> serde_json::Value;

      pub fn encode_attribute_from_json(
          &self,
          cluster_id: u32,
          attr_id: u32,
          value: &serde_json::Value,
      ) -> Result<OwnedTlv, CodecError>;

      pub fn encode_command_request(
          &self,
          cluster_id: u32,
          command_name: &str,
          payload: &serde_json::Value,
      ) -> Result<(u32, Option<OwnedTlv>, bool), CodecError>;

      pub fn decode_command_or_event_name_based(
          &self,
          cluster_id: u32,
          item_id: u32,
          tlv: &TlvValue,
      ) -> serde_json::Value;
  }
  ```
  - **Tag-based mode** (`MatterNodeData.attributes`, `read_attribute`, `read`, `subscribe` / `subscription_report`, `attribute_updated`): TLV structs serialize as JSON objects keyed by decimal context tag string (`"0"`, `"1"`, ...).
  - **Name-based mode** (`device_command` responses, `batched_device_commands` responses, `send_webrtc_provider_command` responses, `node_event.data`): TLV structs serialize as JSON objects keyed by `matter_name_to_wire_field(raw_name, cluster_name)` (acronym-preserving camelCase with `FIELD_NAME_OVERRIDES`; when `wire_name != property_name`, both keys are emitted on outgoing JSON objects). Incoming command payloads match field names case- and separator-insensitively (`canonical_key`).
  - **Scalar & Special Type Rules**:
    - `epoch-s` and `epoch-us` add `MATTER_EPOCH_OFFSET_S` (`946_684_800`) and `MATTER_EPOCH_OFFSET_US` (`946_684_800_000_000`) when decoding to JSON, and subtract them when encoding from JSON to Matter TLV.
    - Bitmaps pack to unsigned `u32` integers on the wire and accept either packed `u32` integers or boolean-flag objects on input.
    - Octet strings encode to base64 on output and accept either base64 strings or `"hex:<hex>"` on input.
    - Unmodeled / unknown clusters or attributes convert octet strings to base64, map lists recursively, and preserve TLV structs as tag-keyed JSON objects.
- **Built-In Standard & Custom Cluster Catalog**:
  - Registers all Matter 1.6 standard clusters (including the 31 typed clusters in `rs-matter-controller` plus `CameraAVStreamManagement` `0x0551`, `WebRTCTransportProvider` `0x0553`, `WebRTCTransportRequestor` `0x0554`, `Chime` `0x0556`, `ElectricalPowerMeasurement` `0x0090`, `ElectricalEnergyMeasurement` `0x0091`, etc.) and all 18 custom clusters plus 1 cluster extension from `@matter-server/custom-clusters`:
    - **Aqara (`0x115f`)**: `AqaraAmbientSensingConfigurationCluster` (`0x115ffc0a`), `AqaraRadarSensingUnionCluster` (`0x115ffc0b`), `AqaraOccupantLocationCluster` (`0x115ffc0c`), `AqaraLedStripCluster` (`0x115ffc0f`).
    - **Draft Electrical Measurement (`0x0000`)**: `DraftElectricalMeasurementCluster` (`0x00000b04`).
    - **Eve Systems (`0x130a`)**: `EveCluster` (`0x130afc01`).
    - **Heiman (`0x120b`)**: `HeimanCluster` (`0x120bfc01`).
    - **IKEA (`0x117c`)**: `IkeaValveCalibrationCluster` (`0x117cfc01`).
    - **Inovelli (`0x122f`)**: `InovelliCluster` (`0x122ffc31`).
    - **Neo (`0x125d`)**: `NeoCluster` (`0x125dfc11`).
    - **TCL (`0x1334`)**: `TclDehumidifierCluster` (`0x1334fc03`).
    - **ThirdReality (`0x130d`)**: `ThirdRealityMeteringCluster` (`0x130dfc02`).
    - **CHIP UnitTesting (`0xfff1`)**: `UnitTestingCluster` (`0xfff1fc05`).
    - **WAGO (`0x1534`)**: `WagoCluster` (`0x1534fc00`) and WAGO `WindowCovering` (`0x0102`) extension attributes `0x15340001..=0x15340005`.
    - **Yeelight (`0x1312`)**: `YeelightBasicCluster` (`0x1312fc00`), `YeelightBasicConfigCluster` (`0x1312fc01`), `YeelightCubeControlCluster` (`0x1312fc02`), `YeelightEnhancedColorEffectConfigV2Cluster` (`0x1312fc05`), `YeelightOverTheAirCluster` (`0x1312fc11`).

### 5. Storage Layout, `ConfigStorage`, and Legacy Data Store Migration

- **Storage Layout under `--storage-path`**:
  - `ServerIdResolver` resolves the server storage identifier: `"server-<hex(fabric_id)>-<hex(vendor_id)>"` (for example `"server-1-fff1"`), automatically migrating a legacy single-fabric `<storage_path>/server` directory if its fabric matches `(fabric_id, vendor_id)`.
  - `rs-matter-controller`'s `RedbControllerStore` (default, `<storage_path>/<server_id>/controller.redb`) or `DirControllerStore` stores Fabric metadata, sealed keys (`AeadSecretSeal`), Commissioned Nodes, Endpoint Trees, `DataVersion` filters, cached attributes, DCL trust anchors, and OTA image metadata, paired with `FsOtaBlobStore` at `<storage_path>/<server_id>/ota-blobs/`.
  - `ConfigStorage` persists server-level settings (`fabric_label` default `"HomeAssistant"`, `fabric_label_locked`, `next_node_id`, `wifi_ssid`, sealed `wifi_credentials`, sealed `thread_dataset`, `additional_wifi_credentials`, `additional_thread_credentials`, and `peer_settings_repaired_for`).
- **First-Start Legacy Data Store Migration (`LegacyDataLoader` & `LegacyDataInjector`)**:
  - When `ControllerStore::load_fabric_metadata()` is `None` and `<storage_path>/chip.json` exists:
    1. Parses `chip.json` (`sdk-config` base64 entries): decodes `g/fidx`, `g/lkgt`, `g/sri`, `f/<hex_idx>/n` (NOC), `f/<hex_idx>/i` (optional ICAC), `f/<hex_idx>/r` (RCAC), `f/<hex_idx>/m` (`TlvFabricMetadata`), `f/<hex_idx>/k/0` (verifying group key set `0` and using `CHIP_DEFAULT_IPK = b"temporary ipk 01"`), and `ExampleOpCredsCAKey<N>` / `ExampleCARootCert<N>` / `ExampleOpCredsICAKey<N>` / `ExampleCAIntermediateCert<N>` (detecting ASN.1 DER `0x30` vs Matter TLV `0x15` certificates and SEC1 DER `0x30` vs 97-byte raw `0x04 || pubkey(65) || privkey(32)` keypairs).
    2. Selects the first fabric in `chip.json` matching `(vendor_id, fabric_id)`, generates a fresh P-256 operational keypair for the Controller, signs a replacement Controller NOC for the existing `controller_node_id` (typically `112233`) and `fabric_id` using the migrated RCAC/ICAC chain, seals the CA/ICAC/NOC/IPK keys via `SecretSeal`, and writes `FabricMetadataRecord` to `ControllerStore`.
    3. Computes the 64-bit `compressed_fabric_id` and loads `<storage_path>/<compressed_fabric_id>.json` (falling back to `.json.backup`). Extracts `most_common_fabric_label` from nodes' `0/62/1` (`OperationalCredentials.Fabrics`) and `0/62/5` (`CurrentFabricIndex`), advances `next_node_id` to `max(next_node_id, last_node_id + 10)`, and imports each node's `CommissionedNodeRecord`, `EndpointDescriptorRecord`s (from Descriptor cluster `29`), and `CachedAttributeRecord`s (converted from tag-based JSON to `OwnedTlv` via `ClusterCodecRegistry`).
  - Also supports importing `<storage_path>/<server_id>.json` / `matterjs-server` storage directories when upgrading directly from `matterjs-server`.
  - When legacy Python files were migrated, `LegacyDataWriter` subscribes to node additions and decommissions, debouncing updates by `30 seconds` (and flushing on shutdown) into `<compressed_fabric_id>.json` with `.backup` rotation.

### 6. `/ble` WebSocket BLE Proxy Protocol and `WebSocketBleProxy`

- When `--ble-proxy` is active, `BleProxyHandler` registers `GET /ble` and wires `WebSocketBleProxy` (`impl BleCentral`) into `MatterControllerBuilder::with_ble_central`.
- **Connection & Handshake Lifecycle (`BleProxyConnection`)**:
  - Enforces a 10-second `HANDSHAKE_TIMEOUT` (closing with WebSocket code `4001` `"Handshake timeout"` on expiry).
  - Requires the first JSON message to be `{"type": "hello", "version": 1}` (closing with `4002` `"Expected hello message"` if another message type arrives, or sending `{"type": "hello_response", "version": 1, "error": "unsupported_version", ...}` and closing with `4003` `"Unsupported protocol version"` if `version != 1`).
  - Replies `{"type": "hello_response", "version": 1}`, starts a 15-second ping timer with a 45-second liveness timeout, and joins any active scan.
- **Multi-Client Hub, Peripheral Ownership, and BTP Channel Flow**:
  - `BleProxyHandler` broadcasts `start_scan { service_uuids: ["fff6"], allow_duplicates: false }` and `stop_scan` across all connected proxy clients. If no proxy client is connected when a scan starts, `WebSocketBleProxy::scan` waits up to `30 seconds` for a client to complete its handshake.
  - Peripherals reported via `device_discovered` (filtered to `connectable == true` and valid 8-byte `0xFFF6` service data) are tracked in `owners: HashMap<BtAddr, PeripheralOwner>` (`OWNER_MAX_AGE = 15 minutes`). First reporter becomes `owner`; additional reporters join `seers`. If `owner` disconnects, ownership automatically fails over to a connected seer.
  - `WebSocketBleProxy::connect(bt_addr)` routes `connect`, `discover_services`, `discover_characteristics`, optional C3 `read_characteristic`, and `disconnect` to `get_owner(bt_addr)` (60-second command timeout, rolling 16-bit `id`).
  - For BTP session establishment, `BleGattConnection` supports both `rs-matter-controller`'s standard `subscribe_c2` + `write_c1` flow and the `/ble` protocol's atomic `write_and_subscribe` optimization, exchanging subsequent BTP segments via 3-byte binary WebSocket frames (`[opcode: u8, connection_handle: u16 BE, payload..]` with `0x01` C1 WriteData, `0x02` C2 Notification, and `0x03` C3 ReadResponse).

### 7. Two-Step HTTP OTA Upload Tickets (`OtaUploadRegistry` & `OtaUploadHandler`)

- Registered when `--disable-ota` is `false`:
  1. **WebSocket Reservation (`initiate_ota_upload`, plus alias `reserve_ota_upload`)**:
     - Sweeps expired tickets, verifies active reservations `< max_in_flight` (default `5`), ensures `<ota_provider_dir_or_storage_path>/ota-uploads` exists with mode `0o700` (verified via `symlink_metadata` to be a real directory owned by the current UID), and mints a 32-char lowercase hex `upload_id` with `expires_in = 60` seconds and `max_size = max_size_mb * 1024 * 1024` (default `64 MiB`), bound to the caller's normalized peer IP (`127.0.0.1`, `::1`, `::ffff:127.0.0.1`, and Unix sockets map to `"loopback"`).
  2. **HTTP Upload (`POST /ota-upload/:ticket_id`)**:
     - Non-`POST` methods return `405 Method Not Allowed` (`Allow: POST`); requests during shutdown return `503 Service Unavailable`; missing or non-32-hex `ticket_id` returns `404 Not Found`.
     - Atomically claims the single-use ticket (`consumed = true`), returning `400 Bad Request` with `{"error_code": 101, "message": "..."}` (`ServerErrorCode::OtaUploadError`) if unknown, expired, already consumed, or from a different peer IP.
     - Enforces `max_size_bytes` on both `Content-Length` and the streamed body (`413 Payload Too Large` on overflow), writes to `<temp_dir>/<upload_id>.ota` (`O_CREAT | O_EXCL`), validates and imports the image via `controller.ota_manager().import_local_image_bytes(...)` (verifying the `OtaImageHeader` and payload digest), removes the staged file, and returns `200 OK` with `MatterSoftwareVersion` (`update_source: "local"`).
  3. **Startup Orphan Cleanup**: Deletes any leftover `/^[0-9a-f]{32}\.ota$/` staging files in `ota-uploads/` before starting the HTTP listener.

### 8. Background Schedulers, Thread Diagnostics, Test Nodes, and Camera Stream Sessions

- **`NodeProcessor` & `CustomClusterPoller`**:
  - `NodeProcessor` classifies Long Idle Time (**ICD**) nodes (`"0/70/8" == 1`, `"0/70/65532"` bit 2 set, and `"0/40/21" >= 0x01040000`). Non-LIT nodes are processed serially with a `2-second` inter-node delay; LIT nodes run in a non-stacking background concurrent batch (`QueuedIcdCommand` / active check-in window).
  - `CustomClusterPoller` polls Eve (`0x130a`) nodes that expose `0x130afc01` (`319486977`) and lack `0x0090` (`ElectricalPowerMeasurement`), reading `watt`, `wattAccumulated`, `voltage`, and `current` every `--custom-cluster-poll-interval` seconds.
- **`TimeSyncManager`**:
  - Enabled by `--enable-time-sync` (and invoked on-demand before retrying a `stuns:`/`turns:` WebRTC offer that failed with `INVALID_IN_STATE`).
  - Pushes `TimeSynchronization::setUtcTime`, `setTimeZone` (scanning host IANA time zone transitions 400 days back and 550 days forward), and `setDstOffset` on startup (`3m + 10s * node_count`), every 24h (or 1m after a DST change), on reconnect (24h cooldown, 1m guard), and on `timeFailure` event (`0/56/3`, 1m cooldown).
- **`ThreadDiagnosticsService`, `ThreadDetailsPoller`, and `NetworkTopologyService`**:
  - Combines `_meshcop._udp` and `_trel._udp` mDNS records in `BorderRouterRegistry` (up to 256 entries, keyed by 16-char uppercase hex `xa`, deriving `xa` from the `_trel._udp` instance name when TXT `xa` is absent).
  - Probes dialable Border Router addresses on `--thread-rest-probe-port` (default `8081`, 3s timeout) for `GET /node` and `/api/diagnostics` or `/diagnostics`, bootstrapping active Thread credentials via `GET /node/dataset/active` when no local dataset is registered for that `extPanId`.
  - Ranks Border Routers by `_meshcop` state bitmap (`BBR Active` + `BBR Is Primary`) and runs MeshCoP CoAP/DTLS or OTBR REST diagnostics collection (`20s` window, `5s` first-batch resolution, `5s` trailing debounce, `1h` cache TTL), serializing batches via `serializeBatch` with `partialReason` and `expiresInMs`.
  - `NetworkTopologyService` merges `rs-matter-controller`'s `FabricTopologySnapshot` with `BorderRouterRegistry` and **Test Nodes**, debouncing graph rebuilds by `2s` (and checking every `60s`), and emitting `network_topology_updated` only when the canonical topology hash changes.
- **`TestNodeCommandHandler` (`import_test_node`)**:
  - Parses Home Assistant / Python Matter Server diagnostic JSON dumps (`data.node`, `data.server.nodes`, or `data.nodes`), assigns sequential Node IDs starting at `TEST_NODE_START = 0xffff_fffe_0000_0000` (and routes any `node_id >= 900_000` to `TestNodeCommandHandler`), and serves `get_nodes`, `get_node`, `interview_node`, `read_attribute`, `write_attribute`, `device_command`, `batched_device_commands`, `read`, `ping_node`, `get_node_ip_addresses`, `get_matter_fabrics`, and `remove_node` in memory while emitting standard `node_added`, `node_updated`, `attribute_updated`, and `node_removed` events.
- **`CameraStreamSessionManager` (`camera_*` & `send_webrtc_provider_command`)**:
  - Orchestrates Matter 1.6 Camera AV Stream Management (`0x0551`) and WebRTC Transport Provider (`0x0553`) over `CommissionedNode::read_attr_raw` and `invoke_raw`:
    - `camera_get_capabilities`: reads `0x0551` features, privacy modes, video/audio/snapshot capabilities, resource limits, allocated streams, and `0x0553` `CurrentSessions` (returning `ServerErrorCode::CameraNotSupported` `105` with `missing_clusters` when `0x0551` is absent).
    - `camera_start_stream`: validates `stream_usage` (`"LiveView" | "Recording" | "Analysis"`), checks privacy attributes (`ServerErrorCode::CameraPrivacyMode` `106`), parses SDP `a=fmtp` codec/level bounds (`ServerErrorCode::CameraStreamIncompatible` `102`), allocates/reuses/evicts video and audio streams across the 5-rung resolution ladder (`ServerErrorCode::CameraResourceExhausted` `103` or `camera_stream_evicted` event), invokes `SolicitOffer` or `ProvideOffer`, holds early `webrtc_callback` and `camera_session_ended` events via `StartingSessionSignalling` until the `camera_start_stream` response is sent, and queues up to 64 early ICE candidates (`client_session_key`, flushed in 1104-byte batches).
    - `camera_stop_stream`, `camera_provide_answer`, `camera_provide_ice_candidates`, `camera_snapshot` (`CaptureSnapshot`), and `camera_release_stream` (mapping `INVALID_IN_STATE` to `ServerErrorCode::CameraStreamInUse` `104`).

### 9. Static Dashboard Packaging, Dynamic Logging, and Graceful Shutdown

- **`StaticFileHandler`**:
  - Embeds the pre-built `@matter-server/dashboard` static web assets at compile time (with an optional runtime override path for development) and serves them on all non-reserved HTTP paths when `--disable-dashboard` is `false`.
  - Enforces `reserved_prefixes` (`["/ws", "/health"]`, plus `"/ota-upload"` when `!disable_ota`, plus `"/ble"` when `ble_proxy`) so disabled feature paths fall through to a clean `404 Not Found` and unclaimed WebSocket `Upgrade` requests immediately receive `HTTP/1.1 404 Not Found\r\nConnection: close\r\n\r\n`.
  - When `--production-mode` is `true`, injects `<script>window.__MATTERJS_PRODUCTION_MODE__ = true;</script>\n` immediately before `</head>` in cached `index.html`.
- **Dynamic Log-Level Reload and `RotatingFileLogger`**:
  - `get_loglevel` and `set_loglevel` (plus aliases `get_log_level` and `set_log_level`) update `console_loglevel` and `file_loglevel` via `tracing_subscriber::reload::Handle` at runtime.
  - When `--log-file <path>` is configured, `RotatingFileLogger` rotates `<path>` through `.1`..`.7` backups at startup and every 24 hours (`LOG_BACKUP_COUNT = 7`), buffering writes in memory during the atomic `.new` flush-and-rename window.
- **Deterministic Startup, Shutdown, and `SIGUSR2`**:
  - `MatterServer::start` executes: (1) CLI & logging init, (2) Legacy Data Store load, (3) `ConfigStorage` open & fabric label lock, (4) `BleProxyHandler` / `WebSocketBleProxy` creation, (5) `MatterController` build & start, (6) awaited `--revocation-sets-dir` load, (7) background `--certificates-dir` import, (8) OTA orphan cleanup & `--ota-provider-dir` load, (9) `LegacyDataWriter` attach, (10) `WebServer` bind & start (with a 30-second hard exit timer if startup fails).
  - `MatterServer::stop` (`SIGINT` / `SIGTERM`) synchronously sets `shutting_down = true` (refusing new `/ws` upgrades with `1001` and `/ota-upload` with `503`), awaits any in-flight `start()`, broadcasts `EventMessage { event: "server_shutdown", data: {} }`, closes all `/ws` and `/ble` WebSockets and TCP/Unix listeners (unlinking bound Unix socket files), shuts down `MatterController` and background services, flushes `LegacyDataWriter`, `ConfigStorage`, `ControllerStore`, and `RotatingFileLogger`.
  - On Unix, `SIGUSR2` logs a point-in-time diagnostic dump (`controller.diagnostic_snapshot()`, active **WebSocket Sessions** and backpressure counters, and **BLE Proxy** peripheral ownership state).

## Testing Decisions

### What Makes a Good Test

- Tests must verify observable external behavior at the wire and public API boundaries (JSON WebSocket frames on `/ws` and `/ble`, HTTP status codes and payloads on `/health`, `/ota-upload/:ticket_id`, and `/`, and persisted `ControllerStore` / `LegacyDataWriter` files on disk) rather than asserting on private internal channels or helper state.
- Every protocol interaction with Matter nodes must run against real `rs-matter` and `rs-matter-controller` TLV codecs, PASE/CASE handshakes, and cluster responders over `VirtualFabricNetwork` in-process, with zero physical hardware, root privileges, or external network access required.

### Primary Testing Seam

- **Single Highest Testing Seam (`MatterServer` Daemon Entrypoint + `MatterWsClient` + `VirtualFabricNetwork` In-Process Harness)**:
  - The primary test seam spawns an in-process `MatterServer` bound to an ephemeral TCP port (`--port 0`) or temporary Unix domain socket (`--listen-address <temp_dir>/matter.sock`), wired to `rs-matter-controller`'s `VirtualFabricNetwork` (`VirtualCommissionableDevice`, `VirtualBorderRouter`), `MemoryControllerStore` / `RedbControllerStore`, and `FsOtaBlobStore`, and drives it externally via `rs-matter-ws-client::MatterWsClient`, standard HTTP client requests, and a simulated `/ble` WebSocket **BLE Proxy** client.
  - This single seam exercises the entire 3-crate workspace end to end: CLI parsing, **Legacy Data Store** migration, `/ws` greeting and all 44 `APICommands`, **Cluster Codec Registry** TLV-to-JSON and JSON-to-TLV conversion, `/ble` remote BTP commissioning, `/ota-upload/:ticket_id` streaming and BDX updates, **Custom Cluster Poller**, `TimeSyncManager`, Thread diagnostics and topology correlation, **Test Node** injection, **Camera Stream Session** signalling, static dashboard serving, and graceful shutdown.

### Modules to Be Tested

- **`rs-matter-ws-client` Wire Models & Client**:
  - Round-trip serialization and deserialization of `ServerInfoMessage`, `CommandMessage` (`null`/omitted `args` normalization and non-object rejection), `SuccessResultMessage`, `ErrorResultMessage` (`ServerErrorCode` `0..=11` and `100..=106`, `status`, `cluster_status`, `CommissionFailureReason`), all 16 `EventMessage` variants, `MatterNodeData`, BigInt (>53-bit and 128-bit) unquoted JSON numbers, and `/ble` v1 JSON + 3-byte binary frames.
  - `MatterWsClient` connection, `ServerInfoMessage` receipt, concurrent `message_id` command correlation, and event stream delivery.
- **`ClusterCodecRegistry` & Custom Vendor Clusters**:
  - Tag-based (`AttributesData`, `attribute_updated`) vs name-based (`device_command`, `batched_device_commands`, `node_event`) struct conversion, `FIELD_NAME_OVERRIDES` dual-key emission, `epoch-s` and `epoch-us` offset conversion (`946684800`), bitmap packing/unpacking, base64 and `"hex:..."` byte encodings, wildcard **Attribute Path** expansion, and all 18 custom vendor/draft clusters plus WAGO `WindowCovering` extensions.
- **CLI, Multi-Listener HTTP/WebSocket Server, Logging, and Static Dashboard**:
  - All 27 CLI flags and environment variables, boolean parser rules, `--dcl-offline` + `--disable-dcl-seed` conflict error, `--ble-proxy` vs `--bluetooth-adapter` precedence, interface IP and IPv6 link-local `%<iface>` expansion, stale vs active Unix socket handling, `GET /health` (`200` vs `405`), unclaimed WebSocket upgrade `404` fallback, `StaticFileHandler` (`--production-mode` script injection and `reserved_prefixes`), `get_loglevel`/`set_loglevel` dynamic reload, `RotatingFileLogger` `.1`..`.7` rotation, and `SIGINT`/`SIGTERM` `server_shutdown` broadcast.
- **Legacy Data Store Migration & Startup Ingestion**:
  - First-start migration from Python Matter Server `chip.json` (both ASN.1 DER and Matter TLV certs, both SEC1 DER and 97-byte raw P-256 keys, `"temporary ipk 01"` default IPK, ephemeral Controller NOC rotation) + `<compressed_fabric_id>.json` (and `.backup` fallback), `most_common_fabric_label` extraction, `next_node_id` advancement, `LegacyDataWriter` 30s debounced node add/remove sync and shutdown flush, `--revocation-sets-dir`, `--certificates-dir` (`.prod.paa.*` upgrade and file deletion), and `--ota-provider-dir` startup import.
- **WebSocket Session Engine, Backpressure, Subscriptions, and Test Nodes**:
  - All 44 `APICommands` end to end against `VirtualCommissionableDevice` and `TestNodeCommandHandler` (`import_test_node` with `TEST_NODE_START = 0xffff_fffe_0000_0000`), adaptive backpressure (`Direct` -> `Queued` transition, pinned vs droppable `send_ordered`, latest-wins `send_coalescable`), `node_updated` debounce and `endpoint_added` flush ordering, per-connection concurrent `device_command` deduplication, and `--disable-auto-subscription` raw `read`/`subscribe`/`unsubscribe` lifecycle.
- **`WebSocketBleProxy`, `OtaUploadRegistry`, Background Services, and Camera Sessions**:
  - `/ble` v1 handshake timeouts (`4001`, `4002`, `4003`), 15s ping / 45s liveness drop, multi-proxy broadcast scan, peripheral ownership and connected-seer failover on disconnect, atomic `write_and_subscribe` BTP handshake, and 3-byte binary frame (`0x01..0x03`) commissioning of a BLE-only `VirtualCommissionableDevice`.
  - `initiate_ota_upload` ticket reservation, peer IP binding (`loopback` normalization), TTL expiry, in-flight cap, `POST /ota-upload/:ticket_id` streaming (`400`, `404`, `405`, `413`, `503`, `200`), dual-checksum validation into `OtaBlobStore`, and startup orphan cleanup.
  - `CustomClusterPoller` (Eve `0x130afc01` polling when `0x0090` is absent, serial 2s pacing, deferred LIT **ICD** batching), `TimeSyncManager` (`setUtcTime`, `setTimeZone`, `setDstOffset`), `ThreadDiagnosticsService` (`_meshcop._udp` + `_trel._udp` + mock OTBR REST server on port 8081 + `serializeBatch`), `NetworkTopologyService`, and `CameraStreamSessionManager` (`camera_get_capabilities`, `camera_start_stream`, `camera_stop_stream`, `camera_provide_answer`, `camera_provide_ice_candidates`, `camera_snapshot`, `camera_release_stream`, `send_webrtc_provider_command`, and error codes `102..106`).

### Prior Art for the Tests

- `/home/gp/Projects/matter-rs/crates/rs-matter-controller` integration suites using `VirtualFabricNetwork`, `VirtualCommissionableDevice`, `VirtualBorderRouter`, `MemoryControllerStore`, and `RedbControllerStore`.
- `matter-js/matterjs-server` test suites across `packages/ws-client/test`, `packages/ws-controller/test`, `packages/ble-proxy/test`, `packages/custom-clusters/test`, and `packages/matter-server/test` (including `test/converter/fixtures/chip.json` and legacy server JSON fixtures).

## Out of Scope

- **Rewriting the `@matter-server/dashboard` Frontend in Rust/WASM**: `matter-rs-server` embeds and serves the standard static web dashboard bundle over HTTP and drives it via `/ws`.
- **Modifying `project-chip/rs-matter` or `rs-matter-controller`**: All **Matter Server** functionality layers strictly on top of `rs-matter-controller`'s existing public traits, handles, and broadcast channels without upstream forks or breaking changes.
- **Media Plane WebRTC Transcoding or TURN Server Hosting**: Consistent with `matterjs-server` and the Matter 1.6 Camera AV Stream Management specification, the **Matter Server** orchestrates WebRTC SDP/ICE signalling and stream allocation between the WebSocket client and the camera **Commissioned Node** without transcoding RTP media packets in the daemon.

## Further Notes

- **Domain Glossary**: All crate, module, struct, and method names must adhere to the vocabulary in `GLOSSARY.md` (**Matter Server**, **WebSocket Session**, **Server Info**, **Command Message**, **Event Notification**, **Attribute Path**, **Cluster Codec Registry**, **BLE Proxy**, **OTA Upload Ticket**, **Legacy Data Store**, **Custom Cluster Poller**, **Test Node**, **Camera Stream Session**) and the 18 inherited terms from `/home/gp/Projects/matter-rs/GLOSSARY.md`.
- **Prose & Typography**: Never use em dashes (U+2014) or en dashes (U+2013) in any markdown, specification, issue, comment, or source file.
- **Detailed Research & Design References**: Full primary-source surveys and integration mappings are recorded in `.scratch/matter-rs-server/map.md`, `.scratch/matter-rs-server/research/01..03.md`, and `.scratch/matter-rs-server/issues/01..08.md`.
