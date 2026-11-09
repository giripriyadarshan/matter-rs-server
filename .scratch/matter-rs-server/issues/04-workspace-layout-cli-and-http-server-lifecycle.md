# Define Workspace Layout, CLI Contract, and HTTP/WebSocket Server Lifecycle

Type: grilling
Status: closed
Blocked by: none

## Question

How should the `matter-rs-server` Cargo workspace, binary CLI contract, and HTTP/WebSocket server runtime be structured? Specifically:
1. How should crate boundaries be organized in `matter-rs-server` (for example, `rs-matter-ws-client` for wire models and Rust WebSocket client, `rs-matter-ws-controller` for the WebSocket session/command engine, Cluster Codec Registry, BLE Proxy, and background services, and `matter-rs-server` for the CLI binary and HTTP/WebSocket daemon) while depending on `rs-matter-controller` from `/home/gp/Projects/matter-rs`?
2. What is the exact CLI flag and environment variable contract matching `matterjs-server` (`--vendorid`, `--fabricid`, `--storage-path`, `--port`, `--listen-address` with IPv6 link-local interface expansion and Unix domain sockets, `--primary-interface`, `--default-fabric-label`, `--enable-test-net-dcl`, `--disable-dcl-seed`, `--dcl-offline`, `--revocation-sets-dir`, `--certificates-dir`, `--bluetooth-adapter`, `--ble-proxy`, `--disable-ota`, `--ota-provider-dir`, `--ota-upload-max-in-flight`, `--ota-upload-max-size-mb`, `--enable-time-sync`, `--disable-dashboard`, `--production-mode`, `--disable-thread-diagnostics`, `--thread-rest-probe-port`, `--custom-cluster-poll-interval`, `--disable-auto-subscription`)?
3. How should the Tokio HTTP/WebSocket listener (`axum` / `tokio-tungstenite`), `/health` endpoint, static dashboard asset handler, runtime log-level switching (`get_log_level` / `set_log_level`), and graceful `SIGINT`/`SIGTERM` shutdown sequence be architected?

## Resolution

### 1. Cargo Workspace Layout and Crate Boundaries

