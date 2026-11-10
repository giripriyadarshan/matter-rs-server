# Convert Migrated Attributes Through the Cluster Codec Registry So Octet Strings Are Not Double-Encoded

Status: closed
Type: task
Blocked by: none

Follow [Parallel Work in One Shared Working Tree](../../../docs/agents/parallel-work.md).

## What to build

Found on 2026-11-10 at d909e52 by [upgrade ticket 04](../../dependency-major-upgrades/issues/04-golden-storage-fixtures-and-end-to-end-compat-test.md): first-start migration converts Legacy Data Store attribute JSON to TLV without the Cluster Codec Registry. [ADR-0003](../../../docs/adr/0003-config-storage-legacy-python-migration-and-startup-artifact-ingestion.md) (Architectural Guardrail 3, step 6, line 25) and [spec.md](../spec.md) (line 204) both say the conversion goes "via `ClusterCodecRegistry`". `LegacyDataInjector::inject_node_data` (`crates/rs-matter-ws-controller/src/legacy.rs:2017`) calls `convert_tag_based_json_to_owned_tlv` (line 2369, its only caller at line 2087). Apart from three Descriptor lists, that function hands every value to the schema-less `json_value_to_tlv_value` (line 2408), which turns every JSON string into a UTF-8 string TLV unless it starts with `"hex:"` (lines 2436-2440) or carries the BigInt marker (lines 2430-2435).

python-matter-server writes octet strings as padded standard base64. Its storage controller writes `<compressed_fabric_id>.json` with `json_dumps` (`matter_server/server/storage.py`, line 165 at `home-assistant-libs/python-matter-server@4c820ed`), whose encoder returns `b64encode(obj).decode("utf-8")` for `bytes` (`json_encoder_default` in `matter_server/common/helpers/json.py`, lines 14 and 31). Each migrated octet string therefore becomes UTF-8 TLV. For a modeled `OctetString` field, the registry then base64-encodes those UTF-8 bytes once more (`crates/rs-matter-ws-controller/src/codec.rs:1440-1442`), so `/ws` serves the base64 encoding of the base64 text. The reference implementation, matterjs-server, converts the same values with its cluster model: `convertWebSocketTagBasedToMatter` in `LegacyDataInjector.ts`, see [research 02](../research/02-ble-proxy-legacy-migration-and-custom-clusters.md) section 2.3.

User-visible impact: after migrating from the Python Matter Server, every modeled octet string of every migrated node is wrong in `start_listening`, `get_nodes`, `get_node`, and `read_attribute` results until the device reports that attribute again. Affected attributes include `OperationalCredentials.Fabrics.RootPublicKey` (`0/62/1` field `1`), `TrustedRootCertificates` (`0/62/4`), `NetworkCommissioning.Networks.NetworkID` (`0/49/1` field `0`), `ThreadNetworkDiagnostics.MeshLocalPrefix` (`0/53/5`), and the General Diagnostics addresses in `0/51/0` once [ticket 20](20-migrated-general-diagnostics-attribute-blocks-server-start.md) lets such nodes start. Offline and sleepy nodes keep the wrong values longest. A client such as Home Assistant can still decode the strings, so it receives wrong bytes and no error.

Reproduce at d909e52 (observed on 2026-11-10):

1. Copy `fixtures/compat/golden-storage/storage/` into a scratch directory, and copy `seal-master.key.bin` there as `seal-master.key`.
2. In the scratch copy of `4558762474457838398.json`, set node `5`'s `"0/49/1"` to `[{"0": "R29sZGVuV2lGaQ==", "1": true}]` and its `"0/53/5"` to `"/d6tAL7vAAA="`.
3. Start `MatterServerBuilder` (`--storage-path <scratch> --port 0 --listen-address 127.0.0.1`, with a `VirtualFabricNetwork`) and call `start_listening`.

`/ws` serves `"0/49/1": [{"0": "UjI5c1pHVnVWMmxHYVE9PQ==", "1": true}]` and `"0/53/5": "L2Q2dEFMN3ZBQUE9"` instead of the stored strings, and `read_attribute` for node `5` and `0/49/1` returns the same doubled value. The golden set itself writes these fields as `"hex:<hex>"`, which migrates correctly.

