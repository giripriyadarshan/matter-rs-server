# Serve and Accept Epoch-Typed Attribute Values as Raw Matter Epoch on `/ws`

Status: closed
Type: task
Blocked by: none

Follow [Parallel Work in One Shared Working Tree](../../../docs/agents/parallel-work.md).

## What to build

Found on 2026-11-10 at `542e426` (and again at `0cd4a54`, with upstream `matter-rs@d7d3ae3`) by [ticket 26](26-verify-epoch-attribute-representation-parity-on-ws.md), whose [research 05](../research/05-epoch-typed-attribute-wire-representation.md) has the sources and probes. Line numbers below are at `0cd4a54`.

Both reference servers put the raw value a device reports on `/ws` for Matter `epoch-us` (microseconds since 2000-01-01T00:00:00Z, unsigned 64-bit) and `epoch-s` (seconds since then, unsigned 32-bit; Matter Core sections 7.19.2.3 and 7.19.2.4), and both expect that raw value on input:

- **python-matter-server** (`home-assistant-libs/python-matter-server@4c820ed`, CHIP SDK `v1.4.2.0`) serves the SDK's TLV decode unchanged and writes command and attribute values unchanged (research 05 section 3).
- **matterjs-server** (`matter-js/matterjs-server@0bd06f2`, matter.js `0.18.0`) gets Unix time from matter.js's `TlvEpochS` and `TlvEpochUs`, subtracts `MATTER_EPOCH_OFFSET_*` in `convertMatterToWebSocket`, and adds it back on input (research 05 section 2).

The Cluster Codec Registry does the opposite for every field it types `EpochS` or `EpochUs`:

- `decode_tlv_with_type` adds `MATTER_EPOCH_OFFSET_S` or `MATTER_EPOCH_OFFSET_US` (`crates/rs-matter-ws-controller/src/codec.rs:1445-1466`);
- `encode_json_with_type` subtracts it (lines 1711-1744) and encodes a result below zero as a signed TLV integer (lines 1720-1725 and 1737-1742) instead of rejecting it, and does not check epoch-s against `u32`;
- [ADR-0002](../../../docs/adr/0002-websocket-session-multiplexing-adaptive-backpressure-and-cluster-codec-registry.md) (line 35) and [spec.md](../spec.md) (lines 13, 41, 175, and 286) prescribe this, based on the wrong claim in [research 01](../research/01-matterjs-server-websocket-and-http-contract.md) (lines 226-228; research 05 section 7).

The registry types 13 of the 77 epoch-typed elements of Matter 1.6.1 this way (35 registry paths; research 05 section 5.1):

- TimeSynchronization (`0x0038`): `UTCTime` (`0x0000`), `LocalTime` (`0x0007`), `TimeZoneStruct.ValidAt` (attribute `0x0005`, command `SetTimeZone`), `DSTOffsetStruct.ValidStarting` and `ValidUntil` (attribute `0x0006`, command `SetDSTOffset`), and `SetUTCTime.UTCTime` (`time_synchronization_cluster_schema`, `codec.rs:3457-3599`);
- GroupKeyManagement (`0x003F`): `GroupKeySetStruct.EpochStartTime0` to `2` in `KeySetWrite` and `KeySetReadResponse` (`codec.rs:3853-3886`);
- ElectricalEnergyMeasurement (`0x0091`): `EnergyMeasurementStruct.StartTimestamp` and `EndTimestamp` (attributes `0x0001` to `0x0004`, events `0x00` and `0x01`) and `CumulativeEnergyResetStruct.ImportedResetTimestamp` and `ExportedResetTimestamp` (attribute `0x0005`) (`electrical_energy_measurement_cluster_schema`, `codec.rs:4234-4323`).

The other 64 are unmodeled, so `/ws` already serves them raw. Separately, the registry declares UnitTesting (`0xFFF1FC05`) `epochUs` and `epochS` at `0x0030` and `0x0031` (`crates/rs-matter-ws-controller/src/custom_clusters.rs:1243-1244`), which the CHIP SDK defines as the booleans `timed_write_boolean` and `general_error_boolean`; the SDK's `epoch_us` and `epoch_s` are `0x0020` and `0x0021` (`project-chip/connectedhomeip@06523c2`, `src/app/zap-templates/zcl/data-model/chip/test-cluster.xml`, lines 180-181 and 194-199).