- **Workspace Root (`/home/gp/Projects/matter-rs-server/Cargo.toml`)**:
  - Uses `resolver = "2"`, `edition = "2021"`, `license = "MIT OR Apache-2.0"`, and enforces the same strict workspace lints as `/home/gp/Projects/matter-rs`:
    ```toml
    [workspace]
    members = [
        "crates/rs-matter-ws-client",
        "crates/rs-matter-ws-controller",
        "crates/matter-rs-server",
    ]
    resolver = "2"

    [workspace.package]
    version = "0.1.0"
    edition = "2021"
    license = "MIT OR Apache-2.0"

    [workspace.lints.rust]
    unsafe_code = "forbid"

    [workspace.lints.clippy]
    unwrap_used = "deny"
    expect_used = "deny"
    let_underscore_must_use = "deny"
    dbg_macro = "deny"
    todo = "deny"
    ```
  - **Three Deep Workspace Crates**:
    1. **`crates/rs-matter-ws-client` (Wire Models & Async Rust WebSocket Client, mirrors `@matter-server/ws-client`)**:
       - Zero dependency on `rs-matter` or `rs-matter-controller` so external Rust tools, CLIs, and test harnesses can depend on it lightweightly.
       - Defines all canonical wire types for `/ws`, `/ble`, and `/health`:
         - `ServerInfoMessage` (schema 14, `min_supported_schema_version = 11`), `CommandMessage`, `SuccessResultMessage`, `ErrorResultMessage`, `ServerErrorCode` (`0..=11` and OHF extensions `100..=106`), `CommissionFailureReason`, all 16 `EventMessage` variants, `MatterNodeData`, `AttributePath`, `AttributesData`, and typed request/response structs for all 44 `APICommands`.
         - `BleProxyProtocol` v1 JSON command/response/event envelopes (`hello`, `hello_response`, 12 GATT commands, 4 events, 18 `BleProxyErrorCode` variants) and the 3-byte binary frame codec (`0x01` C1 WriteData, `0x02` C2 Notification, `0x03` C3 ReadResponse).
         - Inbound boundary validation using `#[serde(try_from = "Raw...")]` and `#[serde(deny_unknown_fields)]` where strict schema validation applies, plus 64-bit / 128-bit integer safe JSON serialization.
         - `MatterWsClient`: async `tokio-tungstenite` client supporting `/ws` connection, initial `ServerInfoMessage` capture, `message_id`-correlated command invocation, and `EventMessage` broadcast subscriptions.
    2. **`crates/rs-matter-ws-controller` (Controller Server Engine, consolidates `@matter-server/ws-controller`, `@matter-server/ble-proxy`, and `@matter-server/custom-clusters`)**:
       - Depends on `rs-matter-controller = { path = "../../../matter-rs/crates/rs-matter-controller" }` and `rs-matter-ws-client = { path = "../rs-matter-ws-client" }`.
       - Consolidating custom clusters and the BLE proxy into cohesive submodules of `rs-matter-ws-controller` avoids artificial cross-crate trait glue because `WebSocketBleProxy` directly implements `rs_matter_controller::btp::BleCentral` and drives `ServerInfo.ble_proxy_connected`, while `ClusterCodecRegistry` and `CustomClusterPoller` share TLV-to-JSON conversion tables.
       - Module layout:
         - `codec`: `ClusterCodecRegistry` for bidirectional Matter 1.6 TLV (`OwnedTlv` / `TlvValue`) <-> Python/OHF JSON conversion (tag-based attribute serialization vs name-based command argument/response serialization) and `custom_clusters` (all 18 vendor/draft cluster schemas across Aqara, Eve, Heiman, IKEA, Inovelli, Neo, TCL, ThirdReality, Wago, Yeelight, draft electrical measurement, and unit testing).
         - `session`: `WebSocketControllerHandler` and `WebSocketSession` (per-connection state, `start_listening`, per-connection `subscribe`/`unsubscribe`, adaptive backpressure queue with `send_reliable`, `send_ordered` pinned/droppable, and `send_coalescable`, 30s ping / 3-miss keepalive, 5-minute flush watchdog, `node_updated` 2s debounce / 10s max deferral coalescing, `endpoint_added` ordering, and per-connection concurrent `device_command` invoke deduplication).
         - `config` & `legacy`: `ConfigStorage` (`fabric_label`, `fabric_label_locked`, `next_node_id`, default + named Wi-Fi/Thread credentials, `peer_settings_repaired_for`) and Legacy Data Store migration (`ChipConfigData`, `LegacyDataLoader`, `LegacyDataInjector`, `LegacyDataWriter`).
         - `ble_proxy`: `BleProxyHandler`, `BleProxyConnection`, and `WebSocketBleProxy` implementing `rs_matter_controller::btp::{BleCentral, BleGattConnection}` with 15-minute peripheral ownership and connected-seer failover.
         - `ota_upload`: `OtaUploadRegistry` (32-hex single-use tickets, 60s TTL, normalized peer IP binding, in-flight and byte-size caps, staging into `OtaBlobStore`).
         - `services`: `CustomClusterPoller`, `TimeSyncManager`, `ThreadDiagnosticsService` (`_meshcop._udp` + `_trel._udp` + OTBR REST port 8081 probing), `NetworkTopologyService`, `TestNodeCommandHandler` (`TEST_NODE_START = 0xffff_fffe_0000_0000` and legacy `>= 900_000`), and `CameraStreamSessionManager`.
    3. **`crates/matter-rs-server` (CLI Binary & HTTP/WebSocket Daemon, mirrors `packages/matter-server`)**:
       - Exposes binary target `matter-server` (for 1:1 drop-in compatibility with existing Docker images, systemd units, and Home Assistant add-on startup scripts) plus `matter-rs-server` binary alias, backed by `lib.rs` so end-to-end integration tests can spawn an in-process `MatterServer` instance on port `0` or a temporary Unix domain socket.
       - Owns `cli.rs` (`CliOptions`), `logging.rs` (console + rotating file logger with dynamic level reload handles), `server/` (`WebServer`, `HealthHandler`, `OtaUploadHandler`, `StaticFileHandler`), startup directory ingestion (`revocation_sets.rs`, `certificates.rs`, `ota.rs`), and process signal handling (`SIGINT`, `SIGTERM`, `SIGUSR2`).

