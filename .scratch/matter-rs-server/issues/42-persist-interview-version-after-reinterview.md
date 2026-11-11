# Persist a Re-Interviewed Node's `interview_version` So It Is Not Re-Interviewed at Every Start

Status: closed
Type: task
Blocked by: none

Follow [Parallel Work in One Shared Working Tree](../../../docs/agents/parallel-work.md).

## What to build

Found on 2026-11-10 by [ticket 31](31-legacy-migration-fidelity-gaps.md): its triage comment (item F, "Known limitation, unchanged") and its closing comment ("Open questions and follow-ups", which proposes having `LegacyDataWriter` record `interview_version` and `last_interview` after a re-interview) record it. `36c6997` records it in the Consequences of the node fidelity amendment of [ADR-0003](../../../docs/adr/0003-config-storage-legacy-python-migration-and-startup-artifact-ingestion.md) (line 92). Line numbers below are at `36c6997`, with upstream `matter-rs@d7d3ae3`.

- **The rule.** A node of the node file is queued for re-interview when its stored `interview_version` is not 6, or when it is a migrated node without attributes (`LegacyDataInjector::requires_reinterview`, `crates/rs-matter-ws-controller/src/legacy.rs:1837-1839`, applied by `node_requires_reinterview`, `crates/rs-matter-ws-controller/src/handler.rs:1950-1967`; ADR-0003 line 76), as python-matter-server does.
- **The node file is read again at every start.** `WebSocketControllerHandler::new` (`handler.rs:1839`) and `set_legacy_data_writer` (lines 1852-1866, while no version is recorded yet) call `seed_legacy_migration_from_storage_path` (lines 1984-2008), which reads the node file and seeds every node's `interview_version` from it (`seed_from_legacy_server_file`, lines 1900-1943). Only a version recorded earlier in the same process wins (line 1901).
- **A re-interview is remembered only in memory.** `ReinterviewNodeProcessorTask::process_node` (lines 1612-1635) runs `cmd_interview_node` (lines 4363-4397) for each queued node, which records `interview_version` 6 and the new `last_interview` in `HandlerMutableState` (lines 4383-4389); the task's fallback without a handler does the same (lines 1624-1633). `HandlerMutableState` (lines 1585-1595) starts empty in every process (lines 1783-1793).
- **Nothing persists either value.** `LegacyDataWriter` only adds and removes node file entries (`LegacyWriteTask`, `legacy.rs:2990-2998`). It writes an added node as a stub with `interview_version` 6 and `last_interview` equal to `date_commissioned` (`write_tasks_to_disk`, lines 3217-3238) and never updates an existing entry. Upstream's `CommissionedNodeRecord` has no field for either value (`crates/rs-matter-controller/src/store.rs:356-373` at `matter-rs@d7d3ae3`).

User-visible impact:

- **Re-interviewed at every start.** A node stored at a version other than 6 is queued again after every restart, and each re-interview reads every attribute (`read_paths` with a wildcard path, `handler.rs:4378`). python-matter-server wrote versions 1 to 5 before 5.1.0 and 7 in 5.4.0 and 5.4.1 ([research 04](../research/04-python-matter-server-legacy-data-formats.md) section 3.6). This already happened for versions below 6 before ticket 31, which added versions above 6.
- **The stored version comes back.** Until that re-interview finishes, `/ws` serves the stored version again after every restart, and `MatterWsClient` cannot parse it ([ticket 41](41-ws-client-rejects-migrated-interview-versions.md)).
- **The stored `last_interview` comes back.** `build_commissioned_node_data` serves `last_interview` from memory, or else from the record's `last_seen_at` (`handler.rs:3261-3269`). Migration set `last_seen_at` from the node file's `last_interview` (`legacy.rs:2087`), and upstream sets it only when commissioning and after an OTA update (`crates/rs-matter-controller/src/ota.rs:1978` at `matter-rs@d7d3ae3`). So after a restart, a re-interviewed migrated node is served its python-matter-server `last_interview` again.
- **A rollback to python-matter-server** reads a node file that still holds the old version and date. python-matter-server itself writes `interview_version` 6 at interview (research 04 section 3.6, `device_controller.py#L641` at `home-assistant-libs/python-matter-server@8dd49d5`).

Candidate fixes; triage chooses, possibly combined:

1. **Record both values in the node file.** A new `LegacyWriteTask` (for example `Interviewed { node_id, last_interview }`) sets the entry's `interview_version` to 6 and its `last_interview`, debounced and flushed like additions, so a rollback reads what python-matter-server would have written. `LegacyDataWriter` is attached only with `--write-legacy-data` (default on, `crates/matter-rs-server/src/server.rs:901`), so with the flag off this records nothing; triage decides whether that limitation is acceptable.
2. **Record both values in this server's own storage**, read before the node file's value at seeding. This also works with `--write-legacy-data false`, but a rollback to python-matter-server still reads the old values.
3. **Ask upstream** for an interview version and date in `CommissionedNodeRecord`, recorded under Upstream items; this repository never changes upstream.

## File ownership

Exhaustive for agent A42 (Wave 6), set at triage on 2026-11-10 for the fix chosen in Comments (option 1 with a data format gate, plus the seeding fix of Notes). Every line range is at `matter-rs-server@ac9937e`, whose code is unchanged since `36c6997`.

