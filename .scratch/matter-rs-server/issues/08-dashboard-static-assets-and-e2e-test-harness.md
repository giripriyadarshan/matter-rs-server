# Design Dashboard Static Asset Packaging and End-to-End Integration Test Harness

Type: grilling
Status: closed
Blocked by: 04-workspace-layout-cli-and-http-server-lifecycle.md, 06-websocket-protocol-and-tlv-json-serialization.md, 07-ble-proxy-ota-upload-and-background-services.md

## Question

Building on [Define Workspace Layout, CLI Contract, and HTTP/WebSocket Server Lifecycle](04-workspace-layout-cli-and-http-server-lifecycle.md), [Prototype WebSocket Command Dispatcher and Cluster TLV-to-JSON Serialization](06-websocket-protocol-and-tlv-json-serialization.md), and [Design WebSocket BLE Proxy Adapter, OTA Upload Tickets, and Background Services](07-ble-proxy-ota-upload-and-background-services.md), how should `matter-rs-server` package and serve the `@matter-server/dashboard` static web assets and provide a deterministic end-to-end test harness? Specifically:
1. How should `StaticFileHandler` in `crates/matter-rs-server` locate, embed (for single-binary distribution via `rust-embed` / `include_dir`), or override at runtime the `@matter-server/dashboard` web bundle, serve MIME-typed assets and `index.html` with `--production-mode` (`window.__MATTERJS_PRODUCTION_MODE__ = true`) injection, and enforce `reserved_prefixes` (`/ws`, `/health`, `/ota-upload`, `/ble`)?
2. How should `matter-rs-server` combine `rs-matter-controller`'s `VirtualFabricNetwork` with an ephemeral in-process `MatterServer` (bound to port `0` or a temporary Unix domain socket) and `rs-matter-ws-client::MatterWsClient` to test the full `/ws` command/event lifecycle, `/ble` WebSocket BLE Proxy commissioning, `/ota-upload/:ticketId` streaming, `/health`, and Python Matter Server legacy directory migration end to end without real hardware?

## Resolution

Locked in [spec.md](../spec.md) (Implementation Decisions Section 9 and Testing Decisions):

1. **`StaticFileHandler` & Dashboard Packaging**:
   - Embeds the pre-built `@matter-server/dashboard` bundle into `matter-rs-server` for single-binary distribution (with optional filesystem override), enforces `reserved_prefixes` (`["/ws", "/health"]`, plus `"/ota-upload"` when `!disable_ota`, plus `"/ble"` when `ble_proxy`), serves MIME-typed static assets, and caches `index.html` with `<script>window.__MATTERJS_PRODUCTION_MODE__ = true;</script>\n` injected immediately before `</head>` when `--production-mode` is enabled.
2. **Single Highest End-to-End Integration Seam**:
   - Pairs an in-process `MatterServer` (bound to `--port 0` or a temporary Unix domain socket) backed by `rs-matter-controller`'s `VirtualFabricNetwork` (`VirtualCommissionableDevice`, `VirtualBorderRouter`), `MemoryControllerStore` / `RedbControllerStore`, and `FsOtaBlobStore` with `rs-matter-ws-client::MatterWsClient`, standard HTTP requests, and a mock `/ble` WebSocket BLE Proxy peer to verify all `/ws`, `/ble`, `/ota-upload/:ticket_id`, `/health`, dashboard, and legacy migration workflows deterministically without hardware.
