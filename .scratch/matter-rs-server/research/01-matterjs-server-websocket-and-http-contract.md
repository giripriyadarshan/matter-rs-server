# Survey: `matterjs-server` WebSocket and HTTP Wire Contract

**Primary Source Repository**: `matter-js/matterjs-server`
**Pinned Commit**: `0bd06f222a3d51415980022c5f207705de57b8aa`

This document specifies the complete WebSocket and HTTP wire contract implemented by `matter-js/matterjs-server` (`@matter-server/ws-client`, `@matter-server/ws-controller`, `@matter-server/ble-proxy`, `matter-server`, and `docs/websockets_api.md`) for Home Assistant and web dashboard compatibility in `matter-rs-server`.

---

## 1. Core WebSocket Wire Schemas

### 1.1 `ServerInfoMessage` (Initial Greeting & Status)

When a client establishes a **WebSocket Session** on `/ws` (or invokes `server_info` / `diagnostics`, or when the server broadcasts `server_info_updated`), the **Matter Server** sends a **Server Info** payload (`ServerInfoMessage`).

- **Type definition**: `packages/ws-client/src/models/model.ts:819-833`
- **Construction**: `packages/ws-controller/src/server/WebSocketControllerHandler.ts:105-110, 616-621, 811-831`

```typescript
export interface ServerInfoMessage {
    fabric_id: number | bigint;
    compressed_fabric_id: number | bigint;
    /** OHF Matter Server extension (not present in Python Matter Server). */
    fabric_index?: number;
    schema_version: number;
    min_supported_schema_version: number;
    sdk_version: string;
    wifi_credentials_set: boolean;
    wifi_ssid?: string;
    thread_credentials_set: boolean;
    bluetooth_enabled: boolean;
    /** True when BLE Proxy mode is enabled (--ble-proxy). OHF extension. */
    ble_proxy_enabled?: boolean;
    /** The controller's own operational (CASE) node ID (rootNodeId). OHF extension. */
    controller_node_id?: number | bigint;
}
```

#### Schema Version & Field Semantics

| Field | Wire Type | Value / Source in `matterjs-server` (`0bd06f22`) | Notes & Compatibility |
|---|---|---|---|
| `fabric_id` | `number \| bigint` | `this.#fabric.fabricId` (`ControllerCommandHandler.ts:1832-1843`) | Unquoted 64-bit integer in JSON (`toBigIntAwareJson`). |
| `compressed_fabric_id` | `number \| bigint` | `this.#fabric.globalId` (`ControllerCommandHandler.ts:1832-1843`) | 64-bit compressed **Fabric** identifier. |
| `fabric_index` | `number` (optional) | `this.#fabric.fabricIndex` (`WebSocketControllerHandler.ts:816`) | OHF extension; omitted by Python Matter Server. |
| `schema_version` | `number` | `SCHEMA_VERSION = 14` (`WebSocketControllerHandler.ts:105`) | Python Matter Server advertises `schema_version = 11`. `matterjs-server` advertises `14` (adding schema 12 Thread/WebRTC/credential lists, schema 13 Network Topology/OTA upload, schema 14 Camera API/raw `read`/`subscribe`/batched invokes). |
| `min_supported_schema_version` | `number` | `MIN_SUPPORTED_SCHEMA_VERSION = 11` (`WebSocketControllerHandler.ts:110`) | Python Matter Server advertises `min_supported_schema_version = 1`; `matterjs-server` advertises `11` (`matter-rs-server` can advertise `schema_version = 11` or `14` and `min_supported_schema_version = 1` or `11` per target client compatibility). |
| `sdk_version` | `string` | `` `matter-server/${this.#serverVersion} (matter.js/${MATTER_VERSION})` `` (`WebSocketControllerHandler.ts:823`) | Format example: `"matter-server/1.1.7 (matter.js/0.17.5-alpha)"`. |
| `wifi_credentials_set` | `boolean` | `!!(this.#config.wifiSsid && this.#config.wifiCredentials)` (`WebSocketControllerHandler.ts:824`) | `true` when default Wi-Fi credentials are configured. |
| `wifi_ssid` | `string` (optional) | `this.#config.wifiSsid` when both SSID and password are set (`WebSocketControllerHandler.ts:825`) | Omitted (`undefined`) when `wifi_credentials_set` is `false`. |
| `thread_credentials_set` | `boolean` | `!!this.#config.threadDataset` (`WebSocketControllerHandler.ts:826`) | `true` when default Thread operational dataset is configured. |
| `bluetooth_enabled` | `boolean` | `this.#commandHandler.bleEnabled` (`WebSocketControllerHandler.ts:827`) | `true` when either `--bluetooth-adapter` or `--ble-proxy` is active (`MatterServer.ts:76-85`). |
| `ble_proxy_enabled` | `boolean` (optional) | `this.#commandHandler.bleProxyEnabled` (`WebSocketControllerHandler.ts:828`) | `true` when `--ble-proxy` is enabled. Live proxy client attachment is tracked internally via `BleProxyHandler.connected` (`packages/ble-proxy/src/BleProxyHandler.ts:69-74`); if `matter-rs-server` also exposes `ble_proxy_connected?: boolean` as an optional extension field, clients ignore unknown fields. |
| `controller_node_id` | `number \| bigint` (optional) | `this.#commandHandler.getCommissionerNodeId()` (`WebSocketControllerHandler.ts:829`) | Returns `this.#fabric.rootNodeId` (`ControllerCommandHandler.ts:1828-1830`). |

---

### 1.2 `CommandMessage`, `SuccessResultMessage`, and `ErrorResultMessage`

- **Type definitions**: `packages/ws-client/src/models/model.ts:808-812, 951-953, 983-1004`
- **Request dispatch & error mapping**: `packages/ws-controller/src/server/WebSocketControllerHandler.ts:169-171, 631-809`

#### `CommandMessage` (Client -> Server)

```typescript
export interface CommandMessage {
    message_id: string;
    command: keyof APICommands;
    args?: APICommands[keyof APICommands]["requestArgs"];
}
```

- **Argument normalization (`commandArguments`)**: In `WebSocketControllerHandler.ts:169-171`, an omitted `args` or `args: null` is normalized to `{}`. Any other non-object `args` value (string, number, boolean, or array) is rejected with `ServerErrorCode.InvalidArguments` (`8`) via `requireArgumentObject` (`packages/ws-controller/src/camera/cameraCommands.ts:144-149`).

#### `SuccessResultMessage` (Server -> Client)

```typescript
export interface ResultMessageBase {
    message_id: string;
}

export interface SuccessResultMessage extends ResultMessageBase {
    result: unknown;
}
```

#### `ErrorResultMessage` (Server -> Client)

```typescript
export type CommissionFailureReason =
    | "not-discovered"
    | "passcode-mismatch"
    | "invalid-payload"
    | "attestation-rejected"
    | "timeout"
    | "other";

export interface ErrorResultMessage extends ResultMessageBase {
    error_code: number;
    details?: string;
    /** Numeric Matter status code received from the device (schema 14+). */
    status?: number;
    /** Numeric cluster-specific status code received from the device (schema 14+). */
    cluster_status?: number;
    /** Commissioning failure classification (schema 14+). */
    reason?: CommissionFailureReason;
}
```

- **Device status extraction (`statusResponseOf`)**: In `WebSocketControllerHandler.ts:201-214, 795-807`, if the thrown error or its cause/AggregateError chain contains a `ReceivedStatusResponseError` from the peer device, `status` (`status.code`) and optional `cluster_status` (`status.clusterCode`) are attached alongside `error_code` and `details`.

#### `ServerErrorCode` Inventory (`0..11` and OHF Extensions `100..106`)

Defined in `packages/ws-controller/src/types/WebSocketMessageTypes.ts:74-119` and `packages/ws-client/src/models/model.ts:1058-1079`:

