# Decode Compact Matter TLV in the Custom Cluster Poller

Status: needs-info
Type: task
Blocked by: none

Follow [Parallel Work in One Shared Working Tree](../../../docs/agents/parallel-work.md).

## What to build

Found on 2026-11-10 at d909e52 by [upgrade ticket 06](../../dependency-major-upgrades/issues/06-wire-format-known-answer-vectors-and-ota-fixture.md): the Custom Cluster Poller turns valid Matter TLV that falls outside upstream's canonical subset into `null`. Its reader, `ControllerAttributeReader::handle_read_attributes` (`crates/rs-matter-ws-controller/src/services.rs:261-301`), reads each path with `read_attr_raw` (lines 274-276) and converts the bytes with `tlv_bytes_to_tag_json(&tlv.0)` (line 279). That function special-cases only a 5-byte anonymous single-precision float (`0x0A`) and a 9-byte anonymous double (`0x0B`) (lines 328-343), passes everything else to upstream `decode_tlv` (line 345), and maps any error to `null` (line 347).

Upstream `decode_tlv` (read-only, `matter-rs@d7d3ae3`, `crates/rs-matter-controller/src/rs_matter.rs:480-490`, element decoder at lines 492-617) reads only the canonical subset that upstream's own `encode_tlv` writes:

- tags: anonymous or 1-byte context tags only (lines 396-397); any other tag fails with "unsupported TLV tag control" (line 516);
- element types: `0x03` and `0x07` (8-byte signed and unsigned integers), `0x08` and `0x09`, `0x0D` (UTF-8 with a 2-byte length), `0x11` (octets with a 2-byte length), `0x14`, `0x15`, `0x17`, and `0x18` (lines 399-408); every other type fails with "unsupported TLV element type" (lines 608-613);
- `TlvValue` has no float or array variant (lines 385-394).

Matter TLV (Matter Core Specification Appendix A) also allows 1-, 2-, and 4-byte integers, single and double floats, 1-, 4-, and 8-byte string lengths, arrays (`0x16`, the encoding of list attributes), and other tag forms. Device SDKs use the smallest integer and length encoding that fits.

The same bytes reach WebSocket Sessions through a second decoder that has the same limitation:

- `read_attr_raw` applies every read to the AttributeCache (upstream `src/clusters.rs:254-282`), which broadcasts it (`src/subscription.rs:1155`).
- The handler turns each update into an `attribute_updated` Event Notification through the Cluster Codec Registry (`crates/rs-matter-ws-controller/src/handler.rs:2171-2198`).
- `ClusterCodecRegistry::decode_attribute_owned_tlv_to_json` (`crates/rs-matter-ws-controller/src/codec.rs:794-804`) decodes through upstream `OwnedTlv::decode_tlv_value` (`src/subscription.rs:79-85`), which calls the same `decode_tlv`, and the bridge maps the error to `null` (`handler.rs:2188`).

### Impact on Real Devices

The poller reads only the four Eve energy attributes `watt`, `wattAccumulated`, `voltage`, and `current` (`0x130a000a`, `0x130a000b`, `0x130a0008`, `0x130a0009`; `services.rs:60-65`). It reads them on vendor `0x130a` nodes that expose EveCluster `0x130afc01` and lack ElectricalPowerMeasurement `0x0090` (`check_polled_attributes`, `services.rs:941-987`). These are the only `polled_read_only` attributes in the registry, all `Float32` (`crates/rs-matter-ws-controller/src/custom_clusters.rs:942-957`), and a device encodes them as single-precision floats. On such a device:

- `tlv_bytes_to_tag_json` decodes the float, but its result reaches only `PolledAttributeUpdate` broadcasts, which no production code subscribes to (see Notes).
- For each poll, Home Assistant receives the bridge's `attribute_updated` with `null` for all four values.
- `build_commissioned_node_data` skips attributes the registry cannot decode (`handler.rs:3053-3071`), so `get_node` and `start_listening` would omit them.
- `check_polled_attributes` registers only Eve paths present in the node's attributes (`services.rs:977-984`), so such a node may never be registered for polling at all.

No other custom vendor cluster is polled. The bridge and the node overlay, however, decode every subscribed attribute the same way, so any custom vendor cluster attribute that a device encodes outside the subset also reads as `null` or goes missing. Examples:

- Neo (`0x125dfc11`) `watt` and `voltage` (`UInt32`, `custom_clusters.rs:1113-1116`) whenever the value fits a 1-, 2-, or 4-byte integer;
- any octet or character string attribute shorter than 256 bytes on any custom vendor cluster.

