# Close the Low-Severity Fidelity Gaps Between Migrated Nodes and What python-matter-server Served

Status: needs-triage
Type: task
Blocked by: none

Follow [Parallel Work in One Shared Working Tree](../../../docs/agents/parallel-work.md).

## What to build

Found on 2026-11-10 at 7417a0d by [ticket 23](23-validate-legacy-migration-against-real-python-matter-server-data.md) ([research 04](../research/04-python-matter-server-legacy-data-formats.md), findings F6 to F12); re-checked at af17b39 with upstream `matter-rs@d7d3ae3`.

Each item below is a place where a migrated node differs from what python-matter-server 8.1.2 stored and served on `/ws`. Every item is low severity and independently testable. Triage may accept, change, or reject each proposed fix separately; items marked "decision" need a choice first.

All items share one reproducer at af17b39 (checked on 2026-11-10):

1. Copy `fixtures/compat/golden-storage/storage/` into a scratch directory under `target/`, and copy `fixtures/compat/golden-storage/seal-master.key.bin` there as `seal-master.key`.
2. Apply the item's edit to the scratch `4558762474457838398.json`.
3. Start `MatterServerBuilder` with `--storage-path <scratch> --port 0 --listen-address 127.0.0.1` and a `VirtualFabricNetwork`.
4. Inspect `legacy_migration_report()`, `start_listening`, and `read_attribute`.

### Checklist

- [ ] **A. Attribute error markers are dropped** (decision).
  - **Finding.**
    - Since python-matter-server 5.0.0, a failed read is stored as `{"TLVValue": null, "Reason": "InteractionModelError: <Status> (0x<hex>)"}` and served as stored ([research 04](../research/04-python-matter-server-legacy-data-formats.md) section 3.5).
    - Its client turns such values into `None` (`home-assistant-libs/python-matter-server@8dd49d5`, `matter_server/common/helpers/util.py:138-143`), so Home Assistant sees the attribute as present with no value.
    - Migration skips the attribute (`is_skipped_legacy_attribute_marker`, `crates/rs-matter-ws-controller/src/legacy.rs:2369-2374`, called at line 2086).
  - **Observed.** With node `5` given `"1/6/16387": {"TLVValue": null, "Reason": "InteractionModelError: UnsupportedAttribute (0x86)"}`, `start_listening` omits `1/6/16387`, and `read_attribute` returns `0` for it (see Notes).
  - **Proposed fix.** Migrate a marker as a present `null` value.
  - **Test.** That path is served as `null` by `start_listening` and `read_attribute`.
- [ ] **B. Timestamps lose their sub-seconds.**
  - **Finding.**
    - python-matter-server writes naive UTC timestamps with microseconds, and without a fraction when it is zero.
    - `parse_iso_timestamp` (`legacy.rs:2583-2632`, used at lines 2049-2050) keeps whole seconds.
    - `get_date_as_string` (`crates/rs-matter-ws-controller/src/codec.rs:1182-1195`) renders the `"YYYY-MM-DDTHH:MM:SS.mmm000"` form that [ADR-0002](../../../docs/adr/0002-websocket-session-multiplexing-adaptive-backpressure-and-cluster-codec-registry.md) line 14 defines.
  - **Observed.** `date_commissioned` `2024-03-10T12:00:00.123456` is served as `2024-03-10T12:00:00.000000`.
  - **Proposed fix.** Keep at least the milliseconds that ADR-0002 allows. Serving microseconds would need an ADR change.
  - **Test.** Pins the result for a stored value with microseconds and for one without a fraction (`2024-06-15T15:30:00`). The golden set's `.000000` values must stay byte-identical.