| Code | Enum Variant | Origin | `details` Wire Format & Trigger |
|---|---|---|---|
| `0` | `UnknownError` | Python / OHF | Plain text error message. Catch-all for unmapped exceptions. |
| `1` | `NodeCommissionFailed` | Python / OHF | Plain text error message. Accompanied by `reason: CommissionFailureReason` (`"not-discovered"`, `"passcode-mismatch"`, `"attestation-rejected"`, `"timeout"`, `"other"`) in `ControllerCommandHandler.ts:242-267`. |
| `2` | `NodeInterviewFailed` | Python / OHF | Plain text error message when node interview fails. |
| `3` | `NodeNotReady` | Python / OHF | Plain text (`"Node <id> is not ready..."`), e.g. `enable_auto_subscription` timeout after 4m15s (`DEFAULT_CASE_CONNECTION_TIMEOUT`). |
| `4` | `NodeNotResolving` | Python / OHF | Plain text (`"Node <id> is not resolving..."`), when CASE session establishment / mDNS resolution fails. |
| `5` | `NodeNotExists` | Python / OHF | Plain text (`"Node <id> does not exist"`), when `node_id` is not in `ControllerCommandHandler` or `TestNodeCommandHandler`. |
| `6` | `VersionMismatch` | Python / OHF | Plain text SDK/schema version mismatch message. |
| `7` | `SDKStackError` | Python / OHF | Plain text stack failure (e.g. `read_attribute` returned 0 values, cancelled `camera_start_stream`, missing fabrics response). |
| `8` | `InvalidArguments` | Python / OHF | Plain text validation failure. Also carries `reason: "invalid-payload"` when `commission_with_code` or `parse_onboarding_payload` cannot decode a pairing code (`onboardingPayload.ts`). |
| `9` | `InvalidCommand` | Python / OHF | Plain text (`"Unknown command: <command>"`), including unsupported legacy `subscribe_attribute`. |
| `10` | `UpdateCheckError` | Python / OHF | Plain text (`"OTA is disabled"` or DCL/OTA check error). |
| `11` | `UpdateError` | Python / OHF | Plain text (`"OTA is disabled"`, `"Node ... is not connected"`, `"Node ... is already in the process of updating"`, `"No update available"`). |
| `100` | `IcdMultiAdmin` | OHF Extension | JSON-serialized `IcdMultiAdminErrorDetails`: `{"message": "Peer has administrators from other vendors that may not support LIT", "admin_vendor_ids": number[]}` (`WebSocketMessageTypes.ts:201-207`, `model.ts:440-443`). |
| `101` | `OtaUploadError` | OHF Extension | Plain text error message for `initiate_ota_upload` or `POST /ota-upload/<upload_id>` failures (OTA disabled, max in-flight exceeded, unknown/expired/used/foreign ticket, corrupt `.ota` image). |
| `102` | `CameraStreamIncompatible` | OHF Extension | JSON-serialized `CameraStreamIncompatibleErrorDetails` (`WebSocketMessageTypes.ts:209-236`, `model.ts:392-408`): `{"message": string, "reason": "codec" \| "bounds" \| "feature" \| "capability" \| "offer" \| "no_media" \| "level", "track"?: "video" \| "audio", "feature"?: string, "device": string[], "requested": string[], "bound"?: {"field": "min_resolution" \| "min_frame_rate" \| "min_bit_rate" \| "sample_rate" \| "channel_count", "requested": string, "limit": string}, "device_status"?: number}`. |
| `103` | `CameraResourceExhausted` | OHF Extension | JSON-serialized `CameraResourceExhaustedErrorDetails` (`WebSocketMessageTypes.ts:238-249`, `model.ts:411-416`): `{"message": "Camera has no capacity for this stream", "allocated": [{"kind": "video" \| "audio" \| "snapshot", "stream_id": number, "reference_count": number}], "max_concurrent_encoders"?: number, "max_encoded_pixel_rate"?: number}`. |
| `104` | `CameraStreamInUse` | OHF Extension | JSON-serialized `CameraStreamInUseErrorDetails` (`WebSocketMessageTypes.ts:251-258`, `model.ts:419-423`): `{"message": "Stream is in use and cannot be released", "stream_id": number, "reference_count"?: number}`. |
| `105` | `CameraNotSupported` | OHF Extension | JSON-serialized `CameraNotSupportedErrorDetails` (`WebSocketMessageTypes.ts:270-276`, `model.ts:426-429`): `{"message": "Endpoint does not support camera streaming", "missing_clusters": number[]}`. |
| `106` | `CameraPrivacyMode` | OHF Extension | JSON-serialized `CameraPrivacyModeErrorDetails` (`WebSocketMessageTypes.ts:260-268`, `model.ts:435-439`): `{"message": "Camera privacy mode is enabled", "modes": ("soft_recording_mode_enabled" \| "soft_livestream_mode_enabled" \| "hard_mode_on")[], "device_status": number}`. |

---

### 1.3 `EventMessage` and All `EventTypes`

- **Type definitions**: `packages/ws-client/src/models/model.ts:836-950`
- **Emission & routing**: `packages/ws-controller/src/server/WebSocketControllerHandler.ts:323-623, 836-862`

Every **Event Notification** on the wire has the envelope:

```json
{
  "event": "<EventTypes>",
  "data": <payload>
}
```

| `event` (`EventTypes`) | Schema | Delivery Scope & Gating | Backpressure Policy | `data` Wire Shape |
|---|---|---|---|---|
| `node_added` | 1+ | Connections with `listening === true` (after `start_listening` response sent) | `sendOrdered(..., { droppable: false })` (pinned) | `MatterNodeData` (`model.ts:837-839`, `WebSocketControllerHandler.ts:348, 391-395, 513-518`) |
| `node_updated` | 1+ | Connections with `listening === true` (or broadcast on `interview_node`, `register_icd`, `unregister_icd`) | `sendCoalescable("node:<nodeId>", ...)` | `MatterNodeData` (`model.ts:840-842`, `WebSocketControllerHandler.ts:345-346, 845-851`) |
| `node_removed` | 1+ | Connections with `listening === true` | `sendOrdered(..., { droppable: false })` (pinned) | `number \| bigint` (the removed `node_id`) (`model.ts:843-845`, `WebSocketControllerHandler.ts:403-410`) |
| `node_event` | 1+ | Connections with `listening === true` (also pushed to 25-entry circular `#eventHistory` for `diagnostics`) | `sendOrdered(...)` (droppable oldest-first) | `MatterNodeEvent`: `{ node_id: number \| bigint, endpoint_id: number, cluster_id: number, event_id: number, event_number: number \| bigint, priority: number, timestamp: number \| bigint, timestamp_type: number, data: unknown \| null }` (`model.ts:796-806`, `Converters.ts:555-589`). `timestamp_type`: `0` = System, `1` = Epoch, `2` = POSIX fallback. |
| `attribute_updated` | 1+ | Connections with `listening === true` | `sendCoalescable("attr:<nodeId>/<pathStr>", ...)` | 3-tuple `[node_id: number \| bigint, attribute_path: string, value: unknown]` (`model.ts:849-851`, `WebSocketControllerHandler.ts:414-441`). Removed attributes emit `null` as `value`. |
| `server_shutdown` | 1+ | All open WebSocket connections on `unregister()` | Direct `client.send` then `client.close()` | `{}` (`Record<string, never>`) (`model.ts:852-854`, `WebSocketControllerHandler.ts:635-645`) |
| `endpoint_added` | 1+ | Connections with `listening === true` (flushes pending `node_updated` for that node first so client sees endpoint in `MatterNodeData` before `endpoint_added`) | `sendOrdered(..., { droppable: false })` (pinned) | `{ node_id: number \| bigint, endpoint_id: number }` (`model.ts:855-857`, `WebSocketControllerHandler.ts:379-384, 491-499`) |
| `endpoint_removed` | 1+ | Connections with `listening === true` | `sendOrdered(..., { droppable: false })` (pinned) | `{ node_id: number \| bigint, endpoint_id: number }` (`model.ts:858-860`, `WebSocketControllerHandler.ts:501-510`) |
| `server_info_updated` | 1+ | Broadcast to all open connections when Wi-Fi or Thread credentials change | `sendReliable(...)` | `ServerInfoMessage` (`model.ts:861-863`, `WebSocketControllerHandler.ts:857-862`) |
| `thread_diagnostics_updated` | 12+ | Opt-in: only connections that issued `get_thread_diagnostics` or `get_thread_border_routers` | `sendCoalescable("thread:<extPanIdHex>", ...)` | `ThreadDiagnosticsBatch` serialized via `serializeBatch()` (`model.ts:864-866`, `WebSocketControllerHandler.ts:132, 527-542`) |
| `network_topology_updated` | 13+ | Opt-in: only connections that issued `get_network_topology` | `sendCoalescable("network_topology", ...)` | `NetworkTopology` (`model.ts:867-869`, `WebSocketControllerHandler.ts:136, 547-561`) |
| `webrtc_callback` | 12+ | Opt-in: connections that issued `send_webrtc_provider_command`, `camera_start_stream`, `camera_provide_answer`, or `camera_provide_ice_candidates`. Routed to session owner if started via `camera_start_stream` (held until response sent); broadcast to opted-in connections if ownerless. | `sendReliable(...)` | `WebRtcCallbackData` (`model.ts:242-284, 875-877`, `WebSocketControllerHandler.ts:140-145, 616-645`): `{ webrtc_session_id: number, node_id: number \| bigint, endpoint_id: number, fabric_index: number, client_session_key?: string } & ({ event_type: "offer", data: { sdp: string, ice_servers?: CameraIceServer[], ice_transport_policy?: string } \| null } \| { event_type: "answer", data: { sdp: string } \| null } \| { event_type: "ice_candidates", data: { ice_candidates: WebRtcIceCandidate[] } \| null } \| { event_type: "end", data: { reason: number } \| null })` |
| `subscription_report` | 14+ | Sent only to the connection that opened `subscription_id` via `subscribe` (held until `subscribe` response is sent; does not require `start_listening`) | `sendOrdered(...)` (droppable oldest-first) | `SubscriptionReportData` (`model.ts:878-880, 922-925`, `WebSocketControllerHandler.ts:1166-1237`): `{ node_id: number \| bigint, subscription_id: number, attributes: AttributesData, events: MatterNodeEvent[], attribute_status?: Record<string, PathStatus>, event_status?: Record<string, PathStatus>, data_versions?: Record<string, number> }` |
| `subscription_ended` | 14+ | Sent only to the connection that opened `subscription_id` when ended without `unsubscribe` (device timeout, node removal, or `keep_subscriptions: false` elsewhere) | `sendReliable(...)` | `SubscriptionEndedData` (`model.ts:881-883, 928-931`): `{ node_id: number \| bigint, subscription_id: number }` |
| `camera_session_ended` | 14+ | Opt-in: connections that issued any `camera_*` command. Routed to session owner (or all camera-opted-in connections if ownerless); never sent to the connection that ended the session or on socket close/server shutdown. | `sendReliable(...)` | `CameraSessionEndedData` (`model.ts:346-354, 894-896`, `WebSocketControllerHandler.ts:150-158, 569-597`): `{ node_id: number \| bigint, endpoint_id: number, webrtc_session_id: number, cause: "peer" \| "other_connection" \| "camera_restarted" \| "camera_dropped" \| "node_removed", reason?: number, client_session_key?: string }` |
| `camera_stream_evicted` | 14+ | Opt-in: broadcast to all connections that issued any `camera_*` command when a video or snapshot stream is deallocated to make room | `sendReliable(...)` | `CameraStreamEvictedData` (`model.ts:364-369, 903-905`, `WebSocketControllerHandler.ts:598-613`): `{ node_id: number \| bigint, endpoint_id: number, kind: "video" \| "snapshot", stream_id: number }` |

