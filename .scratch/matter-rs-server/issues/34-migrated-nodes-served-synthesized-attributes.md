# Serve Migrated Commissioned Nodes Only the Attributes Their Node File Held

Status: closed
Type: task
Blocked by: none

Follow [Parallel Work in One Shared Working Tree](../../../docs/agents/parallel-work.md).

## What to build

Moved on 2026-11-10 from item D of [ticket 31](31-legacy-migration-fidelity-gaps.md). Found at 7417a0d by [ticket 23](23-validate-legacy-migration-against-real-python-matter-server-data.md) ([research 04](../research/04-python-matter-server-legacy-data-formats.md), finding F9). Every line number below is at `794b968`, with upstream `matter-rs@d7d3ae3`.

`build_commissioned_node_data` (`crates/rs-matter-ws-controller/src/handler.rs:2907`) builds a node's `attributes` in six steps. Steps 1 to 4 rebuild attributes from the node's records. Step 5 then overlays the stored attributes (lines 3069-3087), and step 6 the Attribute Cache (lines 3089-3118).

1. **BasicInformation** (lines 2942-2979): `0/40/1` to `0/40/4`, `0/40/7`, `0/40/9`, `0/40/10`, and `0/40/15` from `PersistedBasicInfo`, `0/40/5` from `user_label`, and the constants `0/40/0` `18` and `0/40/21` `0x01040000`.
2. **Descriptor and cluster defaults** (lines 2981-3033): `<ep>/29/0` to `<ep>/29/3` from each `EndpointDescriptorRecord`. For listed clusters also `<ep>/6/0` `false`, `<ep>/8/0` `0`, `<ep>/42/1` `true`, `<ep>/42/2` `1`, `<ep>/42/3` `null`, `<ep>/56/1` `3`, and `<ep>/56/5` `[]`.
3. **OperationalCredentials** (lines 3035-3050): a `0/62/1` entry for this Fabric with an empty root public key `"1": ""`, and `0/62/5`.
4. **IcdManagement** (lines 3052-3067): `0/70/8`, `0/70/65532`, and `0/70/3` when the record marks the node as an ICD.

For a migrated node, these records come from the same node file whose attributes migration stores (`inject_node_data`, `crates/rs-matter-ws-controller/src/legacy.rs:2019-2134`), and they fill gaps with placeholders:

- vendor and product name `"Unknown"`, the server's own `--vendorid`, product ID 1, hardware version 0, and software version 1 and `"1.0"` (`extract_persisted_basic_info`, `legacy.rs:2137-2198`);
- for a node without attributes, an endpoint 0 with Descriptor and BasicInformation (`extract_endpoint_descriptors`, `legacy.rs:2337-2353`).

So every rebuilt path that the overlay does not replace is a value the node never reported. python-matter-server serves a node exactly as stored, serves a node without attributes as `{}`, and re-interviews such a node ([research 04](../research/04-python-matter-server-legacy-data-formats.md) section 3.3 and finding F9).

Observed at 794b968 on 2026-11-10, with the reproduction below. The `matter-server` binary was built from the working tree, whose `handler.rs`, `legacy.rs`, and `codec.rs` were identical to 794b968.

- **Node without attributes.** A node 7 stored with `"attributes": {}` is served 16 paths, and its `matter_version` is `"1.4.0"`: `0/40/0` `18`, `0/40/1` `"Unknown"`, `0/40/2` `65521`, `0/40/3` `"Unknown"`, `0/40/4` `1`, `0/40/5` `""`, `0/40/7` `0`, `0/40/9` `1`, `0/40/10` `"1.0"`, `0/40/21` `17039360`, `0/29/0` `[{"0": 22, "1": 2}]`, `0/29/1` `[29, 40]`, `0/29/2` `[]`, `0/29/3` `[]`, `0/62/1` `[{"1": "", "2": 65521, "3": 1, "4": 7, "5": "Golden Home", "254": 1}]`, and `0/62/5` `1`.
- **Partially stored node.** Golden node 6 stores 25 paths and is served 30. `0/40/0` `18`, `0/40/7` `0`, `0/40/9` `1`, `0/40/10` `"1.0"`, and `0/40/21` `17039360` are not in its node file, and its `matter_version` is `"1.4.0"`. Golden node 5 stores all of these and is served exactly its 37 stored paths.