- `crates/rs-matter-ws-controller/src/legacy.rs`:
  - A new `impl LegacyNodeData` block inserted after line 1654, the end of `LegacyNodeData` (lines 1632-1654, unchanged), with one public method that reads the entry's `last_interview` as migration does, through `parse_iso_timestamp` (lines 2615-2678, unchanged).
  - In the `LegacyDataWriter` section (lines 2985-3274):
    - a new private `const fn` inserted after line 2988, the data format gate (stored `interview_version` 5, 6, or 7);
    - `LegacyWriteTask` (lines 2989-2998): a new variant `Interviewed { node_id, last_interview }`;
    - the doc comment of `LegacyDataWriter` (lines 3008-3009);
    - a new public method `LegacyDataWriter::queue_interview` inserted after `queue_removal` (lines 3105-3108);
    - the doc comments of `flush` and `flush_now` (lines 3143 and 3148);
    - `write_tasks_to_disk` (lines 3187-3273): only its task loop (lines 3215-3244), which gains an `Interviewed` arm, and a new guard after the loop that writes nothing when no task changed the node file.
  - Not mine: `json_value_to_tlv_value` (lines 2568-2613) and its calls in `convert_tag_based_json_to_owned_tlv` (lines 2439-2512) and `convert_list_per_element` (lines 2514-2542), owned by A40 ([ticket 40](40-unify-schema-less-json-to-tlv-conversions.md)); the migration certificate re-minting owned by A28 ([ticket 28](28-migration-re-mints-rcac-icac-with-different-key-identifiers.md)). Everything else in the file stays unchanged, including `LegacyDataInjector::requires_reinterview`, `nodes_requiring_reinterview`, `LegacyDataLoader`, and the `#[cfg(test)]` module.
- `crates/rs-matter-ws-controller/src/handler.rs`:
  - The doc comment of `set_legacy_data_writer` (lines 1849-1851).
  - `apply_legacy_migration` (lines 1868-1896): only line 1875, which records a stored version above 65535 as `u16::MAX` instead of 6 (added at approval on 2026-11-10, from ticket 41).
  - `seed_from_legacy_server_file` (lines 1898-1943): it seeds and queues only the nodes that the Controller store holds, and seeds a migrated node's `last_interview` from its node file entry when that date is later than the record's `last_seen_at`. Line 1910 records a stored version above 65535 as `u16::MAX` instead of 6 (added at approval).
  - `stored_node_record_now` (lines 1969-1982), rebuilt on a new private method inserted after it that tells "no record" from "no answer at once". `node_requires_reinterview` (lines 1945-1967) stays unchanged.
  - `cmd_interview_node` (lines 4363-4397): only a new statement inserted after line 4382 (`let now_str = ...`) that queues the interview on the attached `LegacyDataWriter`. The state block (lines 4383-4389) stays as it is, and the `node_updated` emitter (lines 4392-4395) is left to A43 ([ticket 43](43-node-updated-debounce-has-no-production-caller.md)).
  - Added at the review remediation on 2026-11-11: two private module-level items inserted after `is_migrated_node` (lines 138-156, unchanged), `recorded_interview_version` and the enum `StoredNodeLookup`.
  - Not mine: `build_commissioned_node_data` (lines 3174-3297), owned by A41 ([ticket 41](41-ws-client-rejects-migrated-interview-versions.md)), and the Attribute Cache bridge and the `node_updated` and endpoint emitters, owned by A43. `ReinterviewNodeProcessorTask::process_node` (lines 1612-1635) stays unchanged: its fallback runs only after the handler, which holds the writer, is gone.
- `crates/matter-rs-server/tests/legacy_migration_fidelity_e2e.rs`: a new section appended after line 506, the end of the file, with the two tests of the test plan in Comments and a third for the `u16::MAX` scope added at approval. It uses `crates/matter-rs-server/tests/support/mod.rs` read-only and calls `support::local_options_with` by path, so the `use` block (lines 14-29) stays unchanged. In this file A41 edits only ticket 31's item F test (lines 301-394).
- This ticket.
- Unchanged: `crates/matter-rs-server/src/server.rs` (it attaches the writer at line 978 and flushes it at shutdown at line 1497, as before), `rs-matter-ws-client`, every manifest, everything under `fixtures/`, the ADRs, `GLOSSARY.md`, and the guides; their wording goes under Proposed doc text in the closing comment.

## Acceptance criteria