- **Note on OTA Update Progress (`ota_update_progress` vs `attribute_updated`)**: In `matterjs-server` (`0bd06f222a3d51415980022c5f207705de57b8aa`), OTA progress is delivered via standard `attribute_updated` events on Endpoint `0`, Cluster `42` (`OtaSoftwareUpdateRequestor`, `0x002A`):
  - `"0/42/2"` (`UpdateState`): numeric enum (`1` = Idle, etc.), read via `MatterNode.updateState` in `packages/ws-client/src/models/node.ts:91-94` and checked in `ControllerCommandHandler.ts:2408-2415`.
  - `"0/42/3"` (`UpdateStateProgress`): nullable percentage (`0..100`), read via `MatterNode.updateStateProgress` in `packages/ws-client/src/models/node.ts:96-99`.

---

### 1.4 `MatterNodeData` and Attribute Path Format

- **Type definition**: `packages/ws-client/src/models/node.ts:10-31`
- **Population**: `packages/ws-controller/src/controller/ControllerCommandHandler.ts:189-214, 1079-1119`

```typescript
export type AttributesData = { [key: string]: unknown };
export type EndpointParentsData = { [endpoint: string]: number };

export interface MatterNodeData {
    node_id: number | bigint;
    date_commissioned: string;
    last_interview: string;
    interview_version: number;
    available: boolean;
    is_bridge: boolean;
    attributes: AttributesData;
    /** Always empty array [] in matterjs-server, matching Python Matter Server wire type. */
    attribute_subscriptions: readonly [];
    /** Derived from BasicInformation SpecificationVersion ("0/40/21") or DataModelRevision ("0/40/0"). */
    matter_version?: string;
    /** Direct parent endpoint map for non-root endpoints (e.g. { "1": 0, "2": 1 }), schema 14+. */
    endpoint_parents?: EndpointParentsData;
}
```

#### Field Construction Details

1. **`date_commissioned` & `last_interview`**: Formatted by `getDateAsString(date: Date)` in `packages/ws-controller/src/server/Converters.ts:461-471` as local ISO-like timestamp with microsecond padding: `"YYYY-MM-DDTHH:MM:SS.mmm000"`.
2. **`interview_version`**: Constant `6` (`ControllerCommandHandler.ts:1111`).
3. **`is_bridge`**: Computed by `isBridgeNode(attributes)` checking if any endpoint's Descriptor DeviceTypeList (`"<ep>/29/0"`) contains Aggregator (`0x000e` = `14`) or BridgedNode (`0x0013` = `19`).
4. **`matter_version`**: Computed by `determineMatterVersion(attributes)` (`ControllerCommandHandler.ts:189-214`):
   - If `"0/40/21"` (`SpecificationVersion`) is a positive number, decodes `(major, minor, patch)` -> `"${major}.${minor}.${patch}"`.
   - Otherwise falls back to `"0/40/0"` (`DataModelRevision`): `<= 16` -> `"<1.2.0"`, `=== 17` -> `"1.2.0"`, otherwise `undefined`.
5. **`endpoint_parents`**: Maps every endpoint in `attributes` other than `0` (as string key) to its direct parent endpoint number (`0` for top-level endpoints; omitted if parent is unknown).

#### Attribute Path Format & TLV/JSON Conversion (`Cluster Codec Registry`)

- **Path syntax**: `"<endpoint_id>/<cluster_id>/<attribute_id>"` (`buildAttributePath` and `splitAttributePath` in `packages/ws-controller/src/server/Converters.ts:473-529`):
  - All three components are decimal integers on cached attributes (e.g. `"0/40/1"` = Endpoint 0, BasicInformation cluster 40, VendorName attribute 1).
  - In `read_attribute`, `read`, `subscribe`, and `write_attribute`, `"*"` is supported as a wildcard. Numeric `65535` (`0xffff`) for endpoint and `4294967295` (`0xffffffff`) for cluster, attribute, or event ID are also treated as wildcards (`pathNumbersOf`, `Converters.ts:478-489`).
  - `isWellFormedPath(path, segments)` (`Converters.ts:526-529`) verifies that a path has exact `segments` (`3` for attribute/event paths, `2` for `data_version_filters` `"<endpoint>/<cluster>"`) where every segment matches `/^(\d+|\*)$/`.
- **Value encoding in `AttributesData` vs Command/Event Payloads** (`packages/ws-controller/src/server/Converters.ts:86-459` and `packages/ws-client/src/wire-naming.ts:20-169`):
  - **Tag-based (`convertMatterToWebSocketTagBased`)**: Used for `MatterNodeData.attributes`, `read_attribute`, `read` attributes, `subscribe` / `subscription_report` attributes, and `attribute_updated`. Structs are serialized as JSON objects keyed by **numeric TLV field tag ID** (e.g. `{"0": 14, "1": 1}`).
  - **Name-based (`convertMatterToWebSocketNameBased`)**: Used for `device_command` responses, `batched_device_commands` responses, `send_webrtc_provider_command` responses, and `node_event.data`. Structs are serialized as JSON objects keyed by `matterNameToWireField(rawName, clusterName)` (acronym-preserving camelCase matching Python CHIP clusters, with `FIELD_NAME_OVERRIDES` in `packages/ws-client/src/wire-naming.ts:84-142`; if `wireName !== propertyName`, both keys are emitted on outgoing objects for compatibility, `Converters.ts:352-356`).
  - **Unmodeled / Custom Clusters**: When `model === undefined` (unknown cluster/attribute/event), bytes convert to base64, arrays map recursively, and unmodeled TLV structs stay objects keyed by numeric tag string (`Converters.ts:304-325`).
  - **Bytes**: Outgoing `Uint8Array` -> base64 string (`Bytes.toBase64`). Incoming writes/commands accept base64 strings (in `convertWebSocketGenericToMatter`, `Converters.ts:111-113`) or `"hex:<hex>"` (in `convertWebsocketDataToMatter`, `Converters.ts:409-411`).
  - **Epoch Timestamps**:
    - `epoch-s`: Matter epoch seconds (`2000-01-01T00:00:00Z`) are converted to Unix epoch seconds on the wire by adding `MATTER_EPOCH_OFFSET_S` (`10957 * 86400 = 946684800`) when going to/from internal representation (`Converters.ts:116-121, 330-336`).
    - `epoch-us`: Converted to/from Unix epoch microseconds (`BigInt`) via `MATTER_EPOCH_OFFSET_US`.
    - **Erratum (2026-11-10):** the two bullets above are wrong. matterjs-server puts the raw Matter epoch value on the wire: matter.js `0.18.0` decodes `epoch-s` and `epoch-us` to Unix time, `convertMatterToWebSocket` subtracts the offset on output (`Converters.ts:466-472`), and the cited lines 116-121 are the inbound branch, which adds it. See [research 05](05-epoch-typed-attribute-wire-representation.md) sections 2 and 7.
  - **Bitmaps**: Packed into an unsigned 32-bit integer (`numberValue >>> 0`) on the wire (`Converters.ts:362-386`) and unpacked into boolean/bit-range flags internally (`Converters.ts:50-108`).
  - **BigInt JSON Serialization**: `toBigIntAwareJson` and `parseBigIntAwareJson` (`packages/ws-client/src/json-utils.ts:28-167`) emit and parse integers exceeding `Number.MAX_SAFE_INTEGER` (15+ digits) as raw unquoted JSON numbers.

---

## 2. Complete Inventory of `APICommands`

Defined in `packages/ws-client/src/models/model.ts:463-752` and dispatched in `packages/ws-controller/src/server/WebSocketControllerHandler.ts:653-781`.

### 2.1 Session, Server Info, Logging, and Vendor Commands

| Command | Request `args` Shape | Response `result` Shape | Implementation & Notes |
|---|---|---|---|
| `start_listening` | `{}` (`Record<string, never>`) | `MatterNodeData[]` | Returns all commissioned real nodes and imported **Test Nodes**, then sets `listening = true` on the connection so subsequent **Event Notifications** are forwarded (`WebSocketControllerHandler.ts:600-605, 864-869`). |
| `server_info` | `{}` | `ServerInfoMessage` | Returns current **Server Info** (`WebSocketControllerHandler.ts:769-770, 811-831`). |
| `diagnostics` | `{}` | `{ info: ServerInfoMessage, nodes: MatterNodeData[], events: MatterNodeEvent[] }` | Returns server info, all nodes, and the last 25 `MatterNodeEvent` entries from `#eventHistory` (`WebSocketControllerHandler.ts:103, 725-730`). |
| `get_loglevel` *(also noted as `get_log_level` in ticket)* | `{}` | `LogLevelResponse`: `{ console_loglevel: LogLevelString, file_loglevel: LogLevelString \| null }` | `LogLevelString = "critical" \| "error" \| "warning" \| "notice" \| "info" \| "debug"`. Wire command name in `APICommands` is `"get_loglevel"` (`model.ts:744-746`, `WebSocketControllerHandler.ts:775-776, 2505-2529`). `matter-rs-server` should accept `"get_loglevel"` (and optionally alias `"get_log_level"`). |
| `set_loglevel` *(also noted as `set_log_level` in ticket)* | `{ console_loglevel?: SettableLogLevelString, file_loglevel?: SettableLogLevelString }` | `LogLevelResponse` | `SettableLogLevelString = LogLevelString \| "fatal" \| "warn"`. Wire command name in `APICommands` is `"set_loglevel"` (`model.ts:747-750`, `WebSocketControllerHandler.ts:777-779, 2531-2554`). `matter-rs-server` should accept `"set_loglevel"` (and optionally alias `"set_log_level"`). |
| `set_default_fabric_label` | `{ label: string \| null }` | `null` | Requires `label` key (`string` or `null`; missing/non-string throws `InvalidArguments`). Normalizes empty/`null` to `"HomeAssistant"` (max 32 chars). Ignored (returns `null`) if pinned via `--default-fabric-label` or if another connected **WebSocket Session** already claimed `#fabricLabelOwner`. Updates connected peers in background via `OperationalCredentials.updateFabricLabel` (4 concurrent invokes) (`WebSocketControllerHandler.ts:174-177, 871-912`, `ControllerCommandHandler.ts:1443-1511`). |
| `get_fabric_label` | `{}` | `{ fabric_label: string \| null }` | Schema 12+. Returns live/stored fabric label (`WebSocketControllerHandler.ts:914-916`). |
| `get_vendor_names` | `{ filter_vendors?: number[] }` | `{ [vendorId: string]: string }` | Merges static `VendorIds` table with DCL vendor list (DCL wins). If `filter_vendors` is non-empty, filters to those IDs (`WebSocketControllerHandler.ts:1303-1332`). |

