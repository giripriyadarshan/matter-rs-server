# Implement WebSocket BLE Proxy Adapter and Two-Step OTA Upload Registry (`rs-matter-ws-controller`)

Type: task
Status: closed
Blocked by: 09-workspace-lints-wire-models-and-async-ws-client.md

## Summary

Implement the `/ble` WebSocket **BLE Proxy** v1 hub (`BleProxyHandler`, `BleProxyConnection`, and `WebSocketBleProxy` implementing `rs_matter_controller::btp::{BleCentral, BleGattConnection}`) and the two-step HTTP **OTA Upload Ticket** registry (`OtaUploadRegistry`) in `crates/rs-matter-ws-controller/src/{ble_proxy.rs,ota_upload.rs}` as specified in [spec.md](../spec.md) Sections 6 and 7.

## Deliverables & Acceptance Criteria

- [x] **`BleProxyHandler`, `BleProxyConnection`, and `WebSocketBleProxy` (`crates/rs-matter-ws-controller/src/ble_proxy.rs`)**:
  - Implement `BleProxyConnection` managing a single `/ble` WebSocket client (`ble0`..`bleffff` rolling 16-bit ID):
    - Enforce `HANDSHAKE_TIMEOUT = Duration::from_secs(10)`, closing with WebSocket code `4001` (`"Handshake timeout"`) if `hello` is not completed in time.
    - Ignore pre-handshake non-JSON text and binary frames; if the first JSON message has `type != "hello"`, close with `4002` (`"Expected hello message"`).
    - If `hello.version != 1`, send `{"type": "hello_response", "version": 1, "error": "unsupported_version", "message": "Server supports protocol version 1, client sent version <N>"}` and close with `4003` (`"Unsupported protocol version"`).
    - On valid `{"type": "hello", "version": 1}`, reply `{"type": "hello_response", "version": 1}`, mark handshake complete, start the `15-second` ping timer with `45-second` liveness timeout (updating `last_seen` on every incoming message or pong frame and terminating silent clients), and join any active scan (`start_scan`).
    - Correlate outbound JSON GATT commands (`60-second` `COMMAND_TIMEOUT`, rolling 16-bit `id` `(next_id + 1) & 0xffff`) with inbound `{ id, success, result, error, message }` responses.
  - Implement `BleProxyHandler` as a multi-client hub:
    - Broadcast `start_scan { service_uuids: ["fff6"], allow_duplicates: false }` and `stop_scan` across all connected proxy clients (treating `already_scanning` on start and `not_scanning` on stop as non-fatal, and emitting aggregate `scan_stopped` only when the last scanning client stops or disconnects).
    - Track discovered peripherals (`connectable == true` and valid 8-byte `0xFFF6` Matter BLE service data) in `owners: HashMap<BtAddr, PeripheralOwner>` with `OWNER_MAX_AGE = Duration::from_secs(15 * 60)`: first reporter becomes `owner`, subsequent reporters join `seers`, and if `owner` disconnects, ownership automatically fails over to a remaining connected seer (both eagerly on close and lazily in `get_owner(bt_addr)`). Purge stale owners older than 15 minutes when starting a new scan after `> 15` minutes of scan inactivity.
    - Expose `BleProxyHubSnapshot` (connected proxy count, active scan state, peripheral ownership table, and in-flight GATT commands) for `SIGUSR2` and server diagnostics.
  - Implement `WebSocketBleProxy` (`impl BleCentral` and `impl BleGattConnection` from `rs_matter_controller::btp`):
    - In `scan()`, if no proxy client is connected yet, wait up to `SCAN_CONNECT_WAIT = Duration::from_secs(30)` for a client to complete its handshake before returning a `BleError`.
    - In `connect(bt_addr)`, resolve `get_owner(bt_addr)`, send `connect { address, timeout: 30000 }`, `discover_services`, and `discover_characteristics` (matching canonical UUIDs for Matter service `0xFFF6`, C1 `18EE2EF5-263D-4559-959F-4F9C429F9D11`, C2 `...9D12`, and optional C3 `...9D13` while preserving the client's exact UUID string formatting for subsequent commands).
    - Support optional C3 `read_characteristic` (accepting base64 JSON result or binary frame `0x03`), standard `subscribe_c2` + `write_c1` and atomic `write_and_subscribe` BTP handshake setup (registering the binary `0x02` handshake observer `[0x65, 0x6c, ..]` and early-frame buffer before sending `write_and_subscribe`), subsequent C1 writes via binary frame `0x01`, C2 notifications via binary frame `0x02` (and JSON `characteristic_notification`), and `disconnect` cleanup on drop/close.
- [x] **`OtaUploadRegistry` and Two-Step HTTP Upload Flow (`crates/rs-matter-ws-controller/src/ota_upload.rs`)**:
  - Implement `OtaUploadRegistry` configured with `temp_dir` (`<ota_provider_dir_or_storage_path>/ota-uploads`), `max_in_flight` (default `5`), `max_size_bytes` (`max_size_mb * 1024 * 1024`, default `64 MiB`), and `RESERVATION_TTL = Duration::from_secs(60)`:
    - Verify and create `temp_dir` with mode `0o700` on Unix, checking `symlink_metadata` (`lstat`) to ensure it is a real directory (never a symlink) owned by the current UID.
    - `cleanup_orphans()`: delete any leftover `/^[0-9a-f]{32}\.ota$/` staging files in `temp_dir` on startup before accepting HTTP requests.
    - `initiate_ota_upload(peer_addr)` (and alias `reserve_ota_upload`): sweep expired unconsumed tickets, enforce `reservations.len() < max_in_flight` (returning `ServerErrorCode::OtaUploadError` `101` when full or when `--disable-ota` is set), mint a random 16-byte (32-char lowercase hex) `upload_id` bound to `normalize_peer(peer_addr)` (mapping `"127.0.0.1"`, `"::1"`, `"::ffff:127.0.0.1"`, and Unix domain sockets to `"loopback"`), and return `OtaUploadTicket { upload_id, expires_in: 60, max_size: max_size_bytes }`.
    - `claim_and_stream_upload(ticket_id, peer_addr, content_length, body_stream, controller)`:
      - Validate `ticket_id` is 32 lowercase hex chars (`404 Not Found` otherwise).
      - Atomically claim the reservation (`consumed = true` before streaming starts), returning `400 Bad Request` with `{"error_code": 101, "message": "..."}` if unknown, expired, already consumed, or from a mismatched normalized peer IP.
      - Enforce `max_size_bytes` on both `Content-Length` and the streamed byte count (`413 Payload Too Large` on overflow), writing to `<temp_dir>/<upload_id>.ota` opened with `create_new(true)` (`O_CREAT | O_EXCL`).
      - Validate and import the staged image into `OtaBlobStore` via `controller.ota_manager()` (verifying `OtaImageHeader` and payload digest), invalidate cached update queries for `(vid, pid)`, remove the staged file and reservation slot on completion or failure (sanitizing local filesystem paths in `101` error messages), and return `200 OK` with `MatterSoftwareVersion` (`update_source: "local"`).
    - Expose `OtaUploadRegistrySnapshot` (active reservation count, consumed/in-flight uploads, `max_in_flight`, `max_size_bytes`).
- [x] **Verification**:
  - Integration tests covering `/ble` v1 handshake timeouts (`4001`), non-hello rejection (`4002`), version mismatch (`4003`), 15s ping / 45s liveness drop, 30s pre-scan wait, multi-proxy broadcast scanning, 15-minute peripheral ownership and connected-seer failover on disconnect, atomic `write_and_subscribe` + 3-byte binary frame (`0x01..0x03`) BTP commissioning of a `VirtualCommissionableDevice`, and `OtaUploadRegistry` reservation, loopback normalization, TTL expiry, `max_in_flight` cap, `400`/`404`/`405`/`413`/`503`/`200` HTTP upload responses, dual-checksum validation into `OtaBlobStore`, and startup orphan cleanup.

## Resolution

- Implemented `BleProxyHandler`, `BleProxyConnection`, `WebSocketBleProxy` (`impl BleCentral`), `WebSocketBleGattConnection` (`impl BleGattConnection`), `BleHelloMessage`, `BleHelloResponseMessage`, `BleBtpFrame`, `BinaryFrameOpcode`, `BleProxyErrorCode`, `PeripheralOwner`, and `BleProxyHubSnapshot` in [ble_proxy.rs](../../../crates/rs-matter-ws-controller/src/ble_proxy.rs).
- Implemented `OtaUploadRegistry`, `OtaUploadTicket`, `OtaUploadConfig`, `MatterSoftwareVersion`, `OtaHttpUploadResponse`, `OtaUploadRegistrySnapshot`, and `normalize_peer_ip` in [ota_upload.rs](../../../crates/rs-matter-ws-controller/src/ota_upload.rs).
- Added comprehensive integration and unit tests in [ble_proxy_and_ota_upload.rs](../../../crates/rs-matter-ws-controller/tests/ble_proxy_and_ota_upload.rs) verifying `/ble` v1 handshake close codes (`4001..4003`), 15s ping / 45s liveness timeout, 30s pre-scan wait, multi-client broadcast scanning, 15-minute peripheral ownership with automatic connected-seer failover, full BTP v4 session and GATT simulation over `WebSocketBleProxy` with `VirtualCommissionableDevice`, and all HTTP OTA upload status codes (`200`, `400`, `404`, `405`, `413`, `503`), dual-checksum `OtaBlobStore` + `ControllerStore` verification, and startup orphan cleanup.
