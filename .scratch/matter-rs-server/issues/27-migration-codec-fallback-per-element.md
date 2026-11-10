# Fall Back per List Element When the Cluster Codec Registry Rejects One Element of a Migrated Attribute

Status: ready-for-agent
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

- [ ] A new test in `legacy_octet_string_migration_e2e.rs` migrates, through `MatterServer` + `MatterWsClient` + `VirtualFabricNetwork` on a scratch copy of `fixtures/compat/golden-storage/storage/` (never by editing the committed set), a python-matter-server style node file in which:
  - `0/62/0` holds the node's own entry with base64 `noc` and `icac` plus another Fabric's entry `{"254": 2}`;
  - `0/31/1` holds the node's own entry with base64 `data` plus another Fabric's entry `{"254": 2}`.
- [ ] The test asserts that `start_listening` and `read_attribute` serve both values exactly as stored. Expected values are literals checked with Python `base64`, with a comment saying how.
- [ ] The same test pins what must not change: a `0/62/0` without other Fabrics' entries, and a `0/31/0` with another Fabric's entry, are served as stored; a list attribute whose every element is rejected is still migrated and served as stored.
- [ ] Each rejected element is logged once at warning level with the node ID, the Attribute Path, the element index, and the registry error. Comments quote one such line from a test run.
- [ ] The test is written first and fails before the fix with the doubled strings above (paste the failure into Comments).
- [ ] `legacy_octet_string_migration_e2e`, `compat_golden_storage_e2e`, `e2e_matter_server`, `config_legacy_and_loaders`, and `codec_and_custom_clusters` pass, and nothing under `fixtures/` changes (`sha256sum -c` passes in `fixtures/compat/golden-storage/`).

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