The rule, decided at triage (reasons in Comments):

- **Migrated node: exactly what the node file held.** A Commissioned Node migrated from the Legacy Data Store is served its stored attributes (step 5) plus values cached since (step 6). No step 1 to 4 path is added.
- **Node commissioned here: unchanged.** For a node that this Controller's Commissioning Session commissioned, steps 1 to 4 stay as they are. Upstream commissioning reads BasicInformation and the Endpoint Tree into the records but stores no attribute value, so these steps are the only source of those attributes.
- **One gate, no stored-format change.** Upstream's Commissioning Session stores its `AttestationReceipt` in the record it writes; migration stores none. Move steps 1 to 4 unchanged into one method that returns an empty map for a record without an `AttestationReceipt`, and start `build_commissioned_node_data` from that map.
- **Out of scope.** `read_attribute` of a path that a node never stored keeps upstream's fallback (see Notes). Re-interviewing an empty node is item F of [ticket 31](31-legacy-migration-fidelity-gaps.md).

Reproduce at 794b968 (checked on 2026-11-10):

1. Copy `fixtures/compat/golden-storage/storage/` into a scratch directory under `target/`, and copy `fixtures/compat/golden-storage/seal-master.key.bin` there as `seal-master.key`.
2. In the scratch `4558762474457838398.json`, set `last_node_id` to 7 and add node `"7"`: `node_id` 7, `date_commissioned` and `last_interview` `"2024-05-01T09:00:00"`, `interview_version` 6, `available` `false`, `is_bridge` `false`, `"attributes": {}`, and `attribute_subscriptions` `[]`.
3. Start `matter-server --storage-path <scratch> --listen-address 127.0.0.1 --port 0 --dcl-offline`, or `MatterServerBuilder` with a `VirtualFabricNetwork`.
4. Call `start_listening` and compare each node's Attribute Paths with its node file.

## File ownership

At `794b968`:

- `crates/rs-matter-ws-controller/src/handler.rs`:
  - `WebSocketControllerHandler::build_commissioned_node_data` (lines 2906-3155): only lines 2940-3067, the `AttributesData::new()` line and steps 1 to 4, which become one call of the new method. Not the `available` computation (lines 3130-3135, [ticket 30](30-migrated-nodes-reported-available-at-startup.md)) and not steps 5 and 6.
  - New private method `WebSocketControllerHandler::commissioning_session_attributes`, inserted at line 2905, between `require_node_id` (lines 2889-2904) and the doc comment of `build_commissioned_node_data`. It holds steps 1 to 4 unchanged behind the `AttestationReceipt` check. It names `CommissionedNodeRecord` and `EndpointDescriptorRecord` by their full `rs_matter_controller::store::` paths, so the shared `use` block (lines 37-40) stays untouched.
- `crates/matter-rs-server/tests/migrated_node_attributes_e2e.rs` (new). It uses the shared helpers in `crates/matter-rs-server/tests/support/mod.rs` (ticket 36) and does not change them.
- No other file:
  - `extract_persisted_basic_info` (`legacy.rs:2137-2198`), which the Wave 5 plan assigned to this ticket, stays unchanged.
  - No existing test changes (list in Comments).

## Acceptance criteria

- [x] **Migrated nodes served exactly what they stored.** A test `migrated_nodes_are_served_exactly_the_attributes_their_node_file_held` in `migrated_node_attributes_e2e.rs`:
  - migrates a scratch copy of `fixtures/compat/golden-storage/storage/` with node 7 of the reproduction added, through `MatterServer` + `MatterWsClient` + `VirtualFabricNetwork`, and never edits the committed set;
  - asserts that `start_listening`, `get_nodes`, and `get_node` serve node 7 with `attributes` `{}`, `matter_version` `null`, and no `endpoint_parents`;
  - asserts that they serve nodes 5 and 6 exactly the Attribute Paths of the committed node file (37 and 25), and node 6 with `matter_version` `null`;
  - reads the expected path sets from the committed node file, and a comment derives them with Python.