### 2.2 Credentials Management Commands

| Command | Request `args` Shape | Response `result` Shape | Implementation & Notes |
|---|---|---|---|
| `set_wifi_credentials` | `{ ssid: string, credentials: string, id?: string }` | `{}` (`Record<string, never>`) | Stores Wi-Fi SSID and password under `id ?? "default"`. Blank `credentials` is allowed only when `ssid` is unchanged (keeping stored secret). Broadcasts `server_info_updated` (`WebSocketControllerHandler.ts:2125-2135`). |
| `set_thread_dataset` | `{ dataset: string, id?: string }` | `{}` | Validates non-empty even-length hex string via `Bytes.fromHex`, stores under `id ?? "default"`, registers MeshCoP credentials if `pskc` + `networkKey` present, and broadcasts `server_info_updated` (`WebSocketControllerHandler.ts:2137-2154`). |
| `remove_wifi_credentials` | `{ id?: string }` | `{}` | Schema 12+. Removes named entry or clears `"default"`, then broadcasts `server_info_updated` (`WebSocketControllerHandler.ts:2193-2199`). |
| `remove_thread_dataset` | `{ id?: string }` | `{}` | Schema 12+. Removes named entry or clears `"default"`, unregisters Thread credentials if unreferenced, and broadcasts `server_info_updated` (`WebSocketControllerHandler.ts:2201-2209`). |
| `get_all_credentials` | `{}` | `AllCredentialsSummary`: `{ wifi: Array<{ id: string, ssid: string }>, thread: Array<{ id: string, networkName?: string, extPanId?: string }> }` | Schema 12+. Returns summaries only (secrets are write-only). Always includes `"default"` entry first (`WebSocketControllerHandler.ts:2211-2229`). |

### 2.3 Commissioning and Discovery Commands

| Command | Request `args` Shape | Response `result` Shape | Implementation & Notes |
|---|---|---|---|
| `commission_with_code` | `{ code: string, network_only?: boolean, wifi_credentials_id?: string, thread_dataset_id?: string, discovery_timeout_s?: number }` | `MatterNodeData` | Decodes QR (`MT:...`) or manual code. Uses BLE + IP discovery unless `network_only: true` or BLE disabled. `discovery_timeout_s` (`(0, 172800]`, schema 14+) bounds discovery + PASE (default 3 min). Allocates Node ID with up to 5 collision retries (`MAX_COMMISSION_NODE_ID_ATTEMPTS = 5`), awaits `node.lifecycle.seeded`, registers node, emits `node_added`, and returns `MatterNodeData` (`WebSocketControllerHandler.ts:924-1003`, `ControllerCommandHandler.ts:1710-1826`). |
| `commission_on_network` | `{ setup_pin_code: number, filter_type?: number, filter?: number, ip_addr?: string, discovery_timeout_s?: number }` | `MatterNodeData` | Always IP network-only. `filter_type`: `0` = None, `1` = ShortDiscriminator, `2` = LongDiscriminator, `3` = VendorId, `4` = DeviceType (`filter` required for `1..4`). If `ip_addr` is provided and not link-local (`!ip_addr.startsWith("fe80")`), tries `ip_addr:5540` first before falling back to mDNS discovery (`WebSocketControllerHandler.ts:1032-1085`, `ControllerCommandHandler.ts:1767-1826`). |
| `parse_onboarding_payload` | `{ code: string }` | `OnboardingPayloadResult`: `{ type: "qr", payloads: Array<{ version: number, vendor_id?: number, product_id?: number, flow_type: number, discovery_capabilities: number, discriminator: number, setup_pin_code: number }> } \| { type: "manual", short_discriminator: number, setup_pin_code: number, vendor_id?: number, product_id?: number }` | Schema 14+. Decodes QR (including concatenated multi-payload QR codes) or 11-/21-digit manual code without contacting any device. Omitted `vendor_id`/`product_id` when `0`. Invalid payload fails with `InvalidArguments` (`8`) and `reason: "invalid-payload"` (`WebSocketControllerHandler.ts:1005-1030`). |
| `open_commissioning_window` | `{ node_id: number \| bigint, timeout?: number, iteration?: number, option?: 0 \| 1, discriminator?: number \| null }` | `CommissioningParameters`: `{ setup_pin_code: number, setup_manual_code: string, setup_qr_code: string, discriminator?: number, vendor_id?: number, product_id?: number, commissioning_timeout?: number }` | Opens an Enhanced Commissioning Window on `node_id` (`option` and `discriminator` args are accepted for Python compatibility; random discriminator is used). `timeout` must be positive finite seconds (default 300s) (`WebSocketControllerHandler.ts:2268-2282`, `ControllerCommandHandler.ts:1994-2010`). |
| `discover` | `{}` | `CommissionableNodeData[]` | Alias of `discover_commissionable_nodes` (`WebSocketControllerHandler.ts:751-752, 771-773`). |
| `discover_commissionable_nodes` | `{}` | `CommissionableNodeData[]`: `Array<{ instance_name?: string, host_name?: string, port?: number, long_discriminator?: number, vendor_id?: number, product_id?: number, commissioning_mode?: number, device_type?: number, device_name?: string, pairing_instruction?: string, pairing_hint?: number, mrp_retry_interval_idle?: number, mrp_retry_interval_active?: number, supports_tcp?: boolean, addresses?: string[], rotating_id?: string }>` | Runs a 3-second IP mDNS commissionable discovery scan, deduplicating by last advertisement (`WebSocketControllerHandler.ts:2284-2332`, `ControllerCommandHandler.ts:1846-1897`). |

### 2.4 Node Queries, Lifecycle, Fabrics, and Test Node Commands

| Command | Request `args` Shape | Response `result` Shape | Implementation & Notes |
|---|---|---|---|
| `get_nodes` | `{ only_available?: boolean }` | `MatterNodeData[]` | Returns all commissioned nodes and imported **Test Nodes**, filtered to `available === true` when `only_available` is true (`WebSocketControllerHandler.ts:1087-1103`). |
| `get_node` | `{ node_id: number \| bigint }` | `MatterNodeData` | Awaits `ensureNodePopulated(nodeId)` for real nodes and returns `MatterNodeData` (`WebSocketControllerHandler.ts:1105-1119`). |
| `interview_node` | `{ node_id: number \| bigint }` | `null` | Performs a full wildcard `Read({ fabricFilter: true, attributes: [{}], includeKnownVersions: true })` (no data version filters), updates `#lastInterviewDates`, and broadcasts `node_updated` (`WebSocketControllerHandler.ts:2070-2093`, `ControllerCommandHandler.ts:1045-1058`). |
| `ping_node` | `{ node_id: number \| bigint, attempts?: number }` | `NodePingResult` (`Record<string, boolean>`) | Resolves fresh IP addresses (`preferCache = false`) and pings each IP in parallel (`attempts` default `1`, timeout 10s), returning `{ "<ip>": true/false }` (`WebSocketControllerHandler.ts:2113-2117`, `ControllerCommandHandler.ts:1945-1980`). |
| `get_node_ip_addresses` | `{ node_id: number \| bigint, prefer_cache?: boolean, scoped?: boolean }` | `string[]` | Collects IP addresses from peer service cache, 3s mDNS SRV lookup (if `!prefer_cache` or cache empty), active session channel, and commissioning fallback addresses. Strips `%<interface>` IPv6 scope suffix unless `scoped: true` (`WebSocketControllerHandler.ts:1121-1132`, `ControllerCommandHandler.ts:1899-1943`). |
| `remove_node` | `{ node_id: number \| bigint }` | `null` | If node is connected (or `--disable-auto-subscription`), attempts on-network `node.decommission()`; if unreachable or decommission fails, falls back to local `node.delete()`. Cleans up observers/timers/caches and emits `node_removed` (`WebSocketControllerHandler.ts:2119-2123`, `ControllerCommandHandler.ts:1982-2034`). |
| `get_matter_fabrics` | `{ node_id: number \| bigint }` | `MatterFabricData[]`: `Array<{ fabric_id?: number \| bigint, vendor_id?: number, fabric_index?: number, fabric_label?: string, vendor_name?: string }>` | Reads `OperationalCredentials.fabrics` (`0/62/1`) with `fabricFilter: false` and attaches `VendorIds[vendorId]` (`WebSocketControllerHandler.ts:2334-2344`, `ControllerCommandHandler.ts:2012-2041`). |
| `remove_matter_fabric` | `{ node_id: number \| bigint, fabric_index: number }` | `{}` | Invokes `OperationalCredentials.removeFabric({ fabricIndex })` on endpoint 0 (`WebSocketControllerHandler.ts:2346-2353`, `ControllerCommandHandler.ts:2425-2427`). |
| `import_test_node` | `{ dump: string }` | `null` | Parses Home Assistant diagnostic JSON dump (`dumpData.data.node`, `dumpData.data.server.nodes`, or `dumpData.data.nodes`), assigns sequential IDs starting at `TEST_NODE_START = 0xffff_fffe_0000_0000n` (Matter Temporary Local range; note Python Matter Server uses `>= 900000`), and emits `node_added` for each (`TestNodeCommandHandler.ts:100-163`). |