- [ ] **C. `attribute_subscriptions` is not migrated** (decision).
  - **Finding.** `LegacyNodeData` parses it (`legacy.rs:1651`), nothing stores it, and `build_commissioned_node_data` serves `Vec::new()` (`crates/rs-matter-ws-controller/src/handler.rs:3151`), as ADR-0002 line 14 fixes it (`attribute_subscriptions: []`).
  - **Observed.** `[[1, 6, 0], [null, 6, null]]` is served as `[]`.
  - **Proposed fix.** Keep ADR-0002 and log once per node at migration which subscriptions were dropped, and record that in [ADR-0003](../../../docs/adr/0003-config-storage-legacy-python-migration-and-startup-artifact-ingestion.md). Alternatively, support and serve them.
  - **Test.** Pins the chosen behavior.
- [ ] **D. Nodes with missing attributes are served synthesized values** (decision).
  - **Finding.**
    - `build_commissioned_node_data` first fills BasicInformation from the stored `PersistedBasicInfo` (`handler.rs:2942-2979`). For migrated nodes, that record's defaults are vendor name `"Unknown"`, product name `"Unknown"`, the server's own `--vendorid`, and product ID 1 (`extract_persisted_basic_info`, `legacy.rs:2137-2198`).
    - It then fills Descriptor lists and defaults such as `<ep>/6/0` `false` (lines 2981-3033), and a Fabrics entry with an empty root public key `"1": ""` (lines 3035-3050).
    - Only after that does it overlay the stored attributes.
    - python-matter-server serves a node with no attributes as `{}` and re-interviews it.
  - **Observed.** A node `7` with `"attributes": {}` is served `0/40/1` `"Unknown"`, `0/40/2` `65521`, `0/40/3` `"Unknown"`, `0/40/4` `1`, `0/29/0` `[{"0": 22, "1": 2}]`, `0/29/1` `[29, 40]`, and `0/62/1` `[{"1": "", "2": 65521, "254": 1, "3": 1, "4": 7, "5": "Golden Home"}]`.
  - **Proposed fix.** For migrated nodes, serve only what the node file held, and queue empty nodes for re-interview (item F).
  - **Test.** That node is served without any synthesized path, and a partially stored node gains none.
- [ ] **E. An orphan `null` node aborts migration and startup.**
  - **Finding.**
    - python-matter-server versions before 5.3.0 could leave `"<id>": null` in `nodes`. 5.3.0 and later skip and remove such entries at start (`home-assistant-libs/python-matter-server@8dd49d5`, `matter_server/server/device_controller.py:192-223`, added in `65a4d60`).
    - `LegacyServerFile.nodes` is `BTreeMap<String, LegacyNodeData>` (`legacy.rs:1684-1691`), so parsing fails for the main file and the backup (`parse_server_file`, line 2763).
  - **Observed.** With `"8": null` added, startup fails with `LegacyMigration(Codec("failed to parse legacy server file ...: invalid type: null, expected struct LegacyNodeData ..."))`.
  - **Proposed fix.** Skip `null` entries with a warning.
  - **Test.** Startup succeeds, nodes `5` and `6` are served, node `8` is not, and the warning is logged.
- [ ] **F. The re-interview rule differs.**
  - **Finding.**
    - `LegacyDataInjector::nodes_requiring_reinterview` (`legacy.rs:1810-1829`, rule at line 1821) and `queue_node_reinterview` (`handler.rs:1911-1925`, lines 1916 and 1922) use `interview_version < 6`.
    - python-matter-server re-interviews when the value is `!= 6` or the attributes are empty (`device_controller.py:1428-1434` at the same commit).
    - python-matter-server 5.4.0 and 5.4.1 wrote `interview_version` 7 (`matter_server/common/const.py:5` at those tags).
  - **Observed.** Neither a node with `interview_version` 7 nor node `7` above (version 6, no attributes) appears in `nodes_requiring_reinterview`.
  - **Proposed fix.** Use python-matter-server's rule.
  - **Test.** Both nodes are reported and queued; a version 6 node with attributes is not.