- [x] **Commissioned node unchanged.** A test `node_commissioned_by_this_controller_keeps_attributes_rebuilt_from_its_records` commissions a `VirtualCommissionableDevice` on the same kind of scratch storage with `commission_with_code`. The node is served:
  - `0/40/1` `"TestVendor"` and `0/40/3` `"TestProduct"`;
  - the device's vendor and product ID in `0/40/2` and `0/40/4`;
  - `0/29/1` on endpoints 0 and 1 equal to the device's server cluster lists;
  - `1/6/0` `false`.

  The literals come from the device's configuration (upstream `crates/rs-matter-controller/src/virtual_net.rs:540-576`), not from the code under test.
- [x] **One gate.** Steps 1 to 4 exist only in `attributes_rebuilt_from_records`. It returns an empty map for a record that `is_migrated_node` selects: one without an `AttestationReceipt` that is not still being commissioned (`NodeLifecycleState::Commissioning`). Amended on 2026-11-10: a record whose commissioning is still running is excluded too, because it has no receipt yet either. The method is renamed from `commissioning_session_attributes`, because GLOSSARY.md uses Commissioning Session for the commissioning workflow.
- [x] **Test first.** The first test is written first and fails before the fix (paste the failure into Comments).
- [x] **No regression.** The suites in Verification pass, no existing test changes, and nothing under `fixtures/` changes.

## Verification

```sh
cargo test -p matter-rs-server --test migrated_node_attributes_e2e --test compat_golden_storage_e2e --test legacy_octet_string_migration_e2e --test e2e_matter_server --test compat_wire_e2e --test epoch_wire_parity_e2e
cargo test -p rs-matter-ws-controller --test config_legacy_and_loaders --test ws_session_and_controller_handler
(cd fixtures/compat/golden-storage && sha256sum -c SHA256SUMS)
cargo clippy -p rs-matter-ws-controller -p matter-rs-server --all-targets -- -D warnings
```

## Notes

- **Severity.** Low. Realistic python-matter-server node files hold every attribute their interview read, so the visible cases are empty nodes (a failed strict load or interview) and partial nodes such as golden node 6.
- **Formatting.** Tickets 30 and 31 also edit `handler.rs` in this wave. Check it with `rustfmt --edition 2024 --check` and fix only this ticket's hunks.
- **Still served for paths a node never stored.** `read_attribute` asks upstream for any path that is missing from the node data. Upstream `resolve_live_attr_tlv` (`crates/rs-matter-controller/src/clusters.rs:406-539`) answers from the record and from constants. After this ticket, `read_attribute` of `0/40/1` on node 7 still returns `"Unknown"`, and of `0/29/1` still returns `[29, 40]` (the endpoint 0 that `extract_endpoint_descriptors` adds). Ticket 31's Notes track this upstream fallback. Dropping that endpoint 0 would change only Descriptor reads and wildcard expansion, so it is left out here.
- **Rebuilt values that are inventions for every node.** These remain for nodes commissioned here and are out of scope:
  - `0/40/0` `18` and `0/40/21` `0x01040000` claim Matter 1.4 for every node;
  - the cluster defaults of step 2;
  - the empty root public key in `0/62/1`, although the Controller knows its RCAC.

  Replacing them needs an interview that reads the device (Upstream items in Comments).

## Comments

On 2026-11-10, Phase A triage by agent A34 (Wave 5) at `matter-rs-server@794b968` with upstream `matter-rs@d7d3ae3`. Decision: accept item D of ticket 31 with the rule in What to build. Answers to the Chief of Staff's questions:

- **Is synthesis still needed? Yes, for nodes this Controller commissions, and only for them.**
  - Upstream `commission()` reads BasicInformation into `PersistedBasicInfo` (`commissioning.rs:878-887`) and persists the device's Endpoint Tree as `EndpointDescriptorRecord`s (`commissioning.rs:1516-1530`). It writes no `CachedAttributeRecord`.
  - `activate_subscription` primes no report (`subscription.rs:1543-1593`).
  - `interview_node` calls `read_paths(&[AttrPath::wildcard()])` (`handler.rs:4236`), and upstream expands a wildcard only against attributes that are already stored (`clusters.rs:309-323`).
  - So for a node commissioned here, through a `VirtualFabricNetwork` or not, steps 1 to 4 are the only source of `0/40/*`, `<ep>/29/*`, `0/62/1`, `0/62/5`, and `0/70/*`. Without them, `commission_with_code` would return a node without BasicInformation or Descriptor.
  - A migrated node never needs them. `inject_node_data` stores every attribute of the node file (`legacy.rs:2080-2117`), and its records are derived from those same attributes. Only placeholders and constants survive the overlay.
  - "Interview did not persist every attribute": python-matter-server serves such a node as stored, so a partially stored migrated node gains nothing. Golden node 6 is such a node.
- **Can migrated and locally commissioned nodes be told apart without a stored-format change? Yes, by `CommissionedNodeRecord::attestation_receipt`.**
  - Upstream's only `CommissioningSession` constructor sets `attestation_receipt: Some(receipt)` (`commissioning.rs:1175-1182`), and the final record copies it (`commissioning.rs:1532-1540`). `inject_node_data` writes `None` (`legacy.rs:2060`).
  - Every other production `upsert_node` at both commits rewrites a loaded record and keeps the receipt: `handler.rs:5987` and `6031`, and upstream `actor.rs:905`, `admin.rs:1285` and `1295`, and `ota.rs:1979`. Upstream `VirtualCommissionableDevice::to_commissioned_node_record` (`virtual_net.rs:675-707`) also builds a record without a receipt, but no test in this repository uses it or builds a record directly.
  - The receipt proves what the rebuild needs: the Commissioning Session that verified attestation also read the BasicInformation and Endpoint Tree in the record. An empty `noc_tlv` would also identify migrated nodes, but it would stop doing so if upstream ever rotated a migrated node's NOC.
  - A record still in `NodeLifecycleState::Commissioning` (`commissioning.rs:904-930`) has no receipt yet either. `collect_all_nodes` serves every record that upstream `MatterController::nodes` lists (`controller.rs:464-473`), so such a node is served without rebuilt attributes while its commissioning runs. python-matter-server lists a node only after its interview.
  - The node file cannot tell the two apart. `LegacyDataWriter` adds every node commissioned here with `"attributes": {}` and `interview_version` 6 (`legacy.rs:3151-3170`), the same shape as an empty migrated node.
- **How does an empty node get re-interviewed?** Through ticket 31 item F (agent A31). This ticket does not depend on the re-interview.
  - Under python-matter-server's rule (re-interview when `interview_version != 6` or the attributes are empty, PMS `device_controller.py#L1428-L1434`), item F queues node 7. `ReinterviewNodeProcessorTask` (`handler.rs:1578-1617`) then runs `cmd_interview_node` (`handler.rs:4221-4255`).
  - At `d7d3ae3` that interview reads only what the store already holds (Upstream items 1). So the node stays `{}` until its Node Subscription reports, just as python-matter-server serves `{}` until its interview succeeds.
  - **Coordination for A31.** `seed_from_legacy_server_file` (`handler.rs:1850-1882`) runs at every start: `WebSocketControllerHandler::new` (line 1790) calls it through `seed_legacy_migration_from_storage_path` (lines 1884-1908). It reads the node file in which `LegacyDataWriter` stores every node commissioned here with `{}`. If item F applies its empty-attributes test to that file, every node commissioned here is queued at every start. Apply that test only to nodes without an `AttestationReceipt`, or only to the first-start `LegacyMigrationReport`.
