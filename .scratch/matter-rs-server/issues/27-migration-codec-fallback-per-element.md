# Fall Back per List Element When the Cluster Codec Registry Rejects One Element of a Migrated Attribute

Status: closed
Type: task
Blocked by: none

Follow [Parallel Work in One Shared Working Tree](../../../docs/agents/parallel-work.md).

## What to build

Found on 2026-11-10 while closing [ticket 21](21-legacy-migration-bypasses-cluster-codec-registry.md) (the second open question in its Comments). Line numbers below are at `ae39f8f`, which includes ticket 21's change (`0e2759f`).

Ticket 21 made first-start migration convert modeled attributes through the Cluster Codec Registry, so that the padded base64 octet strings python-matter-server writes become bytes. Its fallback works per attribute:

- `convert_tag_based_json_to_owned_tlv` (`legacy.rs:2377`, called once, from `LegacyDataInjector::inject_node_data` at line 2090) passes the whole value to `ClusterCodecRegistry::encode_attribute_json_to_tlv` (line 2418). On any error it logs a warning with the cluster ID, the attribute ID, and the error (lines 2420-2425) and converts the whole value with the schema-less `json_value_to_tlv_value` (lines 2429 and 2448), which keeps every string as UTF-8.
- The registry encodes a list element by element and fails the whole list on the first rejected element (`encode_json_with_type`, `codec.rs:1749-1762`, the `?` at line 1758). A struct is rejected when a required non-nullable field is missing (`encode_json_struct_fields`, line 1769, error at line 1819).
- On `/ws`, the registry base64-encodes the UTF-8 text of a modeled `OctetString` field (`codec.rs:1442`).

So one rejected element leaves the octet strings of all other elements of that attribute double-encoded, the defect ticket 21 fixed for whole attributes.