### 2.5 Attribute, Event, Command, and Subscription Commands

| Command | Request `args` Shape | Response `result` Shape | Implementation & Notes |
|---|---|---|---|
| `read_attribute` | `{ node_id: number \| bigint, attribute_path: string \| string[], fabric_filtered?: boolean }` | `AttributesData` (`{ [path: string]: unknown }`) | `fabric_filtered` defaults to `false`. Splits paths into batches of `9` (`batchSize = 9`) with `includeKnownVersions: true`. Throws `SDKStackError` (`7`) if the resulting `AttributesData` object is empty (`WebSocketControllerHandler.ts:1134-1148`, `ControllerCommandHandler.ts:1125-1174`). |
| `write_attribute` | `{ node_id: number \| bigint, attribute_path: string, value: unknown, timed_request_timeout_ms?: number \| null }` | `Array<{ Path: { EndpointId: number, ClusterId: number, AttributeId: number }, Status: number, ClusterStatus?: number }> \| null` | `attribute_path` must be `"<ep>/<cluster>/<attr>"` where cluster and attribute are concrete numbers and endpoint is a number or `"*"`. If `node_id` is a Group Node ID, endpoint must be `"*"`, `timed_request_timeout_ms` is forbidden, and response is `null`. For unicast, returns one entry per endpoint answered (`Status: 0` on success) (`WebSocketControllerHandler.ts:1260-1301`, `ControllerCommandHandler.ts:1517-1595`). |
| `device_command` | `{ node_id: number \| bigint, endpoint_id?: number \| null, cluster_id: number, command_name: string, payload: unknown, response_type?: unknown, timed_request_timeout_ms?: number \| null, interaction_timeout_ms?: number \| null }` | `unknown` (`null` if no response payload or groupcast) | Camelizes `command_name`, converts `payload` via `convertCommandDataToMatter`, coalesces identical concurrent invokes per connection (`dedupScope: connection`), and converts any response via `convertMatterToWebSocketNameBased`. Group Node IDs require `endpoint_id` absent/`null` and no timeouts (`WebSocketControllerHandler.ts:1334-1416`, `ControllerCommandHandler.ts:1656-1708`). |
| `batched_device_commands` *(also noted as `batched_device_command` in ticket)* | `{ node_id: number \| bigint, commands: Array<{ endpoint_id: number, cluster_id: number, command_name: string, payload?: unknown }>, timed_request_timeout_ms?: number \| null, interaction_timeout_ms?: number \| null }` | `BatchedCommandResult[]`: `Array<{ status: number, cluster_status?: number, response?: unknown }>` | Schema 14+. Wire command name in `APICommands` is `"batched_device_commands"` (`model.ts:681-693`, `WebSocketControllerHandler.ts:1418-1468`; `matter-rs-server` can also alias `"batched_device_command"`). Sends all commands in one `InvokeRequest` with `commandRef` per entry. Rejects empty list, group node IDs, WebRTC provider cluster (`0x0553`), or `commands.length > maxPathsPerInvoke`. Missing device response gets status `0xCC` (`NO_COMMAND_RESPONSE`) (`ControllerCommandHandler.ts:1610-1654`). |
| `read` | `InteractionReadArgs`: `{ node_id: number \| bigint, attribute_paths?: string[], event_paths?: Array<{ path: string }>, event_min?: number \| bigint, fabric_filtered?: boolean, data_version_filters?: Array<{ path: string, data_version: number }> }` | `InteractionReportData`: `{ attributes: AttributesData, events: MatterNodeEvent[], attribute_status?: Record<string, PathStatus>, event_status?: Record<string, PathStatus>, data_versions?: Record<string, number> }` | Schema 14+. Single unbatched Matter `Read` request. `fabric_filtered` defaults to `true`. Requires at least one attribute or event path; validates path syntax and ID ranges (`interactionArguments.ts:103-166`, `ControllerCommandHandler.ts:1182-1186, 1258-1312`). |
| `subscribe` | `Omit<InteractionReadArgs, "event_paths"> & { event_paths?: Array<{ path: string, is_urgent?: boolean }>, min_interval: number, max_interval: number, keep_subscriptions?: boolean }` | `InteractionReportData & { subscription_id: number }` | Schema 14+. Requires `--disable-auto-subscription` and node auto-subscription off. `min_interval` / `max_interval` in `0..65535` seconds (`max >= min`), `keep_subscriptions` default `false`. Returns priming report + `subscription_id`; subsequent reports arrive via `subscription_report` (`WebSocketControllerHandler.ts:1158-1215`, `ControllerCommandHandler.ts:1196-1256`). |
| `unsubscribe` | `{ node_id: number \| bigint, subscription_id: number }` | `null` | Schema 14+. Requires `--disable-auto-subscription` and that this connection owns `(node_id, subscription_id)` (`WebSocketControllerHandler.ts:1239-1256`). |
| `enable_auto_subscription` | `{ node_id: number \| bigint }` | `null` | Schema 14+. Requires `--disable-auto-subscription`. Enables the server's sustained subscription for `node_id` and awaits active status (up to 4m15s) (`WebSocketControllerHandler.ts:1258-1270`, `ControllerCommandHandler.ts:2475-2550`). |
| `disable_auto_subscription` | `{ node_id: number \| bigint }` | `null` | Schema 14+. Requires `--disable-auto-subscription`. Closes the server's sustained subscription for `node_id` (`WebSocketControllerHandler.ts:1258-1270`, `ControllerCommandHandler.ts:2475-2492`). |

### 2.6 ACL, Bindings, and ICD Management Commands

| Command | Request `args` Shape | Response `result` Shape | Implementation & Notes |
|---|---|---|---|
| `set_acl_entry` | `{ node_id: number \| bigint, entry: AccessControlEntry[] }` where `AccessControlEntry = { privilege: number, auth_mode: number, subjects: Array<number \| bigint> \| null, targets: Array<{ cluster: number \| null, endpoint: number \| null, device_type: number \| null }> \| null }` | `AttributeWriteResult[] \| null` (`[{ path: { endpoint_id: 0, cluster_id: 31, attribute_id: 0 }, status: number }]`) | Resolves controller's `currentFabricIndex` on peer, strips self-ACL subjects matching `node_id`, and writes `AccessControl.acl` (`0/31/0`) (`WebSocketControllerHandler.ts:2355-2358`, `ControllerCommandHandler.ts:2602-2652`). |
| `set_node_binding` | `{ node_id: number \| bigint, endpoint: number, bindings: BindingTarget[] }` where `BindingTarget = { node: number \| bigint \| null, group: number \| null, endpoint: number \| null, cluster: number \| null }` | `AttributeWriteResult[] \| null` (`[{ path: { endpoint_id: endpoint, cluster_id: 30, attribute_id: 0 }, status: number }]`) | Resolves `currentFabricIndex` and writes `Binding.binding` (`<endpoint>/30/0`) (`WebSocketControllerHandler.ts:2360-2367`, `ControllerCommandHandler.ts:2658-2680`). |
| `get_icd_state` | `{ node_id: number \| bigint }` | `IcdStateData`: `{ supported: boolean, lit_supported: boolean, registered: boolean, operating_mode: "SIT" \| "LIT" \| null, awake: boolean \| null, available: boolean \| null, next_expected_checkin: number \| null }` | Reads `IcdManagementClient` and `IcdClient` state on the node (`ControllerCommandHandler.ts:2565-2592`). |
| `register_icd` | `{ node_id: number \| bigint, allow_multi_admin?: boolean, ignored_vendors?: number[] }` | `IcdStateData` | Registers controller as ICD Check-In client; throws `ServerErrorCode.IcdMultiAdmin` (`100`) if other-vendor admins exist and `allow_multi_admin` is not true. Broadcasts `node_updated` (`WebSocketControllerHandler.ts:2095-2104`, `ControllerCommandHandler.ts:2434-2450`). |
| `unregister_icd` | `{ node_id: number \| bigint, force?: boolean }` | `IcdStateData` | Calls `icd.forget()` if `force: true` (local-only), else `icd.unregister()`. Broadcasts `node_updated` (`WebSocketControllerHandler.ts:2106-2111`, `ControllerCommandHandler.ts:2456-2459`). |
| `resync_icd` | `{ node_id: number \| bigint }` | `null` | Drops local ICD registration (`icd.forget()`) and cycles `autoSubscribe` `false` -> `true` to force re-registration (`ControllerCommandHandler.ts:2466-2486`). |

### 2.7 OTA Firmware Updates and Upload Ticket Commands