- **Existing tests: none changes.**
  - These tests read rebuilt values, all on nodes commissioned with `commission_with_code` or `commission_on_network`, which keep them:
    - `e2e_matter_server.rs`: `e2e_commissioning_attributes_commands_dedup_custom_clusters_and_test_nodes` (lines 709-725: `0/29/0`, `0/62/1` fields 2 and 4, and `1/6/0` `false`) and `e2e_two_step_ota_upload_http_statuses_and_node_firmware_update` (lines 1468-1504);
    - `ws_session_and_controller_handler.rs`: `all_44_api_commands_over_virtual_fabric_network_and_test_nodes` (lines 891-905 and 1040-1062);
    - `epoch_wire_parity_e2e.rs`: `epoch_values_reported_by_a_commissioned_node_are_served_as_raw_matter_epoch`, whose `0/56/5` report replaces the rebuilt `[]`.
  - These tests serve migrated nodes but compare only stored paths:
    - `compat_golden_storage_e2e.rs`: `golden_storage_migration_serves_committed_server_info_nodes_and_legacy_data_store_name` (lines 234-255). `expected/nodes.json` lists node 6's 25 stored paths, not the 5 rebuilt ones.
    - `legacy_octet_string_migration_e2e.rs`: both tests (lines 398-441, and `served_value_mismatches` at lines 588-637).
    - `e2e_matter_server.rs`: `e2e_legacy_python_migration_writer_sync_and_startup_directory_ingestion` (lines 1836-1843), and the two tests that call `assert_serves_network_interfaces` (lines 2166-2176).
    - `config_legacy_and_loaders.rs`: `legacy_migration_interview_version_reinterview_scheduling_and_corrupt_file_preservation` (lines 1440-1457, `interview_version` only) and `legacy_migration_chip_json_der_and_tlv_certs_raw_and_sec1_keys_and_writer_rotation` (lines 692-697, record fields read from stored attributes).
- **Other behavior changes, for migrated nodes only:**
  - `matter_version` is `null` when the node file lacks `0/40/21` and `0/40/0` (golden node 6 was `"1.4.0"`).
  - `is_bridge` and `endpoint_parents` come from the stored Descriptor only.
  - `get_matter_fabrics` (`cmd_get_matter_fabrics`, `handler.rs:4445-4512`) returns `[]` when the node file lacks `0/62/1`.
  - When `0/40/2`, `0/40/4`, or `0/40/9` is missing, `check_node_update` and `update_node` use the own defaults of `resolve_node_vid_pid_sw` (`handler.rs:6144-6201`) instead of the record placeholders.
  - `get_icd_state` is unchanged, because it reads the record (`handler.rs:5844-5880`).
- **Released region:** `extract_persisted_basic_info`. `CommissionedNodeRecord::validate` requires a non-zero vendor and product ID (upstream `store.rs:405-414`), so its placeholders must stay. After this ticket they reach `/ws` only through the upstream `read_attribute` fallback.
- **No region of another agent is needed.** This ticket's lines in `handler.rs` (2905 and 2940-3067) do not overlap ticket 30's `available` lines (3130-3135) or ticket 31's `queue_node_reinterview` (1911-1931).
- **Upstream checkout drift.** During this triage the upstream working tree was not always at `d7d3ae3`. Its reflog shows `cos/2026-11-10-wave2-wip` checked out until 17:50 and an integration merge at 18:11, after which `main` returned. Every upstream line above was re-checked with `git show d7d3ae3:<path>`.

### Upstream items

1. `CommissionedNode::read_paths` expands wildcard paths only against stored attributes (`crates/rs-matter-controller/src/clusters.rs:309-323`), and `activate_subscription` primes no report (`subscription.rs:1543-1593`). So no interview can fetch an attribute that the store lacks.
2. `commission()` persists BasicInformation and the Endpoint Tree only as records, never as `CachedAttributeRecord`s (`commissioning.rs:878-887` and `1516-1530`). That is why this server rebuilds those attributes.
3. `resolve_live_attr_tlv` answers paths that a node never reported from record fields and constants (`clusters.rs:406-539`). This is already tracked in the Notes of ticket 31.