---

### 2. Complete CLI Flag and Environment Variable Contract (`CliOptions`)

- **CLI Parser (`clap` with custom value parsers matching `packages/matter-server/src/cli.ts`)**:
  - Binary name in help output: `matter-server` (`"Matter Controller Server using WebSockets."`).
  - **Boolean Option Rule**: All boolean flags marked `[value]` below accept either a bare flag (`--ble-proxy` -> `true`) or an explicit value via CLI or environment variable parsed case-insensitively:
    - Truthy: `"true"`, `"1"`, `"yes"`, `"on"` -> `true`
    - Falsy: `""`, `"false"`, `"0"`, `"no"`, `"off"` -> `false`
    - Any other string fails CLI parsing with: `Invalid boolean value: "<value>". Use true/false, 1/0, yes/no, or on/off.`

| CLI Flag | Env Var | Rust Type | Default | Validation & Normalization Rules |
|---|---|---|---|---|
| `--vendorid <id>` | `VENDOR_ID` | `VendorId` (`u16`) | `0xfff1` (`65521`) | Base-10 integer (or `0x` hex) in `1..=0xffff`. |
| `--fabricid <id>` | `FABRIC_ID` | `FabricId` (`NonZeroU64`) | `1` | Base-10 integer in `1..=u64::MAX`. |
| `--storage-path <path>` | `STORAGE_PATH` | `PathBuf` | `~/.matter_server` | Expanded from user home directory when omitted. |
| `--port <port>` | `PORT` | `u16` | `5580` | `0..=65535`. `0` binds an OS-assigned port on the first TCP listener and reuses that port for all remaining TCP listeners. |
| `--listen-address <address>` | `LISTEN_ADDRESS` | `Option<Vec<ListenTarget>>` | `None` (all interfaces) | Repeatable on CLI; when omitted on CLI, splits `LISTEN_ADDRESS` on `","`, trimming and dropping empty entries. Expands network interface names and normalizes IPv6 link-local scopes (see below). |
| `--log-level <level>` | `LOG_LEVEL` | `ServerLogLevel` | `Info` (`"info"`) | Choices: `"fatal"`, `"critical"`, `"error"`, `"warning"`, `"warn"`, `"notice"`, `"info"`, `"debug"`, `"verbose"`. |
| `--log-file <path>` | `LOG_FILE` | `Option<PathBuf>` | `None` | Must include a filename (rejected if path ends with `/` or `\` or has an empty `file_name()`). |
| `--primary-interface <interface>` | `PRIMARY_INTERFACE` | `Option<String>` | `None` | Restricts mDNS socket binding to the named network interface. |
| `--default-fabric-label <label>` | `DEFAULT_FABRIC_LABEL` | `Option<String>` | `None` | Trimmed; if non-empty, truncated to 32 UTF-8 chars, persisted via `ConfigStorage::lock_fabric_label`, and blocks WebSocket `set_default_fabric_label` mutations. |
| `--enable-test-net-dcl [value]` | `ENABLE_TEST_NET_DCL` | `bool` | `false` | Enables TestNet DCL (`on.test-net.dcl.csa-iot.org`) in addition to MainNet DCL and unlocks `--ota-provider-dir`. |
| `--disable-dcl-seed [value]` | `DISABLE_DCL_SEED` | `bool` | `false` | Disables bundled offline DCL seed (PAA roots, CD signers, vendors). |
| `--dcl-offline [value]` | `DCL_OFFLINE` | `bool` | `false` | Never contacts network DCL for attestation certificates. **Conflict check**: if `dcl_offline && disable_dcl_seed`, exits with `"error: --dcl-offline needs the DCL seed, so it cannot be combined with --disable-dcl-seed"`. |
| `--revocation-sets-dir <path>` | `REVOCATION_SETS_DIR` | `Option<PathBuf>` | `None` | Directory of `*.json` revocation sets loaded before `WebServer` starts. |
| `--certificates-dir <path>` | `CERTIFICATES_DIR` | `Option<PathBuf>` | `None` | Directory of `*.paa.der` / `*.paa.pem` PAA root certs imported asynchronously at startup. |
| `--bluetooth-adapter [id]` | `BLUETOOTH_ADAPTER` | `Option<u16>` | `None` | Accepts unsigned integer HCI ID (`0` -> `hci0`) or boolean (`true`/`yes`/`on` vs `false`/`no`/`off`/empty). Bare flag or `true` resolves to `Some(0)` on `macos`/`windows`, and fails on Linux/other OS with `"--bluetooth-adapter needs the HCI ID of the adapter (e.g. 0 for hci0). Only Windows and macOS accept it without an ID"`. |
| `--ble-proxy [value]` | `BLE_PROXY` | `bool` | `false` | Enables `/ble` WebSocket BLE Proxy. If both `--ble-proxy` and `--bluetooth-adapter` are set, logs warning `"--ble-proxy and --bluetooth-adapter are mutually exclusive. Using --ble-proxy."` and uses `--ble-proxy`. |
| `--disable-ota [value]` | `DISABLE_OTA` | `bool` | `false` | Disables DCL/local OTA provider and omits `POST /ota-upload/:ticketId`. |
| `--ota-provider-dir <path>` | `OTA_PROVIDER_DIR` | `Option<PathBuf>` | `None` | Directory for local OTA provider files and parent of `ota-uploads/` staging dir. |
| `--ota-upload-max-in-flight <count>` | `OTA_UPLOAD_MAX_IN_FLIGHT` | `NonZeroUsize` | `5` | Positive integer `>= 1`. |
| `--ota-upload-max-size-mb <size>` | `OTA_UPLOAD_MAX_SIZE_MB` | `NonZeroU64` | `64` | Positive integer `>= 1` (multiplied by `1024 * 1024` for `max_size_bytes`). |
| `--enable-time-sync [value]` | `ENABLE_TIME_SYNC` | `bool` | `false` | Enables automatic `TimeSynchronization` cluster sync (`TimeSyncManager`). |
| `--disable-dashboard [value]` | `DISABLE_DASHBOARD` | `bool` | `false` | Disables static web dashboard serving (`StaticFileHandler`). |
| `--production-mode [value]` | `PRODUCTION_MODE` | `bool` | `false` | Injects `<script>window.__MATTERJS_PRODUCTION_MODE__ = true;</script>` into served `index.html`. |
| `--disable-thread-diagnostics [value]` | `DISABLE_THREAD_DIAGNOSTICS` | `bool` | `false` | Disables background Thread Border Router mDNS/REST/CoAP probing and periodic neighbor/route table refreshes. |
| `--thread-rest-probe-port <port>` | `THREAD_REST_PROBE_PORT` | `Option<NonZeroU16>` | `None` (`8081` default) | Validated TCP port in `1..=65535`. |
| `--custom-cluster-poll-interval <seconds>` | `CUSTOM_CLUSTER_POLL_INTERVAL` | `u64` | `60` | Validated integer in `60..=86400` seconds. |
| `--disable-auto-subscription [value]` | `DISABLE_AUTO_SUBSCRIPTION` | `bool` | `false` | Disables automatic node subscriptions, custom cluster polling, time sync, fabric label push, automatic OTA checks, and unsolicited Border Router discovery; enables raw `subscribe`/`unsubscribe` commands. |

- **Deprecated Compatibility Flags (Accepted, Ignored with Warning)**:
  - `--log-level-sdk <level>` (`none | error | progress | detail | automation`, hidden from `--help`)
  - `--log-node-ids <ids...>`
  - `--paa-root-cert-dir <path>`
  - `--disable-server-interactions`
  - When any deprecated flag is provided, `matter-server` writes `Warning: <flag> is deprecated and no longer supported. This option will be ignored.` to stderr and continues startup.

- **`--listen-address` Resolution (`ListenTarget`)**:
  1. **Unix Domain Socket (`ListenTarget::Unix(PathBuf)`)**: Any entry starting with `"/"`.
  2. **Network Interface Expansion**: Before parsing as an IP literal, `cli.rs` checks the host's network interface table (`getifaddrs`). If an entry matches an interface name:
     - Collects all IPv4 and IPv6 addresses assigned to that interface.
     - Normalizes any IPv6 link-local address (`fe80:...`) lacking a `%<iface>` zone suffix to `<addr>%<iface>` with `scope_id = if_nametoindex(iface)`.
     - If the interface has zero IP addresses, fails CLI parsing with `No valid IP address found for interface <name>`.
  3. **IP Literal (`ListenTarget::Tcp(IpAddr)` / `SocketAddrV6` with `scope_id`)**: Parses standard IPv4, IPv6, or scoped IPv6 (`fe80::1%eth0`).
  4. **Deduplication**: Preserves first-seen order while deduplicating expanded `ListenTarget` values so specifying both `eth0` and `eth0`'s IP address binds once instead of failing with `EADDRINUSE`.

---

### 3. Tokio HTTP/WebSocket Server, Dynamic Logging, and Graceful Shutdown Architecture

- **Multi-Listener HTTP & WebSocket Server (`WebServer`)**:
  - Built on `axum` + `hyper-util::server::conn::auto::Builder` + `tokio-tungstenite`:
    - When `listen_address` is `None`, binds a dual-stack `[::]:<port>` listener (falling back to `0.0.0.0:<port>` if IPv6 is disabled on the host) and logs the warning:
      `WebSocket server is listening on all network interfaces. Use --listen-address to restrict access. Ensure your environment (firewall, network) prevents unauthorized access.`
    - When `listen_address` is `Some(targets)`, binds one listener per `ListenTarget`:
      - For `ListenTarget::Unix(path)`: runs `remove_stale_socket(&path)` first (checks `symlink_metadata(&path)` for `FileType::is_socket()`, probes `tokio::net::UnixStream::connect(&path)`, and calls `tokio::fs::remove_file(&path)` **only** when `connect` fails with `io::ErrorKind::ConnectionRefused`; active sockets and non-socket files are left untouched so `UnixListener::bind` fails cleanly).
      - For `ListenTarget::Tcp(ip)`: binds `(ip, self.port)`. If `self.port == 0`, updates `self.port = listener.local_addr()?.port()` after the first TCP bind so all subsequent TCP listeners share the same OS-assigned port.
      - Logs `Webserver listening on unix socket <path>` or `Webserver listening on http://<host>:<port>` at `notice` (`INFO`) level.
  - **Route Dispatch and Unclaimed Upgrade Fallback**:
    - Any incoming HTTP request with `Upgrade: websocket` whose path (stripped of `?query`) is not `/ws` (or `/ble` when `--ble-proxy` is active) immediately receives `HTTP/1.1 404 Not Found\r\nConnection: close\r\n\r\n` and closes the socket.
    - **`GET /ws`**:
      - Checks `shutting_down: AtomicBool`. If `true`, accepts the upgrade and immediately sends WebSocket Close frame `1001` (`"server shutting down"`).
      - Otherwise upgrades to a `WebSocketSession`, registers the session in `WebSocketControllerHandler`, and sends `ServerInfoMessage` via `send_reliable`.
    - **`/health` (`HealthHandler`)**:
      - Exact path `/health`:
        - `GET` -> `200 OK` (`Content-Type: application/json`) with `{"version": "<server_version>", "node_count": <real_node_count + test_node_count>}` (or `500 Internal Server Error` `{"error": "Health check failed"}`).
        - Any other HTTP method -> `405 Method Not Allowed` with header `Allow: GET` and empty body.
    - **`/ota-upload` and `/ota-upload/:ticket_id` (`OtaUploadHandler`, registered when `!disable_ota`)**:
      - Non-`POST` methods drain/close request body and return `405 Method Not Allowed` with `Allow: POST`.
      - When `shutting_down` is `true`, returns `503 Service Unavailable` with `{"error": "Server is shutting down"}`.
      - Validates 32-char lowercase hex `ticket_id` (`404 Not Found` `{"error": "Upload id missing; request one via the initiate_ota_upload command"}` if missing or malformed).
      - Claims the reservation in `OtaUploadRegistry` (mapping `127.0.0.1`, `::1`, `::ffff:127.0.0.1`, and Unix domain socket peers to `"loopback"`), streams body to `<temp_dir>/<upload_id>.ota` (`O_CREAT | O_EXCL`) enforcing `max_size_bytes` (`413 Payload Too Large` on overflow), imports into `OtaBlobStore`, and returns `200 OK` with `MatterSoftwareVersion`.
    - **`GET /ble` (`BleProxyHandler`, registered when `ble_proxy == true`)**:
      - Upgrades to `BleProxyConnection`, runs the 10-second `hello` / `hello_response` v1 handshake (`4001` timeout, `4002` expected hello, `4003` unsupported version), and serves GATT commands, events, and 3-byte binary BTP frames.
    - **Static Dashboard (`StaticFileHandler`, registered when `!disable_dashboard`)**:
      - Skips any path matching or under `reserved_prefixes` (`["/ws", "/health"]`, plus `"/ota-upload"` when `!disable_ota`, plus `"/ble"` when `ble_proxy`).
      - Serves `GET /` and `GET /index.html` from a cached `Arc<str>` holding `index.html` (with `<script>window.__MATTERJS_PRODUCTION_MODE__ = true;</script>\n` inserted immediately before `</head>` when `--production-mode` is true).
      - Serves all other dashboard assets by path, returning `404 Not Found` for unknown paths (including `/ota-upload/*` when `--disable-ota` is set).

- **Dynamic Log-Level Switching (`get_loglevel` / `set_loglevel`) and Rotating File Logger**:
  - **Lossless Wire Level Representation**:
    - Defines `ServerLogLevel` (`Critical`, `Error`, `Warning`, `Notice`, `Info`, `Debug`) and `SettableLogLevel` (adding aliases `"fatal"` -> `Critical`, `"warn"` -> `Warning`, `"verbose"` -> `Debug`).
    - Maps to `tracing::LevelFilter`: `Critical | Error -> ERROR`, `Warning -> WARN`, `Notice | Info -> INFO`, `Debug -> DEBUG` (with an internal event filter check distinguishing `Critical` vs `Error` and `Notice` vs `Info` when formatting/filtering).
    - Holds `console_loglevel: ServerLogLevel` and `file_loglevel: Option<ServerLogLevel>` behind `Arc<RwLock<LogLevelState>>` paired with `tracing_subscriber::reload::Handle` so WebSocket `get_loglevel` and `set_loglevel` (plus aliases `get_log_level` and `set_log_level`) take effect immediately at runtime and return `{ "console_loglevel": "...", "file_loglevel": "..." | null }`.
  - **`RotatingFileLogger` (`--log-file <path>`)**:
    - Validates that `<path>` has a filename, creates parent directories (`create_dir_all`), removes any stale `<path>.new`, shifts `.6 -> .7`, `.5 -> .6`, ..., `.1 -> .2`, `<path> -> .1` on startup and every 24 hours (`LOG_ROTATION_INTERVAL = 24h`, `LOG_BACKUP_COUNT = 7`), buffers log lines in memory during the atomic `.new` flush-and-rename window, and flushes all pending data on `close()`.

- **Startup Sequence and Graceful `SIGINT` / `SIGTERM` / `SIGUSR2` Shutdown**:
  - **Deterministic Startup Sequence (`MatterServer::start`)**:
    1. Parse `CliOptions` and initialize console `tracing` subscriber (plus `RotatingFileLogger` if `--log-file` is set).
    2. Run `load_legacy_data(&storage_path, vendor_id, fabric_id)` (`chip.json`, `<compressed_fabric_id>.json`, `<server_id>.json`).
    3. Open `ConfigStorage`; if first legacy migration has a `most_common_fabric_label != "HomeAssistant"` and stored label is `"HomeAssistant"`, persist it; if `--default-fabric-label` is set, call `config.lock_fabric_label(label)`.
    4. If `--ble-proxy` is enabled, create `BleProxyHandler` and `WebSocketBleProxy` (`Arc<dyn BleCentral>`) before building `MatterController`.
    5. Build and start `MatterController` (injecting legacy CA/fabric/node data if migrating, and wiring `WebSocketBleProxy` or `BtleplugCentral` when `--bluetooth-adapter` is set).
    6. If `--revocation-sets-dir` is set, await `load_revocation_sets(&controller, dir)` before starting `WebServer`.
    7. If `--certificates-dir` is set, spawn background PAA certificate import (`import_certificates`).
    8. If `!disable_ota`, clean up orphan files in `<ota_provider_dir_or_storage_path>/ota-uploads` (`0o700`, `lstat` verified non-symlink owned by current UID) and trigger `initialize_ota` (`--ota-provider-dir` import).
    9. If legacy Python data was migrated, attach `LegacyDataWriter` (30s debounced writes on node add/remove).
    10. Bind and start `WebServer`.
    11. If `start()` returns an error while not already stopping, set `stopping = true`, log fatal error, arm a 30-second hard exit timer (`SHUTDOWN_AFTER_START_FAILURE_TIMEOUT = Duration::from_secs(30)`), run `shutdown()`, and exit with code `1`.
  - **Graceful Shutdown Sequence (`MatterServer::stop` on `SIGINT` / `SIGTERM`)**:
    1. Atomically swap `stopping: AtomicBool` (`false -> true`); return immediately if already stopping.
    2. Synchronously invoke `server.initiate_shutdown()` before any `.await` so `/ws` and `/ota-upload` immediately refuse new work.
    3. Await `start_completed` barrier so teardown never races in-flight `start()`.
    4. Execute `shutdown()` in strict order (catching and logging errors at each step without aborting subsequent cleanup steps):
       - `server.stop().await`: broadcasts `EventMessage { event: "server_shutdown", data: {} }` to all active `/ws` sessions, closes all `/ws` and `/ble` WebSockets, and closes all TCP/Unix listeners ( removing bound Unix socket files).
       - `controller.shutdown().await`: stops `CustomClusterPoller`, `TimeSyncManager`, `ThreadDiagnosticsService`, active camera sessions, node subscriptions, mDNS, and `ExchangeActor`.
       - `legacy_data_writer.flush().await`: flushes any pending debounced `chip.json` / `<compressed_fabric_id>.json` updates.
       - `config.close().await` and `controller_store.flush().await`.
       - `file_logger.close().await`: flushes and closes the log file descriptor.
  - **`SIGUSR2` Diagnostic Handler (`#[cfg(unix)]`)**:
    - Spawns a `tokio::signal::unix::signal(SignalKind::user_defined2())` listener that captures `controller.snapshot()`, active WebSocket Session counts/backpressure stats, and BLE Proxy status and writes a formatted diagnostic dump to the logger without stopping the daemon.

