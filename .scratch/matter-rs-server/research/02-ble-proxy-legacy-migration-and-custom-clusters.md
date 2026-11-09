# Survey: BLE Proxy Protocol, Legacy Data Migration, Custom Clusters, and Background Services in `matterjs-server`

Primary source repository: `matter-js/matterjs-server` at commit `0bd06f222a3d51415980022c5f207705de57b8aa` (with `@matter/thread-br-client` inspected in `matter-js/matter.js` at commit `8035cfb405e421a1bc3d8f5bf9c0d60e9b9e5139`).

---

## 1. `/ble` WebSocket BLE Proxy Protocol and Transport Layer

The **BLE Proxy** subsystem (`docs/ble-proxy-protocol.md` and `packages/ble-proxy/src/*`) allows a **Matter Server** to perform Bluetooth Low Energy (BLE) Central operations and **BTP (Bluetooth Transport Protocol)** commissioning through one or more remote BLE proxy clients (such as Home Assistant with local adapters or ESPHome BLE proxies) connected over a WebSocket endpoint on `/ble`.

### 1.1 Endpoint Registration and Mode Selection

- **CLI flags** (`packages/matter-server/src/cli.ts:74-75, 290-303`, `packages/matter-server/src/MatterServer.ts:75-85, 169-174`):
  - `--ble-proxy` (env `BLE_PROXY`, default `false`) enables BLE Proxy mode (`env.vars.set("ble.enable", true)`).
  - If both `--ble-proxy` and `--bluetooth-adapter` are passed, `--ble-proxy` wins and logs a warning (`MatterServer.ts:76-78`).
  - Before `MatterController.create()` is called, `MatterServer.ts:171-174` instantiates `BleProxyHandler`, wraps it in `new ProxyBle(bleProxyHandler, env)`, and registers it on the root environment (`env.set(Ble, ...)`).
  - In `MatterController.ts:55-72`, `loadBleSupport()` skips importing `@matter/nodejs-ble` when `bleProxyEnabled` is `true`.
- **HTTP upgrade handling** (`packages/ble-proxy/src/BleProxyHandler.ts:74-119`):
  - `BleProxyHandler.register(server)` attaches an `upgrade` listener to the Node.js `http.Server` (supports multi-bind across multiple listen addresses).
  - When `req.url?.split("?")[0] === "/ble"`, it sets `req._matterHandledUpgrade = true` and upgrades the socket via `ws.WebSocketServer({ noServer: true })`.
  - Only Central mode is supported; `ProxyBle.peripheralInterface` throws `ImplementationError("BLE Proxy only supports central mode, not peripheral")` (`packages/ble-proxy/src/ProxyBle.ts:34-36`).

### 1.2 Handshake and Protocol Version Negotiation

Source: `docs/ble-proxy-protocol.md:67-111`, `packages/ble-proxy/src/BleProxyProtocol.ts:12-27`, `packages/ble-proxy/src/BleProxyConnection.ts:57, 94-108, 198-230`.

- **Protocol Version Constant**: `BLE_PROXY_PROTOCOL_VERSION = 1` (`BleProxyProtocol.ts:14`).
- **Handshake Timeout**: `HANDSHAKE_TIMEOUT = Seconds(10)` (`BleProxyConnection.ts:57`). If the client does not complete the handshake within 10 seconds of WebSocket connection establishment, the server closes the WebSocket with code `4001` (`"Handshake timeout"`, `BleProxyConnection.ts:98`).
- **Pre-Handshake Enforcement**:
  - Any non-JSON text frame before handshake is logged and ignored (`BleProxyConnection.ts:175-180`).
  - Any JSON message before handshake whose `type !== "hello"` causes the server to close the WebSocket with code `4002` (`"Expected hello message"`, `BleProxyConnection.ts:201`).
  - Any binary frame received before handshake completion is logged and dropped (`BleProxyConnection.ts:251-254`).
  - Outbound `sendCommand()` or `sendBinaryFrame()` calls before `this.connected` (`#handshakeComplete && #ws.readyState === WebSocket.OPEN`) throw `Error("BLE proxy client not connected")` (`BleProxyConnection.ts:130, 141-143, 166-168`).
- **Client -> Server `hello`**:
  ```json
  {
    "type": "hello",
    "version": 1
  }
  ```
- **Server -> Client `hello_response` (Success)**:
  ```json
  {
    "type": "hello_response",
    "version": 1
  }
  ```
  Upon sending a successful `hello_response`, the server marks `#handshakeComplete = true`, starts the liveness ping timer, and emits `handshakeCompleted` (`BleProxyConnection.ts:224-228`).
- **Server -> Client `hello_response` (Version Mismatch)**:
  If `hello.version !== BLE_PROXY_PROTOCOL_VERSION`, the server sends:
  ```json
  {
    "type": "hello_response",
    "version": 1,
    "error": "unsupported_version",
    "message": "Server supports protocol version 1, client sent version <N>"
  }
  ```
  and immediately closes the WebSocket with code `4003` (`"Unsupported protocol version"`, `BleProxyConnection.ts:208-221`).

### 1.3 Ping/Pong Keepalive and Liveness Detection

Source: `docs/ble-proxy-protocol.md:56-65`, `packages/ble-proxy/src/BleProxyConnection.ts:67-69, 102-112, 273-286`.

- `PING_INTERVAL = Seconds(15)` (15,000 ms).
- `LIVENESS_TIMEOUT = Seconds(45)` (45,000 ms).
- `#lastSeen` is updated on every incoming WebSocket `"pong"` frame and every incoming `"message"` (text or binary) (`BleProxyConnection.ts:102-107`).
- Every 15 seconds after handshake completion, the periodic timer checks `Time.nowUs - #lastSeen`:
  - If silence exceeds 45 seconds (`LIVENESS_TIMEOUT`), the server logs a warning, calls `#ws.terminate()`, and runs `#cleanup()` (rejecting all pending commands with `"BLE proxy client disconnected"` and emitting `closed`). Because the check runs on the 15-second ping cadence, a dead client is dropped between 45 and 60 seconds after its last activity.
  - Otherwise, the server sends a WebSocket control ping frame (`#ws.ping()`).

### 1.4 Multi-Client Hub, Peripheral Ownership, Handover, and Expiry

Source: `docs/ble-proxy-protocol.md:36-54`, `packages/ble-proxy/src/BleProxyHandler.ts:29-31, 41-68, 148-281`.

Contrary to a single-socket replacement model, `BleProxyHandler` acts as a multi-client hub that accepts any number of concurrent `/ble` proxy connections (`#connections = new Set<BleProxyConnection>()`):
- **Connection IDs**: Each connection gets a rolling 16-bit hex ID prefixed with `ble` (`ble0`, `ble1`, ..., `bleffff`, `BleProxyConnection.ts:49-53`).
- **Broadcast Scanning**:
  - `startScan(args)` sets `#scanActive = true`, saves `#scanArgs = args`, adds every connected client to `#scanning`, and broadcasts `start_scan` in parallel (`BleProxyHandler.ts:169-186`).
  - Late-joining clients: When a new client completes its handshake while `#scanActive` is `true`, `#onHandshakeCompleted` immediately adds it to `#scanning` and sends `start_scan` with `#scanArgs` (`BleProxyHandler.ts:209-218`).
  - If a client rejects `start_scan` with `already_scanning`, it stays in `#scanning`; any other error removes it from `#scanning` (`BleProxyHandler.ts:228-237`).
  - `stopScan()` sets `#scanActive = false`, records `#scanStoppedAt = Time.nowUs`, sends `stop_scan` to all connected clients (ignoring `not_scanning` errors), and clears `#scanning` (`BleProxyHandler.ts:188-207`).
  - Aggregate `scanStopped`: When a client sends a `scan_stopped` event or disconnects, `#markNotScanning` removes that client from `#scanning`. Only when `#scanning.size === 0` does `BleProxyHandler` emit aggregate `scanStopped` to `ProxyBleClient` (`BleProxyHandler.ts:240-247`).
- **Per-Peripheral Ownership and Handover**:
  - `#owners` maps `address -> { owner: BleProxyConnection, seers: Set<BleProxyConnection>, lastReportedAt: Timestamp }` (`BleProxyHandler.ts:56-59`).
  - First-reporter wins: When `device_discovered` arrives for `data.address`, if no entry exists, that connection becomes `owner` and is added to `seers` (`BleProxyHandler.ts:249-253`).
  - Duplicate reports: If an entry already exists, the reporting connection is added to `entry.seers`, `entry.lastReportedAt` is updated, and if the previous `entry.owner` is no longer connected (`!entry.owner.connected`), ownership transfers immediately to the reporting connection (`BleProxyHandler.ts:254-259`).
  - Disconnect handover: When a connection closes (`#onConnectionClosed`, `BleProxyHandler.ts:276-291`), it is removed from `entry.seers` across all peripherals. For any peripheral where `entry.owner === connection`, ownership is reassigned to the first remaining connected connection in `entry.seers` (`#connectedSeer(entry.seers)`). If no connected seer remains, the peripheral entry is deleted from `#owners`.
  - Lazy handover on lookup: `getOwner(address)` (`BleProxyHandler.ts:152-161`) also checks `if (!entry.owner.connected)` and promotes a connected seer if a close event has not been processed yet.
  - Ownership expiry: `OWNER_MAX_AGE = Minutes(15)` (`BleProxyHandler.ts:29`). When a new scan starts (`startScan()` when `!#scanActive`), `#forgetUnreportedOwners()` (`BleProxyHandler.ts:266-274`) checks whether `now - #scanStoppedAt > 15 minutes`; if so, any peripheral whose `now - lastReportedAt > 15 minutes` is purged from `#owners`.
- **Pre-Scan Connection Wait**:
  - In `ProxyBleClient.startScanning()` (`packages/ble-proxy/src/ProxyBleClient.ts:68-92`), if `!#handler.connected` (no proxy client has completed the handshake yet), the scanner waits up to `SCAN_CONNECT_WAIT = Seconds(30)` (30,000 ms) for `connectionEstablished` before throwing `BleError("BLE proxy client did not connect within 30000ms - cannot start scan")`.

### 1.5 JSON Command, Response, and Event Envelopes

Source: `docs/ble-proxy-protocol.md:113-175`, `packages/ble-proxy/src/BleProxyProtocol.ts:29-203`, `packages/ble-proxy/src/BleProxyConnection.ts:65, 136-163`.

- **Command Timeout**: `COMMAND_TIMEOUT = Seconds(60)` (60,000 ms, `BleProxyConnection.ts:65`).
- **Command ID Allocation**: Monotonically increasing integer starting at `0`, rolling over with `(#nextCommandId + 1) & 0xffff` (0..65535, `BleProxyConnection.ts:83, 146-147`).
- **Command Envelope (Server -> Client)**:
  ```json
  {
    "id": 0,
    "command": "<BleProxyCommandName>",
    "args": { ... }
  }
  ```
  (`args` is omitted when `undefined`, such as for `stop_scan`.)