Fix it:

- **Modeled attributes:** convert each migrated attribute with the Cluster Codec Registry when the registry models its cluster and attribute (`ClusterCodecRegistry::encode_attribute_json_to_tlv`, `codec.rs:807`). Its `OctetString` path accepts base64 and `"hex:<hex>"` through `decode_wire_octet_string` (line 1912).
- **Unmodeled attributes:** keep today's results where the registry has no model, so strings pass through and `"hex:<hex>"` still yields bytes. The registry's unmodeled encoder `encode_json_unmodeled` (line 1847) is close to `json_value_to_tlv_value` but not identical: it numbers non-numeric struct keys instead of skipping them, sorts struct fields, and rejects malformed `"hex:"` text. Choose one deliberately.
- **Unchanged:** keep the Descriptor special cases, the skipped error markers (`is_skipped_legacy_attribute_marker`, line 2361), and the BigInt marker handling. If the registry rejects a modeled value, fall back to today's conversion and log it. Never drop the attribute or the node.
- Change no stored format other than the TLV of affected attributes, which now holds the decoded bytes.

## File ownership

- `crates/rs-matter-ws-controller/src/legacy.rs`: only `convert_tag_based_json_to_owned_tlv`, `json_value_to_tlv_value`, and how `LegacyDataInjector::inject_node_data` obtains a `ClusterCodecRegistry`
- `crates/matter-rs-server/tests/legacy_octet_string_migration_e2e.rs` (new)

## Acceptance criteria

- [x] The new end-to-end test migrates a node file through `MatterServer` + `MatterWsClient` + `VirtualFabricNetwork`, built at test time or from a scratch copy of `fixtures/compat/golden-storage/storage/` (never by editing the committed set). The node file holds modeled octet strings in base64 as python-matter-server writes them: at least `0/62/1` field `1`, `0/62/4`, `0/49/1` field `0`, and `0/53/5`, together covering zero, one, and two `=` of padding and both `+` and `/`.
- [x] The test asserts that `start_listening` and `read_attribute` serve each of these values unchanged. Expected values are literals in the test, derived with an independent tool (for example Python `base64`), with a comment saying how.
- [x] The same test pins today's behavior for the cases this change must not alter:
  - `"hex:<hex>"` octet strings are served as padded standard base64;
  - a base64-looking string in an unmodeled vendor attribute passes through as is;
  - a modeled UTF-8 string that happens to be valid base64 stays that string;
  - an integer above 2^53, a negative integer, and `null` are served as stored.
- [x] The test is written first and fails before the fix (paste the failure into Comments).
- [x] `compat_golden_storage_e2e`, `config_legacy_and_loaders`, `codec_and_custom_clusters`, and `e2e_matter_server` pass, and nothing under `fixtures/` changes (`sha256sum -c` passes in `fixtures/compat/golden-storage/`).

## Verification

```sh
cargo test -p matter-rs-server --test legacy_octet_string_migration_e2e --test compat_golden_storage_e2e --test e2e_matter_server
cargo test -p rs-matter-ws-controller --test config_legacy_and_loaders --test codec_and_custom_clusters
(cd fixtures/compat/golden-storage && sha256sum -c SHA256SUMS)
cargo clippy -p rs-matter-ws-controller -p matter-rs-server --all-targets -- -D warnings
rustfmt --edition 2024 --check crates/rs-matter-ws-controller/src/legacy.rs crates/matter-rs-server/tests/legacy_octet_string_migration_e2e.rs
```

## Notes

