# Prototype WebSocket Command Dispatcher and Cluster TLV-to-JSON Serialization

Type: prototype
Status: closed
Blocked by: 01-survey-matterjs-server-websocket-and-http-contract.md, 03-audit-rs-matter-controller-integration-surface.md

## Question

Building on [Survey matterjs-server WebSocket and HTTP Wire Contract](01-survey-matterjs-server-websocket-and-http-contract.md) and [Audit rs-matter-controller Public Surface and Server Mapping Gaps](03-audit-rs-matter-controller-integration-surface.md), what should the concrete Rust types and traits look like for the WebSocket Session command dispatcher and bidirectional Matter TLV <-> Python/OHF JSON conversion? Produce a concrete Rust API prototype covering:
1. The typed wire models (`ServerInfoMessage`, `CommandMessage`, `SuccessResultMessage`, `ErrorResultMessage`, `EventMessage`, `MatterNodeData`, `AttributesData` keyed by Attribute Path `"<endpoint>/<cluster>/<attribute>"`, `ServerErrorCode` `0..11` and `100..106`) and per-connection lifecycle (`start_listening`, per-connection `subscribe`/`unsubscribe`, event broadcast batching, and concurrent command deduplication).
2. The `ClusterCodecRegistry` translating between `rs-matter-controller`'s `OwnedTlv` / typed cluster handles and the Python Matter Server JSON wire format (camelCase/snake_case field normalization, 64-bit integer safe serialization, byte buffers as base64/hex, nullable fields, wildcard Attribute Path reads/writes, and command name + JSON payload dispatch).
3. Test Node support (`import_test_node` with Node IDs `>= 900000` via `TestNodeCommandHandler`) so dashboard and client integration tests run identically alongside real `CommissionedNode` instances.

## Resolution

Locked in [spec.md](../spec.md) (Implementation Decisions Sections 1, 3, 4, and 8):

1. **Wire Envelopes & `WebSocketSession` Lifecycle**:
   - Defined in `crates/rs-matter-ws-client` (`ServerInfoMessage` at schema 14 / min 11, `CommandMessage` with `null`/omitted `args` normalization, `SuccessResultMessage`, `ErrorResultMessage` with `ServerErrorCode` `0..=11` and `100..=106`, `status`, `cluster_status`, `CommissionFailureReason`, all 16 `EventMessage` variants, `MatterNodeData`, and all 44 `APICommands`).
   - `WebSocketSession` in `crates/rs-matter-ws-controller` implements adaptive `Direct`/`Queued` backpressure (`high_water` `1 MiB..=50 MiB`, outbox cap `max(1000, node_count * 20)`, `send_reliable`, `send_ordered` pinned/droppable, `send_coalescable`), 30s ping keepalive, 5m flush watchdog, `node_updated` 2s debounce / 10s max deferral with immediate flush before `endpoint_added`, and per-connection concurrent unicast `device_command` invoke deduplication.
2. **`ClusterCodecRegistry`**:
   - Dual tag-based (`AttributesData`, `read_attribute`, `read`, `subscribe`, `attribute_updated`) and name-based (`device_command`, `batched_device_commands`, `send_webrtc_provider_command`, `node_event`) TLV <-> JSON codecs with `FIELD_NAME_OVERRIDES`, `MATTER_EPOCH_OFFSET_S` (`946_684_800`) / `MATTER_EPOCH_OFFSET_US` conversion, 32-bit packed bitmaps, base64 / `"hex:..."` byte encodings, BigInt-aware unquoted JSON numbers, and all Matter 1.6 standard + 18 custom vendor clusters.
3. **`TestNodeCommandHandler`**:
   - Parses diagnostic JSON dumps (`data.node`, `data.server.nodes`, `data.nodes`), assigns sequential IDs starting at `TEST_NODE_START = 0xffff_fffe_0000_0000` (and routes any `node_id >= 900_000`), and serves all node queries, attribute reads/writes, and command invocations in memory while broadcasting standard WebSocket events.