Realistic case: fabric-scoped lists of a Commissioned Node that is shared with other Fabrics (multi-admin). python-matter-server (`matter_server/server/device_controller.py` at `home-assistant-libs/python-matter-server@4c820ed`) reads every attribute unfiltered when it interviews a node (`fabric_filtered=False` in `_interview_node`, lines 587-595: at commissioning, after a software version change (line 1204), and on `interview_node`), and fabric-filtered when it subscribes (lines 1354-1363 keep the wrapper's default `fabric_filtered=True`, `matter_server/server/sdk.py` line 264). Each full read replaces the node's values in memory (lines 643 and 1376), and `_write_node_state` (line 1647) persists the whole node right after an interview (line 654) and with the next attribute update after a subscription (line 1210). So a node file holds other Fabrics' entries whenever the node's last full read was an interview, for example after a firmware update or for a node offline since its interview. A device leaves the fabric-sensitive fields of those entries out, so each holds only its FabricIndex (`"254"`):

- **`OperationalCredentials.NOCs` (`0/62/0`):** at `project-chip/connectedhomeip` tag `v1.4.0.0`, `NOCStruct::Type::DoEncode` omits `NOC` and `ICAC` from other Fabrics' entries (`includeSensitive` in `zzz_generated/app-common/app-common/zap-generated/cluster-objects.cpp`, lines 9004-9023). At tag `v1.4.2.0` it encodes them for every Fabric (`zzz_generated/app-common/clusters/OperationalCredentials/Structs.ipp`, lines 118-132), so devices built on the older SDK releases are affected. The registry requires `noc` (`op_creds_cluster_schema`, `codec.rs:3684`).
- **`AccessControl.Extension` (`0/31/1`):** `Data` is fabric-sensitive at `v1.4.0.0` (`cluster-objects.cpp`, lines 2485-2499) and still at `feceb93` (`zzz_generated/app-common/clusters/AccessControl/Structs.ipp`, lines 311-325). The registry requires `data` (`codec.rs:2729`).
- **`AccessControl.ACL` (`0/31/0`)** is rejected the same way (missing `privilege`), but its entries hold no octet string, so the fallback loses nothing there. Ticket 21's test pins it as served as stored (`legacy_octet_string_migration_e2e.rs:338`).

Observed on 2026-11-10 at `ae39f8f`, through a throwaway probe under `target/` (not committed):

| Migrated value | Registry | Served on `/ws` |
|---|---|---|
| `0/62/0` `[{"1": "FTABCCD7/79+PxjA", "2": null, "254": 1}]` | accepted | as stored |
| `0/62/0` `[{"1": "FTABCCD7/79+PxjA", "2": null, "254": 1}, {"254": 2}]` | missing required field `noc` (tag 1) | `[{"1": "RlRBQkNDRDcvNzkrUHhqQQ==", "2": null, "254": 1}, {"254": 2}]` |
| `0/31/1` `[{"1": "R29sZGVuV2lGaQ==", "254": 1}]` | accepted | as stored |
| `0/31/1` `[{"1": "R29sZGVuV2lGaQ==", "254": 1}, {"254": 2}]` | missing required field `data` (tag 1) | `[{"1": "UjI5c1pHVnVWMmxHYVE9PQ==", "254": 1}, {"254": 2}]` |

The doubled strings equal Python `base64.b64encode(b"FTABCCD7/79+PxjA")` and `base64.b64encode(b"R29sZGVuV2lGaQ==")`. Each rejection logged one warning, which names the cluster and attribute IDs but neither the node nor the endpoint.

Reproduce through the existing seams (both observed):

1. **Module:** call `rs_matter_ws_controller::legacy::convert_tag_based_json_to_owned_tlv(&registry, 0x003E, 0x0000, &value)` with `let registry = ClusterCodecRegistry::new();` and a value from the table, then `registry.decode_attribute_owned_tlv_to_json(0x003E, 0x0000, &tlv)` (`0x001F` and `0x0001` for `0/31/1`).
2. **End to end:** copy `fixtures/compat/golden-storage/storage/` into a scratch directory with `seal-master.key.bin` as `seal-master.key`, add the two-entry `"0/62/0"` and `"0/31/1"` values from the table to node `5`'s `attributes` in the scratch `4558762474457838398.json`, start `MatterServerBuilder` (`--storage-path <scratch> --port 0 --listen-address 127.0.0.1`, with a `VirtualFabricNetwork`), and call `start_listening` and `read_attribute` for node `5` and both paths. Both serve the doubled strings from the table.

User-visible impact:

- After migrating such a node file from the Python Matter Server, the node serves the octet strings of its own entry as the base64 of their base64 text in `start_listening`, `get_nodes`, `get_node`, and `read_attribute` results, until the device reports the attribute again: its NOC and ICAC in `0/62/0` if it runs a CHIP SDK release that omits other Fabrics' certificates, and its extension data in `0/31/1` whenever another Fabric holds an extension. Offline nodes and ICDs keep the wrong values longest. Clients get wrong bytes and no error.
- The warning names neither the node nor the endpoint, so an operator cannot tell which node holds the value.

Fix it in `legacy.rs`:

- When the registry rejects a modeled attribute whose value is a JSON array, convert each element on its own: through the registry when it accepts the element, schema-less otherwise, keeping the element order, so the cached TLV is one list.
- Log each rejected element once at warning level with the node ID, the Attribute Path, the element index, and the registry error.
- Keep everything else ticket 21 decided: Descriptor lists, skipped error markers, unmodeled and epoch-typed attributes on the schema-less path, the BigInt marker handling, and a rejected value that is not an array falling back as a whole. Never drop an element, an attribute, or a node.
- Leave the registry's model alone (see Notes), and change no stored format other than the TLV of affected attributes.

## File ownership

- `crates/rs-matter-ws-controller/src/legacy.rs`: only `convert_tag_based_json_to_owned_tlv`, new private helpers next to it, and its call in `LegacyDataInjector::inject_node_data` (line 2090)
- `crates/matter-rs-server/tests/legacy_octet_string_migration_e2e.rs`: new tests, helpers, and constants only; ticket 21's test stays as it is

## Acceptance criteria

- [x] A new test in `legacy_octet_string_migration_e2e.rs` migrates, through `MatterServer` + `MatterWsClient` + `VirtualFabricNetwork` on a scratch copy of `fixtures/compat/golden-storage/storage/` (never by editing the committed set), a python-matter-server style node file in which:
  - `0/62/0` holds the node's own entry with base64 `noc` and `icac` plus another Fabric's entry `{"254": 2}`;
  - `0/31/1` holds the node's own entry with base64 `data` plus another Fabric's entry `{"254": 2}`.
- [x] The test asserts that `start_listening` and `read_attribute` serve both values exactly as stored. Expected values are literals checked with Python `base64`, with a comment saying how.
- [x] The same test pins what must not change: a `0/62/0` without other Fabrics' entries, and a `0/31/0` with another Fabric's entry, are served as stored; a list attribute whose every element is rejected is still migrated and served as stored.
- [x] Each rejected element is logged once at warning level with the node ID, the Attribute Path, the element index, and the registry error. Comments quote one such line from a test run.
- [x] The test is written first and fails before the fix with the doubled strings above (paste the failure into Comments).
- [x] `legacy_octet_string_migration_e2e`, `compat_golden_storage_e2e`, `e2e_matter_server`, `config_legacy_and_loaders`, and `codec_and_custom_clusters` pass, and nothing under `fixtures/` changes (`sha256sum -c` passes in `fixtures/compat/golden-storage/`).

## Verification

```sh
cargo test -p matter-rs-server --test legacy_octet_string_migration_e2e --test compat_golden_storage_e2e --test e2e_matter_server
cargo test -p rs-matter-ws-controller --test config_legacy_and_loaders --test codec_and_custom_clusters
(cd fixtures/compat/golden-storage && sha256sum -c SHA256SUMS)
cargo clippy -p rs-matter-ws-controller -p matter-rs-server --all-targets -- -D warnings
rustfmt --edition 2024 --check crates/rs-matter-ws-controller/src/legacy.rs crates/matter-rs-server/tests/legacy_octet_string_migration_e2e.rs
```

## Notes

- **Why not relax the model:** ticket 21 also asked whether the registry should model fabric-sensitive fields as optional. `AccessControl.ACL` and `Extension` are writable (`codec.rs:2735-2744`), and `write_attribute` encodes its payload with the same schemas (`cmd_write_attribute` in `crates/rs-matter-ws-controller/src/handler.rs`, lines 4800 and 4819), so optional fields would accept an entry without `privilege` or `data` from a client. A per-element fallback in migration keeps the model strict.
- **Per element is enough:** in every case found, the rejected element is another Fabric's entry that holds only its FabricIndex, so converting it schema-less loses nothing. A fallback per struct field would matter only for a rejected element that itself holds octet strings; none is known.
- **No public element encoder:** `ClusterCodecRegistry` encodes whole attribute values. Encoding a one-element list with `encode_attribute_json_to_tlv` and taking its single item from `OwnedTlv::decode_tlv_value` needs no change to `codec.rs`, which this ticket does not own.
- **Live reports are unaffected:** a device report carries bytes, which the registry decodes once; only migrated values take this path.
- **Golden storage:** the set holds no `0/62/0` or `0/31/1` (checked on 2026-11-10; its [README](../../../fixtures/compat/golden-storage/README.md) describes the set), so `compat_golden_storage_e2e` must pass unchanged. Adding such values to the set is optional and must land in a commit of its own with no dependency change (guardrail 6, see [`fixtures/compat/README.md`](../../../fixtures/compat/README.md)).
- **Related:** [ticket 26](26-verify-epoch-attribute-representation-parity-on-ws.md) may change how epoch-typed attributes are migrated; [ticket 23](23-validate-legacy-migration-against-real-python-matter-server-data.md) may find more rejected shapes in real node files.

## Comments

On 2026-11-10, first-start migration now falls back per list element when the Cluster Codec Registry rejects part of a migrated list attribute, and one end-to-end test was added. Files changed: `crates/rs-matter-ws-controller/src/legacy.rs` (`convert_tag_based_json_to_owned_tlv`, its call in `LegacyDataInjector::inject_node_data`, the new private helpers `convert_list_per_element` and `encode_list_element_with_registry` next to it, and `CodecError` added to the `use crate::codec` line) and `crates/matter-rs-server/tests/legacy_octet_string_migration_e2e.rs` (new constants, helpers, and test, plus `use` lines; ticket 21's test and helpers are unchanged). No other file changed. Verified on top of `2dd2e92`.

- **Root cause**: as described above. The registry encodes a list element by element and fails the whole list on the first rejected element, and `convert_tag_based_json_to_owned_tlv` then converted the whole attribute without a schema, so the octet strings of every accepted element stayed UTF-8 and `/ws` base64-encoded them again.
- **Fix**: `convert_tag_based_json_to_owned_tlv` takes two more parameters, `node_id` and `endpoint_id`, used only in warnings (the public function still has no caller outside `legacy.rs`). When the registry rejects a modeled attribute whose type is a list (`ClusterFieldType::Array`, also behind `Nullable`) and whose value is a JSON array, `convert_list_per_element` converts each element in order. `encode_list_element_with_registry` encodes a one-element list with `encode_attribute_json_to_tlv` and takes its single item back from `OwnedTlv::decode_tlv_value`, so `codec.rs` is unchanged. An element the registry rejects is converted with the unchanged `json_value_to_tlv_value` and logged once at warning level with `node_id`, `attribute_path`, `element_index` (zero-based), and `error`. The items form one TLV list. Descriptor lists, skipped error markers, unmodeled and epoch-typed attributes, BigInt markers, and the registry model are unchanged, and no element, attribute, or node is dropped.
- **Deviation: the whole-value warning names the node too.** A rejected value that is not a list still falls back as a whole with one warning, but that warning now carries `node_id` and `attribute_path` instead of `cluster_id` and `attribute_id`, so every rejection warning tells an operator which node and Endpoint hold the value (the second user-visible impact above). The Attribute Path still holds the cluster and attribute IDs.
- **Decision: a JSON array in an attribute that the registry does not model as a list falls back as a whole.** Encoding its elements one by one would fail each with the same "got array" type mismatch and log one misleading warning per element for the same TLV.
- **Test**: `legacy_data_store_migration_falls_back_per_list_element_for_other_fabrics_entries` copies the golden `storage/` set and seal key into `target/test-scratch/` (through ticket 21's `prepare_scratch_storage`, then overwriting the scratch node file), migrates three python-matter-server style nodes through `MatterServer` + `MatterWsClient` + `VirtualFabricNetwork`, compares `start_listening` and `read_attribute` with the stored values, and finally checks that the fixture tree is byte-identical. Each base64 literal's comment gives the Python `base64` expression it was checked with.
  - Node 5 (shared with FabricIndex 2): `0/62/0` `[{"1": "FTABCCD7/79+PxjA", "2": "FTAB+/4/SUNBQxg=", "254": 1}, {"254": 2}]` and `0/31/1` `[{"1": "R29sZGVuV2lGaQ==", "254": 1}, {"254": 2}]`, served as stored; ticket 21's two-entry `0/31/0` is pinned as stored.
  - Node 6 (this Fabric only): `0/62/0` `[{"1": "FTABCPv+P05PQzY=", "2": null, "254": 1}]` and a nonconformant `0/40/19` `{"0": 3}` (a struct the registry rejects whole), both served as stored.
  - Node 7: `0/31/1` `[{"254": 2}, {"254": 3}]`, whose every element the registry rejects, served as stored.
  - Warnings: a `tracing` layer installed as the test thread's default subscriber, next to the server's own `MatterTracingLayer`, records them. The test requires exactly one warning per rejected element (node 5 `0/31/0`, `0/31/1`, and `0/62/0` element 1; node 7 `0/31/1` elements 0 and 1) and one without an element index for node 6 `0/40/19`, each with the node ID, the Attribute Path, and an error naming the missing field. The test quotes this line from a run:

    ```text
    WARNING rs_matter_ws_controller::legacy: Cluster Codec Registry rejected an element of a migrated list attribute; keeping the schema-less conversion for that element node_id=5 attribute_path=0/62/0 element_index=1 error=missing required field `noc` (tag 1)
    ```

- **Red before the fix**: written first and run against the unchanged `legacy.rs`, the test failed with the doubled strings from the table above (`RlRBQkNDRDcvNzkrUHhqQQ==` and `UjI5c1pHVnVWMmxHYVE9PQ==`, plus `RlRBQisvNC9TVU5CUXhnPQ==`, which is Python `base64.b64encode(b"FTAB+/4/SUNBQxg=")`) while every pin passed. The old warnings named only the cluster and attribute IDs (for example ``cluster_id=62 attribute_id=0 error=missing required field `noc` (tag 1)``), one per attribute:

  ```text
  test legacy_data_store_migration_falls_back_per_list_element_for_other_fabrics_entries ... FAILED
  thread 'legacy_data_store_migration_falls_back_per_list_element_for_other_fabrics_entries' (1199597) panicked at crates/matter-rs-server/tests/legacy_octet_string_migration_e2e.rs:780:5:
  migrated list attributes differ from the expected values or warnings:
  start_listening node 5 `0/62/0`: served Some(Array [Object {"1": String("RlRBQkNDRDcvNzkrUHhqQQ=="), "2": String("RlRBQisvNC9TVU5CUXhnPQ=="), "254": Number(1)}, Object {"254": Number(2)}]), expected [{"1":"FTABCCD7/79+PxjA","2":"FTAB+/4/SUNBQxg=","254":1},{"254":2}]
  start_listening node 5 `0/31/1`: served Some(Array [Object {"1": String("UjI5c1pHVnVWMmxHYVE9PQ=="), "254": Number(1)}, Object {"254": Number(2)}]), expected [{"1":"R29sZGVuV2lGaQ==","254":1},{"254":2}]
  read_attribute node 5 `0/62/0`: (same as start_listening)
  read_attribute node 5 `0/31/1`: (same as start_listening)
  warning for node 5 `0/31/0` element Some(1): logged [], expected one whose error names `privilege`
  warning for node 5 `0/31/1` element Some(1): logged [], expected one whose error names `data`
  warning for node 5 `0/62/0` element Some(1): logged [], expected one whose error names `noc`
  warning for node 6 `0/40/19` element None: logged [], expected one whose error names `subscriptionsPerFabric`
  warning for node 7 `0/31/1` element Some(0): logged [], expected one whose error names `data`
  warning for node 7 `0/31/1` element Some(1): logged [], expected one whose error names `data`
  migration logged 0 warnings naming an Attribute Path, expected 6: []
  test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 1 filtered out; finished in 0.21s
  ```

- **Verification** (after the fix):
  - `cargo test -p matter-rs-server --test legacy_octet_string_migration_e2e --test compat_golden_storage_e2e --test e2e_matter_server`: 2, 2 (plus the ignored generator), and 12 passed. `legacy_octet_string_migration_e2e` also passed five more times, three in parallel and two with `--test-threads=1`.
  - `cargo test -p rs-matter-ws-controller --test config_legacy_and_loaders --test codec_and_custom_clusters`: 7 and 9 passed.
  - `(cd fixtures/compat/golden-storage && sha256sum -c SHA256SUMS)`: all 10 files OK, and `git status` lists nothing under `fixtures/`.
  - `cargo clippy -p rs-matter-ws-controller -p matter-rs-server --all-targets -- -D warnings`: clean.
  - `rustfmt --edition 2024 --check` on both files: clean.
  - `cargo test -p rs-matter-ws-client --test repo_guardrails` filtered to `zero_em_or_en_dashes_across_repository`, `zero_panic_macros_unwrap_expect_or_unsafe_in_production_sources`, `zero_forbidden_glossary_synonyms_in_production_identifiers`, and `schedule_1_markdown_relative_links_resolve_across_repository`: 4 passed, including this comment.
  - `cargo +1.92 check -p rs-matter-ws-controller -p matter-rs-server --all-targets --locked`: clean.
- **Open questions**:
  - ADR-0003's 2026-11-10 amendment is now out of date in three places; this ticket does not own it. Proposed wording: for the fourth Decision bullet, "When the registry rejects a modeled list attribute, migration converts each element on its own, in order: through the registry when it accepts the element and without a schema otherwise, and logs each rejected element once at warning level with the node ID, the Attribute Path, the element index, and the registry error. Any other rejected value is converted whole without a schema and logged once with the node ID, the Attribute Path, and the registry error. Migration never drops an element, the attribute, or the node." In Consequences, replace "The fallback works per attribute, so one rejected list element leaves ... moves the fallback to list elements." with "The fallback works per list element (ticket 27, linked as the current sentence links it), so another Fabric's entry that lacks its fabric-sensitive fields no longer leaves the octet strings of the node's own entry double-encoded; a rejected element that itself holds octet strings keeps them as UTF-8, and none is known." In Enforcement, add "and pins `0/62/0` and `0/31/1` with another Fabric's FabricIndex-only entry served with the node's own octet strings unchanged, a list whose every element is rejected and a rejected `0/40/19` struct served as stored, and one warning per rejected element."
  - The doc comment of ticket 21's `acl_with_other_fabric_entry` says migration "keeps the schema-less conversion" for that `0/31/0`; that now holds only for its rejected entry. It is left as is because ticket 21's test stays unchanged.
  - A rejected element that itself holds octet strings would still keep them as UTF-8, because the fallback works per element and not per struct field. None is known; [ticket 23](23-validate-legacy-migration-against-real-python-matter-server-data.md) may find one in real node files.