At `d7d3ae3` this is latent. Upstream fills `read_attr_raw` from responder attributes on the `VirtualFabricNetwork`, the AttributeCache, and node records (`src/clusters.rs:406-418` and following). All of these hold upstream-encoded bytes unless a caller injects other bytes through `simulate_report_data` (`src/subscription.rs:1988-2007`). The problem becomes user-visible as soon as device-encoded TLV reaches these paths, and nothing in this repository guards against it.

### Reproducer

Reproduce at d909e52. On 2026-11-10 these lines ran in a scratch crate that depends on `rs-matter-ws-controller` and `rs-matter-controller` by path, and every assertion holds:

```rust
use rs_matter_controller::subscription::OwnedTlv;
use rs_matter_ws_controller::codec::ClusterCodecRegistry;
use rs_matter_ws_controller::services::tlv_bytes_to_tag_json;
use serde_json::json;

let registry = ClusterCodecRegistry::new();
// Eve `watt` (0x130afc01 / 0x130a000a) = 42.5 as a device encodes it: anonymous float32 (0x0A).
let device_float = [0x0a, 0x00, 0x00, 0x2a, 0x42];
assert_eq!(tlv_bytes_to_tag_json(&device_float), json!(42.5));
assert!(registry
    .decode_attribute_owned_tlv_to_json(0x130a_fc01, 0x130a_000a, &OwnedTlv(device_float.to_vec()))
    .is_err());
// Spec-valid compact elements: uint8, UTF-8 and octets with 1-byte lengths, an array.
let compact: [&[u8]; 4] = [
    &[0x04, 0x07],
    &[0x0c, 0x02, b'h', b'i'],
    &[0x10, 0x02, 0xfb, 0xff],
    &[0x16, 0x04, 0x01, 0x18],
];
for bytes in compact {
    assert_eq!(tlv_bytes_to_tag_json(bytes), serde_json::Value::Null);
}
// The registry's own encoding of `watt` = 42.5 is the f32 bit pattern as an 8-byte unsigned.
let canonical = registry
    .encode_attribute_json_to_tlv(0x130a_fc01, 0x130a_000a, &json!(42.5))
    .unwrap();
assert_eq!(canonical.0, [0x07, 0x00, 0x00, 0x2a, 0x42, 0x00, 0x00, 0x00, 0x00]);
assert_eq!(tlv_bytes_to_tag_json(&canonical.0), json!(1_110_048_768u64));
```

For the float and each compact case, the registry fails with `TlvDecode` ("unsupported TLV element type"). The byte strings follow Matter Core Specification Appendix A: in the control byte, the top three bits are the tag form and the low five bits are the element type.

### Candidate Fixes

Triage chooses the fix; this ticket does not prefer any of them:

1. **In this repository, decode through the Cluster Codec Registry** in tag-based mode ([ADR-0002](../../../docs/adr/0002-websocket-session-multiplexing-adaptive-backpressure-and-cluster-codec-registry.md) lines 31-39). `ControllerAttributeReader` would call `decode_attribute_owned_tlv_to_json`, as `read_attribute` does (`handler.rs:4698`). Polled values then become schema-aware and match `attribute_updated` and `read_attribute` (the `Float32` bit pattern above decodes to `42.5`). On its own, though, this option does not decode compact TLV, because the registry reads through the same upstream `decode_tlv`.
2. **In this repository, add a full Matter TLV reader** covering all of Appendix A next to the registry. It would normalize device TLV into upstream `TlvValue` (widened integers, 2-byte-length strings and octets, arrays as `List`) before decoding. Both the poller's reader and `decode_attribute_owned_tlv_to_json` would use it, so the bridge, the node overlay, `read_attribute`, and the topology refresh are covered too.
   - Floats need a convention because `TlvValue` has no float variant; the registry's bit-pattern encoding needs the attribute schema to read the value back.
   - Upstream stays unmodified, as [CODING_STANDARDS.md](../../../CODING_STANDARDS.md) line 67 requires.
3. **Ask upstream** to extend `decode_tlv` and `TlvValue` to the full Matter TLV grammar. This would go through the upstream owner and the upstream tracker; this repository never writes to either. It fixes every caller here without local code and leaves only the schema question of option 1, but it waits on upstream.

Options 1 and 2 can be combined, and option 3 can follow either of them.

## File ownership

Set at triage from the chosen option. Candidates:

- `crates/rs-matter-ws-controller/src/services.rs`: only `ControllerAttributeReader` and `tlv_bytes_to_tag_json`
- `crates/rs-matter-ws-controller/src/codec.rs`: only a new TLV reader and `decode_attribute_owned_tlv_to_json`
- one new test file under `crates/rs-matter-ws-controller/tests/`

## Acceptance criteria