| Command | Request `args` Shape | Response `result` Shape | Implementation & Notes |
|---|---|---|---|
| `check_node_update` | `{ node_id: number \| bigint }` | `MatterSoftwareVersion \| null` where `MatterSoftwareVersion = { vid: number, pid: number, software_version: number, software_version_string: string, firmware_information?: string, min_applicable_software_version: number, max_applicable_software_version: number, release_notes_url?: string, update_source: "main-net-dcl" \| "test-net-dcl" \| "local" }` | Checks cached `SoftwareUpdateInfo` or queries `SoftwareUpdateManager.queryUpdates({ peerToCheck, includeStoredUpdates: true })`. Fails with `UpdateCheckError` (`10`) if OTA is disabled (`ControllerCommandHandler.ts:2686-2731`). |
| `update_node` | `{ node_id: number \| bigint, software_version: number \| string }` | `MatterSoftwareVersion \| null` | Parses `software_version` to integer, verifies node is connected and `0/42/2` (`UpdateState`) is `1` (Idle), checks update info, and triggers `SoftwareUpdateManager.forceUpdate`. Fails with `UpdateError` (`11`) (`ControllerCommandHandler.ts:2738-2787`). |
| `initiate_ota_upload` *(also noted as `reserve_ota_upload` / `cancel_ota_upload` in ticket/GLOSSARY)* | `{}` | `OtaUploadTicket`: `{ upload_id: string, expires_in: number, max_size: number }` | Schema 13+. Wire command name in `APICommands` is `"initiate_ota_upload"` (`model.ts:716-719`, `WebSocketControllerHandler.ts:766-768`, `OtaUploadRegistry.ts:127-156`). Sweeps expired tickets, enforces `maxInFlight` (default `5`), allocates a random 16-byte (32-hex) `upload_id` bound to normalized peer IP with `expires_in: 60` seconds and `max_size: 67108864` (64 MiB). Note: `matterjs-server` has no separate `cancel_ota_upload` WS command because unconsumed reservations automatically expire after 60s via `sweepExpired()` (`OtaUploadRegistry.ts:238-245`); `matter-rs-server` can support `initiate_ota_upload` and optionally alias `reserve_ota_upload` / `cancel_ota_upload`. |

### 2.8 Thread Diagnostics, Network Topology, and Time Synchronization

| Command | Request `args` Shape | Response `result` Shape | Implementation & Notes |
|---|---|---|---|
| `get_thread_border_routers` | `{}` | `BorderRouterEntry[]` | Schema 12+. Starts passive mDNS `_meshcop._udp` discovery, opts connection into `thread_diagnostics_updated`, and returns discovered **Thread Border Routers** (`WebSocketControllerHandler.ts:741-744`). |
| `get_thread_diagnostics` | `{ ext_pan_id?: string, force?: boolean }` | `ThreadDiagnosticsBatch \| ThreadDiagnosticsBatch[] \| null` | Schema 12+. Opts connection into `thread_diagnostics_updated`. Without `ext_pan_id`, triggers background refresh and returns cached batches serialized via `serializeBatch()`. With 16-hex `ext_pan_id`, awaits `getOrFetch` and returns one `ThreadDiagnosticsBatch` or `null` (`WebSocketControllerHandler.ts:2156-2179`). |
| `get_network_topology` | `{ refresh?: boolean }` | `NetworkTopology`: `{ collected_at: number, nodes: NetworkTopologyNode[], connections: NetworkTopologyConnection[] }` | Schema 13+. Opts connection into `network_topology_updated`. Attaches `#testNodeSource`, optionally refreshes Thread/Wi-Fi diagnostic tables from online nodes (`refresh: true`), and returns graph (`WebSocketControllerHandler.ts:2181-2191`, `model.ts:199-240`). |
| **Time Synchronization (`set_utc_time`, `set_time_zone`, `set_dst_offset`)** | Automatic via `TimeSyncManager` (`--enable-time-sync`) OR invoked via `device_command` on Endpoint `0`, Cluster `56` (`0x0038`, `TimeSynchronization`) | `device_command` returns `null` for `setUtcTime` / `setDstOffset`, and `{ dstOffsetRequired: boolean }` for `setTimeZone` | In `matterjs-server` (`packages/ws-controller/src/controller/timeSyncCommands.ts:52-108` and `TimeSyncManager.ts:1-345`), `set_utc_time`, `set_time_zone`, and `set_dst_offset` are not top-level `APICommands` keys; instead, `ControllerCommandHandler.#syncNodeTime` (`ControllerCommandHandler.ts:593-623`) invokes `TimeSynchronization` cluster (`56`) commands `setUtcTime({ utcTime, granularity: MillisecondsGranularity, timeSource: Admin })`, `setTimeZone({ timeZone: [{ offset, validAt, name }] })`, and (when `response.dstOffsetRequired` is true) `setDstOffset({ dstOffset: [{ offset, validStarting, validUntil }] })` on connect, every 24h (or host TZ offset change), on `timeFailure` event (`0/56/3`), and automatically on `INVALID_IN_STATE` during `turns:`/`stuns:` WebRTC offer setup. Clients can also invoke them directly via `device_command` (`cluster_id: 56`, `command_name: "setUtcTime" \| "setTimeZone" \| "setDstOffset"`). |

### 2.9 Camera WebRTC Streaming and Snapshot Commands (`camera_*` & `send_webrtc_provider_command`)

Defined in `packages/ws-client/src/models/model.ts:569-656` and `packages/ws-controller/src/camera/{cameraCommands.ts,webRtcProviderArguments.ts}`. All `camera_*` commands reject unknown argument keys with `ServerErrorCode.InvalidArguments` (`8`).

| Command | Request `args` Shape | Response `result` Shape | Implementation & Notes |
|---|---|---|---|
| `send_webrtc_provider_command` | `{ node_id: number \| bigint, endpoint_id: number, command_name: "ProvideOffer" \| "SolicitOffer" \| "ProvideAnswer" \| "ProvideIceCandidates", payload: Record<string, unknown> }` | `unknown` (`ProvideOfferResponse` / `SolicitOfferResponse` for session-establishing commands; `null` for `ProvideAnswer` / `ProvideIceCandidates`) | Schema 12+ (`ProvideAnswer`/`ProvideIceCandidates` added in schema 14). Opts connection into `webrtc_callback`. Matches payload keys with case/separators ignored (`canonicalKey`), drops `originatingEndpointId` (injected by server), reconciles `videoStreams`/`audioStreams` vs `videoStreamId`/`audioStreamId` for cluster revision `< 2`, and retries once after `#syncNodeTime` if a new session with `stuns:`/`turns:` fails with `INVALID_IN_STATE` (`WebSocketControllerHandler.ts:1488-1528`, `webRtcProviderArguments.ts:24-312`). |
| `camera_get_capabilities` | `{ node_id: number \| bigint, endpoint_id: number }` | `CameraCapabilitiesResult`: `{ features?: string[], privacy: { soft_recording_mode_enabled?: boolean, soft_livestream_mode_enabled?: boolean, hard_mode_on?: boolean }, video: { sensor?: CameraResolution, min_viewport?: CameraResolution, max_fps?: number, max_hdr_fps?: number, hdr_capable?: boolean, rate_distortion_points: CameraRateDistortionPoint[], codecs: string[] }, audio: { codecs: string[], channels?: number, sample_rates: number[], bit_depths: number[], two_way_talk_support?: string }, snapshot: { capabilities: CameraSnapshotCapability[] }, limits: { max_encoded_pixel_rate?: number, max_concurrent_encoders?: number, max_network_bandwidth?: number, supported_stream_usages: string[], stream_usage_priorities: string[] }, allocated: { video: CameraAllocatedVideoStream[], audio: CameraAllocatedAudioStream[], snapshot: CameraAllocatedSnapshotStream[] }, sessions: CameraWebRtcSession[] }` | Schema 14+. Read-only capability, privacy, stream allocation, and `CurrentSessions` inspection (`cameraCommands.ts:399-504`). Fails with `105` (`CameraNotSupported`) if AV Stream Management cluster (`0x0551`) is missing. |
| `camera_start_stream` | `{ node_id: number \| bigint, endpoint_id: number, stream_usage: string, sdp?: string, video?: CameraVideoHints \| false, audio?: CameraAudioHints \| false, ice_servers?: CameraIceServer[], ice_transport_policy?: string, metadata_enabled?: boolean, allow_eviction?: boolean, talkback?: boolean, client_session_key?: string }` | `CameraStartStreamResult`: `{ webrtc_session_id: number, mode: "solicit_offer" \| "provide_offer", video: CameraStartStreamVideoResult \| null, audio: CameraStartStreamAudioResult \| null, talkback: boolean }` | Schema 14+. `stream_usage` is `"LiveView" \| "Recording" \| "Analysis"` (case-insensitive; `"Internal"` refused). Computes SDP decode ceilings (`a=fmtp`), allocates/reuses/evicts streams across the 5-rung ladder, rewrites audio SDP direction when `talkback` is false, holds `webrtc_callback` and `camera_session_ended` via `StartingSessionSignalling` until response is sent (`WebSocketControllerHandler.ts:2010-2041`, `cameraCommands.ts:311-355, 506-567`). |
| `camera_stop_stream` | `{ node_id: number \| bigint, endpoint_id: number } & ({ webrtc_session_id: number } \| { client_session_key: string })` | `{ ended: boolean }` | Schema 14+. Ends the **Camera Stream Session** (`EndSession`) while keeping video/audio streams allocated for reuse. Cancels an in-flight `camera_start_stream` if called with its `client_session_key`. Returns `{ ended: false }` if device answers `NOT_FOUND` (`WebSocketControllerHandler.ts:2043-2050`). |
| `camera_provide_answer` | `{ node_id: number \| bigint, endpoint_id: number, webrtc_session_id: number, sdp: string }` | `null` | Schema 14+. Sends `ProvideAnswer` for a `solicit_offer` session (`WebSocketControllerHandler.ts:1531-1543`). |
| `camera_provide_ice_candidates` | `{ node_id: number \| bigint, endpoint_id: number, ice_candidates: WebRtcIceCandidate[] } & ({ webrtc_session_id: number } \| { client_session_key: string })` | `null` | Schema 14+. Sends `ProvideIceCandidates`. When using `client_session_key` while `camera_start_stream` is still in flight, queues up to 64 candidates (`MAX_QUEUED_ICE_CANDIDATES = 64`) and flushes them after the start response in UDP-sized batches (`ICE_CANDIDATES_BYTE_BUDGET = 1104` bytes) (`WebSocketControllerHandler.ts:1966-1985`, `startingSessionSignalling.ts:12-227`). |
| `camera_snapshot` | `{ node_id: number \| bigint, endpoint_id: number, max_resolution?: { width: number, height: number }, resolution?: { width: number, height?: number } \| { width?: number, height: number }, codec?: string, watermark_enabled?: boolean, osd_enabled?: boolean }` | `CameraSnapshotResult`: `{ data: string, codec: string, resolution: { width: number, height: number }, degraded: boolean, stream_id: number, provenance: "allocated" \| "reused" \| "adopted" }` | Schema 14+. Allocates or reuses a snapshot stream, invokes `CaptureSnapshot` with aspect-ratio-fitted resolution, and returns base64 image bytes (`WebSocketControllerHandler.ts:2052-2068`, `cameraCommands.ts:366-385, 569-578`). |
| `camera_release_stream` | `{ node_id: number \| bigint, endpoint_id: number, kind: "video" \| "audio" \| "snapshot", stream_id: number }` | `null` | Schema 14+. Deallocates a video, audio, or snapshot stream. Maps device `INVALID_IN_STATE` to error `104` (`CameraStreamInUse`) (`WebSocketControllerHandler.ts:2070-2074`, `cameraCommands.ts:387-397`). |