- **Golden storage:** a correct fix changes no file or expectation under `fixtures/compat/golden-storage/` and nothing in `crates/matter-rs-server/tests/compat_golden_storage_e2e.rs`. The set writes modeled octet strings only as `"hex:<hex>"` and keeps one base64 string in an unmodeled attribute (see its [README](../../../fixtures/compat/golden-storage/README.md)). Their committed outputs are already the correct ones, each checked with Python `base64`, so the suite must pass unchanged; it is the regression guard for the cases above.
- **Extending the golden set:** after this fix, migration input decoding runs through `decode_wire_octet_string`, a base64 path that the Phase 2 dependency bump can affect. Adding python-matter-server style base64 octet strings to the golden set is therefore worthwhile, but only in a commit of its own with no dependency change, as guardrail 6 (`dependency_compat_fixtures_pinned_and_never_changed_with_lockfile`, see [`fixtures/compat/README.md`](../../../fixtures/compat/README.md)) enforces. The decode chain's literal vectors live in `compat_wire_formats.rs` ([upgrade ticket 06](../../dependency-major-upgrades/issues/06-wire-format-known-answer-vectors-and-ota-fixture.md)).
- **Unmodeled strings:** matterjs-server passes unmodeled values through unless they look like base64 ([research 02](../research/02-ble-proxy-legacy-migration-and-custom-clusters.md) section 2.3). Either choice serves the same canonical base64 string on `/ws`, but the cached TLV type differs. Record the choice in Comments.
- **Why a new test file:** [ticket 18](18-fix-x509-skid-lookup-when-last-extension.md) adds a test to `config_legacy_and_loaders.rs` and ticket 20 adds tests to `e2e_matter_server.rs`, so this ticket's test lives in its own file to keep file ownership disjoint.
- [Ticket 23](23-validate-legacy-migration-against-real-python-matter-server-data.md) surveys the other value encodings in real python-matter-server node files, such as floats, enums, bitmaps, and error markers.

## Comments

On 2026-11-10, first-start migration now converts modeled attributes through the Cluster Codec Registry, and one end-to-end test was added. Files changed: `crates/rs-matter-ws-controller/src/legacy.rs` (`convert_tag_based_json_to_owned_tlv`, a doc comment on `json_value_to_tlv_value` with its body unchanged, the line in `LegacyDataInjector::inject_node_data` that builds the registry plus its call, two `use` lines, and the new private helper `contains_epoch_type` next to the converter) and `crates/matter-rs-server/tests/legacy_octet_string_migration_e2e.rs` (new). No other file changed.

- **Root cause**: as described above. Apart from three Descriptor lists, `convert_tag_based_json_to_owned_tlv` handed every value to the schema-less `json_value_to_tlv_value`, which stores a python-matter-server base64 octet string as UTF-8 TLV, and the registry's `OctetString` decoder then base64-encodes that text again.
- **Fix**: `inject_node_data` builds one `ClusterCodecRegistry::new()` per call (the same catalog `WebSocketControllerHandler::new` builds; nothing registers clusters at runtime). Its signature is unchanged, so `migrate_if_needed`, `server.rs`, and the existing tests are untouched. `convert_tag_based_json_to_owned_tlv` (public, no caller outside `legacy.rs`) takes the registry as a new first parameter and converts in this order:
  1. Descriptor `PartsList`, `ServerList`, and `ClientList` as before.
  2. If `registry.attribute(cluster_id, attr_id)` models the attribute (this includes the global attributes `0xFFF8..=0xFFFD` of every cluster) and its type holds no epoch-s or epoch-us field: `encode_attribute_json_to_tlv`, whose `OctetString` path decodes base64 and `"hex:<hex>"` through `decode_wire_octet_string`. If the registry rejects the value: a `warn` log with the cluster ID, attribute ID, and error, then step 3.
  3. The schema-less `json_value_to_tlv_value`, unchanged.

  The skipped error markers (checked by the caller) are unchanged. BigInt marker strings still become integers: the registry's integer parsers accept the marker, and the schema-less branch is unchanged.