- [x] **Not re-interviewed after a restart.** A new end-to-end test migrates a scratch copy of `fixtures/compat/golden-storage/storage/` with one node stored at `interview_version` 7, as ticket 31's item F test does, through `MatterServer` + `MatterWsClient` + `VirtualFabricNetwork`. It runs the pending re-interview, restarts the Matter Server on the same storage, and asserts that the node is no longer queued (`MatterServer::ws_controller().nodes_requiring_reinterview()`) and that `/ws` serves `interview_version` 6 and the `last_interview` of the re-interview. It never edits the committed set.
- [x] **Persisted as triaged.** The test reads what the chosen fix writes (for example the scratch node file after `LegacyDataWriter`'s flush) and asserts the recorded version and date.
- [x] **Rule unchanged.** A node at version 6 with attributes, and a node that this Controller commissioned, are still never queued (`legacy_data_store_restart_does_not_reinterview_locally_commissioned_nodes` passes).
- [x] **Test first.** The test is written first and fails before the fix (paste the failure into Comments).
- [x] **No regression.** `legacy_migration_fidelity_e2e`, `compat_golden_storage_e2e`, `e2e_matter_server`, `config_legacy_and_loaders` (including `legacy_migration_interview_version_reinterview_scheduling_and_corrupt_file_preservation`), and `ws_session_and_controller_handler` pass. Nothing under `fixtures/` changes.

## Verification

```sh
scripts/run-with-pinned-upstream.sh --upstream d7d3ae3 --name a42 \
    'test -p matter-rs-server --test legacy_migration_fidelity_e2e --test compat_golden_storage_e2e --test e2e_matter_server --no-fail-fast' \
    'test -p rs-matter-ws-controller --test config_legacy_and_loaders --test ws_session_and_controller_handler --no-fail-fast' \
    'clippy -p rs-matter-ws-controller -p matter-rs-server --all-targets -- -D warnings'
(cd fixtures/compat/golden-storage && sha256sum -c SHA256SUMS)
```

Use the upstream commit that the brief names if it is not `d7d3ae3` (parallel-work rule 11).

## Notes

- **Severity.** Low: one wildcard read per affected node at every start, and a stale `interview_version` and `last_interview` on `/ws` until that read finishes.
- **Same seeding, also from ticket 31's closing comment.** A removed node that `--write-legacy-data false` leaves in the node file still enters the queue at every start when its stored version is not 6, and its re-interview fails with `NodeNotExists` at every cycle. A fix that seeds only nodes present in the Controller store would close it too; triage decides whether it belongs here.
- **Related.** [Ticket 41](41-ws-client-rejects-migrated-interview-versions.md) (the client rejects versions other than 6).
- **Docs.** ADR-0003's Consequences (line 92) change with the fix; put proposed doc text in Comments.

## Comments

### On 2026-11-10, triage by agent A42 (Wave 6, Phase A)

Line numbers are at `matter-rs-server@ac9937e` and upstream `matter-rs@438b937` unless marked. Upstream was a clean `main` at `438b937` throughout: `git -C /home/gp/Projects/matter-rs --no-optional-locks status --short --branch` printed `## main`, and `rev-parse --short HEAD` printed `438b937`. `PMS` is `home-assistant-libs/python-matter-server@8dd49d5` (tag 8.1.2), as in [research 04](../research/04-python-matter-server-legacy-data-formats.md); every PMS line below was read again for this triage. Phase A ran no test.

**Decision: option 1 with a data format gate, plus the seeding fix of Notes; option 3 as an upstream item; option 2 rejected.**
1. `LegacyDataWriter` gains a task `Interviewed { node_id, last_interview }`, which `cmd_interview_node` queues after each successful interview (a queued re-interview and the `interview_node` command alike), debounced and flushed like additions. When the node file entry is stored at `interview_version` 5, 6, or 7, the task sets the version to 6 and the entry's `last_interview` to the interview's date, the date that `/ws` serves; no other field changes. At any other stored version it leaves the entry unchanged, and it does nothing when the node file holds no entry for the node. A batch that changes no entry writes nothing, so it neither creates the node file nor rotates `.json.backup`.
2. At each start, `seed_from_legacy_server_file` seeds and queues only the nodes that the Controller store holds, and serves a migrated node (`is_migrated_node`) the node file's `last_interview` when it is later than the record's `last_seen_at`, which migration set from that same field (`legacy.rs:2087`). So after a restart a recorded node is served version 6 and the date of its re-interview, and is not queued again.
3. Accepted limitation: with `--write-legacy-data false` no writer is attached, so nothing is recorded. Such a node is re-interviewed at every start, as today, and served its stored version and date until then.

**Re-verification.** Every finding under What to build holds at `ac9937e` (`git diff --stat 36c6997 ac9937e -- crates/` is empty) and at upstream `438b937`, with these updates:
- `store.rs` is unchanged since `d7d3ae3`: `CommissionedNodeRecord` is still lines 356-373, read through `RawCommissionedNodeRecord` with `deny_unknown_fields` (lines 375-394).
- The OTA write of `last_seen_at` moved from `ota.rs:1978` to `ota.rs:2117`. Commissioning also sets it (`commissioning.rs:927` and `:1551`). No upstream code reads it; here only `build_commissioned_node_data` does (`handler.rs:3269`).
- `CommissionedNode::read_paths` (`clusters.rs:286-325`) is the same at `d7d3ae3` and `438b937`: it expands a wildcard only against the stored attributes (line 311). So a re-interview reads nothing from the device yet, and it succeeds for any node that the Controller store holds, reachable or not, because `read_basic_vendor_id` answers from the record (`actor.rs:631-685`).

**Evidence.**
- What PMS persists at interview (`_interview_node`, `device_controller.py#L587-L662`): a new entry (L635-L644) that keeps `date_commissioned`, sets `last_interview=datetime.utcnow()` (L640) and `interview_version=DATA_MODEL_SCHEMA_VERSION` (L641), stores the attributes of a fresh wildcard read (L643), keeps `attribute_subscriptions` (L647), recomputes `is_bridge` from `1/29/0` (L650), and saves at once: `_write_node_state(node_id, True)` (L654) calls `storage.set(..., force=True)`, which saves immediately (`matter_server/server/storage.py#L65-L82`).
- What the version means to PMS: `DATA_MODEL_SCHEMA_VERSION = 6` carries the comment "only bump if the format of the data in MatterNodeData changed and a full re-interview is mandatory" (`matter_server/server/const.py#L9-L12`). The history of the stored versions, from the PMS commits that changed `SCHEMA_VERSION` (read with `gh api`):
  - 4 to 5 changed the data format to raw TLV values (`01c6b2f`, "Support custom Clusters and Attributes (#430)", 5.0.0);
  - 5 to 6 (`17020c0`, #473, 5.1.0: `commission_with_code` with `network_only`) and 6 to 7 (`177dfc9`, #520, 5.4.0: new commissionable node models) changed only the API;
  - 5.5.0 introduced the constant and replaced the rule `< SCHEMA_VERSION` with `!= DATA_MODEL_SCHEMA_VERSION` (`459b203`, #538).

  So entries stored at 5 or 7 hold the data format of version 6, and entries at 1 to 4 do not: they hold cluster-object values with name-based struct keys, or older shapes (research 04 section 3.7).
- What a rollback does with a recorded entry: PMS 8.1.2 finds version 6 and attributes, skips the interview (`device_controller.py#L1428-L1434`), and subscribes; the priming report then updates every attribute that the device reports (L1376). Compared with today, where PMS re-interviews such a node at its first start, it keeps the attributes that the device no longer reports and the stored `is_bridge`. For an entry at 1 to 4 it would also serve the old values as current, against its own contract; hence the gate.
- Why not write the attributes too: the re-interview reads nothing new, and what `/ws` serves differs from what PMS stores (research 04 F12 float digits and F14, error markers served as `null`, and name-based structs of unmodeled clusters served as `{}`, research 04 section 5.2, row "Name-based pre-5.0 values").
- The write: `LegacyDataWriter` rewrites the whole node file through `LegacyServerFile`, as it already does for additions and removals, and `serde_json` is built with `arbitrary_precision` (root `Cargo.toml` line 22), so every stored number keeps its digits. Only one thing is new: a store without additions or removals now meets that round trip after its first recorded interview.
- Parity: matterjs-server's writer records only additions and removals ([research 02](../research/02-ble-proxy-legacy-migration-and-custom-clusters.md) section 2.5), so recording interviews follows the write of PMS, the server that a rollback returns to.

**Rejected alternatives.**
- Option 1 for every stored version (the prior): it breaks PMS's contract for entries at 1 to 4, as above. Entries at 0 (PMS's fallback for an unreadable entry), at 1 to 4, or above 7 (a future data model version) stay as stored, so such a node is still re-interviewed at every start, which today costs one wildcard read of the Controller store.
- Option 2 (this server's own storage): it changes a persisted format of this server, either `config.json`, whose `ServerConfigRecord` is `deny_unknown_fields`, so an older matter-rs-server could not read a store that holds the new field, or a new file. The committed compat fixtures would not change (`fixtures/compat/golden-storage/storage/server-1-fff1/config.json` holds no re-interviewed node), but a new persisted format needs its own compat fixture and guardrail coverage, and a rollback would still read the old version and date. Its only gain over the chosen fix is `--write-legacy-data false`, which the upstream item covers.
- Writing the date into the record's `last_seen_at` with `get_node` then `upsert_node`, as `cmd_register_icd` and `cmd_unregister_icd` do (`handler.rs:6039` and `:6147`): `ControllerStore` has no conditional update (`store.rs:1037-1052`), so a `remove_node` that runs between the two calls (`decommission_node` purges the record at `admin.rs:1318`) would bring the removed node back.
- Seeding the node file's `last_interview` for every node: a node commissioned here gets two `Add` tasks with different dates (`handler.rs:3974` and `server.rs:930`), so its served `last_interview` would move by milliseconds at a restart, and an older node file date would replace a later OTA `last_seen_at`. Hence migrated nodes only, and only a later date.

**Seeding fix.** Small: one more synchronous Controller store lookup per node file entry at start, the same lookup that `node_requires_reinterview` already makes. Safe: a node that the store does not hold can only fail its re-interview with `NodeNotExists` at every cycle, and nothing else reads its seeded version. A store that cannot answer at once (no upstream store) keeps today's behavior: its nodes are seeded and judged by their version alone.

**Ownership.** As rewritten under File ownership above.

**Test plan.** Two tests appended at the end of `legacy_migration_fidelity_e2e.rs`, through `MatterServer` + `MatterWsClient` + `VirtualFabricNetwork` on scratch copies of `fixtures/compat/golden-storage/storage/`; each fails before the change. They read nodes from the raw result of `send_command(ApiCommand::GetNode, ..)`, which `MatterNodeData` does not validate, so they hold before and after ticket 41.
1. `legacy_data_store_restart_does_not_reinterview_a_reinterviewed_node`: node 8 is golden node 6 stored at `interview_version` 4, and node 9 is node 6 at 7, with a `with_legacy_debounce_delay` of 40 ms. It asserts that:
   - the first start queues `[8, 9]` (precondition), and after `run_pending_reinterviews`, `get_node` serves both at 6 with this run's dates `D8` and `D9`;
   - the debounced write lands before `stop()`;
   - after `stop()`, node 9's node file entry is its edited entry with `interview_version` 6 and `last_interview` `D9`, node 8's entry is unchanged (the gate), and `.json.backup` holds the bytes that the test wrote, so the file was written once (node 8's batch changed nothing and wrote nothing);
   - at a restart on the same storage, the queue is `[8]`, `get_node` serves node 9 at 6 with `D9` and node 8 at 4 with `2024-06-15T15:31:00.000000`, and the fixture set stays byte-identical.

   Before the change, node 9 stays at 7 in the node file, and the restart queues `[8, 9]`.
2. `legacy_data_store_restart_does_not_reinterview_nodes_removed_from_the_controller_store`: with `--write-legacy-data false`, node 9 (node 6 at 7) is queued at the first start, then removed with `remove_node`, and the node file keeps it (precondition). At a restart the queue is empty and the re-interview processor holds no entry. Before the change, the queue is `[9]`.

Then the suites of Acceptance criteria and Verification (with `--upstream 438b937`, parallel-work rule 11) as targeted `cargo test -p <pkg> --test <suite>` runs, plus `clippy` for both packages. The three shared files are formatted by hand and checked with `rustfmt --edition 2024 --check`.

**Docs.** The closing comment will hold Proposed doc text for ADR-0003: Architectural Guardrail 4 (the writer also records interviews), and in the node fidelity amendment its re-interview Decision bullet, its Enforcement list (the two tests), and its Consequences (line 92, replaced by the gate and the `--write-legacy-data false` limitation). It will also propose wording for the `GLOSSARY.md` definition of Legacy Data Store ("kept synchronized on node additions and removals") and for user story 6 and line 212 of `.scratch/matter-rs-server/spec.md`.

**Upstream item** (option 3, for the Chief of Staff to record on the wiki; upstream stays read-only here):

> `rs-matter-controller` at `matter-rs@438b937`: `CommissionedNodeRecord` (`crates/rs-matter-controller/src/store.rs:356-373`, read through `RawCommissionedNodeRecord` with `deny_unknown_fields`) has no field for when a node was last read in full or under which data model version, and `ControllerStore` (`store.rs:1037-1052`) has no conditional update, so a downstream `get_node` then `upsert_node` can bring back a node that `MatterController::decommission_node` (`admin.rs:1272-1322`) removed in between. matter-rs-server therefore records a re-interview only in the Legacy Data Store node file, which `--write-legacy-data false` turns off. Ask for an optional last-interview record on `CommissionedNodeRecord` (time and data model version), written by the Controller when a full wildcard read completes, or for an update of a stored record that fails once the node is gone. Related: `CommissionedNode::read_paths` (`clusters.rs:286-325`) expands a wildcard only against the stored attributes (line 311), so a re-interview reads nothing from the device yet (the upstream items of tickets 30 and 34).

**Questions for the Chief of Staff.**
1. The gate departs from the prior, which recorded every version. Approve recording only entries stored at 5, 6, or 7?
2. Approve serving a migrated node the node file's `last_interview` after a restart when it is later than `last_seen_at`, instead of writing `last_seen_at`?
3. A43: my one statement in `cmd_interview_node` goes after line 4382, above the state block. Can A43 keep its edits there to the `node_updated` emitter (lines 4392-4395)?
4. An interview of a node that this Controller commissioned also updates its node file `last_interview`, as PMS does, but `/ws` keeps serving it `last_seen_at` after a restart, as today. Keep that out of scope?

On 2026-11-10, the Chief of Staff approved A42's triage (option 1 gated to entries stored at 5, 6, or 7, the seeding fix, option 2 rejected, and option 3 as an upstream item) with these answers and one added scope item. The 5 to 7 gate is approved, and the Proposed doc text must say that a node stored at 1 to 4 stays queued for re-interview at every start, because rewriting its node file entry would hide the older format from python-matter-server on a rollback. Serving the node file's later `last_interview` after a restart, seeded like `interview_version`, is approved instead of writing `last_seen_at`. [Ticket 43](43-node-updated-debounce-has-no-production-caller.md) keeps to lines 4392-4395 of `cmd_interview_node`. Dates of nodes that this Controller commissioned stay as served at `ac9937e`. Added from [ticket 41](41-ws-client-rejects-migrated-interview-versions.md): `apply_legacy_migration` (`handler.rs` line 1875 at `ac9937e`) and `seed_from_legacy_server_file` (line 1910) record a stored version above 65535 as 6; record it as `u16::MAX` instead, so that the node is re-interviewed and, under ticket 41's rule, served as 0.

### On 2026-11-10, closing comment by agent A42 (Wave 6, Phase B)

Done as triaged and approved, with the Chief of Staff's answers and the added `u16::MAX` scope. Line numbers in the test output below are of the live tree when each run started; those at `ac9937e` are under File ownership.

**Files changed** (only the regions under File ownership):
- `crates/rs-matter-ws-controller/src/legacy.rs`:
  - New `LegacyNodeData::last_interview_time()`, which reads `last_interview` through `parse_iso_timestamp` (unchanged).
  - New private `holds_raw_tlv_attribute_values(interview_version)`, true for 5 to 7.
  - New `LegacyWriteTask::Interviewed { node_id, last_interview }` and `LegacyDataWriter::queue_interview(node_id, last_interview)`, debounced and flushed like additions.
  - `write_tasks_to_disk`: the new `Interviewed` arm sets `interview_version` 6 and `last_interview` on an existing entry stored at 5 to 7, and changes nothing else. A batch without an addition or a removal, whose interviews changed no entry, writes nothing, so it neither creates the node file nor rotates `.json.backup`. The `Add` and `Remove` arms are unchanged.
  - The doc comments of `LegacyDataWriter`, `flush`, and `flush_now`.
- `crates/rs-matter-ws-controller/src/handler.rs`:
  - `cmd_interview_node`: one statement after `let now_str = ...` queues the interview on the attached `LegacyDataWriter`, with the date that the state block records and `/ws` serves. The state block and the `node_updated` emitter are unchanged.
  - `seed_from_legacy_server_file`: it seeds and queues only nodes that the Controller store holds; a store that cannot answer at once keeps the old behavior. It seeds a migrated node's node file `last_interview` into `last_interview_dates` when that date is later than the record's `last_seen_at` (a date recorded earlier in the process wins, as for versions), and records a stored version above 65535 as `u16::MAX`.
  - `apply_legacy_migration`: records a stored version above 65535 as `u16::MAX` (added scope).
  - `stored_node_record_now` now reads through the new private `stored_node_lookup_now`, which returns `Ready(None)` for no record and `Pending` when the store cannot answer at once or fails.
  - The doc comments of `set_legacy_data_writer` and `seed_from_legacy_server_file`.
- `crates/matter-rs-server/tests/legacy_migration_fidelity_e2e.rs`: a section appended at the end with three tests and three local helpers (`golden_node_6_at`, `read_node_file`, `served_interview`). The `use` block and the earlier tests are unchanged.
- This ticket: File ownership (the added `u16::MAX` lines and the third test), this comment, and the Status line.
- Nothing else: `server.rs`, `rs-matter-ws-client`, the manifests, `fixtures/`, the ADRs, `GLOSSARY.md`, and the guides are unchanged.

**Tests.** Every run below used the live tree (`ac9937e` plus the wave's uncommitted edits) against upstream `/home/gp/Projects/matter-rs`, which printed `## main` (clean) and HEAD `3e41606` before each run; `3e41606` differs from `438b937` only in docs, which the Chief of Staff counts for this wave. `MATTER_RS_UPSTREAM_COMMIT` was unset. The pinned gate was not run; the Chief of Staff runs it.

Test first, at 23:39:47 with only the new tests added: `cargo test -p matter-rs-server --test legacy_migration_fidelity_e2e` gave 6 passed and 3 failed (attribute maps elided; they are equal on both sides):

```text
test legacy_data_store_records_interview_versions_above_65535_as_u16_max ... FAILED
test legacy_data_store_restart_does_not_reinterview_nodes_removed_from_the_controller_store ... FAILED
test legacy_data_store_restart_does_not_reinterview_a_reinterviewed_node ... FAILED

panicked at crates/matter-rs-server/tests/legacy_migration_fidelity_e2e.rs:745:5:
assertion `left == right` failed: seeding records node 9's stored 65536 as u16::MAX and queues it for re-interview
  left: (6, [9])
 right: (65535, [9])

panicked at crates/matter-rs-server/tests/legacy_migration_fidelity_e2e.rs:702:5:
a node that the Controller store does not hold must not be queued: [9]

panicked at crates/matter-rs-server/tests/legacy_migration_fidelity_e2e.rs:602:5:
assertion `left == right` failed: LegacyDataWriter records node 9's re-interview in its node file entry: version 6 and the date that `/ws` served, and nothing else
  left: Object {.., "interview_version": Number(7), "is_bridge": Bool(false), "last_interview": String("2024-06-15T15:31:00.000000"), "node_id": Number(9)}
 right: Object {.., "interview_version": Number(6), "is_bridge": Bool(false), "last_interview": String("2026-11-10T22:39:53.684000"), "node_id": Number(9)}
```

After the fix (each passed at 23:44 to 23:46, and again at 23:50 after A41's `handler.rs` edits landed):
- `cargo test -p matter-rs-server --test legacy_migration_fidelity_e2e --test compat_golden_storage_e2e --test e2e_matter_server --test migrated_node_attributes_e2e --test legacy_octet_string_migration_e2e --no-fail-fast`: 9 passed; 2 passed and 1 ignored (the fixture generator); 12 passed; 2 passed; and 2 passed.
- `cargo test -p rs-matter-ws-controller --lib --test config_legacy_and_loaders --test ws_session_and_controller_handler --no-fail-fast`: 2 passed; 7 passed, including `legacy_migration_interview_version_reinterview_scheduling_and_corrupt_file_preservation`; and 10 passed.
- At 23:54:12, with A40's ticket 40 edits of `legacy.rs` also in the tree: `legacy_migration_fidelity_e2e` 9 passed and `config_legacy_and_loaders` 7 passed.
- `cargo clippy -p rs-matter-ws-controller -p matter-rs-server --all-targets -- -D warnings`: clean at 23:49:50. The first try, at 23:46:15, stopped on ``method `node_left_out` is never used`` at `handler.rs:3396`, in A41's ticket 41 work in progress; it passed after a one-minute wait (parallel-work rule 3).
- `cargo test -p rs-matter-ws-client --test repo_guardrails`: 31 passed and 1 failed at 23:50:51. The failure is `schedule_1_markdown_relative_links_resolve_across_repository`, on a link to `file` at line 22 of ticket 46, which W46 owns; this ticket passes the link, typography, and identifier checks.
- `rustfmt --edition 2024 --check` on the three changed source files: clean. They are shared files, so they were formatted by hand.
- `sha256sum -c SHA256SUMS` in `fixtures/compat/golden-storage/`: OK. `git status fixtures/` shows only A32's new `python-matter-server-8.1.2/`.

**Deviations from the triage.**
1. The added scope (`u16::MAX`) came with a third test, `legacy_data_store_records_interview_versions_above_65535_as_u16_max`, which checks the seeding through node 9 stored at 65536 and `apply_legacy_migration` through a report that holds node 5 at 65537.
2. `stored_node_lookup_now` also treats a store error as no answer, not as no record, so a failing lookup keeps the old behavior instead of dropping the node from the queue.
3. The first test also asserts `processed == 2` as a precondition. Its `.json.backup` check pins the no-op batch guard whenever node 8's batch is flushed apart from node 9's, which the 2-second inter-node delay against the 40 ms debounce makes the normal case; when both land in one batch the check still holds, because the file is written once.

**Open questions and follow-ups.**
- The upstream item (option 3) is in the triage comment, for the wiki.
- `ReinterviewNodeProcessorTask::process_node` still records nothing in its fallback, which runs only after the handler, and with it the writer, is gone.
- Approved out of scope (question 4): an interview of a node that this Controller commissioned updates its node file `last_interview`, but `/ws` serves it `last_seen_at` after a restart, as at `ac9937e`.
- Existing writer behavior that more stores now reach: the round trip writes an entry that lacks `interview_version` back with the default 6 (python-matter-server always writes the field), as additions and removals already did.

#### Proposed doc text

For the docs pass after Wave 6. Paths are code spans so that this ticket holds no link that resolves only from `docs/adr/`; when applying, link ticket 42 relative to `docs/adr/` as the earlier amendments do.

1. ADR-0003, Architectural Guardrail 4, first bullet (line 27): append "It also records each completed interview of a node (`interview_node` and queued re-interviews) through `LegacyDataWriter::queue_interview`, debounced and flushed the same way, as the 2026-11-10 node fidelity amendment at the end of this ADR defines."
2. ADR-0003, the node fidelity amendment:
   - Opening paragraph: after its first sentence, insert "Later on 2026-11-10, ticket 42 (`.scratch/matter-rs-server/issues/42-persist-interview-version-after-reinterview.md`) recorded each completed interview in the node file, so that a re-interviewed node is not re-interviewed at every start."
   - Decision, the re-interview bullet (line 76): append "Only a node that the Controller store holds is queued. `LegacyDataWriter` records each completed interview in the node file, as python-matter-server does at interview: an entry stored at `interview_version` 5, 6, or 7 gets version 6 and the interview's `last_interview`, and every start seeds both from the node file, serving a migrated node that `last_interview` when it is later than its record's `last_seen_at`. A node stored at 1 to 4 keeps its node file entry and stays queued for re-interview at every start, because rewriting its version would hide its older data format from python-matter-server on a rollback; so does a node stored at 0 or above 7. A stored version above 65535 is recorded as `u16::MAX`, never as 6."
   - Rationale: append the bullet "python-matter-server writes `interview_version=DATA_MODEL_SCHEMA_VERSION` and `last_interview=datetime.utcnow()` at interview and saves at once (`device_controller.py#L635-L654`), so a rollback reads what it would have written. The gate keeps its contract for that version, 'only bump if the format of the data in MatterNodeData changed and a full re-interview is mandatory' (`matter_server/server/const.py#L9-L12`): entries at 5 and 7 hold the raw TLV values of version 6, because the bumps to 6 and 7 (`17020c0` and `177dfc9`) changed only the API, while entries at 1 to 4 hold older formats. The record lives in the node file because upstream `CommissionedNodeRecord` has no field for it, a record of this server's own would be a new persisted format, and writing `last_seen_at` with `get_node` then `upsert_node` could bring back a node that a concurrent `remove_node` removed, since `ControllerStore` has no conditional update. A node that the Controller store does not hold, such as one that `--write-legacy-data false` kept in the node file after `remove_node`, could only fail its re-interview with `NodeNotExists`."
   - Enforcement: append three items to the list:
     - "a node stored at 7 that `LegacyDataWriter` records after its re-interview at version 6 with the served `last_interview`, changing nothing else, and that the next start neither queues nor serves differently, while a node stored at 4 keeps its node file entry and is queued again, and the batch of its interview writes nothing;"
     - "no re-interview at a restart for a node that `remove_node` removed while `--write-legacy-data false` kept its node file entry;"
     - "a stored version above 65535 recorded as `u16::MAX` at start and by `apply_legacy_migration`."
   - Consequences: replace the bullet "Neither the Controller store nor `LegacyDataWriter` records `interview_version` after a re-interview, ..." (line 92) with these bullets:
     - "A node stored at 1 to 4, at 0, or above 7 is re-interviewed at every start, as nodes below version 6 were before ticket 42, and python-matter-server re-interviews it after a rollback. With `--write-legacy-data false` no interview is recorded, so every node whose stored version is not 6 is re-interviewed at every start."
     - "After a rollback, python-matter-server finds a recorded node at version 6 and subscribes to it without an interview; the priming report updates every attribute that the device reports, but attributes that the device no longer reports and the stored `is_bridge` stay."
     - "A store without additions or removals is rewritten by `LegacyDataWriter` after its first recorded interview, through the same round trip as additions: key order, whitespace, and fields that an entry lacks change, and every stored number keeps its digits."
     - "`CommissionedNodeRecord` has no field for an interview (the upstream item of ticket 42), so this server keeps none outside the node file."
3. `GLOSSARY.md`, Legacy Data Store: replace "optionally kept synchronized on node additions and removals" with "optionally kept synchronized on node additions, removals, and interviews".
4. `.scratch/matter-rs-server/spec.md`:
   - User story 6 (line 38): replace "whenever nodes are added or decommissioned" with "whenever nodes are added, decommissioned, or interviewed (an interview only for an entry stored at version 5, 6, or 7)".
   - Implementation decision 5 (line 212): replace "subscribes to node additions and decommissions" with "subscribes to node additions and decommissions, records each completed interview,".

### On 2026-11-11, review remediation by agent A42 (Wave 6)

Both Standards findings are fixed in `crates/rs-matter-ws-controller/src/handler.rs`. Behavior is unchanged, and the Status stays closed.

1. **One rule, one helper.** The new private module-level function `recorded_interview_version(stored: u32) -> u16` holds the rule (`u16::try_from(stored).unwrap_or(u16::MAX)`), and `apply_legacy_migration` and `seed_from_legacy_server_file` call it instead of repeating it. The inline comment in `apply_legacy_migration` became the helper's doc comment.
2. **Named states instead of `Poll` meaning "unknown".** The line was mine: Phase B's `stored_node_lookup_now`, the check of the seeding for nodes that the Controller store holds. The new private enum `StoredNodeLookup` names the three answers: `Found(Box<CommissionedNodeRecord>)`, `Missing`, and `Unknown` (the store did not answer at once, or failed).
   - `stored_node_lookup_now` returns it. It still polls the store's `get_node` future once without awaiting, and its only `Poll` patterns now map that future's result to the named states. An async check would need an async `WebSocketControllerHandler::new`, which seeds synchronously.
   - `seed_from_legacy_server_file` skips `Missing`, keeps an `Unknown` node without a record (the old behavior), and uses the record of `Found`. `stored_node_record_now` returns the record of `Found` and `None` otherwise.
   - The record is boxed so that `clippy::large_enum_variant` stays quiet.

Both new items sit right after `is_migrated_node`, which no other Wave 6 ticket edits; File ownership now lists them.

**Tests**, from 01:25:38 to 01:26:32 on the live tree:
- `cargo test -p matter-rs-server --test legacy_migration_fidelity_e2e --test compat_golden_storage_e2e --test e2e_matter_server --test migrated_node_attributes_e2e --test legacy_octet_string_migration_e2e --no-fail-fast`: 9 passed; 2 passed and 1 ignored; 12 passed; 2 passed; and 2 passed.
- `cargo test -p rs-matter-ws-controller --lib --test config_legacy_and_loaders --test ws_session_and_controller_handler --no-fail-fast`: 2, 7, and 10 passed.
- `cargo clippy -p rs-matter-ws-controller -p matter-rs-server --all-targets -- -D warnings`: clean.
- `rustfmt --edition 2024 --check` on `handler.rs`: clean; my lines were formatted by hand.

**Upstream state: unverified under parallel-work rule 10.** Before and after every run, upstream printed `## main` with uncommitted changes only under `.scratch/` (`matter-js-parity` issues and map, and a new `server-reported-defects/`), and HEAD `e65bd8d`. Unlike `3e41606`, `e65bd8d` changes upstream code since `438b937`: `git diff --stat 438b937 e65bd8d -- crates/` lists `actor.rs`, `attestation.rs`, `commissioning.rs`, `dcl.rs`, `subscription.rs`, and `virtual_net.rs` under `crates/rs-matter-controller/src/`, plus four test files, and no manifest. Upstream `main` will not return to `438b937`, and the brief keeps agents off `scripts/run-with-pinned-upstream.sh`, so these results stay unverified against the pin until the Chief of Staff's pinned gate runs.