---

## 3. HTTP Routes and Server Endpoints

### 3.1 HTTP Listener & Upgrade Multiplexing (`WebServer.ts`)

- **Source**: `packages/matter-server/src/server/WebServer.ts:15-190`, `packages/matter-server/src/MatterServer.ts:226-248`
- **Binding**:
  - `listenAddresses: string[] | null` and `port: number` (default `5580`; `0` binds an OS-assigned port on the first TCP listener and shares that port across remaining TCP listeners).
  - Supports IPv4/IPv6 addresses, interface name expansion (`cli.ts:440-462`), and Unix domain socket paths (any address starting with `"/"`). Before binding a Unix socket, `removeStaleSocket()` (`WebServer.ts:152-177`) probes the path with `net.connect({ path })` and unlinks it only if it is a socket that returns `ECONNREFUSED`.
- **Unclaimed WebSocket Upgrade Fallback** (`WebServer.ts:46-64`):
  - Path-specific WebSocket handlers (`/ws` and `/ble`) use `WebSocketServer({ noServer: true })` and set `req._matterHandledUpgrade = true` when they claim a matching upgrade path.
  - `WebServer` attaches a fallback `server.on("upgrade", ...)` listener that runs on `setImmediate()`: if `!req._matterHandledUpgrade` and `!socket.destroyed`, it writes `"HTTP/1.1 404 Not Found\r\nConnection: close\r\n\r\n"` and destroys the socket.

### 3.2 `GET /ws` - Controller WebSocket Endpoint

- **Source**: `packages/ws-controller/src/server/WebSocketControllerHandler.ts:261-319`
- Matches `req.url?.split("?")[0] === "/ws"`.
- If the server is closing or shutting down (`#closed || #shuttingDown`), immediately closes the WebSocket with code `1001` (`"server shutting down"`).
- Otherwise creates a `WebSocketConnection`, registers observer groups, and asynchronously sends the initial `ServerInfoMessage` greeting via `connection.sendReliable(toBigIntAwareJson(response))`.

### 3.3 `GET /health` - Health Probe Endpoint

- **Source**: `packages/matter-server/src/server/HealthHandler.ts:13-43`, `packages/ws-controller/src/server/WebSocketControllerHandler.ts:226-233`
- Matches `req.url === "/health"`:
  - `GET /health` -> `200 OK` with `Content-Type: application/json`:
    ```json
    {
      "version": "1.1.7",
      "node_count": 12
    }
    ```
    where `node_count = realNodeCount + testNodeCount`. On internal error, responds `500` with `{"error": "Health check failed"}`.
  - Any other HTTP method on `/health` -> `405 Method Not Allowed` with header `Allow: GET` and empty body.

### 3.4 `POST /ota-upload/:ticketId` - OTA Firmware Upload Endpoint

- **Source**: `packages/matter-server/src/server/OtaUploadHandler.ts:16-237`, `packages/ws-controller/src/controller/OtaUploadRegistry.ts:18-303`
- Registered when `--disable-ota` is false (`MatterServer.ts:229-232`), adding `"/ota-upload"` to `StaticFileHandler`'s `reservedPrefixes`.
- Matches `path === "/ota-upload" || path.startsWith("/ota-upload/")` (where `path = req.url?.split("?")[0]`):
  - **Method check**: Non-`POST` requests drain the request stream (`req.resume()`) and return `405 Method Not Allowed` with `Allow: POST`.
  - **Shutdown check**: If `#shuttingDown` is true, returns `503 Service Unavailable` with `{"error": "Server is shutting down"}`.
  - **Path parameter validation**: Must match `/^\/ota-upload\/([0-9a-f]{32})$/`. Otherwise returns `404 Not Found` with `{"error": "Upload id missing; request one via the initiate_ota_upload command"}`.
  - **Reservation claim (`OtaUploadRegistry.claim`)**:
    - Verifies `uploadId` exists, has not been consumed (`reservation.consumed === false`), has not expired (`RESERVATION_TTL_MS = 60_000` ms from `initiate_ota_upload`), and matches the normalized client IP (`normalizePeer` maps `"127.0.0.1"`, `"::1"`, and `"::ffff:127.0.0.1"` to `"loopback"`).
    - Marks `reservation.consumed = true` immediately upon claim (single-use before streaming begins).
    - Any claim failure throws `ServerError.otaUploadError(...)` (`code: 101`), which `OtaUploadHandler` answers with `400 Bad Request`:
      ```json
      {
        "error_code": 101,
        "message": "Unknown OTA upload id"
      }
      ```
  - **Size enforcement (`maxSizeBytes`, default 64 MiB)**:
    - Checks `Content-Length` header upfront and counts bytes during `pipeline()` streaming to `<tempDir>/<uploadId>.ota` (opened with `flags: "wx"` / `O_EXCL`).
    - If exceeded, responds `413 Payload Too Large` with `{"error": "Firmware image exceeds the 64 MB limit"}` and arms a 10-second socket destroy deadline (`DISCARD_TIMEOUT_MS = 10_000`).
  - **Completion & cleanup (`completeOtaUpload` & `release`)**:
    - Validates and imports the `.ota` file into the OTA store (`controller.storeOtaImage`), invalidates cached updates for `(info.vid, info.pid)`, deletes the staged file and reservation slot (`release(uploadId)`), and responds `200 OK` with `MatterSoftwareVersion` (`update_source: "local"`).
    - Corrupt images or store failures throw `ServerError.otaUploadError(...)` -> `400 Bad Request` `{"error_code": 101, "message": "..."}` (with filesystem paths sanitized to `"<staged upload>"` / `"<path>"`). Unexpected non-`ServerError` exceptions return `500 Internal Server Error` `{"error": "Failed to store OTA image"}`.

### 3.5 `GET /ble` - Remote BLE Proxy WebSocket Endpoint

- **Source**: `packages/ble-proxy/src/BleProxyHandler.ts:43-286`, `packages/ble-proxy/src/BleProxyConnection.ts:51-323`, `packages/ble-proxy/src/BleProxyProtocol.ts:1-294`
- Registered when `--ble-proxy` (`BLE_PROXY=true`) is passed (`MatterServer.ts:183-186, 233-235`).
- Upgrades WebSocket requests where `req.url?.split("?")[0] === "/ble"` and sets `req._matterHandledUpgrade = true`.
- **Handshake Lifecycle**:
  1. Server starts a 10-second `HANDSHAKE_TIMEOUT` timer (`BleProxyConnection.ts:51, 95-101`). If it expires before handshake completes, server closes with WebSocket code `4001` (`"Handshake timeout"`).
  2. Client must send text frame `{"type": "hello", "version": 1}`. Any other first message closes with `4002` (`"Expected hello message"`).
  3. If `hello.version !== 1` (`BLE_PROXY_PROTOCOL_VERSION`), server sends `{"type": "hello_response", "version": 1, "error": "unsupported_version", "message": "..."}` and closes with `4003` (`"Unsupported protocol version"`).
  4. On match, server replies `{"type": "hello_response", "version": 1}`, starts a 15-second ping timer (`PING_INTERVAL = Seconds(15)`) with a 45-second liveness timeout (`LIVENESS_TIMEOUT = Seconds(45)`), and syncs any active scan (`start_scan`).