### Proposed doc text

For the docs pass after the wave.

**`docs/adr/0003-config-storage-legacy-python-migration-and-startup-artifact-ingestion.md`**: append this amendment.

> ## Amendment (2026-11-10): Migrated Commissioned Nodes Are Served Only What Their Node File Held
>
> On 2026-11-10 we stopped rebuilding attributes from records for Commissioned Nodes migrated from the Legacy Data Store (ticket 34). `build_commissioned_node_data` used to rebuild four groups and then overlay the cached attributes:
>
> - BasicInformation (`0/40/*`), from the `CommissionedNodeRecord`;
> - Descriptor (`<ep>/29/*`) and default values for OnOff, LevelControl, OTA Software Update Requestor, and Time Synchronization, from the `EndpointDescriptorRecord`s;
> - an OperationalCredentials Fabrics entry with an empty root public key, and `CurrentFabricIndex` (`0/62/1`, `0/62/5`);
> - IcdManagement (`0/70/*`).
>
> A migrated node's records are derived from its node file, with placeholders where the file has no value: vendor and product name `"Unknown"`, the server's `--vendorid`, product ID 1, and an endpoint 0 for a node without attributes. So every rebuilt path that the overlay did not replace was a value the node never reported.
>
> - **Decision**: the `attributes` of a migrated node's `MatterNodeData` hold exactly the attributes its node file held, converted as step 6 of Architectural Guardrail 3 and the migration amendment above define, plus values reported since. Attributes are rebuilt from records only for a node that this Controller commissioned. Such a node is recognized by the `AttestationReceipt` that its Commissioning Session stores in the `CommissionedNodeRecord`; migration stores none. The stored format is unchanged.
> - **Rationale**: python-matter-server serves a node exactly as stored, serves a node without attributes as `{}`, and re-interviews such a node (research 04, finding F9). `rs-matter-controller` commissioning reads BasicInformation and the Endpoint Tree into the records but stores no attribute value. For a node commissioned here, the records therefore remain the only source of these attributes.
> - **Consequences**: a migrated node whose node file lacks `0/40/21` and `0/40/0` is served `matter_version: null`. Migration still writes placeholders into `PersistedBasicInfo`, because `CommissionedNodeRecord` requires a non-zero vendor and product ID. `read_attribute` of a path that a node never stored still returns the upstream fallback, which reads those placeholders.

**`docs/adr/0002-websocket-session-multiplexing-adaptive-backpressure-and-cluster-codec-registry.md` line 14**:

- Current text: "`attributes: AttributesData` keyed by `AttributePath`,"
- Replacement: "`attributes: AttributesData` keyed by `AttributePath` (for a node migrated from the Legacy Data Store, exactly the attributes its node file held plus later reports, as the 2026-11-10 node attribute amendment of ADR-0003 defines),"

Link targets for the docs pass, relative to `docs/adr/`:

- "ticket 34": `../../.scratch/matter-rs-server/issues/34-migrated-nodes-served-synthesized-attributes.md`
- "research 04": `../../.scratch/matter-rs-server/research/04-python-matter-server-legacy-data-formats.md`

On 2026-11-10, Phase B by agent A34 (Wave 5): implemented the triaged rule with the Chief of Staff's conditions.