- **Response Envelope (Client -> Server)**:
  - Success:
    ```json
    {
      "id": 0,
      "success": true,
      "result": { ... }
    }
    ```
  - Error:
    ```json
    {
      "id": 0,
      "success": false,
      "error": "<BleProxyErrorCode>",
      "message": "<human-readable detail>"
    }
    ```
    Rejected as `BleProxyCommandError(code, detail)` (`BleProxyProtocol.ts:229-237`).
- **Event Envelope (Client -> Server)**:
  ```json
  {
    "event": "<BleProxyEventName>",
    "data": { ... }
  }
  ```

### 1.6 Complete Command Catalog

Source: `docs/ble-proxy-protocol.md:177-416`, `packages/ble-proxy/src/BleProxyProtocol.ts:31-180`.

| Command (`BleProxyCommand`) | `args` Fields | `result` Fields | Specific Error Codes | Notes & Matter Usage |
|---|---|---|---|---|
| `"start_scan"` | `service_uuids?: string[]` (default `[]`), `allow_duplicates?: boolean` (default `true`) | `{}` / `void` | `bluetooth_unavailable`, `already_scanning` | `ProxyBleClient` sends `{ service_uuids: ["fff6"], allow_duplicates: false }` (`ProxyBleClient.ts:90`). |
| `"stop_scan"` | omitted (`undefined`) | `{}` / `void` | `not_scanning` | Broadcast to all connected proxy clients. |
| `"connect"` | `address: string` (MAC e.g. `"AA:BB:CC:DD:EE:FF"`), `timeout?: number` (ms, default `30000`) | `connection_handle: number` (uint16, client-scoped), `mtu: number` (negotiated ATT MTU) | `device_not_found`, `connection_failed`, `already_connected`, `timeout` | Sent only to `getOwner(peripheralAddress)` (`ProxyBleChannel.ts:85-97`). |
| `"disconnect"` | `connection_handle: number` | `{}` / `void` | `not_connected` | Sent on BTP session close or connect-failure cleanup (`ProxyBleChannel.ts:242, 294`). |
| `"discover_services"` | `connection_handle: number` | `services: Array<{ uuid: string }>` | `not_connected`, `discovery_failed` | Server searches for Matter service UUID (`0000FFF6-0000-1000-8000-00805F9B34FB` / `"fff6"`, `ProxyBleChannel.ts:110-118`). |
| `"discover_characteristics"` | `connection_handle: number`, `service_uuid: string` | `characteristics: Array<{ uuid: string, properties: string[] }>` (`"read"`, `"write"`, `"write-without-response"`, `"notify"`, `"indicate"`) | `not_connected`, `service_not_found`, `discovery_failed` | Server resolves C1, C2, and optional C3 UUIDs (`ProxyBleChannel.ts:121-143`). |
| `"read_characteristic"` | `connection_handle: number`, `characteristic_uuid: string` | `value: string` (base64) or binary frame `0x03` | `not_connected`, `characteristic_not_found`, `read_failed` | Used for C3 when `hasAdditionalAdvertisementData` is true (`ProxyBleChannel.ts:146-152`). Must never be called on a subscribed characteristic (C2). |
| `"write_characteristic"` | `connection_handle: number`, `characteristic_uuid: string`, `value: string` (base64), `response?: boolean` (default `false`; C1 requires `true`) | `{}` / `void` | `not_connected`, `characteristic_not_found`, `write_failed` | Sets the active write characteristic context for binary `0x01` frames. |
| `"subscribe_characteristic"` | `connection_handle: number`, `characteristic_uuid: string` | `{}` / `void` | `not_connected`, `characteristic_not_found`, `subscribe_failed`, `notify_not_supported` | Sets the active notify characteristic context for binary `0x02` frames. |
| `"write_and_subscribe"` | `connection_handle: number`, `write_uuid: string`, `write_value: string` (base64), `write_response?: boolean`, `subscribe_uuid: string` | `{}` / `void` | `not_connected`, `characteristic_not_found`, `write_failed`, `subscribe_failed`, `notify_not_supported` | Atomic write to `write_uuid` (C1, `write_response: true`), await GATT Write Response, then enable CCCD on `subscribe_uuid` (C2) without an intervening WS round-trip (`ProxyBleChannel.ts:194-200`). |
| `"unsubscribe_characteristic"` | `connection_handle: number`, `characteristic_uuid: string` | `{}` / `void` | `not_connected`, `characteristic_not_found`, `not_subscribed` | Tears down notifications on a subscribed characteristic. |
| `"request_mtu"` | `connection_handle: number`, `mtu: number` | `mtu: number` (actual negotiated MTU) | `not_connected`, `mtu_request_failed` | Optional explicit ATT MTU negotiation. |

### 1.7 Complete Event Catalog

Source: `docs/ble-proxy-protocol.md:418-496`, `packages/ble-proxy/src/BleProxyProtocol.ts:48-55, 134-159`, `packages/ble-proxy/src/ProxyBleClient.ts:107-147`.

