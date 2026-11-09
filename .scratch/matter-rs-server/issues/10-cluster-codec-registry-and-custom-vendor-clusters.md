# Implement ClusterCodecRegistry and Custom Vendor Clusters (`rs-matter-ws-controller`)

Type: task
Status: closed
Blocked by: 09-workspace-lints-wire-models-and-async-ws-client.md

## Summary

Implement `ClusterCodecRegistry` and the custom vendor cluster catalog in `crates/rs-matter-ws-controller/src/{codec.rs,custom_clusters.rs}`, providing bidirectional translation between `rs-matter-controller` TLV payloads (`OwnedTlv` / `TlvValue` and typed Matter 1.6 cluster structs) and the Open Home Foundation JSON wire format (tag-based attribute serialization vs name-based command/event serialization, `FIELD_NAME_OVERRIDES` dual-key emission, Matter epoch offsets, packed 32-bit bitmaps, base64/hex byte strings, wildcard **Attribute Path** expansion, and all 18 custom vendor/draft clusters plus WAGO's `WindowCovering` extension) as specified in [spec.md](../spec.md) Section 4.

## Deliverables & Acceptance Criteria

- [x] **Dual Tag-Based & Name-Based TLV <-> JSON Conversion (`crates/rs-matter-ws-controller/src/codec.rs`)**:
  - Implement `ClusterCodecRegistry` indexing all Matter 1.6 standard clusters and custom vendor clusters by numeric `cluster_id: u32` and normalized cluster name:
    - `decode_attribute_tag_based(&self, cluster_id: u32, attr_id: u32, tlv: &TlvValue) -> serde_json::Value`: serializes struct fields using decimal TLV context tag string keys (`"0"`, `"1"`, ...) for `MatterNodeData.attributes`, `read_attribute`, `read`, `subscribe` / `subscription_report`, and `attribute_updated`.
    - `encode_attribute_from_json(&self, cluster_id: u32, attr_id: u32, value: &serde_json::Value) -> Result<OwnedTlv, CodecError>`: converts incoming JSON attribute writes and tag-based legacy attribute caches (`convertWebSocketTagBasedToMatter`) into `OwnedTlv`.
    - `encode_command_request(&self, cluster_id: u32, command_name: &str, payload: &serde_json::Value) -> Result<(u32, Option<OwnedTlv>, bool), CodecError>`: resolves `command_name` (camelCase or snake_case, matching field keys case- and separator-insensitively via `canonical_key`), returns `(command_id, encoded_tlv, requires_timed_invoke)`.
    - `decode_command_or_event_name_based(&self, cluster_id: u32, item_id: u32, tlv: &TlvValue) -> serde_json::Value`: serializes struct fields using `matter_name_to_wire_field(raw_name, cluster_name)` (acronym-preserving camelCase with `FIELD_NAME_OVERRIDES`, emitting both `wire_name` and `property_name` when they differ) for `device_command` responses, `batched_device_commands` responses, `send_webrtc_provider_command` responses, and `node_event.data`.
- [x] **Scalar, Timestamp, Bitmap, Byte String, and Unmodeled Fallback Rules**:
  - Convert `epoch-s` and `epoch-us` fields by adding `MATTER_EPOCH_OFFSET_S` (`946_684_800`) and `MATTER_EPOCH_OFFSET_US` (`946_684_800_000_000`) when decoding Matter TLV to JSON, and subtracting them when encoding JSON to Matter TLV.
  - Pack bitmap fields into unsigned 32-bit integers (`u32`) on outgoing JSON, and accept either packed `u32` integers or boolean-flag objects on incoming JSON.
  - Encode octet strings (`OctetString`) as standard base64 strings on outgoing JSON, and accept both base64 strings and `"hex:<hex>"` prefixed strings on incoming writes and command payloads.
  - Preserve 64-bit (`u64`, `i64`) and 128-bit (`u128`, `i128`) integers as unquoted JSON numbers.
  - Handle unmodeled or unknown clusters/attributes/events gracefully by converting octet strings to base64, mapping arrays recursively, and preserving TLV structs as tag-keyed JSON objects.
  - Implement `MatterNodeData` derivation helpers: `get_date_as_string` (`"YYYY-MM-DDTHH:MM:SS.mmm000"`), `is_bridge_node` (checking Descriptor DeviceTypeList `"<ep>/29/0"` for Aggregator `0x000e` or BridgedNode `0x0013`), `determine_matter_version` (from `"0/40/21"` `SpecificationVersion` or `"0/40/0"` `DataModelRevision`), and `compute_endpoint_parents` (from Descriptor `PartsList` `"<ep>/29/3"`).
  - Implement wildcard **Attribute Path** expansion against a node's cached `EndpointTree` and attributes for `"*"`, `65535` (`0xffff`), and `4294967295` (`0xffff_ffff`).
- [x] **Standard Matter 1.6 & Custom Vendor Cluster Catalog (`crates/rs-matter-ws-controller/src/custom_clusters.rs`)**:
  - Register all Matter 1.6 standard clusters supported by `rs-matter-controller` plus `CameraAVStreamManagement` (`0x0551`), `WebRTCTransportProvider` (`0x0553`), `WebRTCTransportRequestor` (`0x0554`), `Chime` (`0x0556`), `ElectricalPowerMeasurement` (`0x0090`), and `ElectricalEnergyMeasurement` (`0x0091`).
  - Register all 18 custom vendor/draft clusters and 1 standard cluster extension matching `@matter-server/custom-clusters`:
    1. `AqaraAmbientSensingConfigurationCluster` (`0x115ffc0a` / `291503114`, vendor `0x115f`: attributes `0x0000..=0x0008`, `0x0010` `zones` list of `AqaraZoneStruct`, `0x0011..=0x0014`, `0x0016`, `0x0023`, `0x0029..=0x002f`; commands `0x00..=0x0a` with response commands `0x05`, `0x07`, `0x09`, `0x0b`).
    2. `AqaraRadarSensingUnionCluster` (`0x115ffc0b` / `291503115`: attributes `0x0000..=0x0002`; event `0x00` `motionDetected`).
    3. `AqaraOccupantLocationCluster` (`0x115ffc0c` / `291503116`: attributes `0x0000`, `0x0007`; commands `0x00` `subscribeLocationData`, `0x01` `removeDetectionTarget`; event `0x00` `locationInfo` list of `AqaraTargetStruct`).
    4. `AqaraLedStripCluster` (`0x115ffc0f` / `291503119`: attributes `0x0013`, `0x0015`, `0x0016`).
    5. `DraftElectricalMeasurementCluster` (`0x00000b04` / `2820`: attributes `0x0505`, `0x0508`, `0x050b`, `0x0600..=0x0605`).
    6. `EveCluster` (`0x130afc01` / `319486977`, vendor `0x130a` / `4874`: attributes `0x130a0000..=0x130a0003`, `0x130a0006..=0x130a000e`, `0x130a0010..=0x130a0015`, `0x130a0017`, `0x130a0018`, including `single` float energy attributes `voltage` `0x130a0008`, `current` `0x130a0009`, `watt` `0x130a000a`, `wattAccumulated` `0x130a000b`).
    7. `HeimanCluster` (`0x120bfc01` / `302775297`, vendor `0x120b`: attributes `0x0010..=0x0016`, `0x1004`; commands `0x00` `mutingSensor`, `0x01` `sirenActivate`).
    8. `IkeaValveCalibrationCluster` (`0x117cfc01` / `293403649`, vendor `0x117c`: attributes `0x0000`, `0x0001`; command `0x00` `triggerCalibration`).
    9. `InovelliCluster` (`0x122ffc31` / `305134641`, vendor `0x122f`: attributes `0x122f0061`, `0x122f0062`, `0x122f0106`).
    10. `NeoCluster` (`0x125dfc11` / `308149265`, vendor `0x125d`: attributes `0x125d0021..=0x125d0024`).
    11. `TclDehumidifierCluster` (`0x1334fc03` / `322239491`, vendor `0x1334`: attributes `0x0000..=0x0006`).
    12. `ThirdRealityMeteringCluster` (`0x130dfc02` / `319683586`, vendor `0x130d`: attributes `0x0000`, `0x0400`, `0x0301`, `0x0302`).
    13. `UnitTestingCluster` (`0xfff1fc05` / `4294048773`, vendor `0xfff1`: attributes `0x0017` `floatSingle`, `0x0019` `octetString`, `0x0025` `structAttr` `UnitTestingSimpleStruct`, `0x002a` `listLongOctetString`).
    14. `WagoCluster` (`0x1534fc00` / `355793920`, vendor `0x1534`: attributes `0x00000000` `directlyConnected`, `0x00000001` `switchType`) plus WAGO `WindowCovering` (`0x0102`) extension attributes `0x15340001..=0x15340005` (`WagoTravelTimeUp`, `WagoTravelTimeDown`, `WagoSlatRotationTime`, `WagoManualMode`, `WagoBlindType`).
    15. `YeelightBasicCluster` (`0x1312fc00` / `320011264`, vendor `0x1312`: attributes `0x13120000..=0x13120002`).
    16. `YeelightBasicConfigCluster` (`0x1312fc01` / `320011265`: attributes `0x13120001..=0x13120003`; command `0x13120000` `setMicMusicMode`).
    17. `YeelightCubeControlCluster` (`0x1312fc02` / `320011266`: attributes `0x13120000`, `0x13120001`; command `0x13120002` `updateTopology`).
    18. `YeelightEnhancedColorEffectConfigV2Cluster` (`0x1312fc05` / `320011269`: attributes `0x13120000`, `0x13120001`; commands `0x13120000`, `0x13120002`, `0x13120006..=0x1312000f` with response commands `0x13120001`, `0x13120003`, `0x13120004`) and `YeelightOverTheAirCluster` (`0x1312fc11` / `320011281`: attributes `0x13120000`, `0x13120001`).
- [x] **Verification**:
  - Unit and property tests in `crates/rs-matter-ws-controller` verifying tag-based vs name-based struct serialization/deserialization, `FIELD_NAME_OVERRIDES` dual-key output, `epoch-s` / `epoch-us` offset round-trips (`946_684_800`), 32-bit bitmap packing/unpacking, base64 and `"hex:..."` byte encodings, wildcard **Attribute Path** expansion, and all 18 custom vendor/draft clusters plus WAGO `WindowCovering` extension attributes.

## Resolution

- Implemented `CustomClusterSchema`, `ClusterFieldSchema`, `ClusterFieldType`, `CustomAttributeDef`, `CustomCommandDef`, and `CustomEventDef` in `crates/rs-matter-ws-controller/src/custom_clusters.rs`, covering all 18 custom vendor/draft clusters (`Aqara`, `DraftElectricalMeasurement`, `Eve`, `Heiman`, `IKEA`, `Inovelli`, `Neo`, `TCL`, `ThirdReality`, `UnitTesting` / `FaultInjection` / `SampleMei`, `WAGO`, and `Yeelight`), WAGO `WindowCovering` (`0x0102`) and Aqara `DoorLock` (`0x0101`) extensions, and Matter 1.6 `CameraAVStreamManagement` (`0x0551`), `WebRTCTransportProvider` (`0x0553`), `WebRTCTransportRequestor` (`0x0554`), and `Chime` (`0x0556`).
- Implemented `ClusterCodecRegistry`, `ClusterCodecRegistrySnapshot`, `CodecError`, `MATTER_EPOCH_OFFSET_S`, `MATTER_EPOCH_OFFSET_US`, `FIELD_NAME_OVERRIDES`, `matter_name_to_wire_field`, `matter_name_to_property_field`, `canonical_key`, `get_date_as_string`, `is_bridge_node`, `determine_matter_version`, `compute_endpoint_parents`, and wildcard `AttributePath` expansion in `crates/rs-matter-ws-controller/src/codec.rs`.
- Added integration and round-trip tests in `crates/rs-matter-ws-controller/tests/codec_and_custom_clusters.rs` and verified `cargo test -p rs-matter-ws-controller --test codec_and_custom_clusters` and `cargo test -p rs-matter-ws-client --test repo_guardrails` pass.
