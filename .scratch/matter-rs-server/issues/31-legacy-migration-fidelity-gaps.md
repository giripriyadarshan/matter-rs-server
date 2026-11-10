# Close the Low-Severity Fidelity Gaps Between Migrated Nodes and What python-matter-server Served

Status: closed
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

- [x] **A. Attribute error markers are dropped** (decision).
  - **Finding.**
    - Since python-matter-server 5.0.0, a failed read is stored as `{"TLVValue": null, "Reason": "InteractionModelError: <Status> (0x<hex>)"}` and served as stored ([research 04](../research/04-python-matter-server-legacy-data-formats.md) section 3.5).
    - Its client turns such values into `None` (`home-assistant-libs/python-matter-server@8dd49d5`, `matter_server/common/helpers/util.py:138-143`), so Home Assistant sees the attribute as present with no value.
    - Migration skips the attribute (`is_skipped_legacy_attribute_marker`, `crates/rs-matter-ws-controller/src/legacy.rs:2369-2374`, called at line 2086).
  - **Observed.** With node `5` given `"1/6/16387": {"TLVValue": null, "Reason": "InteractionModelError: UnsupportedAttribute (0x86)"}`, `start_listening` omits `1/6/16387`, and `read_attribute` returns `0` for it (see Notes).
  - **Proposed fix.** Migrate a marker as a present `null` value.
  - **Test.** That path is served as `null` by `start_listening` and `read_attribute`.
- [x] **B. Timestamps lose their sub-seconds.**
  - **Finding.**
    - python-matter-server writes naive UTC timestamps with microseconds, and without a fraction when it is zero.
    - `parse_iso_timestamp` (`legacy.rs:2583-2632`, used at lines 2049-2050) keeps whole seconds.
    - `get_date_as_string` (`crates/rs-matter-ws-controller/src/codec.rs:1182-1195`) renders the `"YYYY-MM-DDTHH:MM:SS.mmm000"` form that [ADR-0002](../../../docs/adr/0002-websocket-session-multiplexing-adaptive-backpressure-and-cluster-codec-registry.md) line 14 defines.
  - **Observed.** `date_commissioned` `2024-03-10T12:00:00.123456` is served as `2024-03-10T12:00:00.000000`.
  - **Proposed fix.** Keep at least the milliseconds that ADR-0002 allows. Serving microseconds would need an ADR change.
  - **Test.** Pins the result for a stored value with microseconds and for one without a fraction (`2024-06-15T15:30:00`). The golden set's `.000000` values must stay byte-identical.
- [x] **C. `attribute_subscriptions` is not migrated** (decision).
  - **Finding.** `LegacyNodeData` parses it (`legacy.rs:1651`), nothing stores it, and `build_commissioned_node_data` serves `Vec::new()` (`crates/rs-matter-ws-controller/src/handler.rs:3151`), as ADR-0002 line 14 fixes it (`attribute_subscriptions: []`).
  - **Observed.** `[[1, 6, 0], [null, 6, null]]` is served as `[]`.
  - **Proposed fix.** Keep ADR-0002 and log once per node at migration which subscriptions were dropped, and record that in [ADR-0003](../../../docs/adr/0003-config-storage-legacy-python-migration-and-startup-artifact-ingestion.md). Alternatively, support and serve them.
  - **Test.** Pins the chosen behavior.
- [ ] **D. Nodes with missing attributes are served synthesized values** (decision). **Moved on 2026-11-10 to [ticket 34](34-migrated-nodes-served-synthesized-attributes.md)** (agent A34, Wave 5). The re-interview of empty nodes that its proposed fix names is item F's rule here.
  - **Finding.**
    - `build_commissioned_node_data` first fills BasicInformation from the stored `PersistedBasicInfo` (`handler.rs:2942-2979`). For migrated nodes, that record's defaults are vendor name `"Unknown"`, product name `"Unknown"`, the server's own `--vendorid`, and product ID 1 (`extract_persisted_basic_info`, `legacy.rs:2137-2198`).
    - It then fills Descriptor lists and defaults such as `<ep>/6/0` `false` (lines 2981-3033), and a Fabrics entry with an empty root public key `"1": ""` (lines 3035-3050).
    - Only after that does it overlay the stored attributes.
    - python-matter-server serves a node with no attributes as `{}` and re-interviews it.
  - **Observed.** A node `7` with `"attributes": {}` is served `0/40/1` `"Unknown"`, `0/40/2` `65521`, `0/40/3` `"Unknown"`, `0/40/4` `1`, `0/29/0` `[{"0": 22, "1": 2}]`, `0/29/1` `[29, 40]`, and `0/62/1` `[{"1": "", "2": 65521, "254": 1, "3": 1, "4": 7, "5": "Golden Home"}]`.
  - **Proposed fix.** For migrated nodes, serve only what the node file held, and queue empty nodes for re-interview (item F).
  - **Test.** That node is served without any synthesized path, and a partially stored node gains none.
- [x] **E. An orphan `null` node aborts migration and startup.**
  - **Finding.**
    - python-matter-server versions before 5.3.0 could leave `"<id>": null` in `nodes`. 5.3.0 and later skip and remove such entries at start (`home-assistant-libs/python-matter-server@8dd49d5`, `matter_server/server/device_controller.py:192-223`, added in `65a4d60`).
    - `LegacyServerFile.nodes` is `BTreeMap<String, LegacyNodeData>` (`legacy.rs:1684-1691`), so parsing fails for the main file and the backup (`parse_server_file`, line 2763).
  - **Observed.** With `"8": null` added, startup fails with `LegacyMigration(Codec("failed to parse legacy server file ...: invalid type: null, expected struct LegacyNodeData ..."))`.
  - **Proposed fix.** Skip `null` entries with a warning.
  - **Test.** Startup succeeds, nodes `5` and `6` are served, node `8` is not, and the warning is logged.