- **Unmodeled attributes (the requested choice)**: `json_value_to_tlv_value` stays, not `encode_json_unmodeled`. It keeps today's results, never rejects (malformed `"hex:"` text stays a string instead of failing the attribute), and skips struct keys that are not `u8` tags instead of numbering them by position, which can collide with a real tag. So unmodeled strings, base64-looking or not, stay UTF-8 in the cached TLV, and `/ws` serves them as stored, including non-canonical forms such as unpadded base64 that decoding and re-encoding would change. matterjs-server instead skips base64-looking unmodeled values, which this ticket forbids.
- **Deviation: epoch-typed attributes keep the schema-less conversion.** `encode_attribute_json_to_tlv` reads epoch-s and epoch-us JSON as Unix time and subtracts `MATTER_EPOCH_OFFSET_S` or `MATTER_EPOCH_OFFSET_US`, but python-matter-server stores raw TLV values (`GetTLVAttribute`, `GetTLVAttributes`, and `tlvAttributes` in `matter_server/server/device_controller.py` at `4c820ed`), that is Matter epoch. Through the registry, `0/56/0` (UTCTime) `784111777000000` would be cached as `784111777000000 - 946684800000000` and served as `784111777000000`, instead of today's `1730796577000000`, which is also what a live report of the same raw value serves. That would change stored TLV that holds no octet string, against "Change no stored format other than the TLV of affected attributes", so `contains_epoch_type` keeps these attributes on the schema-less path: TimeSynchronization `0/56/0`, `5`, `6`, and `7`, the ElectricalEnergyMeasurement measurement and reset structs, and the UnitTesting `epochS` and `epochUs` attributes. No modeled attribute holds both an epoch field and an octet string.
- **Other effects on modeled attributes**: the cached TLV now follows the registry's types (signed integers for signed types, booleans, struct fields in ascending tag order instead of JSON key order, f64 bits for `Float64`). Served JSON is unchanged except for octet strings; `compat_golden_storage_e2e` confirms this for all 62 golden attributes. Two registry rules for nonconformant structs also reach `/ws`: a missing required nullable field is served as `null`, and `null` in an optional non-nullable field is dropped.
- **Test**: `legacy_data_store_migration_serves_base64_octet_strings_without_double_encoding` copies `fixtures/compat/golden-storage/storage/` and `seal-master.key.bin` into `target/test-scratch/`, replaces the scratch node file with a python-matter-server style file built from literal constants, migrates it through `MatterServer` + `MatterWsClient` + `VirtualFabricNetwork`, checks every path through both `start_listening` and `read_attribute`, and finally checks that the fixture tree is byte-identical. Each literal's comment gives the Python `base64` or `datetime` expression it was checked with.
  - Modeled base64 octet strings, each served unchanged: `0/62/1` field `1` (the golden 65-byte Root CA public key: one `=`, `+`, and `/`), `0/62/4` (a 12-byte stand-in: no padding, `+`, and `/`), `0/49/1` field `0` (`GoldenWiFi`: two `=`), and `0/53/5` (one `=` and `/`).
  - Pinned as today: `"hex:<hex>"` in `0/49/6` served as padded standard base64; NodeLabel `0/40/5` `R29sZGVu` (valid base64 of `Golden`) stays that string; unmodeled `1/4294048768/1` (padded) and `1/4294048768/4` (unpadded) base64 pass through; `0/53/4` `16045481867444538110`, `1/1026/1` `-4000`, and `0/49/7` `null` are served as stored; `0/56/0` raw Matter epoch is served as `1730796577000000`; and `0/31/0`, whose second ACL entry lacks the fabric-sensitive fields as an unfiltered read returns it (python-matter-server interviews with `fabric_filtered=False`), is rejected by the registry for its missing `privilege` and served as stored.
