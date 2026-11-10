# Persist a Re-Interviewed Node's `interview_version` So It Is Not Re-Interviewed at Every Start

Status: needs-triage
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

Set at triage from the chosen fix. Candidates, at `36c6997`:

- `crates/rs-matter-ws-controller/src/legacy.rs`: `LegacyWriteTask` (lines 2990-2998), `write_tasks_to_disk` (lines 3187-3273), and a new public `LegacyDataWriter` method next to `queue_addition` (lines 3097-3103)
- `crates/rs-matter-ws-controller/src/handler.rs`: the state updates of `cmd_interview_node` (lines 4383-4390) and of `ReinterviewNodeProcessorTask::process_node` (lines 1624-1633), and `seed_from_legacy_server_file` (lines 1898-1943) if option 2 is chosen
- `crates/matter-rs-server/tests/legacy_migration_fidelity_e2e.rs`: a new test, using `crates/matter-rs-server/tests/support/mod.rs` read-only

## Acceptance criteria

- [ ] **Not re-interviewed after a restart.** A new end-to-end test migrates a scratch copy of `fixtures/compat/golden-storage/storage/` with one node stored at `interview_version` 7, as ticket 31's item F test does, through `MatterServer` + `MatterWsClient` + `VirtualFabricNetwork`. It runs the pending re-interview, restarts the Matter Server on the same storage, and asserts that the node is no longer queued (`MatterServer::ws_controller().nodes_requiring_reinterview()`) and that `/ws` serves `interview_version` 6 and the `last_interview` of the re-interview. It never edits the committed set.
- [ ] **Persisted as triaged.** The test reads what the chosen fix writes (for example the scratch node file after `LegacyDataWriter`'s flush) and asserts the recorded version and date.
- [ ] **Rule unchanged.** A node at version 6 with attributes, and a node that this Controller commissioned, are still never queued (`legacy_data_store_restart_does_not_reinterview_locally_commissioned_nodes` passes).
- [ ] **Test first.** The test is written first and fails before the fix (paste the failure into Comments).
- [ ] **No regression.** `legacy_migration_fidelity_e2e`, `compat_golden_storage_e2e`, `e2e_matter_server`, `config_legacy_and_loaders` (including `legacy_migration_interview_version_reinterview_scheduling_and_corrupt_file_preservation`), and `ws_session_and_controller_handler` pass. Nothing under `fixtures/` changes.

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