- [x] **F. The re-interview rule differs.**
  - **Finding.**
    - `LegacyDataInjector::nodes_requiring_reinterview` (`legacy.rs:1810-1829`, rule at line 1821) and `queue_node_reinterview` (`handler.rs:1911-1925`, lines 1916 and 1922) use `interview_version < 6`.
    - python-matter-server re-interviews when the value is `!= 6` or the attributes are empty (`device_controller.py:1428-1434` at the same commit).
    - python-matter-server 5.4.0 and 5.4.1 wrote `interview_version` 7 (`matter_server/common/const.py:5` at those tags).
  - **Observed.** Neither a node with `interview_version` 7 nor node `7` above (version 6, no attributes) appears in `nodes_requiring_reinterview`.
  - **Proposed fix.** Use python-matter-server's rule.
  - **Test.** Both nodes are reported and queued; a version 6 node with attributes is not.
- [ ] **G. Modeled `float32` values are served in shortest `f32` form** (decision). **Moved on 2026-11-10 to [ticket 29](29-unmodeled-float-attributes-served-as-bit-patterns.md)** (agent A29, Wave 5).
  - **Finding.** `f32_to_json_number` (`codec.rs:2134-2145`) prints `f32::to_string`, while python-matter-server writes the digits of the double widening.
  - **Observed.** Eve `1/319486977/319422475` stored `1.2345000505447388` is served as `1.2345`. The `f32` value is the same, and live values get the same form.
  - **Proposed fix.** Keep the shortest form and record it in ADR-0002, or serve the double digits for every `Float32`.
  - **Test.** Pins the chosen form for a migrated and a live value.

## File ownership

Exhaustive for items A, B, C, E, and F (agent A31, Wave 5), at `matter-rs-server@794b968`: every line range below is of that commit. Items D and G moved to tickets 34 and 29 with their files.

- `crates/rs-matter-ws-controller/src/legacy.rs`:
  - E: `LegacyServerFile` (lines 1682-1691), only the attribute of its `nodes` field (lines 1689-1690), plus a new private function `deserialize_legacy_server_nodes` inserted after line 1691.
  - F: a new associated function `LegacyDataInjector::requires_reinterview` inserted after line 1806, and `LegacyDataInjector::nodes_requiring_reinterview` (lines 1807-1828, rule at line 1821).
  - C: `LegacyDataInjector::inject_node_data` (lines 2017-2134), only a new `tracing::info!` statement inserted after line 2070 (`store.upsert_node(&node_record).await?;`).
  - A: `LegacyDataInjector::inject_node_data`, only lines 2086-2098 (the marker check and the `let Some(owned_tlv) = convert_tag_based_json_to_owned_tlv(..) else { continue; };` statement it guards, whose call arguments stay unchanged), and `is_skipped_legacy_attribute_marker` (lines 2369-2374), renamed `is_legacy_attribute_error_marker`.
  - B: `parse_iso_timestamp` (lines 2566-2615).
- `crates/rs-matter-ws-controller/src/handler.rs`, F only:
  - `WebSocketControllerHandler::apply_legacy_migration` (lines 1819-1846, rule at line 1827).
  - `WebSocketControllerHandler::seed_from_legacy_server_file` (lines 1848-1882, rule at line 1865).
  - Two new private methods inserted after line 1882, between `seed_from_legacy_server_file` and `seed_legacy_migration_from_storage_path` (added at close, see Comments): `node_requires_reinterview`, the one handler-side form of the rule, which calls `is_migrated_node` (added by agent A34 for ticket 34 and not edited here); and `stored_node_record_now`.
  - `WebSocketControllerHandler::queue_node_reinterview` (lines 1910-1931, rule at lines 1916 and 1922).
  - The doc comment of `WebSocketControllerHandler::run_pending_reinterviews` (line 1964).
- `crates/matter-rs-server/tests/legacy_migration_fidelity_e2e.rs` (new): one test per item and the Chief of Staff's restart test for a locally commissioned node, built on the shared `crates/matter-rs-server/tests/support/mod.rs` (agent A36), with a local `tracing` capture layer for info and warning events and a local root-endpoint-only device helper (`support` provides neither).
- Existing test functions changed: none. These pass unchanged:
  - `compat_golden_storage_e2e`, `legacy_octet_string_migration_e2e`, `e2e_matter_server`, and `codec_and_custom_clusters`;
  - `config_legacy_and_loaders`, including `legacy_migration_interview_version_reinterview_scheduling_and_corrupt_file_preservation` (node 4 at version 5 and node 7 at version 6 with attributes still give `[4]`) and `matterjs_server_json_migration_cert_context_and_writer_backup_preservation` (its `0/40/999` marker is now cached as `null`, which no assertion reads).
- Released, no change needed:
  - `crates/rs-matter-ws-controller/src/codec.rs` `get_date_as_string` (lines 1182-1198) already renders the milliseconds that ADR-0002 allows, truncating, as `codec_and_custom_clusters.rs` line 843 pins (`.123000`);
  - `days_from_civil` (lines 2617-2629), `LegacyNodeData` (lines 1630-1652), and `LegacyDataLoader::parse_server_file` (lines 2746-2755).