1. **`"device_discovered"`**:
   ```ts
   interface DeviceDiscoveredData {
       address: string;
       name?: string;
       rssi?: number;
       connectable: boolean;
       service_data?: Record<string, string>; // UUID -> base64
       manufacturer_data?: Record<string, string>; // manufacturer ID -> base64
       service_uuids?: string[];
   }
   ```
   - `ProxyBleClient.#handleDeviceDiscovered` (`ProxyBleClient.ts:107-147`) decodes all `service_data` entries from base64, checks `MatterBle.isServiceUuid(uuid)` (matching `"fff6"`, `"FFF6"`, dashed 128-bit, or compact 32-hex 128-bit), ignores devices where `!connectable` or `matterServiceData === undefined || matterServiceData.length !== 8`, and forwards valid 8-byte Matter BLE advertisements to `ProxyBleScanner` (which extends `matter.js`'s `BleScanner`).
2. **`"disconnected"`**:
   ```ts
   interface DisconnectedData {
       connection_handle: number;
       reason?: string;
   }
   ```
   - Handled in `ProxyBleChannel.ts:264-276`: marks the `ProxyBleChannel` disconnected and closes the BTP session.
3. **`"scan_stopped"`**:
   ```ts
   interface ScanStoppedData {
       reason: string; // e.g. "adapter_off", "proxy_disconnected"
   }
   ```
   - Per-client notification; `BleProxyHandler` removes the client from `#scanning` and only notifies `ProxyBleClient` when no scanning clients remain (`BleProxyHandler.ts:224-225, 240-247`).
4. **`"characteristic_notification"`**:
   ```ts
   interface CharacteristicNotificationData {
       connection_handle: number;
       characteristic_uuid: string;
       value: string; // base64
   }
   ```
   - JSON alternative to binary frame `0x02` for infrequent notifications.

### 1.8 Binary Frames and BTP Channel Lifecycle (C1, C2, C3, MTU)

Source: `docs/ble-proxy-protocol.md:498-629`, `packages/ble-proxy/src/BleProxyProtocol.ts:239-280`, `packages/ble-proxy/src/ProxyBleChannel.ts:27-302`.

- **Binary Frame Layout** (`BINARY_FRAME_HEADER_SIZE = 3` bytes minimum):
  ```
  Byte 0:      opcode (uint8)
  Bytes 1..2:  connection_handle (uint16 big-endian: (data[1] << 8) | data[2])
  Bytes 3..N:  payload (raw bytes)
  ```
- **Binary Frame Opcodes (`BinaryFrameOpcode`)**:
  - `0x01` (`WriteData`, Server -> Client): Write raw payload to the active write characteristic (C1: `18EE2EF5-263D-4559-959F-4F9C429F9D11`) established by `write_and_subscribe` or `write_characteristic`. Must use ATT Write Request (with response).
  - `0x02` (`Notification`, Client -> Server): Notification/indication payload from the active subscribed characteristic (C2: `18EE2EF5-263D-4559-959F-4F9C429F9D12`) established by `write_and_subscribe` or `subscribe_characteristic`.
  - `0x03` (`ReadResponse`, Client -> Server): Binary response payload for the most recent `read_characteristic` command on `connection_handle`.
- **UUID Normalization** (`toCanonicalUuid` in `ProxyBleChannel.ts:41-54`):
  - Uppercases input; if length is 32 hex chars without dashes (e.g. `@stoprocent/noble` format), inserts dashes as `8-4-4-4-12` to match:
    - Matter BLE Service: `0000FFF6-0000-1000-8000-00805F9B34FB` (short: `fff6`)
    - C1 (BTP write): `18EE2EF5-263D-4559-959F-4F9C429F9D11`
    - C2 (BTP notify/indicate): `18EE2EF5-263D-4559-959F-4F9C429F9D12`
    - C3 (Additional commissioning data read): `18EE2EF5-263D-4559-959F-4F9C429F9D13`
- **BTP Channel Open Sequence (`ProxyBleCentralInterface.openChannel`, `ProxyBleChannel.ts:69-301`)**:
  1. Resolve owning `BleProxyConnection` via `this.#handler.getOwner(peripheralAddress)`.
  2. Send `connect { address: peripheralAddress }` -> receive `{ connection_handle, mtu: peripheralMtu }`. Compute `mtu = MatterBle.btpSegmentSizeFromAttMtu(peripheralMtu ?? 0)`.
  3. Send `discover_services { connection_handle }` -> find service matching `MatterBle.isServiceUuid(s.uuid)`.
  4. Send `discover_characteristics { connection_handle, service_uuid: matterService.uuid }` -> match canonical UUIDs for `c1Uuid`, `c2Uuid`, and optional `c3Uuid` (preserving the exact UUID string format returned by the client when sending subsequent commands).
  5. If `c3Uuid && hasAdditionalAdvertisementData`, send `read_characteristic { connection_handle, characteristic_uuid: c3Uuid }` (`ProxyBleChannel.ts:146-152`).
  6. Register `handshakeObserver` on `connection.binaryFrameReceived` **before** sending `write_and_subscribe` (`ProxyBleChannel.ts:154-182`) with timer `MatterBle.BTP_CONN_RSP_TIMEOUT`. It watches for an inbound binary frame with `frame.connectionHandle === connection_handle`, `frame.opcode === 0x02` (`Notification`), `data[0] === 0x65`, `data[1] === 0x6c`, and `data.length === 6` (Matter spec 4.18.2.5.6 BTP handshake response).
  7. Encode BTP handshake request via `BtpCodec.encodeBtpHandshakeRequest({ versions: MatterBle.BTP_SUPPORTED_VERSIONS, attMtu: mtu, clientWindowSize: MatterBle.BTP_MAXIMUM_WINDOW_SIZE })` and concurrently `await Promise.all([sendCommand("write_and_subscribe", { connection_handle, write_uuid: c1Uuid, write_value: base64, write_response: true, subscribe_uuid: c2Uuid }), handshakePromise])` (`ProxyBleChannel.ts:186-206`).
  8. Register `binaryObserver` on `connection.binaryFrameReceived` (buffering any early `0x02` frames in `earlyFrames` while `BtpSessionHandler.createAsCentral` initializes), create `BtpSessionHandler` whose write callback invokes `connection.sendBinaryFrame(0x01, connection_handle, bytes)` and whose disconnect callback invokes `connection.sendCommand("disconnect", { connection_handle })`, flush `earlyFrames`, and attach `Disconnected` event and `connection.closed` observers (`ProxyBleChannel.ts:208-291`).

### 1.9 Error Codes Reference

Source: `packages/ble-proxy/src/BleProxyProtocol.ts:207-226`, `docs/ble-proxy-protocol.md:631-652`.

All 18 `BleProxyErrorCode` values:
- `"bluetooth_unavailable"`
- `"already_scanning"`
- `"not_scanning"`
- `"device_not_found"`
- `"connection_failed"`
- `"already_connected"`
- `"not_connected"`
- `"timeout"`
- `"service_not_found"`
- `"characteristic_not_found"`
- `"read_failed"`
- `"write_failed"`
- `"subscribe_failed"`
- `"not_subscribed"`
- `"notify_not_supported"`
- `"mtu_request_failed"`
- `"discovery_failed"`
- `"internal_error"`

Handshake error / close codes:
- `hello_response` error string: `"unsupported_version"` (`BleProxyConnection.ts:215`).
- WebSocket close codes: `4001` (`"Handshake timeout"`), `4002` (`"Expected hello message"`), `4003` (`"Unsupported protocol version"`).

---

## 2. Legacy Data Migration, `chip.json`, `<fabric_id>.json`, and `ConfigStorage`

`matterjs-server` migrates existing Python Matter Server installations from `--storage-path` (default `~/.matter_server`, `packages/matter-server/src/cli.ts:29`) using `ChipConfigData`, `TlvSchemas`, `LegacyDataLoader`, `LegacyDataWriter`, `LegacyDataInjector`, `ServerIdResolver`, and `ConfigStorage`.

### 2.1 `chip.json` On-Disk Structure and TLV Schemas

Source: `packages/matter-server/src/converter/types.ts:116-120`, `packages/matter-server/src/converter/TlvSchemas.ts:1-166`, `packages/matter-server/src/converter/ChipConfigData.ts:46-542`, `packages/matter-server/test/converter/fixtures/chip.json:1-41`.

Top-level JSON schema (`ChipConfigFile` in `types.ts:116-120`):
```ts
interface ChipConfigFile {
    "sdk-config": Record<string, string>; // key -> base64-encoded value
    "repl-config"?: Record<string, unknown>; // e.g., { caList: { "1": [{ fabricId: 2, vendorId: 4939 }] } }
}
```

`ChipConfigData.load()` (`ChipConfigData.ts:226-267`) preserves `repl-config` verbatim and categorizes every key in `sdk-config` (each value is base64-decoded into `{ raw: Uint8Array, base64: string }`):

1. **Global Keys (`g/...`)** (`ChipConfigData.ts:183-221`, `TlvSchemas.ts:35-106`):
   - `"g/fidx"` -> `TlvFabricIndexList`:
     ```ts
     TlvObject({
         nextFabricIndex: TlvField(0, TlvUInt8),
         fabricIndices: TlvField(1, TlvArray(TlvUInt8)),
     })
     ```
   - `"g/lkgt"` -> `TlvLastKnownGoodTime`:
     ```ts
     TlvObject({
         epochSeconds: TlvField(0, TlvUInt32),
     })
     ```
   - `"g/sri"` -> `TlvSessionResumptionIndex`:
     ```ts
     TlvArray(TlvObject({
         fabricIndex: TlvField(1, TlvUInt8),
         peerNodeId: TlvField(2, TlvUInt64),
     }))
     ```
   - `"g/s/<resumptionIdBase64>"` -> `TlvSessionResumptionEntry` (`{ fabricIndex: tag 1 uint8, peerNodeId: tag 2 uint64 }`). Routed to `fabric.resumptions` for `decoded.fabricIndex` (or `generic` if TLV decoding fails).

2. **Ignored Keys (`ChipConfigData.IGNORED_KEY_PATTERNS`, `ChipConfigData.ts:68-74`)**:
   - `/^g\/fs\/[cn]$/` (`"g/fs/c"`, `"g/fs/n"` failsafe markers)
   - `/^g\/gdc$/` (global group data counter, non-TLV)
   - `/^g\/gcc$/` (global group control counter, non-TLV)
   - `/^g\/gfl$/` (group-to-endpoint mapping)
   - `/^g\/icdfl$/` (ICD table)

3. **Fabric Keys (`f/<hexFabricIndex>/...`)** (`ChipConfigData.ts:135-178`, `TlvSchemas.ts:121-165`):
   - `<hexFabricIndex>` is parsed in base 16 (`parseInt(match[1], 16)`).
   - `"f/<idx>/n"`: **NOC** (`Operational Certificate`) in Matter TLV format (`Noc.fromTlv(raw)`). Subject contains `nodeId` (controller node ID, typically `112233`) and `fabricId`.
   - `"f/<idx>/i"`: **ICAC** (Intermediate CA Certificate, optional) in Matter TLV format (`Icac.fromTlv(raw)`).
   - `"f/<idx>/r"`: **RCAC** (Root CA Certificate) in Matter TLV format (`Rcac.fromTlv(raw)`). Subject contains `rcacId`, and `cert.ellipticCurvePublicKey` (65-byte uncompressed P-256 public key).
   - `"f/<idx>/m"`: `TlvFabricMetadata`:
     ```ts
     TlvObject({
         vendorId: TlvField(0, TlvUInt16),
         label: TlvField(1, TlvString),
     })
     ```
   - `"f/<idx>/k/<decimalKeyIndex>"`: `TlvGroupKeySet`:
     ```ts
     TlvObject({
         policy: TlvField(1, TlvUInt8),
         keyCount: TlvField(2, TlvUInt8),
         keys: TlvField(3, TlvArray(TlvObject({
             startTime: TlvField(4, TlvUInt64),
             keyHash: TlvField(5, TlvUInt16),
             key: TlvField(6, TlvByteString.bound({ length: 16 })),
         }))),
         groupKeySetId: TlvField(7, TlvUInt16),
     })
     ```
     - **IPK handling** (`ChipConfigData.ts:39, 519-526`): Key set index `0` (`"f/<idx>/k/0"`) holds the derived operational IPK in `chip.json` (with `groupKeySetId: 65535`). `getFabricConfig()` verifies that key set `0` exists and has a 16-byte key entry, then returns the standard CHIP default plain IPK constant:
       `CHIP_DEFAULT_IPK = Bytes.fromHex("74656d706f726172792069706b203031")` (ASCII `"temporary ipk 01"`).
   - `"f/<idx>/s/<16CharHexNodeId>"`: `TlvSessionResumptionDetails`:
     ```ts
     TlvObject({
         resumptionId: TlvField(3, TlvByteString.bound({ length: 16 })),
         sharedSecret: TlvField(4, TlvByteString.bound({ length: 32 })),
         cat: TlvField(5, TlvByteString.bound({ length: 12 })),
     })
     ```
   - Any other `"f/<idx>/<subKey>"` (such as `"f/1/g"`) is stored in `fabric.other`.

4. **Operational Credentials (`ExampleOpCreds*` / `ExampleCA*`)** (`ChipConfigData.ts:89-116, 333-427`, `types.ts:103-112`):
   - Key patterns (where `<N>` is decimal credential set index, typically `1`):
     - `ExampleOpCredsCAKey<N>` -> `rootCaKey`
     - `ExampleCARootCert<N>` -> `rootCaCert`
     - `ExampleOpCredsICAKey<N>` -> `icaKey`
     - `ExampleCAIntermediateCert<N>` -> `icaCert` (Note: `types.ts:100` comment mentions `ExampleICACert<N>`, but the actual regex in `ChipConfigData.ts:93` and `save()` in `ChipConfigData.ts:313` is `ExampleCAIntermediateCert(\d+)`).
   - **Certificate format detection** (`ChipConfigData.ts:346-348, 386-388`):
     - If `certBytes[0] === 0x30`, parsed as ASN.1/DER X.509 (`Rcac.fromAsn1(certBytes)` / `Icac.fromAsn1(icacCertBytes)`), then converted to Matter signed TLV bytes via `.asSignedTlv()`.
     - Otherwise (starts with `0x15`), parsed as Matter TLV (`Rcac.fromTlv(certBytes)` / `Icac.fromTlv(icacCertBytes)`).
   - **Private keypair format detection** (`ChipConfigData.ts:356-374, 394-410`):
     - If `keyBytes[0] === 0x30`: parsed as SEC1 DER (`Key({ sec1: keyBytes })`) yielding 65-byte `publicKey` and 32-byte `privateKey`.
     - If `keyBytes.length === 97 && keyBytes[0] === 0x04`: raw concatenation of 65-byte uncompressed P-256 public key (`keyBytes.slice(0, 65)`) + 32-byte raw private scalar (`keyBytes.slice(65)`). (This 97-byte raw format is what Python Matter Server's `chip.json` fixture uses, as seen in `fixtures/chip.json:6-7`).
   - **Next Certificate ID (`nextCertificateId`)** (`ChipConfigData.ts:336, 381, 420-422`):
     - Defaults to `BigInt(rootCertId) + 1n`, and if an ICAC is present with `icacCertId >= config.nextCertificateId`, advances to `BigInt(icacCertId) + 1n` (typically `3n` when `rcacId = 1` and `icacId = 2`).

5. **Why the Controller Operational Keypair Is Rotated on Migration** (`LegacyDataInjector.ts:44-63, 192-238`, `ControllerNode.ts:154-162`):
   - Python's CHIP SDK (`FabricTable.cpp`) never saves the controller's own operational private key to `chip.json`; it only saves the CA/ICA signing keys (`ExampleOpCredsCAKey1` / `ExampleOpCredsICAKey1`) and the NOC (`f/1/n`).
   - During migration (`buildLegacyFabric` in `LegacyDataInjector.ts:192-238`), `matterjs-server` creates a new P-256 keypair via `FabricBuilder.create(crypto)` and uses `new CertificateAuthority(crypto, credentialData).generateNoc(builder.publicKey, certFabricId, certNodeId)` to sign a replacement NOC for the same `fabricId` and `nodeId` (`112233`) under the existing RCAC/ICAC chain. Furthermore, `ControllerNode.ts:154-162` rotates the operational keypair on every subsequent server start via `fabricAuthority.defaultFabric(...)`.

### 2.2 `<compressed_fabric_id>.json` Server File Format and Backup Rotation

Source: `packages/ws-controller/src/controller/LegacyDataInjector.ts:94-121`, `packages/matter-server/src/converter/LegacyDataLoader.ts:37-111, 157-395`, `packages/ws-client/src/json-utils.ts:27-146`.

- **Filename Computation** (`LegacyDataLoader.ts:249-252`, `MatterController.ts:74-80`):
  - `compressedFabricId = (await GlobalFabricId.compute(crypto, FabricId(fabricConfig.fabricId), fabricConfig.rootPublicKey)).toString()` (decimal string representation of the 64-bit compressed fabric ID).
  - File path: `<storagePath>/<compressedFabricId>.json`, with fallback to `<storagePath>/<compressedFabricId>.json.backup` (`LegacyDataLoader.ts:256-308`).
- **BigInt-Aware JSON Parsing** (`parseBigIntAwareJson` / `toBigIntAwareJson` in `packages/ws-client/src/json-utils.ts:27-146`):
  - Pre-scans raw JSON outside string literals for integer tokens with 15+ digits outside `[Number.MIN_SAFE_INTEGER, Number.MAX_SAFE_INTEGER]`, wraps them with a random Private Use Area marker (`\uE000<hex>:`), and revives them to `BigInt` (and serializes `BigInt` back to bare decimal numbers in JSON).
- **JSON Schema (`LegacyServerFile`, `LegacyDataInjector.ts:116-121`)**:
  ```ts
  interface LegacyServerFile {
      vendor_info: Record<string, LegacyVendorInfo>;
      last_node_id: number | bigint;
      nodes: Record<string, LegacyNodeData>;
  }

  interface LegacyVendorInfo {
      vendor_id: number;
      vendor_name: string;
      company_legal_name: string;
      company_preferred_name: string;
      vendor_landing_page_url: string;
      creator: string;
  }

  interface LegacyNodeData {
      node_id: number | bigint;
      date_commissioned: string; // e.g. "2024-01-15T10:30:00.000000"
      last_interview: string;    // e.g. "2024-06-20T14:45:00.000000"
      interview_version: number; // e.g. 6
      available: boolean;
      is_bridge: boolean;
      attributes: Record<string, unknown>; // keyed by "<endpoint>/<cluster>/<attribute>"
      attribute_subscriptions: readonly [];
  }
  ```
- **Fabric Selection and Most Common Fabric Label** (`LegacyDataLoader.ts:53-111, 195-225`):
  - `loadLegacyData()` iterates `chipConfig.getFabricIndices()` in ascending order and picks the first fabric where `config.rootVendorId === targetVendorId && Number(config.fabricId) === targetFabricId`.
  - `extractMostCommonFabricLabel(serverFile)` inspects every node in `serverFile.nodes`: reads `"0/62/5"` (`OperationalCredentials.CurrentFabricIndex`), finds the entry in `"0/62/1"` (`OperationalCredentials.Fabrics`) where tag `"254"` (`FabricIndex`) equals `CurrentFabricIndex`, reads tag `"5"` (`Label`), and returns the non-empty label with the highest frequency across nodes.
  - On first migration, if `mostCommonFabricLabel` is non-empty, not `"HomeAssistant"`, and `config.fabricLabel === "HomeAssistant"`, `MatterServer.ts:154-161` persists it to `ConfigStorage`.

### 2.3 Server ID Resolution (`<server_id>`) and `matterjs-server` Storage Layout

Source: `packages/matter-server/src/pre-init.ts:17-18`, `packages/ws-controller/src/controller/ServerIdResolver.ts:27-143`, `packages/matter-server/src/converter/LegacyDataLoader.ts:118-123`, `packages/ws-controller/src/controller/LegacyDataInjector.ts:35-38, 147-446`.

- **Storage Drivers** (`pre-init.ts:17-18`):
  - `process.env.MATTER_STORAGE_DRIVER ??= "wal"` (KV storage)
  - `process.env.MATTER_STORAGE_BLOBDRIVER ??= "dir"` (Blob storage)
- **Server ID Naming (`ServerIdResolver.ts:27-35`, `LegacyDataLoader.ts:118-123`)**:
  - `DEFAULT_SERVER_ID = "server"`.
  - `computeServerId(fabricId, vendorId)` formats `"server-<hex(fabricId)>-<hex(vendorId)>"` in lowercase hex (e.g. `"server-1-fff1"`).
  - In `loadLegacyData()`, if the matched fabric is the **first** fabric in `chip.json` (`i === 0`), `determineLegacyServerId` returns `"server"` (`DEFAULT_SERVER_ID`); for subsequent fabrics (`i > 0`), it returns `"server-<hex(fabricId)>-<hex(vendorId)>"`.
  - In `resolveServerId()` (`ServerIdResolver.ts:62-143`):
    1. If `options.serverId` is provided and `!== "server"`, use it directly (note: when `legacyData.serverId` is `"server"`, `options.serverId` is `"server"`, so step 2 runs!).
    2. Compute `candidateId = computeServerId(fabricId, vendorId)` (e.g. `"server-1-fff1"`).
    3. If `<storagePath>/<candidateId>` exists, return `candidateId`.
    4. If `<storagePath>/server` exists, open `"server"` storage, read context `"fabrics"` key `"fabrics"`: if it has 1 fabric matching `fabricId` and `vendorId`, close storage and `rename("<storagePath>/server", "<storagePath>/<candidateId>")` (falling back to `"server"` if rename fails).
    5. Otherwise return `candidateId`.
- **Legacy Credential and Node Injection (`LegacyDataInjector.ts:147-446`)**:
  - `injectCredentials(storage, crypto, credentialData, fabricData)` (`LegacyDataInjector.ts:147-190`):
    - Verifies `Bytes.areEqual(credentialData.rootCertBytes, fabricData.rootCert)`.
    - Opens context `"certificates"`: if `"rootCertBytes"` already exists and differs from `credentialData.rootCertBytes`, logs warning and aborts (`false`).
    - Opens context `"fabrics"`, reads `"fabrics"` (`Fabric.Config[]`): if an entry at `fabricData.fabricIndex` exists with a different `rootCert` or `fabricId`, aborts (`false`).
    - Otherwise writes `credentialData` to `"certificates"` and appends `buildLegacyFabric(...)` config to `"fabrics"`.
  - `injectNodeData(baseStorage, nodeData, fabricIndex)` (`LegacyDataInjector.ts:240-445`):
    - Opens context `"nodes"` and checks `has("commissionedNodes")`.
    - **Direct Injection (`injectAsDirectInjection`, `LegacyDataInjector.ts:351-445`)**: Used on a clean first migration when `fabricIndex` is 1..254, `"commissionedNodes"` does not exist, and `"nodes"` has no sub-contexts.
      - For each `[nodeId, nodeDetails]` in `nodeData.nodes`:
        - Assigns sequential `peerId = "peer1"`, `"peer2"`, ...
        - Under `nodes.<peerId>.endpoints.0.commissioning`, sets `"peerAddress"` to `{ fabricIndex, nodeId: NodeId(BigInt(nodeId)) }` and `"discoveredAt"` to `Time.nowMs`.
        - Under `node-<nodeId>.<firstEndpointId>.<firstClusterId>`, writes `"__version__": 1` marker.
        - For each `"<endpointId>/<clusterId>/<attributeId>"` in `nodeDetails.attributes`:
          - Sets `"__version__": 1` on `nodes.<peerId>.endpoints.<endpointId>.<clusterId>`.
          - Converts tag-based WebSocket JSON value to Matter internal value via `convertWebSocketTagBasedToMatter(value, model, clusterModel.model)` (skipping objects with `"TLVValue"` or `"Reason"`, converting unknown FeatureMap `65532` to `{}`, and passing unknown primitive/primitive-array attributes through if not matching base64).
          - Stores the raw converted value directly at key `<attributeId>` in `nodes.<peerId>.endpoints.<endpointId>.<clusterId>`.
        - Appends `[NodeId(BigInt(nodeId)), {}]` to `nodes.commissionedNodes`.
    - **Full Injection (`injectAsFullInjection`, `LegacyDataInjector.ts:261-349`)**: Used when `"commissionedNodes"` or peer sub-contexts already exist. Writes into top-level `node-<nodeId>.<endpointId>.<clusterId>` with `{ value: convertedValue }` wrappers (skipping nodes that already have `"__version__"`).
  - **Commissioned Dates & `nextNodeId` Advancement** (`MatterController.ts:218-236, 464-480`):
    - `date_commissioned` strings from `legacyData.nodeData.nodes` are parsed to epoch ms (`Timestamp(new Date(commissionedAt).getTime())`) and written into each peer's `CommissioningClient` state (`commissionedAt`) once the controller starts.
    - If `legacyData.nodeData?.last_node_id` is present and `BigInt(config.nextNodeId) <= BigInt(lastNodeId)`, `config.nextNodeId` is updated to `BigInt(lastNodeId) + 10n` (`MatterController.ts:227-235`).
- **Startup Peer Repairs (`ControllerNode.ts:99-103, 168-171`)**:
  - `removeStoredDiscoveryTtl` (`packages/ws-controller/src/controller/storedDiscoveryTtl.ts:29-84`): Opens `<serverId>` storage before `ServerNode.create`, iterates `nodes.<peerId>.endpoints.0.commissioning`, deletes `"ttl"` unconditionally, and strips invalid `ttl` fields (`null`, `< 0`, or `> 0xffff_ffff`) from `"addresses"` entries (fixing a matter.js 0.15-0.16 TTL multiplication overflow bug).
  - `repairRestoredPeers` (`packages/ws-controller/src/controller/restoredPeers.ts:29-88`): Runs once per `serverId` scope (tracked via `ConfigStorage.peerSettingsRepairedFor`), resetting `isDisabled: false`, `autoSubscribe: true`, and `defaultSubscription: undefined` on `NetworkClient` state.
  - `applyAutoSubscribe` (`restoredPeers.ts:99-121`): Synchronizes `network.autoSubscribe` with `!options.disableAutoSubscription` on every start.
  - `loadCertContext` / `applyCertContext` (`packages/ws-controller/src/controller/certContext.ts:227-268`): When `--disable-auto-subscription` is active and `cert-context.json` exists in storage, loads pre-provisioned group key sets (`keySets`) and `groupKeyMap` into the controller fabric's runtime groups for certification testing.

### 2.4 `ConfigStorage` Persistent Fields

Source: `packages/ws-controller/src/server/ConfigStorage.ts:15-336`.

`ConfigStorage` opens storage namespace `"config"` and context `"values"` (`ConfigStorage.ts:95-96`), storing:

| Key in `"config"` / `"values"` | Type | Default | Description & Rules |
|---|---|---|---|
| `fabricLabel` | `string` | `"HomeAssistant"` (or env `fabricLabel`) | Fabric label. If `--default-fabric-label` is set, `lockFabricLabel()` truncates to 32 chars, persists it, and sets `#fabricLabelLocked = true` to ignore WebSocket `set_default_fabric_label` calls (`MatterServer.ts:163-168`, `ConfigStorage.ts:144-152`). |
| `nextNodeId` | `number \| bigint` | `1` | Monotonically increasing Node ID counter. `allocateNodeId(isInUse)` acquires `#nodeIdMutex`, increments past any in-use IDs on the fabric, persists `candidate + 1`, and returns `candidate` (`ConfigStorage.ts:171-188`). |
| `wifiSsid` | `string \| undefined` | `undefined` | Default Wi-Fi credential SSID (`id = "default"`). |
| `wifiCredentials` | `string \| undefined` | `undefined` | Default Wi-Fi password/secret (redacted in logs as `<redacted>`). When updating `"default"` with the same `ssid`, an empty/omitted password reuses the stored secret; changing `ssid` requires a non-empty password (`ConfigStorage.ts:221-226, 291-295`). |
| `threadDataset` | `string \| undefined` | `undefined` | Default Thread operational dataset hex string (`id = "default"`, redacted in logs). |
| `peerSettingsRepairedFor` | `string[] \| undefined` | `undefined` | Array of `serverId` scopes for which `repairRestoredPeers` has completed (upgraded from a single `string` if legacy stored as string, `ConfigStorage.ts:113-116`). |
| `additionalWifiCredentials` | `Array<{ id: string, ssid: string, credentials: string }>` | `[]` | Additional named Wi-Fi credentials. `id` is trimmed, must be non-empty, cannot be `"default"` or `"delete"` (`RESERVED_CREDENTIAL_IDS`), and cannot case-clash with an existing entry (`ConfigStorage.ts:27, 297-313`). |
| `additionalThreadCredentials` | `Array<{ id: string, dataset: string }>` | `[]` | Additional named Thread operational datasets with the same ID validation rules. |

### 2.5 `LegacyDataWriter` Synchronization

Source: `packages/matter-server/src/converter/LegacyDataLoader.ts:325-609`, `packages/matter-server/src/MatterServer.ts:199-211, 249-256`.

When `legacyData.serverFile && legacyData.fabricConfig && controller.legacyDataMigrated` are all truthy at startup (`MatterServer.ts:200`), `MatterServer` creates `LegacyDataWriter`:
- **Event Hooks**:
  - `controller.commandHandler.events.nodeAdded` -> `legacyDataWriter.queueAddition(nodeId, new Date().toISOString())`.
  - `controller.commandHandler.events.nodeDecommissioned` -> `legacyDataWriter.queueRemoval(nodeId)`.
- **Debouncing and Batching** (`LegacyDataLoader.ts:380-505`):
  - `DEFAULT_DEBOUNCE_DELAY_MS = 30_000` (30 seconds).
  - Queuing a task starts `#debounceTimer` if not already running (does not reset an active timer).
  - If `#activeOperation` is still running when the timer fires, it reschedules another debounce window.
  - On shutdown (`MatterServer.ts:250-253`), `await legacyDataWriter.flush()` stops the timer, awaits any in-flight write, and immediately executes remaining queued tasks.
- **Task Application (`#applyTasks`, `LegacyDataLoader.ts:507-608`)**:
  - Reads `<compressedFabricId>.json` (or falls back to `<compressedFabricId>.json.backup` with `loadedFromMainFile = false`, or initializes `{ vendor_info: {}, last_node_id: 0, nodes: {} }`).
  - For each `"add"` task: inserts `serverFile.nodes[String(nodeId)]` with:
    ```json
    {
      "node_id": <nodeId>,
      "date_commissioned": "<ISO string>",
      "last_interview": "<ISO string>",
      "interview_version": 6,
      "available": false,
      "is_bridge": false,
      "attributes": {},
      "attribute_subscriptions": []
    }
    ```
    and updates `serverFile.last_node_id = task.nodeId` if `BigInt(task.nodeId) > BigInt(serverFile.last_node_id)`.
  - For each `"remove"` task: deletes `serverFile.nodes[String(nodeId)]`.
- **Backup Rotation (`saveLegacyServerFile`, `LegacyDataLoader.ts:338-395`)**:
  - If `loadedFromMainFile === true` and `<compressedFabricId>.json` exists: unlinks `<compressedFabricId>.json.backup` (ignoring `ENOENT`), renames `<compressedFabricId>.json` -> `<compressedFabricId>.json.backup`, and writes the new `<compressedFabricId>.json` formatted with `toBigIntAwareJson(serverFile, 2)`.
  - If `loadedFromMainFile === false` (main file was corrupt/missing and backup was used): leaves `<compressedFabricId>.json.backup` untouched and writes the new `<compressedFabricId>.json`.

---

## 3. Custom Clusters, Extensions, Polling, Time Sync, Thread Diagnostics, and Startup Ingestion

### 3.1 Custom Cluster Registry (`packages/custom-clusters`)

Source: `packages/custom-clusters/src/register.ts:1-16`, `packages/custom-clusters/src/clusters/*`, `packages/custom-clusters/src/extensions/*`, `packages/ws-controller/src/model/ModelMapper.ts:53-89`.

`packages/custom-clusters/src/register.ts` is imported at the top of `MatterServer.ts:11` **before** any `@matter/main/behaviors/*` or `@matter-server/ws-controller` import because `matter.js` freezes standard cluster models on first use.
1. It imports `./extensions/index.js`, which calls `clusterExtension(WindowCovering.id, ...)` to inject vendor-prefixed attributes into standard clusters (`extensions/extension.ts:20-73`).
2. It iterates all exported classes in `./clusters/index.js`, wraps each with `Schema.Required(ClusterDefinition)`, and pushes it to `Matter.children` (`register.ts:12-15`).
3. When `ModelMapper.ts` initializes `ClusterMap`, it indexes all standard and custom `Matter.clusters` by both lowercase cluster name and numeric cluster ID (`ModelMapper.ts:53-89`), enabling automatic TLV-to-JSON conversion in `Converters.ts` and `AttributeDataCache.ts`.

#### Complete Custom Clusters & Extensions Catalog

| Vendor / Category | Source File | Vendor ID | Cluster Class & Cluster ID | Attributes (`id`: `name` (`type`, access)) | Commands & Events | Polled by `CustomClusterPoller`? |
|---|---|---|---|---|---|---|
| **Aqara** (Lumi United / FP400 & LED Strip) | `clusters/aqara.ts:171-383` | `0x115f` (`4447`) | `AqaraAmbientSensingConfigurationCluster` (`0x115ffc0a` / `291503114`) | `0x0000`: `installMode` (`enum8`, RW)<br>`0x0001`: `supportedInstallModes` (`listOf(enum8)`, R)<br>`0x0002`: `sideInstall` (`enum8`, RW)<br>`0x0003`: `supportedSideInstalls` (`listOf(enum8)`, R)<br>`0x0004`: `installHeight` (`uint16`, RW)<br>`0x0005`: `installHeightMin` (`uint16`, R)<br>`0x0006`: `installHeightMax` (`uint16`, R)<br>`0x0007`: `installStatus` (`enum8`, R)<br>`0x0008`: `installAngle` (`uint8`, R)<br>`0x0010`: `zones` (`listOf(AqaraZoneStruct)`, R)<br>`0x0011`: `maxZones` (`uint8`, R)<br>`0x0012`: `entryExitRegionBitmask` (`octstr`, RW)<br>`0x0013`: `interferenceRegionBitmask` (`octstr`, RW)<br>`0x0014`: `edgeRegionBitmask` (`octstr`, RW)<br>`0x0016`: `learningReportingTimeout` (`uint8`, R)<br>`0x0023`: `enableHumanCountDetection` (`bool`, RW)<br>`0x0029`: `enableAiHighPrecisionRecognition` (`bool`, RW)<br>`0x002a`: `enableAiAdaptiveSensitivity` (`bool`, RW)<br>`0x002b`: `enableAiEntryExitRegionRecognition` (`bool`, RW)<br>`0x002c`: `enableAiInterferenceSourceRecognition` (`bool`, RW)<br>`0x002d`: `coordinateReverse` (`enum8`, RW)<br>`0x002e`: `detectionDirection` (`enum8`, RW)<br>`0x002f`: `proximityDistanceLevel` (`enum8`, RW) | Commands:<br>`0x00`: `subscribeAutoInterferenceSourceRecognitionData`<br>`0x01`: `subscribeAutoEdgeRecognitionData(timeout: uint16)`<br>`0x02`: `subscribeAiEntryExitRegionRecognitionData`<br>`0x03`: `enableAiSpaceBackgroundLearning`<br>`0x04` -> `0x05`: `appendZone(zone)`<br>`0x06` -> `0x07`: `updateZone(zone)`<br>`0x08` -> `0x09`: `removeZone(zoneId)`<br>`0x0a` -> `0x0b`: `setZones(zones)` | No (relies on Matter subscription) |
| **Aqara** | `clusters/aqara.ts:288-303` | `0x115f` (`4447`) | `AqaraRadarSensingUnionCluster` (`0x115ffc0b` / `291503115`) | `0x0000`: `childEndpointList` (`listOf(uint16)`, R)<br>`0x0001`: `zoneId` (`uint8`, R)<br>`0x0002`: `currentHumanCount` (`uint8`, R) | Event:<br>`0x00`: `motionDetected(motion: enum8)` | No |
| **Aqara** | `clusters/aqara.ts:346-367` | `0x115f` (`4447`) | `AqaraOccupantLocationCluster` (`0x115ffc0c` / `291503116`) | `0x0000`: `maxDetectionTargets` (`uint8`, R)<br>`0x0007`: `activityState` (`enum8`, R) | Commands:<br>`0x00`: `subscribeLocationData(timeout: uint16)`<br>`0x01`: `removeDetectionTarget(targetId: uint8)`<br>Event:<br>`0x00`: `locationInfo(targets: listOf(AqaraTargetStruct))` | No |
| **Aqara** | `clusters/aqara.ts:379-390` | `0x115f` (`4447`) | `AqaraLedStripCluster` (`0x115ffc0f` / `291503119`) | `0x0013`: `musicSyncEnabled` (`bool`, RW)<br>`0x0015`: `musicSyncEffect` (`enum8`, RW)<br>`0x0016`: `musicSyncSensitivity` (`uint8`, RW) | None | No |
| **Draft Electrical Measurement** | `clusters/draft-electrical-measurement.ts:8-36` | Standard / Draft (`0x0000`) | `DraftElectricalMeasurementCluster` (`0x00000b04` / `2820`) | `0x0505`: `rmsVoltage` (`uint32`, R)<br>`0x0508`: `rmsCurrent` (`uint32`, R)<br>`0x050b`: `activePower` (`int32`, R)<br>`0x0600`: `acVoltageMultiplier` (`uint32`, R)<br>`0x0601`: `acVoltageDivisor` (`uint32`, R)<br>`0x0602`: `acCurrentMultiplier` (`uint32`, R)<br>`0x0603`: `acCurrentDivisor` (`uint32`, R)<br>`0x0604`: `acPowerMultiplier` (`uint32`, R)<br>`0x0605`: `acPowerDivisor` (`uint32`, R) | None | No |
| **Eve Systems** | `clusters/eve.ts:9-71` | `0x130a` (`4874`) | `EveCluster` (`0x130afc01` / `319486977`) | `0x130a0000`: `getConfig` (`octstr`, R)<br>`0x130a0001`: `setConfig` (`octstr`, RW)<br>`0x130a0002`: `loggingMetadata` (`octstr`, R)<br>`0x130a0003`: `loggingData` (`octstr`, R)<br>`0x130a0006`: `timesOpened` (`uint32`, R)<br>`0x130a0007`: `lastEventTime` (`uint32`, R)<br>`0x130a0008`: `voltage` (`single`, R)<br>`0x130a0009`: `current` (`single`, R)<br>`0x130a000a`: `watt` (`single`, R)<br>`0x130a000b`: `wattAccumulated` (`single`, R)<br>`0x130a000c`: `statusFault` (`uint8`, R)<br>`0x130a000d`: `motionSensitivity` (`uint32`, R)<br>`0x130a000e`: `wattAccumulatedControlPoint` (`uint32`, R)<br>`0x130a0010`: `obstructionDetected` (`bool`, R)<br>`0x130a0011`: `childLock` (`bool`, RW)<br>`0x130a0012`: `rloc16` (`uint16`, R)<br>`0x130a0013`: `altitude` (`single`, R)<br>`0x130a0014`: `pressure` (`single`, R)<br>`0x130a0015`: `weatherTrend` (`uint32`, R)<br>`0x130a0017`: `windowOpenMode` (`bool`, R)<br>`0x130a0018`: `valvePosition` (`uint32`, R) | None | **Yes**: `watt` (`0x130a000a`), `wattAccumulated` (`0x130a000b`), `voltage` (`0x130a0008`), `current` (`0x130a0009`) when vendor is `4874` and cluster `0x0090` is absent |
| **Heiman** | `clusters/heiman.ts:34-73` | `0x120b` (`4619`) | `HeimanCluster` (`0x120bfc01` / `302775297`) | `0x0010`: `tamperAlarm` (`uint8`, R)<br>`0x0011`: `preheatingState` (`uint8`, R)<br>`0x0012`: `noDisturbingState` (`uint8`, R)<br>`0x0013`: `sensorType` (`uint8`, R)<br>`0x0014`: `sirenActive` (`uint8`, RW)<br>`0x0015`: `alarmMute` (`uint8`, RW)<br>`0x0016`: `lowPowerMode` (`uint8`, RW)<br>`0x1004`: `indicatorEnable` (`uint8`, RW) | Commands:<br>`0x00`: `mutingSensor(mutingTime: uint16)`<br>`0x01`: `sirenActivate(sirenType: uint8, volume: uint8, duration: uint16)` | No |
| **IKEA of Sweden** | `clusters/ikea.ts:23-35` | `0x117c` (`4476`) | `IkeaValveCalibrationCluster` (`0x117cfc01` / `293403649`) | `0x0000`: `calibrationStatus` (`enum8`, R)<br>`0x0001`: `lastCalibrationError` (`enum8`, R) | Command:<br>`0x00`: `triggerCalibration()` | No |
| **Inovelli** | `clusters/inovelli.ts:8-18` | `0x122f` (`4655`) | `InovelliCluster` (`0x122ffc31` / `305134641`) | `0x122f0061`: `ledIndicatorIntensityOn` (`uint32`, RW)<br>`0x122f0062`: `ledIndicatorIntensityOff` (`uint32`, RW)<br>`0x122f0106`: `clearNotificationWithConfigDoubleTap` (`bool`, RW) | None | No |
| **Neo** | `clusters/neo.ts:8-21` | `0x125d` (`4701`) | `NeoCluster` (`0x125dfc11` / `308149265`) | `0x125d0021`: `wattAccumulated` (`uint32`, R)<br>`0x125d0022`: `current` (`uint32`, R)<br>`0x125d0023`: `watt` (`uint32`, R)<br>`0x125d0024`: `voltage` (`uint32`, R) | None | No |
| **TCL** | `clusters/tcl.ts:34-82` | `0x1334` (`4916`) | `TclDehumidifierCluster` (`0x1334fc03` / `322239491`) | `0x0000`: `mode` (`enum8`, RW, 0..4)<br>`0x0001`: `targetHumidity` (`uint8`, RW)<br>`0x0002`: `currentHumidity` (`uint8`, R)<br>`0x0003`: `waterBucketFull` (`bool`, R)<br>`0x0004`: `filterAlert` (`bool`, R)<br>`0x0005`: `errorCodes` (`string`, R, JSON array string e.g. `"[5]"`)<br>`0x0006`: `featureSet` (`string`, R, JSON array string e.g. `"[3]"`) | None | No |
| **ThirdReality** | `clusters/thirdreality.ts:8-21` | `0x130d` (`4877`) | `ThirdRealityMeteringCluster` (`0x130dfc02` / `319683586`) | `0x0000`: `currentSummationDelivered` (`uint32`, R)<br>`0x0400`: `instantaneousDemand` (`int32`, R)<br>`0x0301`: `multiplier` (`uint32`, R)<br>`0x0302`: `divisor` (`uint32`, R) | None | No |
| **CHIP UnitTesting** | `clusters/unit-testing.ts:72-85` | `0xfff1` (`65521`) | `UnitTestingCluster` (`0xfff1fc05` / `4294048773`) | `0x0017`: `floatSingle` (`single`, RW)<br>`0x0019`: `octetString` (`octstr`, RW)<br>`0x0025`: `structAttr` (`UnitTestingSimpleStruct`, RW)<br>`0x002a`: `listLongOctetString` (`listOf(octstr)`, RW) | None | No |
| **WAGO** (Custom Cluster) | `clusters/wago.ts:8-24` | `0x1534` (`5428`) | `WagoCluster` (`0x1534fc00` / `355793920`) | `0x00000000`: `directlyConnected` (`bool`, RW)<br>`0x00000001`: `switchType` (`uint8`, RW) | None | No |
| **WAGO** (Standard Cluster Extension) | `extensions/window-covering.ts:19-56` | `0x1534` (`5428`) | Extends standard `WindowCovering` (`0x0102` / `258`) | `0x15340001`: `WagoTravelTimeUp` (`uint32`, RW VM)<br>`0x15340002`: `WagoTravelTimeDown` (`uint32`, RW VM)<br>`0x15340003`: `WagoSlatRotationTime` (`uint32`, RW VM)<br>`0x15340004`: `WagoManualMode` (`bool`, RW VM)<br>`0x15340005`: `WagoBlindType` (`uint8`, RW VM) | None | No |
| **Yeelight** (Cube Lite) | `clusters/yeelight.ts:100-110` | `0x1312` (`4882`) | `YeelightBasicCluster` (`0x1312fc00` / `320011264`) | `0x13120000`: `yeelightId` (`uint32`, R)<br>`0x13120001`: `softwareVersion` (`uint32`, R)<br>`0x13120002`: `softwareVersionString` (`string`, R) | None | No |
| **Yeelight** | `clusters/yeelight.ts:127-143` | `0x1312` (`4882`) | `YeelightBasicConfigCluster` (`0x1312fc01` / `320011265`) | `0x13120001`: `lanControl` (`bool`, RW)<br>`0x13120002`: `micMusicOnOff` (`bool`, R)<br>`0x13120003`: `micMusicEffectId` (`uint64`, R) | Command:<br>`0x13120000`: `setMicMusicMode(on, effectId?, palette?)` | No |
| **Yeelight** | `clusters/yeelight.ts:151-166` | `0x1312` (`4882`) | `YeelightCubeControlCluster` (`0x1312fc02` / `320011266`) | `0x13120000`: `cubeTopology` (`listOf(enum8)`, R)<br>`0x13120001`: `rotationAngle` (`enum8`, RW) | Command:<br>`0x13120002`: `updateTopology(topology)` | No |
| **Yeelight** | `clusters/yeelight.ts:302-360` | `0x1312` (`4882`) | `YeelightEnhancedColorEffectConfigV2Cluster` (`0x1312fc05` / `320011269`) | `0x13120000`: `effectId` (`uint64`, R)<br>`0x13120001`: `customId` (`uint64`, R) | Commands:<br>`0x13120000`: `setEffect`<br>`0x13120002`: `setRate`<br>`0x13120006`: `setMixer`<br>`0x13120007`: `setData`<br>`0x13120008`: `setDirection`<br>`0x13120009`: `resetEffect`<br>`0x1312000a`: `updatePersistEffectList`<br>`0x1312000b` -> `0x13120001`: `getPersistEffectList`<br>`0x1312000d` -> `0x13120003`: `getCurrentEffect`<br>`0x1312000e`: `setPresetsEffect`<br>`0x1312000f` -> `0x13120004`: `sendGifDataFragment` | No |
| **Yeelight** | `clusters/yeelight.ts:363-370` | `0x1312` (`4882`) | `YeelightOverTheAirCluster` (`0x1312fc11` / `320011281`) | `0x13120000`: `yeeUpdateState` (`enum8`, R)<br>`0x13120001`: `progress` (`uint8`, R, nullable) | None | No |

### 3.2 `NodeProcessor`, `CustomClusterPoller`, and `ThreadDetailsPoller`

Source: `packages/ws-controller/src/controller/NodeProcessor.ts:1-265`, `packages/ws-controller/src/controller/CustomClusterPoller.ts:1-215`, `packages/ws-controller/src/controller/ThreadDetailsPoller.ts:1-118`, `packages/ws-client/src/icd.ts:1-46`.

- **`NodeProcessor` Base Scheduling Architecture (`NodeProcessor.ts:35-265`)**:
  - Manages a set of registered peers (`#peers`) and a subset of Long Idle Time (**ICD**) peers (`#longIdleTimePeers`).
  - **LIT ICD Detection (`packages/ws-client/src/icd.ts:28-45`)**: `isLongIdleTimeDevice(attributes)` returns `true` when:
    1. `"0/70/8"` (`IcdManagement.OperatingMode`) `=== 1` (`Lit`),
    2. `"0/70/65532"` (`IcdManagement.FeatureMap`) has bit `1 << 2` (`LongIdleTimeSupport`) set, AND
    3. `"0/40/21"` (`BasicInformation.SpecificationVersion`) `>= 0x01040000` (Matter 1.4.0).
  - **Serial Cycle + Deferred LIT Batch**:
    - When the timer fires (`#processAll()`), non-LIT peers that satisfy `shouldProcess(peer)` are processed **serially** with a 2-second inter-node delay (`INTER_NODE_DELAY = Seconds(2)`, `NodeProcessor.ts:17, 198-207`) so the controller does not burst the network.
    - LIT peers are held back from the serial loop and launched concurrently in a background `Promise.allSettled` batch (`#startLongIdleTimeBatch`, `NodeProcessor.ts:234-264`) after the next cycle's timer is armed. If a previous LIT batch is still running when the next cycle ends, LIT peers are skipped for that cycle rather than stacking concurrent queued requests.
    - When the last peer unregisters, `#timer.stop()` is called and the timer interval resets to `#initialDelay` (`NodeProcessor.ts:81-87`).
- **`CustomClusterPoller` (`CustomClusterPoller.ts:19-215`)**:
  - **Eligibility (`checkPolledAttributes`, `CustomClusterPoller.ts:70-121`)**:
    1. Node must have `attributes["0/40/2"] === 4874` (`VENDOR_ID_EVE`, `0x130A`).
    2. Node must have at least one attribute on `EVE_CLUSTER_ID = 0x130afc01` (`319486977`).
    3. Node must **not** have any attribute on standard `ElectricalPowerMeasurement` cluster (`0x0090` / `144`).
    4. For each endpoint exposing `0x130afc01`, any of the 4 energy attributes present in `attributes` are added to the poll set:
       - `${endpoint}/319486977/319422474` (`watt`, `0x130a000a`)
       - `${endpoint}/319486977/319422475` (`wattAccumulated`, `0x130a000b`)
       - `${endpoint}/319486977/319422472` (`voltage`, `0x130a0008`)
       - `${endpoint}/319486977/319422473` (`current`, `0x130a0009`)
  - **Timing**:
    - Initial delay: random `30..60` seconds (`Millis(INITIAL_DELAY + Math.floor(Math.random() * INITIAL_DELAY))` where `INITIAL_DELAY = Seconds(30)`, `CustomClusterPoller.ts:57, 134`).
    - Target interval: `--custom-cluster-poll-interval` (CLI range `60..86400` seconds, default `60` seconds, floored at `MIN_POLL_INTERVAL = Seconds(60)` in `effectivePollInterval`, `CustomClusterPoller.ts:36-54`, `cli.ts:34-36, 113-120`).
  - **Poll Execution**: Calls `handleReadAttributes(peer, paths, true)` (`fabricFiltered = true`), which updates the attribute cache and emits `attribute_updated` WebSocket events (`CustomClusterPoller.ts:189-203`).
- **`ThreadDetailsPoller` (`ThreadDetailsPoller.ts:27-118`)**:
  - Enabled when `threadDiagnosticsEnabled` is `true` (i.e. `--disable-thread-diagnostics` is not set).
  - Initial delay: `2 * TIME_SYNC_STARTUP_BASE_DELAY` = `6 minutes` (`ThreadDetailsPoller.ts:33`).
  - Poll interval: `POLL_INTERVAL = Hours(24)` (`ThreadDetailsPoller.ts:29`).
  - Polls `THREAD_TOPOLOGY_ATTRIBUTE_PATHS` present on Thread nodes (`getNetworkTypeFromAttributes(attributes) === "thread"`) with `fabricFiltered = true` so `NeighborTable` and `RouteTable` do not go stale on long-running servers.

### 3.3 `TimeSyncManager`, `timeSyncCommands`, and `hostTimeZone`

Source: `packages/ws-controller/src/controller/TimeSyncManager.ts:1-345`, `packages/ws-controller/src/controller/timeSyncCommands.ts:1-116`, `packages/ws-controller/src/util/hostTimeZone.ts:1-313`, `packages/ws-controller/src/controller/ControllerCommandHandler.ts:471-478, 579-592, 839-870`.

- **Activation**: Opt-in via `--enable-time-sync` (`ENABLE_TIME_SYNC`, default `false`, `cli.ts:330-337`).
- **Node Eligibility (`TimeSyncManager.ts:116-139`)**:
  - `hasTimeSyncCluster(attributes)`: checks `attributes["0/56/1"] !== undefined` (Endpoint `0`, Cluster `0x0038` / `56` `TimeSynchronization`, Attribute `1` `Granularity`).
  - `hasTimeZoneFeature(attributes)`: checks `attributes["0/56/5"] !== undefined` (`TimeZone` attribute `5`).
  - `timeZoneListMaxSize(attributes)`: `attributes["0/56/10"]` (defaults to `2`).
  - `dstOffsetListMaxSize(attributes)`: `attributes["0/56/11"]` (defaults to `2`).
- **Three Sync Triggers & Cooldowns (`TimeSyncManager.ts:29-65, 169-265`)**:
  1. **Startup + Periodic Resync**:
     - Startup window delay: `startupDelay(commissionedNodeCount) = min(3 minutes + commissionedNodeCount * 10 seconds, MAX_TIMER_DELAY)` (`STARTUP_BASE_DELAY = Minutes(3)`, `STARTUP_DELAY_PER_NODE = Seconds(10)`, `TimeSyncManager.ts:41-42, 82-84`). During the startup window (`#startupComplete === false`), node registrations and reactive triggers are deferred to the first periodic cycle (`onCycleStart` flips `#startupComplete = true`).
     - Periodic cadence: `RESYNC_INTERVAL = Hours(24)`, dynamically brought forward by `resyncDelay(now, nextChange)` to `nextChange + POST_CHANGE_MARGIN (1 minute)` when the host time zone has an upcoming DST or standard-offset transition within 24 hours (floored at `MIN_ACCELERATED_DELAY = Minutes(1)`, `TimeSyncManager.ts:38, 46-48, 91-97, 294-305`).
  2. **Reconnect Trigger (`SyncTrigger.Reconnect`)**:
     - Fired when a node registers/reconnects after `#startupComplete` is `true`.
     - Guarded by `RECENT_SYNC_GUARD = Minutes(1)` (against any recent sync) and `RECONNECT_SYNC_COOLDOWN = Hours(24)` per peer (`TimeSyncManager.ts:52, 62, 232-246`).
  3. **Reactive `timeFailure` Event Trigger (`SyncTrigger.TimeFailure`)**:
     - When `ControllerCommandHandler` receives a node event with `clusterId === 0x0038 (56)` and `eventId === 0x03` (`TIME_FAILURE_EVENT_ID`), it calls `timeSyncManager.syncNode(peer, SyncTrigger.TimeFailure)` (`ControllerCommandHandler.ts:583-590`).
     - Bypasses `RECENT_SYNC_GUARD` and uses a short `TIME_FAILURE_SYNC_COOLDOWN = Minutes(1)` (`TimeSyncManager.ts:58, 232-246`).
- **Commands Invoked (`pushNodeTime` in `timeSyncCommands.ts:53-115`)**:
  1. Always invokes `TimeSynchronization.setUtcTime` on endpoint `0`:
     ```ts
     {
         utcTime: Timestamp.toMicroseconds(Timestamp(nowMs)), // Unix epoch microseconds (matter.js TlvEpochUs subtracts MATTER_EPOCH_OFFSET_US on encode)
         granularity: TimeSynchronization.Granularity.MillisecondsGranularity, // 3
         timeSource: TimeSynchronization.TimeSource.Admin, // 1
     }
     ```
     If the node responds with cluster status `TimeSynchronization.StatusCode.TimeNotAccepted`, it is logged at `info` level rather than `warn` (`TimeSyncManager.ts:106-111`).
  2. If `hasTimeZoneFeature(attributes)` is `true` (best-effort; errors are caught and logged at `warn`):
     - Resolves the host IANA zone via `Intl.DateTimeFormat().resolvedOptions().timeZone ?? "UTC"` (`hostTimeZone.ts:43-46`).
     - Scans `SCAN_BACK_DAYS = 400` days back and `SCAN_FORWARD_DAYS = 550` days forward (plus `PROBE_DAYS = 400` days to distinguish permanent offset changes from seasonal DST) using binary search (`findTransitionInstant`) to millisecond precision (`hostTimeZone.ts:19-127`).
     - Invokes `setTimeZone` with `1..2` entries (`{ offset: regime.offsetSeconds, validAt: regime.validFromMs === null ? MATTER_EPOCH_OFFSET_US : unixMsToEpochUs(regime.validFromMs), name: zone }`).
     - If `setTimeZone` returns `response?.dstOffsetRequired === true`, invokes `setDstOffset` with `dstWindows` (or a single permanent `{ offset: 0, validStarting: MATTER_EPOCH_OFFSET_US, validUntil: null }` entry if the zone has no DST, because an empty `DSTOffset` list would force `LocalTime` to `null` per Matter spec, `timeSyncCommands.ts:90-102`).

### 3.4 `ThreadDiagnosticsService`, `BorderRouterRegistry`, `OtbrRestProbe`, and `NetworkTopologyService`

Source: `packages/ws-controller/src/controller/ThreadDiagnosticsService.ts:1-664`, `packages/ws-controller/src/controller/NetworkTopologyService.ts:1-466`, `packages/ws-controller/src/server/serializeBatch.ts:1-106`, `packages/thread-br-client/src/discovery/BorderRouterRegistry.ts:1-515`, `packages/thread-br-client/src/otbr-rest/OtbrRestProbe.ts:1-50`, `packages/thread-br-client/src/otbr-rest/OtbrRestDiagnosticSource.ts:1-319`, `packages/thread-br-client/src/selection/selectBr.ts:1-92`, `packages/thread-br-client/src/selection/selectSource.ts:1-62`.

#### 3.4.1 mDNS Border Router Discovery (`_meshcop._udp` and `_trel._udp`)
- `BorderRouterRegistry` (`BorderRouterRegistry.ts:33-138`) filters and solicits DNS-SD PTR records for:
  - `_meshcop._udp.local` (`source = "meshcop"`)
  - `_trel._udp.local` (`source = "trel"`)
- **Primary Key (`extAddressHex`)**:
  - Extracted from the 8-byte binary TXT key `xa` as 16-char uppercase hex (`rawHex(params.raw("xa"), 8)`, `BorderRouterRegistry.ts:310, 496-500`).
  - Fallback for `_trel._udp`: per Thread spec 11.4.2, if TXT `xa` is missing on a TREL record, `deriveXaFromTrelInstance(name.qname)` extracts the 16-char hex EUI-64 from the DNS-SD instance label (`BorderRouterRegistry.ts:311-318, 508-514`).
- **Extracted Fields (`BorderRouterEntry`, `BorderRouterEntry.ts:14-49`, `BorderRouterRegistry.ts:346-409`)**:
  - From `_meshcop._udp`: `meshcopPort` (SRV port), `hostname` (SRV target), `addresses` (sorted IPv4 first, then IPv6 GUA `2xxx`/`3xxx`, ULA `fc`/`fd`, link-local `fe80:`, other), `extendedPanIdHex` (TXT `xp`, 8 bytes -> 16 uppercase hex chars), `networkName` (TXT `nn`), `vendorName` (TXT `vn`), `modelName` (TXT `mn`), `threadVersion` (TXT `tv`), `swVersion` (TXT `sv`), `recordVersion` (TXT `rv`), `borderAgentIdHex` (TXT `ai` preferred over `dd`), `stateBitmapHex` (TXT `sb`, 4 bytes), `activeTimestampHex` (TXT `at`, 8 bytes), `partitionIdHex` (TXT `pt`, 4 bytes), `domainName` (TXT `dn`).
  - From `_trel._udp`: `trelPort` (SRV port), plus `extendedPanIdHex`, `hostname`, and `addresses` only if `_meshcop._udp` has not already contributed to this `xa` (`meshcopWins`, `BorderRouterRegistry.ts:349-374`).
- **Bounds & Pruning**: Max `REGISTRY_MAX_ENTRIES = 256` entries, `INSTANCE_OBSERVER_CAP = 512`, `STALE_RETENTION = Hours(24)` (`BorderRouterRegistry.ts:22-32`).

#### 3.4.2 OTBR REST Port 8081 Probing and Credential Bootstrap
- When `BorderRouterRegistry.events.added` fires (or on `getOrFetch` if no capability is cached yet), `ThreadDiagnosticsService.#probeBrForRest` (`ThreadDiagnosticsService.ts:174-179, 558-595`) filters `br.addresses` to non-link-local addresses (`!isLinkLocal(addr)`, excluding `fe80:`..`febf:`) and probes them concurrently using `Promise.any` on `restProbePort` (default `8081`, configurable via `--thread-rest-probe-port` / `THREAD_REST_PROBE_PORT`, timeout `DEFAULT_REST_PROBE_TIMEOUT_MS = 3000` ms).
- `OtbrRestProbe.probe(host, port, timeoutMs)` (`OtbrRestProbe.ts:27-48`):
  1. Sends `GET /node` via `OtbrRestClient.probeNode()` to verify the endpoint is an OTBR, extract `networkName` and `extPanId`, and detect `keyFormat` (`"pascal"` on legacy OTBR vs `"camel"` on post-2024 OTBR).
  2. Calls `client.detectDiagnosticsApi()` to classify `diagnosticsApi`:
     - `"collection"`: post-2024 action model (`/api/actions` + `/api/diagnostics` + `/api/devices`)
     - `"legacy"`: `GET /diagnostics` snapshot
     - `"none"`: REST server has no diagnostics endpoints.
- **REST Credential Bootstrap** (`MatterController.ts:269-275`, `ThreadDiagnosticsService.ts:288-323`):
  - If a Border Router has a probed REST capability (`#restCaps.get(key)`), is dialable, and the controller has no locally registered Thread credentials for `extPanIdBytes`, `#maybeBootstrapCredentialsFromRest` calls `new OtbrRestClient({ host, port }).getActiveDataset()` (`GET /node/dataset/active`) once per network to register the operational dataset into `ThreadCredentialsRegistry` and promote diagnostics from slow REST-only actions to direct MeshCoP (CoAP over DTLS).

#### 3.4.3 Border Router Ranking, Hybrid Transport Selection, and Streaming Collection
- **BR Ranking (`rankBrs` in `selectBr.ts:53-91`)**:
  - Excludes BRs with only IPv6 link-local addresses (`hasDialableAddress`).
  - Scores remaining BRs by `_meshcop` TXT `sb` (state bitmap) and link-local presence:
    - Bit 7 (`BBR Active`) + Bit 8 (`BBR Is Primary`) -> score `+4`
    - Bit 7 (`BBR Active`) only -> score `+2`
    - Neither -> score `0`
    - Has at least one `fe80::/10` link-local address -> score `+1`
    - Tie-breaker: ascending alphabetical `extAddressHex`.
- **Transport Selection (`selectSource` in `selectSource.ts:43-61`, `ThreadDiagnosticsService.ts:392-455`)**:
  - When Thread credentials exist for `extPanId`, `ThreadDiagnosticsService` attempts `connectMeshcop` (DTLS handshake + CoAP Commissioner petition) across ranked BR candidates in order (`#acquireMeshcopWithFallback`).
  - If both MeshCoP and a usable REST capability (`diagnosticsApi !== "none"`) are available, `selectSource` returns a `HybridDiagnosticSource` preferring CoAP (`detailTransport` defaults to `"coap"`).
  - If MeshCoP connection fails (or all BRs are link-local-only / undialable, `#fetchRestOnly`) and a usable REST capability exists, it falls back to `OtbrRestDiagnosticSource` (`source: "otbr-rest"`).
- **Streaming Multicast Query & Caching (`ThreadDiagnosticsService.ts:138-145, 457-556`)**:
  - Issues `queryMulticast("ff03::2", { tlvTypes: [...DefaultTlvSet], windowMs: 20_000 })`:
    - `DEFAULT_TTL_MS = 3_600_000` (1 hour cache TTL for completed batches).
    - `DEFAULT_WINDOW_MS = 20_000` (20s multicast collection window).
    - `DEFAULT_FIRST_BATCH_MS = 5_000` (5s timer resolves `getOrFetch()` with the initial snapshot, setting `partialReason` to `"in_progress"`, `"meshcop_no_responses_yet"`, or `"rest_no_responses_yet"`).
    - `DEFAULT_DEBOUNCE_MS = 5_000` (5s trailing debounce for `events.batchUpdated` emissions as additional nodes respond during the 20s window).
  - **Partial Reasons (`ThreadDiagnosticsPartialReason`, `ThreadDiagnosticsService.ts:27-68, 643-663`)**:
    - Streaming partials (expire after `cacheTtlMs`): `"in_progress"`, `"meshcop_no_responses_yet"`, `"rest_no_responses_yet"`.
    - Terminal partials (never expire from `listCached()`, but do not count as a cache hit in `getOrFetch()` so subsequent calls re-try): `"petition_rejected"`, `"dtls_failed"`, `"border_router_unreachable"`, `"no_credentials"`, `"no_source"`, `"rest_unreachable"`, `"rest_protocol"`, `"timeout"`.

#### 3.4.4 `NetworkTopologyService`
- Source: `packages/ws-controller/src/controller/NetworkTopologyService.ts:36-466`.
- Watches attribute changes on clusters `49` (`0x31` `NetworkCommissioning`), `51` (`0x33` `GeneralDiagnostics`), `53` (`0x35` `ThreadNetworkDiagnostics`), and `54` (`0x36` `WiFiNetworkDiagnostics`), plus node lifecycle and `BorderRouterRegistry` events.
- Debounces graph rebuilds by `DEFAULT_DEBOUNCE_MS = 2_000` ms, runs a periodic rebuild every `DEFAULT_PERIODIC_MS = 60_000` ms, and only emits `events.topologyUpdated` when the canonical sorted graph hash (`hashTopology`, excluding `collected_at`) changes.
- `refresh()` re-reads `THREAD_REFRESH_PATHS = ["0/53/7", "0/53/8", "0/51/0", "0/53/64", "0/53/1", "0/53/2", "0/53/4"]` on online Thread nodes and `WIFI_REFRESH_PATHS = ["0/54/0", "0/54/3", "0/54/4", "0/49/1"]` on online Wi-Fi nodes with `fabricFiltered = true`, bounded by `DEFAULT_REFRESH_CONCURRENCY = 4` and `DEFAULT_REFRESH_TIMEOUT_MS = 30_000` ms.

### 3.5 Two-Step OTA Upload Registry (`OtaUploadRegistry` and `OtaUploadHandler`)

Source: `packages/ws-controller/src/controller/OtaUploadRegistry.ts:1-277`, `packages/matter-server/src/server/OtaUploadHandler.ts:1-235`, `packages/matter-server/src/controller-options.ts:31-35`.

- **Staging Directory & Limits**:
  - `tempDir`: `join(cliOptions.otaProviderDir ?? cliOptions.storagePath, "ota-uploads")` (`controller-options.ts:33`), created with mode `0o700` and verified via `lstat()` to be a real directory (not a symlink) owned by `process.getuid()` (`OtaUploadRegistry.ts:249-266`).
  - `maxInFlight`: default `5` (`--ota-upload-max-in-flight` / `OTA_UPLOAD_MAX_IN_FLIGHT`).
  - `maxSizeBytes`: default `64 * 1024 * 1024` (64 MB, `--ota-upload-max-size-mb` / `OTA_UPLOAD_MAX_SIZE_MB`).
  - `RESERVATION_TTL_MS = 60_000` (60 seconds for the HTTP `POST` to start).
- **Step 1 - Ticket Reservation (`initiateOtaUpload(peerAddress)`)**:
  - Sweeps expired unconsumed reservations, prepares the staging dir, checks `#reservations.size < #maxInFlight`, generates a 16-byte random hex ID (`uploadId = randomBytes(16).toString("hex")`, matching `/^[0-9a-f]{32}$/`), binds it to `normalizePeer(peerAddress)` (collapsing `"127.0.0.1"`, `"::1"`, and `"::ffff:127.0.0.1"` to `"loopback"`), and returns `{ upload_id, expires_in: 60, max_size }`.
- **Step 2 - Streaming HTTP Upload (`POST /ota-upload/<upload_id>`, `OtaUploadHandler.ts:44-169`)**:
  - `claim(uploadId, req.socket.remoteAddress)` verifies the ticket exists, is not yet `consumed`, has not expired, and matches the normalized peer address, then marks `reservation.consumed = true` (single-use).
  - Checks `Content-Length` header against `maxSizeBytes` (returning `413` JSON error if exceeded), opens `<tempDir>/<uploadId>.ota` with `flags: "wx"` (`O_CREAT | O_EXCL`), and streams chunks while enforcing `size <= maxSizeBytes`.
  - Calls `completeOtaUpload(uploadId)` -> `controller.storeOtaImage(filePath)` (which parses the OTA header via `otaService.updateInfoFromStream` and imports into `otaService.store(stream, updateInfo, "local")`), invalidates cached update results for `(vid, pid)`, deletes the staged file in `release(uploadId)`, and responds `200 OK` with `MatterSoftwareVersion` (`update_source: "local"`).
- **Orphan Cleanup**: At startup (`MatterServer.ts:194`), `controller.otaUploads.cleanupOrphans()` deletes any leftover `/^[0-9a-f]{32}\.ota$/` files in `tempDir` (`OtaUploadRegistry.ts:224-243`).

### 3.6 Startup Directory Ingestion: Revocation Sets, PAA Certificates, and OTA Provider Files

Source: `packages/matter-server/src/MatterServer.ts:182-197`, `packages/matter-server/src/revocation-sets.ts:1-68`, `packages/matter-server/src/certificates.ts:1-126`, `packages/matter-server/src/ota.ts:1-61`.

| CLI Flag / Env Var | Module & Function | Startup Timing in `MatterServer.ts` | File Matching & Validation Rules | Persistence & Post-Import File Disposition |
|---|---|---|---|---|
| `--revocation-sets-dir <path>` (`REVOCATION_SETS_DIR`) | `revocation-sets.ts`: `loadRevocationSets(controller, dir)` | **Awaited before `server.start()`** (`MatterServer.ts:183-185`) so no commissioning can run before revocations are active. | Reads sorted `*.json` files (case-insensitive `.endsWith(".json")`), follows symlinks via `stat(path).isFile()`, parses CHIP revocation sets via `DclCertificateService.parseRevocationSet(utf8)`, and calls `controller.installRevocations(set)`. Invalid files are logged as errors and skipped. | Installed **in memory only** (`DclCertificateService`); files are **kept on disk** and reloaded on every startup (`revocation-sets.ts:19-21`). |
| `--certificates-dir <path>` (`CERTIFICATES_DIR`) | `certificates.ts`: `importCertificates(service, dir)` | **Fire-and-forget** after `controller.certificateService()` resolves (`MatterServer.ts:188-192`) so waiting for the initial DCL fetch does not delay server startup. | Matches `/^.+?(?<production>\.prod)?\.paa\.(?<format>der\|pem)$/i`. Follows symlinks via `stat(path).isFile()`. `.der` holds 1 DER cert; `.pem` holds 1+ `-----BEGIN CERTIFICATE-----` blocks (and no non-CERTIFICATE PEM blocks). Pre-validates all certs in a file via `Paa.fromAsn1(der)` before storing any (`certificates.ts:62-66`). | Stored in persisted `DclCertificateService` trust store as `isProduction = true` if filename ends in `.prod.paa.{der,pem}`, else `test`. A `.prod` file upgrades an existing `test` cert with the same `subjectKeyIdentifier` (`deleteCertificate` + `addCertificate`); a `test` file never downgrades a stored cert. **Deletes the file (`unlink(path)`) after all its certs are stored**; invalid files are kept (`certificates.ts:84-97`). |
| `--ota-provider-dir <path>` (`OTA_PROVIDER_DIR`) | `ota.ts`: `initializeOta(controller, cliOptions)` -> `loadOtaFiles(controller, dir)` | Triggered on `controller.commandHandler.events.started.once(...)` when `!cliOptions.disableOta` (`MatterServer.ts:193-196`). | **Requires `--enable-test-net-dcl`**: if `--ota-provider-dir` is set without `--enable-test-net-dcl`, logs a warning and ignores the directory (`ota.ts:15-21`). Iterates regular files (`e.isFile()`), **skips `*.json`** metadata files, and calls `controller.storeOtaImageFromFile(filePath)`. | Imported into the controller's persistent `DclOtaUpdateService` (`"local"` source). **Deletes each OTA file (`unlink(filePath)`) after a successful import**; failed files are logged and kept (`ota.ts:44-52`). |
