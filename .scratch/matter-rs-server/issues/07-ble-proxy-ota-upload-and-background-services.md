# Design WebSocket BLE Proxy Adapter, OTA Upload Tickets, and Background Services

Type: grilling
Status: closed
Blocked by: 02-survey-ble-proxy-legacy-migration-and-custom-clusters.md, 04-workspace-layout-cli-and-http-server-lifecycle.md, 06-websocket-protocol-and-tlv-json-serialization.md

## Question

Building on [Survey BLE Proxy Protocol, Legacy Data Migration, and Custom Clusters in matterjs-server](02-survey-ble-proxy-legacy-migration-and-custom-clusters.md), [Define Workspace Layout, CLI Contract, and HTTP/WebSocket Server Lifecycle](04-workspace-layout-cli-and-http-server-lifecycle.md), and [Prototype WebSocket Command Dispatcher and Cluster TLV-to-JSON Serialization](06-websocket-protocol-and-tlv-json-serialization.md), how should `matter-rs-server` implement the `/ble` WebSocket BLE Proxy adapter, HTTP OTA Upload Ticket registry, Custom Cluster Poller, and Thread/TimeSync background services on top of `rs-matter-controller`? Specifically:
1. How does `WebSocketBleProxy` implement `rs_matter_controller::btp::BleCentral` and `BleGattConnection` over the `/ble` WebSocket protocol (`docs/ble-proxy-protocol.md`), handle proxy replacement/disconnects, and update `ServerInfo.ble_proxy_connected` (`server_info_updated`)?
2. How do `reserve_ota_upload`, `cancel_ota_upload`, and `POST /ota-upload/<ticket_id>` enforce in-flight (`--ota-upload-max-in-flight`) and byte-size (`--ota-upload-max-size-mb`) bounds, verify OTA headers/digests via `rs-matter-controller`'s `OtaBlobStore`, and clean up orphan staging files?
3. How are custom vendor cluster schemas (Aqara, Eve, Heiman, IKEA, Inovelli, Neo, TCL, ThirdReality, Wago, Yeelight), `CustomClusterPoller`, `TimeSyncManager`, and `ThreadDiagnosticsService` (`_trel._udp` + OTBR REST port probing) integrated with `rs-matter-controller`?

## Resolution

Locked in [spec.md](../spec.md) (Implementation Decisions Sections 4, 6, 7, and 8):

1. **`BleProxyHandler` & `WebSocketBleProxy`**:
   - Implements `rs_matter_controller::btp::{BleCentral, BleGattConnection}` over `GET /ble` v1 (`hello` / `hello_response` with 10s timeout and close codes `4001..4003`, 15s ping / 45s liveness check, 30s pre-scan connection wait, broadcast `start_scan` / `stop_scan`, 15-minute per-peripheral ownership with connected-seer failover on disconnect, atomic `write_and_subscribe` C1/C2 BTP handshake setup, and 3-byte binary frames `0x01..0x03`).
2. **`OtaUploadRegistry` & `OtaUploadHandler`**:
   - `initiate_ota_upload` (plus alias `reserve_ota_upload`) mints a single-use 32-hex `upload_id` (60s TTL, bound to normalized peer IP with loopback coalescing, capped by `--ota-upload-max-in-flight` default 5).
   - `POST /ota-upload/:ticket_id` claims the ticket, streams up to `--ota-upload-max-size-mb` (default 64 MiB) to `<temp_dir>/<upload_id>.ota` (`O_CREAT | O_EXCL`, `0o700` dir), imports into `OtaBlobStore` via `controller.ota_manager().import_local_image_bytes(...)`, and cleans up orphan `*.ota` files on startup.
3. **Custom Clusters, Pollers, TimeSync, Thread Diagnostics, and Camera Stream Sessions**:
   - Registers all 18 custom vendor/draft clusters + WAGO `WindowCovering` extension in `ClusterCodecRegistry`.
   - `NodeProcessor` runs `CustomClusterPoller` (Eve `0x130afc01` when `0x0090` is absent), `TimeSyncManager` (`setUtcTime`, `setTimeZone`, `setDstOffset` with IANA transition scanning), `ThreadDiagnosticsService` (`_meshcop._udp` + `_trel._udp` + OTBR REST port 8081 probing, active dataset bootstrap, MeshCoP/REST hybrid collection, and `serializeBatch`), `ThreadDetailsPoller`, `NetworkTopologyService`, and `CameraStreamSessionManager` (`0x0551` + `0x0553` with `ServerErrorCode` `102..106`).