- `docs/adr/0002-websocket-session-multiplexing-adaptive-backpressure-and-cluster-codec-registry.md` and `docs/adr/0003-config-storage-legacy-python-migration-and-startup-artifact-ingestion.md`: not edited in Wave 5; their wording is under **Proposed doc text** in Comments.

## Acceptance criteria

- [x] **One test per accepted item.** Each accepted item has its own test in `legacy_migration_fidelity_e2e.rs`. It migrates a scratch copy of `fixtures/compat/golden-storage/storage/` with that item's edit through `MatterServer` + `MatterWsClient` + `VirtualFabricNetwork`, never editing the committed set, and asserts the item's expected result.
- [x] **Recorded decisions.** Each rejected item is recorded in Comments with its reason. Each decision that changes documented behavior has its ADR-0002 or ADR-0003 wording under **Proposed doc text** in Comments, which the Chief of Staff's docs pass after Wave 5 applies (Wave 5 plan), so no Wave 5 agent edits an ADR.
- [x] **Test first.** Each test is written first and fails before its fix (paste the failures into Comments).
- [x] **No regression.** `compat_golden_storage_e2e`, `legacy_octet_string_migration_e2e`, `e2e_matter_server`, `config_legacy_and_loaders`, and `codec_and_custom_clusters` pass. Nothing under `fixtures/` changes (`sha256sum -c` passes in `fixtures/compat/golden-storage/`).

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
- **For a later ticket: `MatterWsClient` rejects the `interview_version` that `/ws` serves for migrated nodes** (recorded on 2026-11-10 at the Chief of Staff's request; `rs-matter-ws-client` stays unchanged here).
  - `MatterNodeData::validate` in `crates/rs-matter-ws-client/src/lib.rs` (line 1996 at `794b968`) rejects any `interview_version` other than 6, and `CODING_STANDARDS.md` Section 3 states that invariant.
  - `/ws` serves a migrated node's stored `interview_version` until its re-interview (`build_commissioned_node_data`, `handler.rs` line 3141 at `794b968`), as python-matter-server does. Item F re-interviews nodes at versions other than 6, for example 7, written by python-matter-server 5.4.0 and 5.4.1.
  - So `MatterWsClient::start_listening`, `get_nodes`, and `get_node` fail to parse the result on a store with a node at version 4, 5, or 7 until that node is re-interviewed. Home Assistant does not use this client, but the suites in this repository do; item F's test therefore reads the re-interview queue through `MatterServer::ws_controller()`.

## Comments

### On 2026-11-10, triage by agent A31 (Wave 5, Phase A)

Scope: items A, B, C, E, and F. As the Chief of Staff's Wave 5 plan assigns them, item D moved to [ticket 34](34-migrated-nodes-served-synthesized-attributes.md) (agent A34) and item G to [ticket 29](29-unmodeled-float-attributes-served-as-bit-patterns.md) (agent A29). Every line number here is at `matter-rs-server@794b968`, and some differ from the `af17b39` numbers above (for example `parse_iso_timestamp` is at lines 2566-2615). `PMS` is `home-assistant-libs/python-matter-server@8dd49d5` (tag 8.1.2), as in [research 04](../research/04-python-matter-server-legacy-data-formats.md); every PMS line cited here was checked again for this triage.

**A. Accepted: migrate an error marker as a present `null`.**
- Fix: `inject_node_data` caches a value that `is_legacy_attribute_error_marker` recognizes (today's `is_skipped_legacy_attribute_marker` with the same test: an object with a `TLVValue` or `Reason` key) as a TLV `null` that it builds directly. It bypasses the Cluster Codec Registry, which rejects `null` for a non-nullable modeled attribute (`encode_json_with_type`, `codec.rs` line 1574) and would log a misleading rejection warning.
- No codec or handler change: a cached TLV `null` already decodes to JSON `null` for modeled and unmodeled attributes (`codec.rs` lines 1350 and 1546). So `build_commissioned_node_data` serves it to `start_listening`, `get_node`, and `get_nodes`, and `read_attribute` serves it too, because it overlays that value (`handler.rs` lines 4728-4732).
- Why:
  - python-matter-server serves the marker as stored. Its client turns it into `None` (PMS `matter_server/common/helpers/util.py#L138-L143`) and reports the attribute as present (`MatterEndpoint.has_attribute` checks the path in `node_data.attributes`, PMS `matter_server/client/models/node.py#L156-L178`).
  - Home Assistant's entity discovery requires that presence for a schema's required attributes (`endpoint.has_attribute`, `homeassistant/components/matter/discovery.py#L88-L90` at `home-assistant/core` tag 2024.1.0), so it created entities for marker paths. Skipping them, as matterjs-server's migration does, would orphan those entities when a user switches servers.
  - The Attribute Cache cannot hold the marker object (TLV structs have numeric tags only), and `null` is what the python client sees. The `Reason` text is not kept.
- Consequences: `imported_attribute_count` and the migrated cluster data versions count marker paths. A live report replaces the `null`. A device that keeps failing the read keeps it, as python-matter-server keeps the marker.
- Test `legacy_data_store_migration_serves_attribute_error_markers_as_null`: node 5 gets the ticket's `1/6/16387` marker (nullable `StartUpOnOff`), a marker on the non-nullable modeled `1/6/16385` (`OnTime`, `uint16`), and one on the unmodeled vendor attribute `1/4294048768/4`. `start_listening` and `read_attribute` serve `null` for all three, and migration logs no Cluster Codec Registry rejection for them.

**B. Accepted within ADR-0002's millisecond form; no amendment proposed.**
- Fix: `parse_iso_timestamp` keeps the fraction after `YYYY-MM-DDTHH:MM:SS`: one to nine digits, kept to the nanosecond. It ignores further digits and any suffix such as `Z`, as it does today.
- `get_date_as_string` stays as it is: it already renders `"YYYY-MM-DDTHH:MM:SS.mmm000"` from `subsec_millis()`, which truncates. Upstream `CommissionedNodeRecord.commissioned_at` and `last_seen_at` are `SystemTime` values, which serde stores with their nanoseconds, so no persisted format changes.
- Why:
  - ADR-0002 Guardrail 1 fixes the millisecond form. matterjs-server serves it, and Home Assistant (`datetime.fromisoformat`) and JavaScript `Date` both read it.
  - Serving python-matter-server's microseconds (orjson's form, which also drops a zero fraction) would change the wire form of every node, live ones included, for precision that no client uses.
  - Truncation matches `datetime.isoformat(timespec="milliseconds")`.
- Test `legacy_data_store_migration_keeps_timestamp_milliseconds`:
  - node 5 is stored with `date_commissioned` `2024-01-15T10:30:00` and `last_interview` `2026-11-10T04:51:33.415909`, two values that python-matter-server 8.1.2 wrote in research 04 section 3.3;
  - it is served `2024-01-15T10:30:00.000000` and `2026-11-10T04:51:33.415000` (Python: `datetime.fromisoformat(s).isoformat(timespec="milliseconds") + "000"`; the second also tells truncation from rounding);
  - node 6 keeps the golden `.000000` values byte-identical.

**C. Logging accepted; serving the subscriptions rejected.**
- Fix: at migration, `inject_node_data` logs once at info level for each node with a non-empty `attribute_subscriptions`, naming the node ID and the dropped set as compact JSON. `/ws` keeps serving `[]` (ADR-0002 Guardrail 1, `handler.rs` line 3151). The Legacy Data Store node file keeps the set, because `LegacyDataWriter` rewrites node entries as parsed, so a rollback to python-matter-server still finds it.
- Cost of serving the set instead:
  1. Wire contract. In `crates/rs-matter-ws-client/src/lib.rs`, `MatterNodeData.attribute_subscriptions` is `Vec<()>` (line 1964), and `TryFrom<RawMatterNodeData>` rejects any non-empty value (line 2017). Serving the set needs a new constrained path-triple type there, a value in every `MatterNodeData` constructor (`handler.rs` lines 2883 and 3151, Test Nodes, tests), and an ADR-0002 amendment.
  2. Persistence. Upstream's `CommissionedNodeRecord` (read-only here, `deny_unknown_fields`) has no slot, so the set needs a new server-owned persisted record (a `config.json` field under `deny_unknown_fields`, or a new file), removal on `remove_node`, and an ADR-0003 amendment. Re-reading the node file at each start fails once `LegacyDataWriter` replaces an entry with a stub.
  3. Tests for the new type, the persistence, and `MatterWsClient`.
- Benefit: nothing a client sees.
  - python-matter-server 3.6.0 to 5.x filled the set from `subscribe_attribute` (`node.attribute_subscriptions.update(..)` at tag 5.5.0, `device_controller.py#L707`), which Home Assistant called for every entity (`homeassistant/components/matter/entity.py#L106` at `home-assistant/core` tag 2024.1.0), so real files often hold a set.
  - 6.0.0 made the command a no-op, and 6.1.0 removed it. 8.1.2 only carries a stored set over on re-interview (PMS `device_controller.py#L646-L647`) and never subscribes from it.
  - This server subscribes to every attribute of a node, which covers every stored path, and matterjs-server always serves `[]`.
- Info, not warning, because nothing that the operator must act on is lost.
- Test `legacy_data_store_migration_logs_dropped_attribute_subscriptions`: node 5 stored with `[[1, 6, 0], [null, 6, null]]` is served `attribute_subscriptions: []`. Migration logs exactly one info event naming node 5 and `[[1,6,0],[null,6,null]]` (Python: `json.dumps([[1, 6, 0], [None, 6, None]], separators=(",", ":"))`), and none for node 6.

**E. Accepted.**
- Fix: a private `deserialize_with` function on `LegacyServerFile.nodes` reads each entry as `Option<LegacyNodeData>` and skips `null` with a warning naming the node key. The fields and every consumer of `LegacyServerFile` stay unchanged.
- Every reader of a node file gets the same result: first-start migration (main file and `.backup`), the handler's re-interview seeding at each start (`WebSocketControllerHandler::new`, `handler.rs` line 1790), and `LegacyDataWriter`, whose next write leaves the entry out, as python-matter-server 5.3.0 and later remove it at start (PMS `device_controller.py#L192-L223`).
- The warning repeats on each read of a file that still holds the entry (at first start, migration and the seeding each read it once) until `LegacyDataWriter` next rewrites the file.
- Out of scope: python-matter-server loads any other unreadable entry as a stub that it re-interviews, but it only ever writes `null` or valid entries.
- Test `legacy_data_store_migration_skips_orphan_null_nodes`: with `"8": null` in the node file, startup succeeds and the report imports `[5, 6]`. `start_listening` serves nodes 5 and 6 only, and `get_node` for node 8 answers `NodeNotExists` (5). At least one warning names node 8, and each such warning is the `null` entry warning.

**F. Accepted.**
- Fix:
  - One predicate, `LegacyDataInjector::requires_reinterview(interview_version: u32, has_attributes: bool)`, is true when `interview_version != 6` or the node has no attributes. That is python-matter-server's rule (PMS `device_controller.py#L1428-L1434`, with `DATA_MODEL_SCHEMA_VERSION = 6` in `matter_server/server/const.py#L12`).
  - `nodes_requiring_reinterview` (the report) applies it to the node file.
  - `seed_from_legacy_server_file`, `apply_legacy_migration`, and `queue_node_reinterview` replace their copies of `< 6` with it. For `has_attributes`, they also count what the Attribute Cache holds for the node (`AttributeCache::cached_attribute_count_for_node`, synchronous and hydrated from the Controller store): a node holds no attributes only when neither its node file entry nor the Attribute Cache holds any. `queue_node_reinterview`, which has no node file entry, reads the Attribute Cache alone.
- Why the Attribute Cache:
  - python-matter-server checks the attributes in its own store.
  - `LegacyDataWriter` writes each node that this server commissions as a stub with `attributes: {}` and version 6 (`write_tasks_to_disk`, `legacy.rs` line 3167), and the handler reads the node file again at every start (line 1790). Read from the node file alone, the rule would re-interview every node commissioned here at every start.
  - Requiring an empty node file entry too keeps a removed node, which `--write-legacy-data false` leaves in the file, out of the queue as before.
  - At first start the cache holds exactly what migration imported, so the report and the queue agree.
- Test `legacy_data_store_migration_reinterviews_like_python_matter_server`:
  - node 7 (version 6, `attributes: {}`) and node 9 (version 7, with attributes) are in `legacy_migration_report().nodes_requiring_reinterview` and in `ws_controller().nodes_requiring_reinterview()`, and golden nodes 5 and 6 (version 6, with attributes) are not;
  - after a restart on the same storage, with node 5's entry replaced by a `LegacyDataWriter` stub, node 5 is still not queued and node 7 still is;
  - the test reads the queue through `MatterServer::ws_controller()` and never calls `MatterWsClient::start_listening`, which rejects version 7 (see Related).
- Known limitation, unchanged: neither the store nor `LegacyDataWriter` records `interview_version` after a re-interview, so a node whose stored version is not 6 is re-interviewed at every start. At `794b968` that already happens for versions below 6. A follow-up could persist it.

**Related, not in scope:**
- `rs-matter-ws-client`'s `MatterNodeData::validate` rejects any `interview_version` other than 6 (`lib.rs` line 1996), and `CODING_STANDARDS.md` Section 3 states that invariant. Yet `/ws` serves a migrated node's stored version until its re-interview (`handler.rs` line 3141), as python-matter-server does, so `MatterWsClient::start_listening` and `get_nodes` fail on a store with a node at version 4, 5, or 7. Candidate ticket.
- The upstream `read_attribute` fallback in Notes stays; item A only removes it for migrated marker paths.

**Upstream items:**
- `resolve_live_attr_tlv` (`crates/rs-matter-controller/src/clusters.rs` lines 406-537 at `matter-rs@d7d3ae3`) returns `OwnedTlv::from_u64(0)` (line 537) for a path without a responder, cached, or record value. So `read_attribute` serves `0` for an Attribute Path that a node does not have. Report it upstream; it is read-only here.

**Coordination:**
- Beyond the plan's row for A31, F needs `handler.rs` `apply_legacy_migration`, `seed_from_legacy_server_file`, and the `run_pending_reinterviews` doc comment. The plan gives them to no other agent.
- A29 owns `convert_tag_based_json_to_owned_tlv`, and A31 owns its call site in `inject_node_data` (lines 2089-2098), so A29 keeps the signature or tells A31 first.
- A34: item F covers item D's "queue empty nodes for re-interview", so A34 leaves the re-interview functions above alone. A31 leaves `extract_persisted_basic_info` and its call at line 2041 alone. Ticket 34's coordination note (the `LegacyDataWriter` stubs) is met by requiring an empty Attribute Cache as well. Its two alternatives fall short:
  - Testing only the first-start report would never re-interview an empty migrated node after a restart if its first re-interview failed.
  - An `AttestationReceipt` test needs an async store read in the synchronous `WebSocketControllerHandler::new`. The Attribute Cache count is synchronous and also counts the PartsList that hydration derives from the endpoints that commissioning stores.
- A36: `tests/support/mod.rs` has no `tracing` capture, so the new suite defines a local info and warning capture layer, as `legacy_octet_string_migration_e2e.rs` does for warnings, unless A36 moves one into `support`.

**Phase B plan:** write each test first and paste its failure here, then fix. Verify with the commands under Verification, run through `cargo test -p <package> --test <suite>` only (parallel work rule 3), and check that `fixtures/` stays byte-identical.

#### Proposed doc text

For the docs pass after Wave 5 (item F's wording updated at close for the `is_migrated_node` gate, see the closing comment). ADR-0003:

1. Architectural Guardrail 3, step 4: append "A node entry stored as `null`, which python-matter-server before 5.3.0 could leave, is skipped with a warning instead of failing the load, as the 2026-11-10 node fidelity amendment at the end of this ADR defines."
2. Architectural Guardrail 3, step 6: replace "(preserving `date_commissioned` and `last_interview`)" with "(preserving `date_commissioned` and `last_interview` with their fractional seconds)", and replace "skipping raw error/TLV markers" with "caching each `TLVValue` or `Reason` error marker as `null`, and queueing nodes for re-interview by python-matter-server's rule, as the 2026-11-10 node fidelity amendment at the end of this ADR defines".
3. The 2026-11-10 migration amendment, first Decision bullet: replace "and values holding a `TLVValue` or `Reason` error marker are still skipped" with "and a value holding a `TLVValue` or `Reason` error marker is cached as `null` without the registry (the 2026-11-10 node fidelity amendment)".
4. Append this section. Its links are written as code spans of repository paths, so this ticket holds no link that resolves only from `docs/adr/`; when applying it, link ticket 31, research 04, and ADR-0002 relative to `docs/adr/` as the earlier amendments do.

> ## Amendment (2026-11-10): Migrated Nodes Keep python-matter-server's Node-Level Fidelity
>
> On 2026-11-10 we closed the node-level gaps between a migrated node and what python-matter-server 8.1.2 stored and served (ticket 31, `.scratch/matter-rs-server/issues/31-legacy-migration-fidelity-gaps.md`, on the evidence of research 04, `.scratch/matter-rs-server/research/04-python-matter-server-legacy-data-formats.md`, findings F6, F7, F8, F10, and F11), refining steps 4 and 6 of Architectural Guardrail 3. Everything else in this ADR stands.
>
> - **Decision**:
>   - A failed read that python-matter-server 5.0.0 and later stored as `{"TLVValue": null, "Reason": "InteractionModelError: ..."}` is cached as a TLV `null` without the Cluster Codec Registry, so `/ws` serves its Attribute Path as present with the value `null`. The `Reason` text is not kept.
>   - `date_commissioned` and `last_interview` keep their fractional seconds. `/ws` serves them in the `"YYYY-MM-DDTHH:MM:SS.mmm000"` form of ADR-0002 (`docs/adr/0002-websocket-session-multiplexing-adaptive-backpressure-and-cluster-codec-registry.md`), truncated to the millisecond.
>   - `attribute_subscriptions` is not migrated. `/ws` serves `[]` (ADR-0002), migration logs each node's non-empty set once at info level, and the node file keeps it.
>   - Every read of a node file skips a `null` node entry with a warning naming the node, and `LegacyDataWriter`'s next write leaves it out.
>   - A node of the node file is queued for re-interview when its stored `interview_version` is not 6, or when it is a migrated node (its `CommissionedNodeRecord` holds no `AttestationReceipt`, the gate of the 2026-11-10 migrated node attributes decision of ticket 34) and neither its node file entry nor the Attribute Cache holds any attribute for it. Until its re-interview `/ws` serves its stored `interview_version`.
> - **Rationale**:
>   - python-matter-server serves a marker as stored, and its client reads it as a present attribute with the value `None` (`matter_server/client/models/node.py#L156-L178` and `matter_server/common/helpers/util.py#L138-L143` at `home-assistant-libs/python-matter-server@8dd49d5`), so Home Assistant created entities for such paths. Skipping markers, as matterjs-server's migration does, would orphan those entities, and the Attribute Cache cannot hold the marker object itself.
>   - Milliseconds are what ADR-0002 serves for every node and what both reference clients read. Serving microseconds would change every node's timestamps for precision that no client uses.
>   - python-matter-server 3.6.0 to 5.x filled `attribute_subscriptions` from the `subscribe_attribute` command; 6.0.0 made the command a no-op and 6.1.0 removed it, so 8.1.2 never subscribes from the set. This server subscribes to every attribute, and serving the set would need a new wire type in `rs-matter-ws-client` and a new persisted record for no gain that a client sees.
>   - python-matter-server 5.3.0 and later skip and remove `null` node entries at start (`device_controller.py#L192-L223`). Failing the whole migration over one left-over entry would stop the Matter Server.
>   - The re-interview rule is python-matter-server's (`device_controller.py#L1428-L1434`, `DATA_MODEL_SCHEMA_VERSION = 6`), which also re-interviews the version 7 nodes that 5.4.0 and 5.4.1 wrote. "No attributes" means the node's own store holds none, as in python-matter-server, so it also counts the Attribute Cache: the node file is read again at every start and keeps a migrated node's entry as it was before its re-interview. It applies only to migrated nodes, because a node that this Controller commissioned keeps BasicInformation and its Endpoint Tree as records, can have an empty Attribute Cache, and is written to the node file by `LegacyDataWriter` with `attributes: {}`.
> - **Enforcement**: `crates/matter-rs-server/tests/legacy_migration_fidelity_e2e.rs` migrates scratch copies of `fixtures/compat/golden-storage/storage/`, each with one edit, through `MatterServer` + `MatterWsClient` + `VirtualFabricNetwork`. It pins:
>   - error markers on a nullable, a non-nullable, and an unmodeled attribute, served `null` by `start_listening` and `read_attribute`;
>   - `2026-11-10T04:51:33.415909` and `2024-01-15T10:30:00`, served as `2026-11-10T04:51:33.415000` and `2024-01-15T10:30:00.000000`, while the golden `.000000` values stay unchanged;
>   - `[[1, 6, 0], [null, 6, null]]`, served as `[]` with one info event;
>   - a `null` node entry, skipped with a warning while nodes 5 and 6 are served;
>   - a re-interview queue that holds a version 6 node without attributes and a version 7 node but no version 6 node with attributes, also after a restart on a node file in which a migrated node's entry lost its attributes while the Attribute Cache kept them;
>   - no re-interview at a restart for a node that this Controller commissioned, which `LegacyDataWriter` wrote back with `attributes: {}` and for which the Attribute Cache holds no attribute.
> - **Consequences**:
>   - Marker paths count as imported attributes. A device that keeps failing the read keeps being served `null`, as python-matter-server keeps the marker.
>   - Neither the Controller store nor `LegacyDataWriter` records `interview_version` after a re-interview, so a node whose stored version is not 6 is re-interviewed at every start, as nodes below version 6 already were.
>   - `MatterWsClient` cannot parse a migrated node served with an `interview_version` other than 6, because its `MatterNodeData` requires 6 (noted in ticket 31 as a candidate ticket).

ADR-0002, Architectural Guardrail 1, `MatterNodeData` bullet: replace "`interview_version: 6`" with "`interview_version` (`6`; a migrated node keeps its stored value until its re-interview, ADR-0003)", and replace "`attribute_subscriptions: []`" with "`attribute_subscriptions: []` (also for a migrated node that stored a set, ADR-0003)".
### On 2026-11-10, closing comment by agent A31 (Wave 5, Phase B)

Items A, B, C, E, and F are done as triaged, with the Chief of Staff's later conditions of 2026-11-10: the Phase B approval, the item F steer, and the pinned-run recipe.

**Files changed** (only the regions under File ownership):
- `crates/rs-matter-ws-controller/src/legacy.rs`:
  - E: `LegacyServerFile.nodes` is read through the new private `deserialize_legacy_server_nodes`, which skips each `null` entry with a warning carrying the field `node_id`.
  - F: the new `LegacyDataInjector::requires_reinterview(interview_version, has_attributes)` holds python-matter-server's rule, and `nodes_requiring_reinterview` uses it.
  - C: `inject_node_data` logs at info level, once per node with a non-empty set, the fields `node_id` and `attribute_subscriptions` (compact JSON).
  - A: `inject_node_data` caches an error marker as a TLV `null` that it builds directly. `is_legacy_attribute_error_marker`, renamed from `is_skipped_legacy_attribute_marker`, keeps the same test. Every other value still goes through `convert_tag_based_json_to_owned_tlv`, called with unchanged arguments.
  - B: `parse_iso_timestamp` keeps a `.<digits>` fraction (up to nine digits, to the nanosecond). Its comment now names the real fallback, 2024-01-01T00:00:00Z.
- `crates/rs-matter-ws-controller/src/handler.rs`, F:
  - `seed_from_legacy_server_file` and `queue_node_reinterview` decide through the new private `node_requires_reinterview`.
  - `apply_legacy_migration` follows the report's `nodes_requiring_reinterview` instead of `ver < 6`.
  - The doc comments of these three and of `run_pending_reinterviews` name the rule.
  - The new private `stored_node_record_now` reads a `CommissionedNodeRecord` by polling the store's future once with `Waker::noop()`, as upstream's `AttributeCache::ensure_hydrated_sync` does. Every upstream store answers `get_node` at once (`MemoryControllerStore`, `DirControllerStore`, and `RedbControllerStore` at `matter-rs@d7d3ae3`). A pending answer counts as no record, which leaves only the version test.
- `crates/matter-rs-server/tests/legacy_migration_fidelity_e2e.rs` (new): six tests, one per item plus the restart test that the Chief of Staff asked for, on `tests/support/mod.rs`.
- This ticket: the two triage corrections the Chief of Staff asked for (the relative links in Proposed doc text are now code spans, and the `MatterWsClient` note is under Notes), File ownership, the item F wording of Proposed doc text, the checklists, and this comment.
- Nothing else. `codec.rs` (`get_date_as_string` already truncates to `.mmm000`), `rs-matter-ws-client`, the ADRs, and `fixtures/` are unchanged.

**Deviations from the triage:**
1. Item F's empty-attributes branch also requires `is_migrated_node`, which agent A34 added for ticket 34; this ticket calls it and does not edit it.
   - This follows the Chief of Staff's steer. A node commissioned here keeps BasicInformation and its Endpoint Tree as records, its Attribute Cache can be empty, and `LegacyDataWriter` writes it back with `attributes: {}`, so the rule without the gate queues every such node at every start.
   - The rule is now: re-interview when the stored version is not 6, or when the node is migrated and neither its node file entry nor the Attribute Cache holds an attribute for it.
   - The record is read synchronously because `WebSocketControllerHandler::new` seeds the queue synchronously.
2. There is one test more than triaged: `legacy_data_store_restart_does_not_reinterview_locally_commissioned_nodes`.
   - It commissions a virtual device with only the root endpoint, so hydration derives no PartsList, waits for `LegacyDataWriter`'s write-back, and restarts.
   - It then asserts three things: the node file holds the node at version 6 with `{}`; the Attribute Cache holds no attribute for it (the precondition under which only `is_migrated_node` keeps it out of the queue); and no node is queued.
   - It passes at `794b968`, because the old rule never queued a version 6 node. It guards the new rule.
3. Item F's first test checks the restart with node 5's entry emptied: a migrated node whose Attribute Cache keeps its attributes. The triage called this a `LegacyDataWriter` stub of node 5; the data is the same.
4. Item F's wording under Proposed doc text was updated in place to state the gate.

**Test-first failures**, from a pinned run before the fixes:
- Setup: `git archive 794b968`, plus `tests/support/mod.rs` as it stood then (sha256 `e97af121...`) and the new suite (sha256 `b842d225...`, unchanged since), in a copy beside the pin.
- Built against `matter-rs@d7d3ae3` (pinned) in the private target dir `$P/target-a31-pre`, since deleted.
- `cargo test --locked -p matter-rs-server --test legacy_migration_fidelity_e2e`: 5 failed, 1 passed (the restart test, as expected).

```text
test legacy_data_store_migration_keeps_timestamp_milliseconds ... FAILED
test legacy_data_store_migration_serves_attribute_error_markers_as_null ... FAILED
test legacy_data_store_migration_skips_orphan_null_nodes ... FAILED
test legacy_data_store_migration_reinterviews_like_python_matter_server ... FAILED
test legacy_data_store_migration_logs_dropped_attribute_subscriptions ... FAILED
test legacy_data_store_restart_does_not_reinterview_locally_commissioned_nodes ... ok

A: panicked at crates/matter-rs-server/tests/legacy_migration_fidelity_e2e.rs:103:5:
error markers are not served as a present `null`:
start_listening node 5 `1/6/16387`: served None, expected null
start_listening node 5 `1/6/16385`: served None, expected null
start_listening node 5 `1/4294048768/4`: served None, expected null
read_attribute node 5 `1/6/16387`: served Some(Number(0)), expected null
read_attribute node 5 `1/6/16385`: served Some(Number(0)), expected null
read_attribute node 5 `1/4294048768/4`: served Some(Number(0)), expected null

B: panicked at crates/matter-rs-server/tests/legacy_migration_fidelity_e2e.rs:173:5:
assertion `left == right` failed: start_listening timestamps differ from the expected millisecond form
  left: {5: ("2024-01-15T10:30:00.000000", "2026-11-10T04:51:33.000000"), 6: ("2024-04-01T08:00:00.000000", "2024-06-15T15:31:00.000000")}
 right: {5: ("2024-01-15T10:30:00.000000", "2026-11-10T04:51:33.415000"), 6: ("2024-04-01T08:00:00.000000", "2024-06-15T15:31:00.000000")}

C: panicked at crates/matter-rs-server/tests/legacy_migration_fidelity_e2e.rs:241:5:
assertion `left == right` failed: migration must log the dropped attribute_subscriptions once for node 5 only
  left: []
 right: [("5", "[[1,6,0],[null,6,null]]")]

E: panicked at crates/matter-rs-server/tests/support/mod.rs:267:33:
start MatterServer: legacy JSON or base64 decode error: failed to parse legacy server file `<scratch>/storage/4558762474457838398.json`: invalid type: null, expected struct LegacyNodeData at line 165 column 13

F: panicked at crates/matter-rs-server/tests/legacy_migration_fidelity_e2e.rs:381:5:
assertion `left == right` failed: migration report: nodes 7 (no attributes) and 9 (version 7) need a re-interview
  left: []
 right: [7, 9]
```

**Pinned results after the fixes:**
- Setup: a snapshot of the live tree taken at 18:43:22, rsynced beside the pin and built against `matter-rs@d7d3ae3` (pinned) in the private `CARGO_TARGET_DIR=$P/target-a31`. The copy's sources were touched, so cargo rebuilt every workspace crate. `legacy.rs`, `handler.rs`, and the suite were byte-identical to the live tree at close.
- `cargo test --locked -p matter-rs-server --test legacy_migration_fidelity_e2e --test compat_golden_storage_e2e --test legacy_octet_string_migration_e2e --test e2e_matter_server`: 6 passed; 2 passed and 1 ignored; 2 passed; and 12 passed.
- `cargo test --locked -p rs-matter-ws-controller --test config_legacy_and_loaders --test codec_and_custom_clusters`: 7 passed and 12 passed.
- `cargo clippy --locked -p rs-matter-ws-controller -p matter-rs-server --all-targets -- -D warnings`: clean.
- `cargo test --locked -p rs-matter-ws-client --test repo_guardrails`: 21 passed. This covers Markdown links, typography, and identifiers, this ticket included.
- `sha256sum -c SHA256SUMS` in `fixtures/compat/golden-storage/`: OK in the pinned copy and in the live tree, and `git status fixtures/` is empty.
- `rustfmt --edition 2024 --check` on `legacy.rs`, `handler.rs`, and the suite: clean. The shared files were formatted by hand.

Not quoted, because they are unverified or invalid:
- The live-tree runs against upstream `matter-rs@1d2b70d` with staged changes (green, with the same counts).
- The first two pinned runs in the shared `$P/target`. The post-fix one reused a test binary from my earlier pre-fix copy, which read fixtures from that copy's deleted path. Both were run again as above. The pre-fix and post-fix builds used separate private target dirs, because `git archive` and `rsync -a` keep old source mtimes, so cargo can reuse a newer build of a unit across copies even within one target dir.

**Open questions and follow-ups:**
- `MatterWsClient` rejects any `interview_version` other than 6 (see Notes): candidate ticket.
- Re-interview state is not persisted, so a node whose stored version is not 6 is re-interviewed at every start, as nodes below version 6 already were at `794b968`. A follow-up could have `LegacyDataWriter` record `interview_version` and `last_interview` after a re-interview, which a rollback to python-matter-server would also want.
- A removed node that `--write-legacy-data false` leaves in the node file still enters the queue when its stored version is not 6, and its re-interview fails with `NodeNotExists` at every cycle. This was already the case below version 6 at `794b968` and is unchanged here.
- Upstream: the `resolve_live_attr_tlv` fallback to `0`, under Upstream items in the triage comment.