- **Red before the fix**: the first version of the test (without the epoch and ACL pins) failed at HEAD on exactly the four double-encoded octet strings, matching the ticket's `UjI5c1pHVnVWMmxHYVE9PQ==` and `L2Q2dEFMN3ZBQUE9`. The final test, re-run with the registry branch temporarily disabled (which is the HEAD conversion), fails the same way while every pin passes:

  ```text
  test legacy_data_store_migration_serves_base64_octet_strings_without_double_encoding ... FAILED
  thread 'legacy_data_store_migration_serves_base64_octet_strings_without_double_encoding' panicked at crates/matter-rs-server/tests/legacy_octet_string_migration_e2e.rs:409:5:
  migrated attributes served on /ws differ from the expected values:
  start_listening node 5 `0/49/1`: served Some(Array [Object {"0": String("UjI5c1pHVnVWMmxHYVE9PQ=="), "1": Bool(true)}]), expected [{"0":"R29sZGVuV2lGaQ==","1":true}]
  start_listening node 5 `0/62/1`: served Some(Array [Object {"1": String("QkVISTJGdXA2WEFoS0RiMDcvVmVPWWlHNWV0T3NGbHhQcHZrTjBHVHpQRkdBLyt6RDZ4dzNsWWczbkxWRGtnVW9MWm5DQUM3bGM1UjU4NUtIRjJ5eUJvPQ=="), "2": Number(65521), "254": Number(1), "3": Number(1), "4": Number(5), "5": String("Golden Home")}]), expected [{"1":"BEHI2Fup6XAhKDb07/VeOYiG5etOsFlxPpvkN0GTzPFGA/+zD6xw3lYg3nLVDkgUoLZnCAC7lc5R585KHF2yyBo=","2":65521,"254":1,"3":1,"4":5,"5":"Golden Home"}]
  start_listening node 5 `0/62/4`: served Some(Array [String("RlRBQkNDRDcvNzkrUHhqQQ==")]), expected ["FTABCCD7/79+PxjA"]
  start_listening node 6 `0/53/5`: served Some(String("L2Q2dEFMN3ZBQUE9")), expected "/d6tAL7vAAA="
  read_attribute node 5 `0/49/1`: (same as start_listening)
  read_attribute node 5 `0/62/1`: (same as start_listening)
  read_attribute node 5 `0/62/4`: (same as start_listening)
  read_attribute node 6 `0/53/5`: (same as start_listening)
  test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.24s
  ```

  The epoch pin failed against the registry routing before `contains_epoch_type` existed (``start_listening node 6 `0/56/0`: served Some(Number(784111777000000)), expected 1730796577000000``, and the same for `read_attribute`), and the ACL pin failed (`served None`) while rejected values were temporarily dropped instead of falling back. Both probes were reverted.
- **Verification** (after the fix):
  - `cargo test -p matter-rs-server --test legacy_octet_string_migration_e2e --test compat_golden_storage_e2e --test e2e_matter_server`: 1, 2 (plus the ignored generator), and 9 passed, including ticket 20's two new `0/51/0` tests, whose migrated attribute now goes through the registry.
  - `cargo test -p rs-matter-ws-controller --test config_legacy_and_loaders --test codec_and_custom_clusters`: 7 and 9 passed. Also `--test compat_persisted_formats --test compat_wire_formats`: 7 and 9 passed (plus an ignored generator).
  - `(cd fixtures/compat/golden-storage && sha256sum -c SHA256SUMS)`: all 10 files OK. `git status` reports nothing under `fixtures/` and no change to `compat_golden_storage_e2e.rs`.
  - `cargo clippy -p rs-matter-ws-controller -p matter-rs-server --all-targets -- -D warnings`: clean.
  - `rustfmt --edition 2024 --check` on both files: clean.
  - `cargo test -p rs-matter-ws-client --test repo_guardrails` filtered to `zero_em_or_en_dashes_across_repository`, `zero_panic_macros_unwrap_expect_or_unsafe_in_production_sources`, and `zero_forbidden_glossary_synonyms_in_production_identifiers`: 3 passed.
  - `cargo +1.92 check -p rs-matter-ws-controller -p matter-rs-server --all-targets --locked`: clean.
- **Open questions**:
  - Epoch direction on `/ws`: matterjs-server's `convertMatterToWebSocket` (`packages/ws-controller/src/server/Converters.ts`) subtracts `MATTER_EPOCH_OFFSET_*` from matter.js's Unix-based value, so it serves raw Matter epoch like python-matter-server, and `convertWebSocketTagBasedToMatter` adds the offset back during migration. Our registry adds the offset when decoding (ADR-0002, research 01 "Epoch Timestamps"), so it serves Unix time for live and migrated values alike. If that changes, migration can drop `contains_epoch_type`, and the `0/56/0` pin changes to the raw value. For ticket 23 or a new ticket.
  - The fallback works per attribute: one rejected element sends the whole attribute to the schema-less path, so base64 octet strings elsewhere in it stay double-encoded. Realistic case: `0/62/0` (NOCs) read unfiltered, where another Fabric's entry lacks the fabric-sensitive `noc`, which `codec.rs` models as required. Should the registry model fabric-sensitive fields as optional, or should the fallback work per list element?
  - ADR-0003 (guardrail 3, step 6) still says the conversion goes "via `ClusterCodecRegistry`" without the exceptions (Descriptor lists, unmodeled, epoch-typed, and rejected values). The ADR is outside this ticket's file list.