First-start migration keeps epoch-typed attributes off the registry for exactly this reason (`contains_epoch_type`, `crates/rs-matter-ws-controller/src/legacy.rs:2514-2525`, its condition and comment at lines 2422-2425, and the function's doc comment at lines 2376-2383), so migrated values follow live ones.

User-visible impact:

- `start_listening`, `get_nodes`, `get_node`, `node_added`, `node_updated`, `diagnostics`, `read_attribute`, `read`, `attribute_updated`, `subscribe` priming, `subscription_report`, `node_event` data (ElectricalEnergyMeasurement events), and `device_command` results (`KeySetReadResponse`) serve these 13 elements 946684800 s (about 30 years) later than both reference servers. After migrating from the Python Matter Server, each of them jumps by that amount.
- A client that sends a reference server's value in `device_command` (`SetUTCTime`, `SetTimeZone`, `SetDSTOffset`, `KeySetWrite`) or `write_attribute` gets a success result, while the invoke carries a negative signed TLV integer that a CHIP SDK device rejects (`TLVReader::Get(uint64_t &)`, SDK `src/lib/core/TLVReader.cpp:243-258`).
- Test Nodes serve imported values raw, so a Test Node and a real node disagree about the same attribute.
- Writing a boolean to UnitTesting `0x0030` or `0x0031` fails ("type mismatch: expected signed integer for `epochUs`, got bool").

Reproduce at `0cd4a54` (all observed on 2026-11-10; research 05 sections 4.2 to 4.5):

1. **Live:** start `MatterServerBuilder` (`--storage-path <scratch> --port 0 --listen-address 127.0.0.1`) with a `VirtualFabricNetwork`, commission a `VirtualCommissionableDevice` with `commission_with_code`, call `start_listening`, and apply `controller().attribute_cache().apply_attribute_report(node_id, DecodedAttrReport { endpoint_id: 0, cluster_id: 0x0038, attr_id: 0x0000, data_version: 7, value_tlv }, None)` with `TlvValue::Unsigned(784111777000000)`. `attribute_updated`, `get_node`, `get_nodes`, `start_listening`, and `read_attribute` all serve `1730796577000000`.
2. **Command:** on the same node, `device_command` `SetUTCTime` with payload `{"UTCTime": 784111777000000, "granularity": 3}` returns `null`, the invoke payload's field 0 is `TlvValue::Signed(-162573023000000)`, and `read_attribute` `0/56/0` then serves `946684800000003` (the facade's simulated `SetUTCTime` stores the first unsigned field it finds, upstream `crates/rs-matter-controller/src/clusters.rs:736-747` and 819-828, here `granularity`).
3. **Migration:** the existing `legacy_data_store_migration_serves_base64_octet_strings_without_double_encoding` pins a migrated `0/56/0` of `784111777000000` as served `1730796577000000` (`crates/matter-rs-server/tests/legacy_octet_string_migration_e2e.rs:84-94` and 340-341).