- [ ] **G. Modeled `float32` values are served in shortest `f32` form** (decision).
  - **Finding.** `f32_to_json_number` (`codec.rs:2134-2145`) prints `f32::to_string`, while python-matter-server writes the digits of the double widening.
  - **Observed.** Eve `1/319486977/319422475` stored `1.2345000505447388` is served as `1.2345`. The `f32` value is the same, and live values get the same form.
  - **Proposed fix.** Keep the shortest form and record it in ADR-0002, or serve the double digits for every `Float32`.
  - **Test.** Pins the chosen form for a migrated and a live value.

## File ownership

Set per accepted item:

- `crates/rs-matter-ws-controller/src/legacy.rs`:
  - A: only `is_skipped_legacy_attribute_marker` and its call in `inject_node_data`;
  - B: only `parse_iso_timestamp`;
  - C: only the migration log;
  - E: only `LegacyServerFile` parsing;
  - F: only `nodes_requiring_reinterview`.
- `crates/rs-matter-ws-controller/src/handler.rs`:
  - D: only the synthesized defaults in `build_commissioned_node_data`;
  - F: only `queue_node_reinterview`.
- `crates/rs-matter-ws-controller/src/codec.rs`:
  - B: only `get_date_as_string`;
  - G: only `f32_to_json_number`.
- `docs/adr/0002-websocket-session-multiplexing-adaptive-backpressure-and-cluster-codec-registry.md` and `docs/adr/0003-config-storage-legacy-python-migration-and-startup-artifact-ingestion.md`: only the sentences an accepted decision changes.
- `crates/matter-rs-server/tests/legacy_migration_fidelity_e2e.rs` (new): one test per accepted item.

## Acceptance criteria

- [ ] **One test per accepted item.** Each accepted item has its own test in `legacy_migration_fidelity_e2e.rs`. It migrates a scratch copy of `fixtures/compat/golden-storage/storage/` with that item's edit through `MatterServer` + `MatterWsClient` + `VirtualFabricNetwork`, never editing the committed set, and asserts the item's expected result.
- [ ] **Recorded decisions.** Each rejected item is recorded in Comments with its reason. Each decision that changes documented behavior updates ADR-0002 or ADR-0003 in the same change.
- [ ] **Test first.** Each test is written first and fails before its fix (paste the failures into Comments).
- [ ] **No regression.** `compat_golden_storage_e2e`, `legacy_octet_string_migration_e2e`, `e2e_matter_server`, `config_legacy_and_loaders`, and `codec_and_custom_clusters` pass. Nothing under `fixtures/` changes (`sha256sum -c` passes in `fixtures/compat/golden-storage/`).

## Verification

```sh
cargo test -p matter-rs-server --test legacy_migration_fidelity_e2e --test compat_golden_storage_e2e --test legacy_octet_string_migration_e2e --test e2e_matter_server
cargo test -p rs-matter-ws-controller --test config_legacy_and_loaders --test codec_and_custom_clusters
(cd fixtures/compat/golden-storage && sha256sum -c SHA256SUMS)
cargo clippy -p rs-matter-ws-controller -p matter-rs-server --all-targets -- -D warnings
```

## Notes

- **Related, not migration specific.** `read_attribute` returns `0` for any path without a responder, cached, or record value, including clusters a node does not have, for example `1/8/0` on golden node `5`. The value comes from upstream `resolve_live_attr_tlv` (`crates/rs-matter-controller/src/clusters.rs:406-537`, fallback `_ => Ok(OwnedTlv::from_u64(0))` at line 537). This is out of scope here because the upstream repository is read-only; triage may track it separately.
- **Out of scope, Info only** (research 04 section 5.3, F13 to F16):
  - F13: the `FabricNotFound` message and the deployment notes should name the add-on's `--vendorid 4939 --fabricid 2`.
  - F14: struct keys are served in string order.
  - F15: `f/<idx>/k/0` is not checked against the default IPK.
  - F16: CA set indices are parsed as decimal.
- **Fixture.** [Ticket 32](32-real-format-python-matter-server-fixture-set.md)'s real-format set covers items A, B, C, and G with python-matter-server's own output and lists them as pending until this ticket closes.

## Comments