Proposed, to confirm at triage:

- [ ] A new test feeds device-encoded TLV through the poller's reader and asserts the decoded JSON. The inputs are an anonymous single-precision float for each Eve energy attribute, plus 1-, 2-, and 4-byte integers, 1-byte-length strings and octets, and an array. Each input is literal bytes with a comment deriving them from Matter Core Specification Appendix A.
- [ ] The same bytes, once applied to the AttributeCache, reach a WebSocket Session as `attribute_updated` with the decoded value rather than `null`, and they appear in `MatterNodeData.attributes`.
- [ ] Canonical upstream bytes decode exactly as before on every path. `compat_wire_formats` (upgrade ticket 06) and the existing poller, codec, and handler suites pass unchanged.
- [ ] This ticket modifies no file in `/home/gp/Projects/matter-rs`.
- [ ] The test is written first and fails before the fix (paste the failure into Comments).

## Verification

```sh
cargo test -p rs-matter-ws-controller --test services_thread_testnodes_and_camera --test codec_and_custom_clusters --test ws_session_and_controller_handler --test compat_wire_formats
cargo clippy -p rs-matter-ws-controller --all-targets -- -D warnings
rustfmt --edition 2024 --check crates/rs-matter-ws-controller/src/services.rs crates/rs-matter-ws-controller/src/codec.rs
```

## Notes

- **Why nothing caught this:**
  - The poller tests read JSON from a test `NodeAttributeReader` (`crates/rs-matter-ws-controller/tests/services_thread_testnodes_and_camera.rs:189`).
  - The `VirtualFabricNetwork` serves only upstream-encoded TLV.
  - Upgrade ticket 06's poller vector (`custom_cluster_poller_tlv_octets_emit_padded_standard_base64` in `crates/rs-matter-ws-controller/tests/compat_wire_formats.rs`) had to use the canonical 2-byte-length form for that reason.
- **No production subscriber for the poller's broadcast at d909e52:**
  - `CustomClusterPoller::subscribe_attribute_updates` (`services.rs:1141`) is called only by that test file (line 274).
  - `ControllerAttributeReader::subscribe_updates` (`services.rs:255`) is called by nothing.
  - Polled values therefore reach WebSocket Sessions only through the AttributeCache bridge, although [ADR-0004](../../../docs/adr/0004-websocket-ble-proxy-ota-upload-tickets-and-background-services.md) line 27 and [spec.md](../spec.md) line 44 say the poller broadcasts `attribute_updated`. Triage may want that gap tracked separately.
- **The same reader also serves Thread topology** (`handler.rs:1695-1711` and line 6448):
  - `NetworkTopologyService::refresh` (`crates/rs-matter-ws-controller/src/thread_diag.rs:2727-2804`) handles `THREAD_REFRESH_PATHS` (lines 55-57), including `0/53/7` NeighborTable and `0/53/8` RouteTable, which Matter encodes as arrays of structures.
  - It copies the returned values into its node attributes (lines 2786-2800) before rebuilding the topology (line 2802), so device-encoded tables would become `null` in `get_network_topology` and `network_topology_updated`.
  - `ThreadDetailsPoller` (lines 2247-2267) discards the returned values and relies on the bridge.
- **Related, schema-blind output for canonical bytes:** `tlv_bytes_to_tag_json` returns a `Float32` stored in the registry's bit-pattern convention (`codec.rs:1677-1687`) as an integer (`1110048768` for `42.5`, as the reproducer shows), while the registry decodes it to `42.5` (`codec.rs:1393`). At d909e52 this has no user-visible effect because nothing subscribes to the poller's broadcast. Option 1 removes it.
- **Upstream facts** (read-only, `matter-rs@d7d3ae3`, `crates/rs-matter-controller`):
  - `OwnedTlv::from_bytes` documents its input as canonical TLV (`src/subscription.rs:50`).
  - `resolve_live_attr_tlv` tries responder attributes, then the AttributeCache, then node records (`src/clusters.rs:406-418`).
  - `apply_attribute_report` persists and broadcasts every read (`src/subscription.rs:1084-1157`).
- **Out of scope:** changing the upstream repository from this repository.

## Comments

On 2026-11-10, the Chief of Staff set this ticket to `needs-info`: the defect is latent at `matter-rs@d7d3ae3`, because upstream does not yet pass device-encoded TLV to these paths, so no user sees it today. It is revisited under Schedule 6 (Upstream Drift and Coordination Watch) when upstream starts passing device-encoded TLV or changes `decode_tlv`, and the upstream half (candidate 3) is recorded on the wiki's Upstream Coordination page for an upstream session, since this repository never writes to the upstream tracker.