- **Files changed**:
  - `crates/rs-matter-ws-controller/src/handler.rs`, only around `build_commissioned_node_data`:
    - **First edit, alone:** the private free function `is_migrated_node(record) -> bool`, directly before `build_commissioned_node_data`. `cargo check -p rs-matter-ws-controller` built right after it, with only the expected `dead_code` warning until the next edit used it.
      - It returns `true` when the record has no `AttestationReceipt` and is not in `NodeLifecycleState::Commissioning`.
      - Its doc comment states the invariant and cites `legacy.rs:2060` at `794b968` and `commissioning.rs:1182`, `:1540`, and `:904-930` at `matter-rs@d7d3ae3`.
      - Ticket 31 calls it from its re-interview code.
    - **New private method `commissioning_session_attributes(&self, rec, endpoints)`.** It holds steps 1 to 4, moved unchanged except `for ep in &endpoints`, which became `for ep in endpoints`. It returns an empty `AttributesData` when `is_migrated_node(rec)`.
    - **`build_commissioned_node_data`** now starts from `self.commissioning_session_attributes(&rec, &endpoints)`. Steps 5 and 6 and the `available` computation are unchanged.
  - `crates/matter-rs-server/tests/migrated_node_attributes_e2e.rs` (new): `migrated_nodes_are_served_exactly_the_attributes_their_node_file_held` and `node_commissioned_by_this_controller_keeps_attributes_rebuilt_from_its_records`. Both use `tests/support/mod.rs` unchanged.
  - Not changed: `legacy.rs` (`extract_persisted_basic_info` was released at triage), every existing test, `fixtures/`, and the ADRs (the proposed text above waits for the docs pass).
- **Test first.** Run pinned at `matter-rs@d7d3ae3` (pinned) on the corrected recipe (`CARGO_TARGET_DIR=target/pin/target-a34`), on a copy of the shared tree with this ticket's gate disabled in the copy only (`if false && is_migrated_node(rec)`). The new suite: 1 passed, 1 failed:

  ```text
  test migrated_nodes_are_served_exactly_the_attributes_their_node_file_held ... FAILED
  test node_commissioned_by_this_controller_keeps_attributes_rebuilt_from_its_records ... ok
  migrated nodes must be served exactly the attributes their node file held:
  start_listening node 6: served paths missing from its node file ["0/40/0", "0/40/10", "0/40/21", "0/40/7", "0/40/9"], stored paths not served []
  start_listening node 6: served matter_version "1.4.0"
  start_listening node 7: served paths missing from its node file ["0/29/0", "0/29/1", "0/29/2", "0/29/3", "0/40/0", "0/40/1", "0/40/10", "0/40/2", "0/40/21", "0/40/3", "0/40/4", "0/40/5", "0/40/7", "0/40/9", "0/62/1", "0/62/5"], stored paths not served []
  start_listening node 7: served matter_version "1.4.0"
  (get_nodes and get_node: the same four lines each)
  test result: FAILED. 1 passed; 1 failed
  ```

  The first run, before the gate existed, failed with the same lines. That run used an isolated `git archive` of `d7d3ae3` with this ticket's free function but no gate.
- **Verification.** All runs are pinned at `matter-rs@d7d3ae3` (pinned) on the corrected recipe (`CARGO_TARGET_DIR=target/pin/target-a34`, deleted with the copy afterwards), on a copy of the shared tree with the fix and the other Wave 5 agents' edits in progress at copy time:
  - `cargo test -p matter-rs-server`, all passed:
    - `migrated_node_attributes_e2e`: 2;
    - `compat_golden_storage_e2e`: 2, plus 1 ignored (the generator);
    - `legacy_octet_string_migration_e2e`: 2;
    - `e2e_matter_server`: 12;
    - `compat_wire_e2e`: 5;
    - `epoch_wire_parity_e2e`: 3.
  - `cargo test -p rs-matter-ws-controller`, all passed: `config_legacy_and_loaders` 7, and `ws_session_and_controller_handler` 10.
  - `cargo clippy -p rs-matter-ws-controller -p matter-rs-server --all-targets -- -D warnings`: clean.
  - `sha256sum -c SHA256SUMS` in `fixtures/compat/golden-storage/`: OK, in the copy and in the shared tree.
  - `rustfmt --edition 2024 --check`: clean on `handler.rs` (shared, so checked only) and on the new test (shared tree).
  - **Unverified**, on the shared tree with upstream `1d2b70d` and 11 dirty paths:
    - `cargo check -p rs-matter-ws-controller` built after each edit;
    - `migrated_node_attributes_e2e` passed 2 of 2;
    - `repo_guardrails` passed 20 and failed 1: `schedule_1_markdown_relative_links_resolve_across_repository`, on ticket 30 line 171, not this ticket.