- **Command / Event / Binary Frame Wire Protocol**:
  - **Server -> Client Commands** (`CommandMessage`, 60s `COMMAND_TIMEOUT`, `id` rolls over at `0xffff`):
    `{ "id": number, "command": "start_scan" | "stop_scan" | "connect" | "disconnect" | "discover_services" | "discover_characteristics" | "read_characteristic" | "write_characteristic" | "subscribe_characteristic" | "write_and_subscribe" | "unsubscribe_characteristic" | "request_mtu", "args"?: ... }`
  - **Client -> Server Responses** (`ResponseMessage`):
    `{ "id": number, "success": true, "result"?: ... }` or `{ "id": number, "success": false, "error": BleProxyErrorCode, "message": string }`
  - **Client -> Server Events** (`EventMessage`):
    `{ "event": "device_discovered" | "disconnected" | "scan_stopped" | "characteristic_notification", "data": ... }`
  - **Binary Frames** (3-byte header `[opcode: u8, connection_handle: u16 BE, payload: u8[]]`):
    - `0x01` (`WriteData`, Server -> Client): write payload to active BTP write characteristic (C1).
    - `0x02` (`Notification`, Client -> Server): notification/indication payload from subscribed characteristic (C2).
    - `0x03` (`ReadResponse`, Client -> Server): read characteristic payload.
  - **Multi-Proxy Peripheral Ownership**: `BleProxyHandler` tracks `address -> { owner, seers, lastReportedAt }` (`OWNER_MAX_AGE = Minutes(15)`). If the owning proxy disconnects, ownership seamlessly fails over to another connected proxy in `seers` (`BleProxyHandler.ts:144-160, 268-284`).

### 3.6 Static Dashboard Assets & Production-Mode Detection (`StaticFileHandler.ts`)

- **Source**: `packages/matter-server/src/server/StaticFileHandler.ts:16-80`
- Registered unless `--disable-dashboard` (`DISABLE_DASHBOARD=true`) is set (`MatterServer.ts:236-240`).
- **Reserved Prefixes**: `#reservedPrefixes = ["/ws", "/health", ...reservedPrefixes]` (which includes `"/ota-upload"` when OTA is enabled). Any request whose path equals a reserved prefix or starts with `${prefix}/` is ignored by `StaticFileHandler` so the dedicated handler answers it (and if a feature like `/ota-upload` is disabled, it is omitted from `reservedPrefixes` so `StaticFileHandler` returns a clean 404 instead of hanging the socket).
- **Production-Mode Injection**:
  - When serving `GET /` or `GET /index.html`, reads `index.html` from the dashboard web root and caches it in `#indexHtml`.
  - When `productionMode === true` (`--production-mode` or `PRODUCTION_MODE=true`, `cli.ts:392-399`), injects:
    ```html
    <script>window.__MATTERJS_PRODUCTION_MODE__ = true;</script>
    ```
    immediately before `</head>` (`StaticFileHandler.ts:62-73`), instructing the web dashboard to auto-connect to the server without prompting for a URL when behind a reverse proxy.

---

## 4. Connection Lifecycle, Serialization, Backpressure, and Deduplication

### 4.1 Thread Diagnostics Serialization (`serializeBatch.ts`)

- **Source**: `packages/ws-controller/src/server/serializeBatch.ts:15-106`
- `serializeBatch(batch: ThreadDiagnosticsBatch, expiresIn?: Duration): ThreadDiagnosticsBatchWire` converts internal OpenThread diagnostic TLVs into the schema 12+ wire representation:
  - Uppercases `extPanIdHex` and all binary TLV fields (`extMacAddress`, `networkData`, `ipv6Addresses[]`, `eui64`, `unknown[].value`) via `Bytes.toHex(bytes).toUpperCase()`.
  - Maps `mode.fullThreadDevice` (and `childTable[].mode.fullThreadDevice`) to wire key `ftd` alongside `rxOnWhenIdle` and `fullNetworkData`.
  - Copies `mleCounters` (64-bit millisecond role timers serialized as unquoted integers via `toBigIntAwareJson`), `macCounters`, `connectivity`, `route64`, `leaderData`, `batteryLevel`, `supplyVoltage`, and vendor strings.
  - Includes `partialReason` if defined (`"petition_rejected" | "dtls_failed" | "border_router_unreachable" | "no_credentials" | "no_source" | "rest_unreachable" | "rest_protocol" | "timeout" | "in_progress" | "meshcop_no_responses_yet" | "rest_no_responses_yet"`).
  - Includes relative `expiresInMs: Millis.of(expiresIn)` when the batch has a finite remaining cache TTL so clients with skewed clocks can expire stale snapshots locally.

### 4.2 Adaptive WebSocket Backpressure & Keepalive (`WebSocketConnection.ts`)

- **Source**: `packages/ws-controller/src/server/WebSocketConnection.ts:24-316`
- Each `/ws` client is wrapped in a `WebSocketConnection` managing two send modes (`"direct"` and `"queued"`):
  1. **Dynamic High-Water Mark**:
     - Floor: `DEFAULT_HIGH_WATER = 1_048_576` bytes (1 MiB).
     - Ceiling: `DEFAULT_HIGH_WATER_CEILING = 50 * 1_048_576` bytes (50 MiB).
     - Every frame sent ratchets `#highWater` up to `min(highWaterCeiling, 2 * Buffer.byteLength(frame))` so a single large `start_listening` node dump does not trip backpressure by itself.
     - When `ws.bufferedAmount > #highWater` in `"direct"` mode, the connection transitions to `"queued"` mode.
  2. **Three Delivery Policies**:
     - `sendReliable(frame)`: Always sent immediately via `#directSend(frame)`, bypassing the queue (`ServerInfoMessage`, command responses, `server_info_updated`, `subscription_ended`, `webrtc_callback`, `camera_session_ended`, `camera_stream_evicted`).
     - `sendOrdered(frame, { droppable })`: Sent immediately in `"direct"` mode; enqueued with key `seq:${#seq++}` in `"queued"` mode.
       - `droppable: true` (default: `node_event`, `subscription_report`): Dropped oldest-first when `#outbox.size > cap`.
       - `droppable: false` (`policy: "pinned"`: `node_added`, `node_removed`, `endpoint_added`, `endpoint_removed`): Never dropped. If `#pinnedCount > cap`, the connection is terminated via `ws.terminate()` so the client reconnects and resyncs via `start_listening`.
     - `sendCoalescable(key, build)`: Latest-wins per key (`attr:${nodeId}/${pathStr}`, `node:${nodeId}`, `thread:${extPanIdHex}`, `network_topology`), retaining the first occurrence's map insertion order and invoking `build()` lazily at drain time.
  3. **Outbox Cap, Byte-Window Drain, Watchdog, and Keepalive**:
     - Outbox cap: `cap = Math.max(DEFAULT_CAP_BASE /* 1000 */, nodeCount * DEFAULT_CAP_PER_NODE /* 20 */)`.
     - Drain loop keeps frames in flight while `#inFlightCount === 0 || ws.bufferedAmount < #highWater`. When `#outbox.size === 0 && #inFlightCount === 0`, transitions back to `"direct"` mode.
     - **Watchdog**: `DEFAULT_WATCHDOG = Minutes(5)`. Armed while `#inFlightCount > 0` and reset on each socket flush callback; terminates the connection if no flush completes for 5 minutes.
     - **Keepalive**: `DEFAULT_KEEPALIVE = Seconds(30)`. Sends `ws.ping()` every 30s. Resets `#unansweredPings` on any `"pong"`, `"message"`, or while in `"queued"` mode; terminates the connection after `MAX_UNANSWERED_PINGS = 3` unanswered pings.

### 4.3 `node_updated` Coalescing & `endpoint_added` Ordering

- **Controller-level debounce** (`ControllerCommandHandler.ts:152-155, 761-805`): Structure and basic-information updates arm a per-node timer (`NODE_UPDATE_DEBOUNCE = Seconds(2)`, extended on incoming subscription report batches up to `NODE_UPDATE_MAX_DEFERRAL = Seconds(10)`) before rebuilding the **Attribute Cache** and emitting `nodeStructureChanged` followed by any queued `nodeEndpointAdded` events.
- **Connection-level microtask batching** (`WebSocketControllerHandler.ts:360-427`): Multiple `node_updated` triggers within the same tick (`nodeAvailabilityChanged`, `nodeStructureChanged`, lazy cache populate) are collected in `pendingNodeUpdated` and flushed once via `setImmediate(flushNodeUpdated)`. If `nodeEndpointAdded` fires for `nodeId`, `flushNodeUpdatedFor(nodeId)` flushes that node's `node_updated` immediately before sending `endpoint_added` so the client's node model already contains the new endpoint.

### 4.4 Concurrent Invoke Deduplication

- **Source**: `packages/ws-controller/src/controller/ControllerCommandHandler.ts:313, 1656-1708`, `packages/ws-controller/src/server/WebSocketControllerHandler.ts:1371-1380`, `packages/ws-controller/src/types/CommandHandler.ts:49-53`
- `ControllerCommandHandler` maintains `#inFlightInvokes = new WeakMap<object, Map<string, Promise<unknown>>>()`.
- When `WebSocketControllerHandler.#handleDeviceCommand` dispatches a unicast `device_command`, it passes `dedupScope: connection` (the `WebSocketConnection` object reference, never the recycled short `connId` string).
- `ControllerCommandHandler.handleInvoke` validates and converts the command arguments first, then constructs:
  ```text
  dedupKey = "${nodeId}:${endpointId}:${clusterId}:${commandName}:${timedInteractionTimeoutMs ?? ""}:${interactionTimeoutMs ?? ""}:${serializedData}"
  ```
- If `inFlight.get(dedupKey)` exists for that `dedupScope`, the duplicate call logs a warning and awaits the existing in-flight `Promise<unknown>`, which is cleaned up in `.finally(() => inFlight.delete(dedupKey))`. Commands from different WebSocket connections (different `dedupScope` objects), groupcasts (`handleGroupInvoke`), and `batched_device_commands` are never coalesced.
