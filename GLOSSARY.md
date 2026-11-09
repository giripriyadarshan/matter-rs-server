# Matter Controller Server (`matter-rs-server`)

A Rust Matter 1.6 Controller Server daemon and workspace built on top of `rs-matter-controller` (`/home/gp/Projects/matter-rs`) that provides a drop-in replacement for `matter-js/matterjs-server` and the Open Home Foundation Python Matter Server.

## Language

### Core Controller Vocabulary (`rs-matter-controller`)

Inherits all 18 canonical terms from `/home/gp/Projects/matter-rs/GLOSSARY.md`: **Controller**, **Fabric**, **Fabric Authority**, **Operational Certificate (NOC)**, **Commissioned Node**, **Commissionable Node**, **Onboarding Payload**, **Commissioning Session**, **BTP (Bluetooth Transport Protocol)**, **DCL (Distributed Compliance Ledger)**, **OTA Provider**, **Endpoint Tree**, **Thread Border Router**, **ICD (Intermittently Connected Device)**, **Exchange Actor**, **Node Subscription**, **Attribute Cache**, and **Fabric Topology**.

### Server and Wire Protocol Vocabulary

**Matter Server**:
The HTTP and WebSocket daemon that hosts a `MatterController` instance and exposes the Open Home Foundation Matter Server API on `/ws`, health probes on `/health`, firmware uploads on `/ota-upload`, optional remote BLE proxying on `/ble`, and static dashboard assets.
_Avoid_: Gateway daemon, bridge service, coordinator server

**WebSocket Session**:
A stateful client connection to `/ws` that immediately receives a `ServerInfoMessage` greeting and, after invoking `start_listening` or `subscribe`, receives asynchronous `EventMessage` notifications.
_Avoid_: Socket client, peer channel, subscriber connection

**Server Info**:
The initial greeting and status payload (`ServerInfoMessage`) sent to each WebSocket Session containing `fabric_id`, `compressed_fabric_id`, `schema_version`, `min_supported_schema_version`, `sdk_version`, credential readiness flags, and BLE / BLE Proxy status.
_Avoid_: Handshake banner, hello packet, server metadata

**Command Message**:
A JSON request (`CommandMessage`) sent over a WebSocket Session carrying a caller-assigned `message_id`, a `command` name from `APICommands`, and typed `args`, answered by either a `SuccessResultMessage` or an `ErrorResultMessage` with a `ServerErrorCode`.
_Avoid_: RPC call, action request, packet

**Event Notification**:
An unsolicited JSON message (`EventMessage`) broadcast to subscribed WebSocket Sessions when controller or server state changes (`node_added`, `node_updated`, `node_removed`, `attribute_updated`, `node_event`, `endpoint_added`, `endpoint_removed`, `server_info_updated`, `server_shutdown`, `ota_update_progress`, `thread_diagnostics_updated`, `network_topology_updated`, `subscription_report`, `subscription_ended`, `webrtc_callback`, `camera_session_ended`, `camera_stream_evicted`).
_Avoid_: Push webhook, callback message, alert

**Attribute Path**:
The slash-delimited string coordinate `"<endpoint_id>/<cluster_id>/<attribute_id>"` (supporting `"*"` wildcards in read and subscribe requests) used to key `AttributesData` maps in `MatterNodeData` and `attribute_updated` events across the WebSocket API.
_Avoid_: Property key, attribute URI, cluster key

**Cluster Codec Registry**:
The server-side schema catalog that translates between `rs-matter-controller` TLV payloads (`OwnedTlv` and typed Matter 1.6 cluster structs, plus registered custom vendor clusters) and the JSON wire representation expected by Home Assistant and the web dashboard.
_Avoid_: TLV mapper, JSON converter, attribute serializer

**BLE Proxy**:
A remote Bluetooth Low Energy bridge connected to the server's `/ble` WebSocket endpoint that implements `rs-matter-controller`'s `BleCentral` and `BleGattConnection` traits over the Open Home Foundation BLE Proxy protocol so BTP commissioning can use a remote adapter.
_Avoid_: Remote HCI tunnel, Bluetooth relay, GATT forwarder

**OTA Upload Ticket**:
A bounded, single-use reservation created via the `initiate_ota_upload` (or alias `reserve_ota_upload`) WebSocket command that authorizes streaming a `.ota` firmware image to `POST /ota-upload/<ticket_id>` for dual-checksum validation and import into `OtaBlobStore`.
_Avoid_: Upload token, firmware session, staging handle

**Legacy Data Store**:
The on-disk Python Matter Server and `matterjs-server` JSON persistence files (`chip.json`, `<fabric_id>.json`, `<server_id>.json`) read during first-start migration into `ControllerStore` and optionally kept synchronized on node additions and removals.
_Avoid_: Old database, v1 config, Python state file

**Custom Cluster Poller**:
The periodic background scheduler that reads non-subscribable vendor-specific cluster attributes (such as legacy Eve Energy measurement attributes) on Commissioned Nodes at a configurable interval and emits `attribute_updated` Event Notifications.
_Avoid_: Vendor scraper, attribute timer, fallback reader

**Test Node**:
A synthetic node (with Node ID `>= 900000`) imported via `import_test_node` and served by an in-memory command handler alongside real Commissioned Nodes for dashboard inspection and automated client testing without Matter hardware.
_Avoid_: Mock device, dummy node, fake accessory

**Camera Stream Session**:
An active WebRTC or snapshot negotiation orchestrated over Matter 1.6 Camera AV Stream Management clusters (`camera_get_capabilities`, `camera_start_stream`, `camera_stop_stream`, `camera_snapshot`) between a WebSocket Session and a camera Commissioned Node.
_Avoid_: Video pipeline, RTSP stream, media channel