- **Deviations**:
  - **Placement.** `build_commissioned_node_data` is a method of the one `impl WebSocketControllerHandler` block (lines 1662-6997 at `794b968`). To put a free function directly before it, the block is split there: `require_node_id` and `commissioning_session_attributes` end the first block, then comes `is_migrated_node`, and the second block opens with `build_commissioned_node_data`.
  - **Signature.** The parameter type is written as `&rs_matter_controller::store::CommissionedNodeRecord`, the type the Chief of Staff named. This keeps the shared `use` block (lines 37-40) untouched; callers still write `is_migrated_node(&rec)`.
  - **Commissioning records.** `is_migrated_node` also returns `false` for a record whose commissioning is still running. Such a record has no receipt yet, so it would otherwise count as migrated, and nodes commissioned here keep today's attributes at every stage.
  - **No quoted result comes from the shared `target/pin/target`.** The first pinned run used it, and served this ticket's pre-fix behavior although the copy held the gate: the build it ran came from another agent's copy.
    - Cargo's artifact hashes for workspace members do not depend on the copy's absolute path. The test binaries had the same hashes in every target directory, for example `migrated_node_attributes_e2e-c86b7c7ad69161ae` and `e2e_matter_server-018465889dfd17db`.
    - `rsync -a` keeps source mtimes, which were older than the other copy's fingerprints (`librs_matter_ws_controller-*.rlib` built at 18:36, with this ticket's `handler.rs` dated 18:28). So Cargo skipped the rebuild.
    - Every result above was re-run on the corrected recipe, with the same outcome as an earlier run in a private target directory inside the copy.
- **Open questions**:
  - **Docs pass.** The proposed ADR-0003 amendment and the ADR-0002 line 14 clause in the triage comment still need that pass.

On 2026-11-10, review remediation by agent A34. The code change is a rename and a move, with no behavior change.

- **Files changed:** only `crates/rs-matter-ws-controller/src/handler.rs`, plus this ticket.
  - **Rename.** `commissioning_session_attributes` is now `attributes_rebuilt_from_records`, in its definition and in its one call in `build_commissioned_node_data`. GLOSSARY.md defines Commissioning Session as the commissioning workflow, so the old name misused the term. The new name's words (attributes, rebuilt, records) are neither GLOSSARY.md terms nor `_Avoid_` synonyms.
  - **Move.** `is_migrated_node` moved to the module's free functions, after `is_group_node_id`, so `impl WebSocketControllerHandler` is one block again. Its name, signature, and doc comment are unchanged. Its callers, `attributes_rebuilt_from_records` and ticket 31's re-interview code, are unchanged.
  - **This ticket.** The acceptance criteria that hold are ticked. "One gate" is amended, with a date, for the exclusion of records still being commissioned and for the rename.
- **Verification** (pinned):
  - Command: `scripts/run-with-pinned-upstream.sh --upstream d7d3ae3 --name a34-fix`.
  - Upstream: `matter-rs@d7d3ae303dba889a0a9ab6aba93170f3f9fb2ff1` (pinned clone, clean).
  - matter-rs-server: the working tree on `794b968`, with 43 changed paths.
  - `cargo test -p matter-rs-server`: `migrated_node_attributes_e2e` 2 passed, `legacy_migration_fidelity_e2e` 6 passed, and `e2e_matter_server` 12 passed.
  - `cargo clippy -p rs-matter-ws-controller -p matter-rs-server --all-targets -- -D warnings`: clean.
  - `rustfmt --edition 2024 --check` on `handler.rs`: clean. It was checked only, because ticket 30 edits other regions of the file.
- **Not rerun:** the other suites of Verification. They passed in the pinned runs of the Phase B comment above.