Fix it (the Chief of Staff decided on 2026-11-10 to restore parity, because the wire-compatible drop-in constraint of the [map](../map.md) outranks ADR-0002's offset rule):

- **Decode:** serve an `EpochS` or `EpochUs` TLV integer exactly as received, like `UInt32` and `UInt64`, in tag-based and name-based mode. Keep both types in the registry; they still say what the field is and carry the range checks.
- **Encode:** accept a JSON integer, or the BigInt marker string the integer parsers already accept, as raw Matter epoch and encode it unchanged as `TlvValue::Unsigned`. Reject negative values, epoch-s values above `4294967295`, and epoch-us values above `18446744073709551615` with `CodecError::OutOfRange`, so `device_command` and `write_attribute` answer `InvalidArguments` and send nothing. Never encode an epoch field as `TlvValue::Signed`.
- **UnitTesting:** declare `epochUs` (`EpochUs`) at `0x0020` and `epochS` (`EpochS`) at `0x0021`, both read-write, and `timedWriteBoolean` and `generalErrorBoolean` (`Bool`, read-write) at `0x0030` and `0x0031`.
- **Migration:** remove `contains_epoch_type` and its condition, so epoch-typed attributes go through `encode_attribute_json_to_tlv` like every other modeled attribute, with ticket 27's per-element fallback; drop "epoch-typed attributes" from the doc comment and the comment above the condition.
- **Constants:** keep `MATTER_EPOCH_OFFSET_S` and `MATTER_EPOCH_OFFSET_US` (`codec.rs:26-30`, re-exported in `lib.rs:48`) and change their doc comments to say they convert a served raw value to Unix time; the codec no longer applies them.
- **TimeSyncManager:** leave its TLV alone. `ControllerNodeTimeInvokers` already encodes the Matter-epoch fields (`crates/rs-matter-ws-controller/src/services.rs:2085-2160`). Correct only the doc comments that call the Unix-based values the "wire" values: `unix_ms_to_wire_epoch_us` (lines 1803-1808) and the Unix-based fields of `SetUtcTimeRequest`, `TimeZoneEntry`, and `DstOffsetEntry` (lines 1814-1816, 1830-1832, and 1861-1868). Removing those fields is out of scope.
- Change no persisted format. The Attribute Cache already holds the device's TLV, and migration already cached epoch-typed attributes as raw TLV, so stores written before this fix serve the right values without migrating again.

## File ownership

- `crates/rs-matter-ws-controller/src/codec.rs`: only the `ClusterFieldType::EpochS` and `ClusterFieldType::EpochUs` arms of `decode_tlv_with_type` (lines 1445-1466) and `encode_json_with_type` (lines 1711-1744), and the doc comments of `MATTER_EPOCH_OFFSET_S` and `MATTER_EPOCH_OFFSET_US` (lines 26-30)
- `crates/rs-matter-ws-controller/src/custom_clusters.rs`: only the attribute list of `unit_testing_cluster` (from line 1212; the entries at lines 1243-1244 and the new `0x0020`, `0x0021`, `0x0030`, and `0x0031` entries)
- `crates/rs-matter-ws-controller/src/legacy.rs`: only `contains_epoch_type` (lines 2514-2525), its condition and comment in `convert_tag_based_json_to_owned_tlv` (lines 2422-2425), and that function's doc comment (lines 2376-2383)
- `crates/rs-matter-ws-controller/src/services.rs`: only the doc comments at lines 1803-1808, 1814-1816, 1830-1832, and 1861-1868
- `crates/rs-matter-ws-controller/tests/codec_and_custom_clusters.rs`: only `epoch_s_and_epoch_us_offset_conversions` (from line 372), which this ticket replaces, and new tests
- `crates/matter-rs-server/tests/legacy_octet_string_migration_e2e.rs`: only the constants `UTC_TIME_MATTER_EPOCH_US` and `UTC_TIME_UNIX_US` with their doc comments (lines 84-94), the `0/56/0` expectation and its comment (lines 340-341), and new attributes, expectations, and constants for migrated `0/56/5` and `0/145/1` in the same test's node file
- `crates/matter-rs-server/tests/epoch_wire_parity_e2e.rs` (new)
- Only if [ticket 32](32-real-format-python-matter-server-fixture-set.md)'s set has landed: its `expected/pending.json` entry for `0/56/0` and its `SHA256SUMS`, in a commit that changes no `Cargo.lock` or dependency (guardrail 6, [`fixtures/compat/README.md`](../../../fixtures/compat/README.md))
- ADR-0002, ADR-0003, `spec.md`, research 01, and the wiki stay with the Chief of Staff (see Notes)

## Acceptance criteria

- [ ] Every expected epoch value in the new and changed tests is a literal, never computed by this repository's code (not with `MATTER_EPOCH_OFFSET_*`, the registry, or `services.rs`). Each literal's comment gives its source:
  - the Matter definition (an offset from 2000-01-01T00:00:00Z) as a Python expression, for example `(datetime(2024, 11, 5, 8, 49, 37, tzinfo=timezone.utc) - datetime(2000, 1, 1, tzinfo=timezone.utc)) // timedelta(microseconds=1) == 784111777000000`;
  - or the reference servers' own output recorded in research 05: `784111777000000` for `0/56/0` from matterjs-server's `Converters.ts` on matter.js `0.18.0` and from python-matter-server's helpers on the `2025.7.0` wheel, TLV `0740aaee3f25c90200` for that value as both encode it, and `{"energyImported": {"energy": 12345678, "startTimestamp": 784111200, "endTimestamp": 784111777}}` for the `CumulativeEnergyMeasured` data both serve.
- [ ] `epoch_wire_parity_e2e.rs` commissions a virtual node through `MatterServer` + `MatterWsClient` + `VirtualFabricNetwork`, applies these reports with `AttributeCache::apply_attribute_report` on Endpoint 0, and asserts that `attribute_updated`, `get_node`, `get_nodes`, `start_listening`, and `read_attribute` serve each value exactly as reported, as both reference servers do:
  - `0/56/0`: `784111777000000`;
  - `0/56/5`: `[{"0": 3600, "1": 0, "2": "Europe/Berlin"}]`;
  - `0/56/6`: `[{"0": 3600, "1": 0, "2": 783306000000000}]` (2024-10-27T01:00:00Z);
  - `0/56/7`: `784115377000000`;
  - `0/145/1`: `{"0": 12345678, "1": 784111200, "2": 784111777}`;
  - `0/145/5`: `{"0": 784000000, "1": null}`.
- [ ] The same file records a `CumulativeEnergyMeasured` event (`AttributeCache::record_event`, cluster `0x0091`, event `0x00`) whose `energyImported` holds the values of `0/145/1`, and asserts the `node_event` data above.
- [ ] The same file starts a server with `--disable-auto-subscription`, calls `subscribe` for `0/56/0`, and asserts the raw value in the priming result and in the `subscription_report` of a later report (`784115377000000`).
- [ ] The same file sends `device_command` `SetUTCTime` with `{"UTCTime": 784111777000000, "granularity": 3}` and, separately, with the key `utcTime`, and asserts that `read_attribute` `0/56/0` then serves `784111777000000`. It also asserts that `{"UTCTime": -1, "granularity": 3}` fails with `ServerErrorCode::InvalidArguments` (`8`) and leaves `0/56/0` unchanged.
- [ ] Tests in `codec_and_custom_clusters.rs` replace `epoch_s_and_epoch_us_offset_conversions` and pin, through `ClusterCodecRegistry` alone:
  - raw decoding of the six attributes above, of `KeySetReadResponse` `epochStartTime0` `784111777000000`, and of the `CumulativeEnergyMeasured` event;
  - raw encoding of `setUtcTime` `{"UTCTime": 784111777000000, "granularity": 3}` to field 0 `TlvValue::Unsigned(784111777000000)` and of `keySetWrite` `epochStartTime0` `784111777000000`;
  - UnitTesting `0x0020` (`784111777000000`) and `0x0021` (`784111777`) round-tripping raw, and `0x0030` and `0x0031` encoding and decoding `true`;
  - `CodecError::OutOfRange` for `-1` in an epoch-us and an epoch-s field, `4294967296` at UnitTesting `0x0021` (epoch-s is unsigned 32-bit), and `18446744073709551616` at UnitTesting `0x0020`.
- [ ] In `legacy_octet_string_migration_e2e.rs`, the migrated `0/56/0` is expected as stored (`784111777000000`), as python-matter-server stores and serves it (research 04 F4, research 05 section 3); `UTC_TIME_UNIX_US` is gone; migrated `0/56/5` and `0/145/1` (the values above) are served as stored.
- [ ] The new and changed tests are written first and fail at the parent commit (paste the failures into Comments).
- [ ] `services_thread_testnodes_and_camera` passes unchanged (the time sync TLV does not change).
- [ ] `codec_and_custom_clusters`, `services_thread_testnodes_and_camera`, `config_legacy_and_loaders`, `compat_persisted_formats`, `compat_wire_formats`, `epoch_wire_parity_e2e`, `legacy_octet_string_migration_e2e`, `compat_golden_storage_e2e`, and `e2e_matter_server` pass, and nothing under `fixtures/` changes except as File ownership allows (`sha256sum -c` passes in `fixtures/compat/golden-storage/`).

## Verification

```sh
cargo test -p rs-matter-ws-controller --test codec_and_custom_clusters --test services_thread_testnodes_and_camera --test config_legacy_and_loaders --test compat_persisted_formats --test compat_wire_formats
cargo test -p matter-rs-server --test epoch_wire_parity_e2e --test legacy_octet_string_migration_e2e --test compat_golden_storage_e2e --test e2e_matter_server
(cd fixtures/compat/golden-storage && sha256sum -c SHA256SUMS)
cargo clippy -p rs-matter-ws-controller -p matter-rs-server --all-targets -- -D warnings
rustfmt --edition 2024 --check crates/rs-matter-ws-controller/src/codec.rs crates/rs-matter-ws-controller/src/custom_clusters.rs crates/rs-matter-ws-controller/src/legacy.rs crates/rs-matter-ws-controller/src/services.rs crates/rs-matter-ws-controller/tests/codec_and_custom_clusters.rs crates/matter-rs-server/tests/legacy_octet_string_migration_e2e.rs crates/matter-rs-server/tests/epoch_wire_parity_e2e.rs
cargo test -p rs-matter-ws-client --test repo_guardrails
```

## Notes

- **ADR amendments:** ADR-0002 gets a dated amendment that replaces the first bullet of Guardrail 4's "Scalar and special type rules" (line 35) with the raw Matter epoch rule and the input range checks; the wire `schema_version` stays 14, since schema 14 as the reference servers serve it already means raw values. [ADR-0003](../../../docs/adr/0003-config-storage-legacy-python-migration-and-startup-artifact-ingestion.md) gets a dated amendment that removes the epoch exception of its 2026-11-10 amendment (lines 41 and 43 to 45; its `0/56/0` pin becomes "served as stored"). The Chief of Staff writes both after the verification gate, together with `spec.md` (lines 13, 41, 175, and 286) and the erratum in research 01.
- **Paths outside the registry stay as they are:** `TimeSyncManager` (its own TLV, already Matter epoch), Test Nodes (imported JSON served as is, `crates/rs-matter-ws-controller/src/test_nodes.rs:451-453`), and `LegacyDataWriter` (writes no attributes).
- **Clients:** Home Assistant reads epoch values as Matter epoch (`home-assistant/core@94f471d`, `homeassistant/components/matter/sensor.py:271-290`) and reads none of the 13 elements as a time, and matterjs-server's dashboard reads and writes epoch-s values as Matter epoch (`packages/dashboard/src/util/time.ts:7-8`, 14-16, and 41-49 at `0bd06f2`). No client relying on this server's Unix values is known; the ADR-0002 amendment and the release notes should say that these 13 elements move by 946684800 s.
- **Testing seam:** the virtual node's `SetUTCTime` side effect stores the first unsigned field of the payload (upstream `clusters.rs:819-828`), which after the fix is `UTCTime`, so `read_attribute` `0/56/0` observes what the server sent.
- **Coordination:** [ticket 29](29-unmodeled-float-attributes-served-as-bit-patterns.md) lists `convert_tag_based_json_to_owned_tlv` and `codec.rs` among its candidate files, so the two must not run in the same wave.
- **Not verified by ticket 26:** a real device's rejection of the signed value is inferred from the SDK source, not observed; and the registry still registers 40 standard clusters, not all Matter 1.6 clusters as ADR-0002 says, which this ticket does not change.

## Comments

On 2026-11-10, `/ws` serves and accepts epoch-s and epoch-us values as raw Matter epoch, as matterjs-server and python-matter-server do, and ADR-0002 and ADR-0003 carry the Chief of Staff's decision. Production code changed only in `rs-matter-ws-controller`. Verified on top of `f070782`, whose code equals `0cd4a54`, with upstream `matter-rs@d7d3ae3`.

- **Files changed**:
  - `crates/rs-matter-ws-controller/src/codec.rs`: one `EpochS | EpochUs` arm of `decode_tlv_with_type` serves the TLV integer as received; the `EpochS` and `EpochUs` arms of `encode_json_with_type` parse input with `parse_json_u128`, as `UInt32` and `UInt64` do (JSON integers and the BigInt marker string), encode it as `TlvValue::Unsigned`, and reject negative values, epoch-s above `4294967295`, and epoch-us above `18446744073709551615` with `CodecError::OutOfRange`. The doc comments of `MATTER_EPOCH_OFFSET_S` and `MATTER_EPOCH_OFFSET_US` say that they convert a served value to Unix time and that the codec never applies them.
  - `crates/rs-matter-ws-controller/src/custom_clusters.rs`: `unit_testing_cluster` declares `epochUs` (`EpochUs`) at `0x0020`, `epochS` (`EpochS`) at `0x0021`, and `timedWriteBoolean` and `generalErrorBoolean` (`Bool`) at `0x0030` and `0x0031`, all read-write.
  - `crates/rs-matter-ws-controller/src/legacy.rs`: `contains_epoch_type`, its condition and comment in `convert_tag_based_json_to_owned_tlv`, and "epoch-typed attributes" in that function's doc comment are gone, so epoch-typed attributes go through `encode_attribute_json_to_tlv` with ticket 27's per-element fallback. A run of the migration test logs no registry warning for `0/56/0`, `0/56/5`, or `0/145/1`.
  - `crates/rs-matter-ws-controller/src/services.rs`: doc comments only. `unix_ms_to_wire_epoch_us` and the Unix-based fields `utc_time`, `valid_at`, `valid_starting`, and `valid_until` are described as the form matter.js's `TlvEpochUs` takes, which `ControllerNodeTimeInvokers` never sends.
  - Tests: `crates/matter-rs-server/tests/epoch_wire_parity_e2e.rs` (new), `crates/rs-matter-ws-controller/tests/codec_and_custom_clusters.rs`, and `crates/matter-rs-server/tests/legacy_octet_string_migration_e2e.rs`, as below.
  - [ADR-0002](../../../docs/adr/0002-websocket-session-multiplexing-adaptive-backpressure-and-cluster-codec-registry.md) and [ADR-0003](../../../docs/adr/0003-config-storage-legacy-python-migration-and-startup-artifact-ingestion.md), as below.
- **Tests**: every expected epoch value is a committed literal whose comment gives its Python `datetime` expression against 2000-01-01T00:00:00Z or the reference servers' output recorded in [research 05](../research/05-epoch-typed-attribute-wire-representation.md) (`784111777000000`, TLV `0740aaee3f25c90200`, and the `CumulativeEnergyMeasured` data). No test uses `MATTER_EPOCH_OFFSET_*`, the registry, or `services.rs` to compute an expected value.
  - `epoch_wire_parity_e2e.rs` (`MatterServer` + `MatterWsClient` + `VirtualFabricNetwork`, one commissioned virtual node per test, reports applied with `AttributeCache::apply_attribute_report` on Endpoint 0):
    - `epoch_values_reported_by_a_commissioned_node_are_served_as_raw_matter_epoch`: `0/56/0`, `0/56/5`, `0/56/6`, `0/56/7`, `0/145/1`, and `0/145/5` with the values of "Acceptance criteria" in `attribute_updated`, `get_node`, `get_nodes`, `start_listening`, and `read_attribute`, and a recorded `CumulativeEnergyMeasured` event served as `{"energyImported": {"energy": 12345678, "startTimestamp": 784111200, "endTimestamp": 784111777}}`.
    - `raw_subscription_primes_and_reports_epoch_values_as_raw_matter_epoch` (`--disable-auto-subscription`): `subscribe` to `0/56/0` primes `784111777000000`, and the `subscription_report` of a later report carries `784115377000000`.
    - `raw_matter_epoch_input_reaches_the_node_unchanged_and_negative_input_is_rejected`: `device_command` `SetUTCTime` with `{"UTCTime": 784111777000000, "granularity": 3}`, then `784115377000000`, then `{"utcTime": 784111777000000, "granularity": 3}`, each read back through `read_attribute` `0/56/0`; `{"UTCTime": -1, "granularity": 3}` fails with `InvalidArguments` (`8`) and leaves `0/56/0` at `784111777000000`; `write_attribute` of UnitTesting `epochUs` (`1/4294048773/32`) reads back `784111777000000`, and `-1` fails with `InvalidArguments` and leaves it unchanged.
  - `codec_and_custom_clusters.rs` (`ClusterCodecRegistry` alone) replaces `epoch_s_and_epoch_us_offset_conversions` with `epoch_s_and_epoch_us_decode_as_raw_matter_epoch` (the six attributes, `KeySetReadResponse` `epochStartTime0`, and the `CumulativeEnergyMeasured` event), `epoch_s_and_epoch_us_encode_raw_matter_epoch_as_unsigned_tlv` (`0/56/0` encodes to `0740aaee3f25c90200`, `setUtcTime` to `Struct([(0, Unsigned(784111777000000)), (1, Unsigned(3))])`, and `keySetWrite` field 3 to `Unsigned(784111777000000)`), `epoch_s_and_epoch_us_reject_values_outside_their_unsigned_range` (`-1` in `setUtcTime` `UTCTime` and at UnitTesting `0x0021`, `4294967296` at `0x0021`, `18446744073709551616` at `0x0020`), and `unit_testing_cluster_models_epoch_and_boolean_attributes_at_their_sdk_ids` (`0x0020` and `0x0021` round-trip `784111777000000` and `784111777` raw; `0x0030` and `0x0031` encode and decode `true`).
  - `legacy_octet_string_migration_e2e.rs`: migrated `0/56/0` is expected as stored (`UTC_TIME_MATTER_EPOCH_US`), `UTC_TIME_UNIX_US` is gone, and node 6 gains `0/56/5` `[{"0": 3600, "1": 0, "2": "Europe/Berlin"}]` and `0/145/1` `{"0": 12345678, "1": 784111200, "2": 784111777}`, both expected as stored.
- **Red before the fix**: all new and changed tests were written first and run against the unchanged production code (`818cf8b`, code equal to `0cd4a54`). Each failed for the offset or the UnitTesting IDs; the INFO log lines are cut:

  ```text
  codec_and_custom_clusters: test result: FAILED. 8 passed; 4 failed
  ---- epoch_s_and_epoch_us_encode_raw_matter_epoch_as_unsigned_tlv stdout ----
  assertion `left == right` failed
    left: "0340cab604246cffff"
   right: "0740aaee3f25c90200"
  ---- epoch_s_and_epoch_us_decode_as_raw_matter_epoch stdout ----
  assertion `left == right` failed: 0/56/0
    left: Number(1730796577000000)
   right: Number(784111777000000)
  ---- unit_testing_cluster_models_epoch_and_boolean_attributes_at_their_sdk_ids stdout ----
  UnitTesting 0x0030 = true: type mismatch: expected signed integer for `epochUs`, got bool
  ---- epoch_s_and_epoch_us_reject_values_outside_their_unsigned_range stdout ----
  setUtcTime UTCTime -1: Ok((0, Some(OwnedTlv([21, 35, 0, 255, 31, 200, 196, 254, 162, 252, 255, 39, 1, 3, 0, 0, 0, 0, 0, 0, 0, 24])), false))

  epoch_wire_parity_e2e: test result: FAILED. 0 passed; 3 failed
  ---- raw_subscription_primes_and_reports_epoch_values_as_raw_matter_epoch stdout ----
  assertion `left == right` failed: subscribe priming: {"attributes":{"0/56/0":1730796577000000},"events":[],"subscription_id":1}
    left: Number(1730796577000000)
   right: Number(784111777000000)
  ---- raw_matter_epoch_input_reaches_the_node_unchanged_and_negative_input_is_rejected stdout ----
  assertion `left == right` failed: read_attribute `0/56/0` after SetUTCTime {"UTCTime":784111777000000,"granularity":3}
    left: Number(946684800000003)
   right: Number(784111777000000)
  ---- epoch_values_reported_by_a_commissioned_node_are_served_as_raw_matter_epoch stdout ----
  epoch-typed values served on /ws differ from the raw values the node reported:
  attribute_updated `0/56/0`: served 1730796577000000, expected 784111777000000
  attribute_updated `0/56/5`: served [{"0":3600,"1":946684800000000,"2":"Europe/Berlin"}], expected [{"0":3600,"1":0,"2":"Europe/Berlin"}]
  attribute_updated `0/56/6`: served [{"0":3600,"1":946684800000000,"2":1729990800000000}], expected [{"0":3600,"1":0,"2":783306000000000}]
  attribute_updated `0/56/7`: served 1730800177000000, expected 784115377000000
  attribute_updated `0/145/1`: served {"0":12345678,"1":1730796000,"2":1730796577}, expected {"0":12345678,"1":784111200,"2":784111777}
  attribute_updated `0/145/5`: served {"0":1730684800,"1":null}, expected {"0":784000000,"1":null}
  (get_node, get_nodes, start_listening, and read_attribute: the same six lines each)
  node_event `CumulativeEnergyMeasured` data: served {"energyImported":{"endTimestamp":1730796577,"energy":12345678,"startTimestamp":1730796000}}, expected {"energyImported":{"endTimestamp":784111777,"energy":12345678,"startTimestamp":784111200}}

  legacy_octet_string_migration_e2e: test result: FAILED. 1 passed; 1 failed
  migrated attributes served on /ws differ from the expected values:
  start_listening node 6 `0/56/0`: served Some(Number(1730796577000000)), expected 784111777000000
  start_listening node 6 `0/56/5`: served Some(Array [Object {"0": Number(3600), "1": Number(946684800000000), "2": String("Europe/Berlin")}]), expected [{"0":3600,"1":0,"2":"Europe/Berlin"}]
  start_listening node 6 `0/145/1`: served Some(Object {"0": Number(12345678), "1": Number(1730796000), "2": Number(1730796577)}), expected {"0":12345678,"1":784111200,"2":784111777}
  (read_attribute node 6: the same three lines)
  ```

- **Verification** (after the fix):
  - The ticket's commands: `cargo test -p rs-matter-ws-controller` for `codec_and_custom_clusters` (12), `services_thread_testnodes_and_camera` (16, unchanged), `config_legacy_and_loaders` (7), `compat_persisted_formats` (7), and `compat_wire_formats` (9, 1 ignored); `cargo test -p matter-rs-server` for `epoch_wire_parity_e2e` (3), `legacy_octet_string_migration_e2e` (2), `compat_golden_storage_e2e` (2, 1 ignored), and `e2e_matter_server` (12); all passed. `sha256sum -c SHA256SUMS` passes in `fixtures/compat/golden-storage/` and `fixtures/compat/ota/`, and `git status` lists nothing under `fixtures/`. `rustfmt --edition 2024 --check` on the seven files: clean.
  - The full gate: `cargo test --workspace`: 164 passed, 0 failed, 3 ignored (158 before: one test replaced by four, three new). `cargo clippy --workspace --all-targets -- -D warnings`: clean. `cargo fmt --all -- --check`: clean. `cargo +1.92 check --workspace --all-targets --locked`: clean.
- **Deviations**:
  - **ADR amendments written here**, at the Chief of Staff's request, although "File ownership" left them to the Chief of Staff. ADR-0002 gains `## Amendment (2026-11-10): Epoch-Typed Values Travel as Raw Matter Epoch` (Decision, Rationale, Enforcement, Consequences, with the 13 elements, the 946684800 s move, the unchanged schema version 14, and research 01's erratum); Guardrail 4's first scalar bullet states the raw rule and points to it; and Guardrail 1's pointer names "the 2026-11-10 credential readiness amendment", because the ADR now has two amendments of that date. ADR-0003's 2026-11-10 migration amendment is revised in place, as ticket 27 revised it: its title loses "Except Epoch-Typed Ones", its introduction records ticket 33 with the date, the epoch exception leaves the Decision and the Rationale, the Enforcement pins `0/56/0`, `0/56/5`, and `0/145/1` as served as stored, and the Consequences say why stores migrated before this ticket need no new migration.
  - **Three edits outside the listed line ranges**: `codec.rs` loses the private helper `i128_to_json_value` and the imports `json_number_from_i128` and `json_number_from_u128`, which only the old epoch arms used (dead code fails `-D warnings`); `codec_and_custom_clusters.rs` drops the now unused `MATTER_EPOCH_OFFSET_S` and `MATTER_EPOCH_OFFSET_US` imports; and node 6 of the migration test lists `145` in `0/29/1`, so its ServerList names the cluster of the new `0/145/1`, as every other attribute of that node file does.
  - **Two additions to the e2e criteria**: the `write_attribute` checks of UnitTesting `epochUs` pin the `write_attribute` half of the encode rule end to end; and a `SetUTCTime` of `784115377000000` runs before the `utcTime` request, because the virtual node keeps the last stored `UTCTime`, so a second request with the same value could not show its own effect.
- **Not changed**: no fixture ([ticket 32](32-real-format-python-matter-server-fixture-set.md)'s set has not landed, so there is no `expected/pending.json` entry for `0/56/0`); `spec.md`, the research notes, the map, `AGENTS.md`, and the wiki.
- **Open questions**:
  - [spec.md](../spec.md) lines 13, 41, 175, and 286 still describe the offset conversion, and `AGENTS.md` still lists `MATTER_EPOCH_OFFSET_S` among ADR-0002's registry topics (the constant stays, but the codec no longer applies it).
  - The release notes must say that the 13 elements move by 946684800 s (946684800000000 us) on `/ws`.
  - ADR-0002 Guardrail 4 still says "all Matter 1.6 standard clusters" while the registry registers 40 (research 05 section 5.1); this ticket does not change that.
  - A CHIP SDK device's rejection of the old signed TLV is still inferred from SDK source, not observed.
