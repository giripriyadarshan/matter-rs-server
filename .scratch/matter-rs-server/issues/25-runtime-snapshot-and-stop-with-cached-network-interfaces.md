# Serve a Current Controller Snapshot from `MatterServer::diagnostic_snapshot()` and `stop()` While a `NetworkInterfaces` Attribute Is Cached

Status: closed
Type: task
Blocked by: none

Follow [Parallel Work in One Shared Working Tree](../../../docs/agents/parallel-work.md).

## What to build

Found on 2026-11-10 while closing [ticket 20](20-migrated-general-diagnostics-attribute-blocks-server-start.md). Line numbers below are at `c3fe3b8` (upstream `matter-rs@d7d3ae3`). The behavior was observed at `c3fe3b8` plus ticket 20's change (not yet committed), with a throwaway probe test in an isolated copy under `target/`.

Ticket 20 lets the Matter Server start while a General Diagnostics `NetworkInterfaces` record (`0/51/0`) is cached: its helper `startup_controller_snapshot` (in `crates/matter-rs-server/src/server.rs`, after `cleanup_after_start_failure`) falls back to an empty `FabricTopologySnapshot` when only the Fabric Topology fails. The two runtime callers still call upstream directly, and upstream's `MatterController::diagnostic_snapshot()` fails on every call while the record is cached: `controller.rs:550` calls `topology_snapshot()`, which runs `load_node_diagnostics` for every node (`topology.rs:1702`), and that parses the TLV as JSON (`topology.rs:749`).

- **`MatterServer::diagnostic_snapshot()`** (`server.rs:1452-1466`) discards the error (`Err(_)` at line 1461) and returns `last_controller_snapshot` (the field at line 1101, set at line 1047 from startup step 5 and refreshed only by successful calls). Nothing is logged. `log_diagnostic_dump()` (line 1491) logs that snapshot; it is the SIGUSR2 dump that `spawn_sigusr2_handler` (line 1524) runs and the daemon wires up at `lib.rs:78`.
- **`MatterServer::stop()`** (`server.rs:1349-1449`) tries to capture a final snapshot at lines 1355-1361 (`if let Ok(..)`), silently keeps the old one when that fails, and continues: the Exchange Actor shutdown (line 1427) and the `LegacyDataWriter`, `ConfigStorage`, `ControllerStore`, and `RotatingFileLogger` flushes (lines 1429-1446) still run, and it returns `Ok(())`.

Observed on 2026-11-10:

- **Stale data, no error:** on a migrated install whose node 5 holds `0/51/0`, after commissioning a virtual device (node 16), `MatterServer::diagnostic_snapshot()` returned `controller.nodes` `[5, 6]` and `controller.store.commissioned_node_ids` `[5, 6]`, while `MatterController::diagnostic_snapshot()` returned `Err(Storage(Codec("expected value at line 1 column 1")))`. The whole `controller` part equaled the snapshot taken right after start: 2 active CASE sessions and 4 processed commands, where a control run without `0/51/0` reported 3 and 16 at the same point, and frozen attribute cache counters. `MatterServerSnapshot::validate()` passed. A real SIGUSR2 (`kill -USR2`) wrote the same `[5, 6]` dump to the `--log-file`. The control run reported `[5, 6, 16]` everywhere.
- **Frozen at the last good call:** on a fresh install, `diagnostic_snapshot()` listed `[1]` after commissioning node 1. After a `0/51/0` report for node 1 (`AttributeCache::apply_attribute_report`) and commissioning node 2, it still listed `[1]`, and its `controller` part equaled the earlier one.
- **No data loss on shutdown:** `stop()` returned `Ok(())` in 14 ms (17 ms in the control run). With a 600 s Legacy Data Store debounce, the pending addition of node 16 was flushed: `4558762474457838398.json` listed nodes 5, 6, and 16, its `.backup` existed, `config.json` held `next_node_id` 17, and reopening `controller.redb` in a new process listed nodes 5, 6, and 16. After `stop()`, `diagnostic_snapshot()` still returned the post-start `controller` part instead of a final one.

User-visible impact:

- Operators reading SIGUSR2 dumps see a `controller` section frozen at startup (migrated installs, and every restart after a device reported `0/51/0`) or at the last call before the first report (fresh installs). Commissioned Nodes added since then are missing, and CASE sessions, command and cache counters, and per-node states are stale. Nothing marks the section as stale or logs the failure. General Diagnostics is mandatory on every node's root endpoint, so this affects every installation with a real device.
- Embedders and tests that call `MatterServer::diagnostic_snapshot()` get the same stale data, and `validate()` passes.
- `stop()` loses no data, but it does not capture the final controller snapshot that step 6 of its doc comment (line 1347) promises.
- Every call still runs upstream's snapshot up to the topology (including a 50 ms border router browse without a `VirtualFabricNetwork`) and discards the result.

Reproduce through `MatterServer` + `MatterWsClient` + `VirtualFabricNetwork`, set up as ticket 20's `e2e_legacy_migration_with_network_interfaces_attribute_starts_and_restarts` does:

1. Copy `fixtures/compat/golden-storage/storage/` into a scratch directory with `seal-master.key.bin` as `seal-master.key`, and add a `NetworkInterfaces` value to node 5's `attributes` in `4558762474457838398.json` (octet strings as `"hex:<hex>"`).
2. Start `MatterServerBuilder` with `--storage-path <scratch> --port 0 --listen-address 127.0.0.1 --log-file <scratch>/logs/server.log`, a `VirtualFabricNetwork` holding one `VirtualCommissionableDevice`, and `with_legacy_debounce_delay(Duration::from_secs(600))`.
3. Take `server.diagnostic_snapshot()`, commission the device with `commission_with_code` (node 16), and take it again: both list nodes `[5, 6]`, and their `controller` parts are equal. `server.controller().diagnostic_snapshot()` returns the error above.
4. Call `spawn_sigusr2_handler()` and send SIGUSR2 to the process: the dump line in the log file lists nodes `[5, 6]`.
5. `server.stop()` returns `Ok(())`, the node file then lists nodes 5, 6, and 16, and `diagnostic_snapshot()` still returns the post-start `controller` part.

Without the `0/51/0` value, steps 3 to 5 list `[5, 6, 16]`. For the fresh install case, start on an empty storage path, commission one device, apply a `0/51/0` report as ticket 20's `e2e_live_network_interfaces_report_does_not_block_restart` does, and commission a second device.

Fix it:

- Obtain the controller snapshot in `MatterServer::diagnostic_snapshot()` and in `stop()` through ticket 20's helper, so that a Fabric Topology failure yields a current snapshot with an empty `FabricTopologySnapshot` instead of the frozen one.
- Keep one copy of the assembly code: rename the helper now that it is no longer startup-only (for example `controller_snapshot_tolerating_topology`), update its call in startup step 5, and word its warning for all three callers.
- Keep serving `last_controller_snapshot` for any other failure, for example after `stop()` has shut the Exchange Actor down.
- Change no persisted format, keep `MatterServerSnapshot` validation as it is, and add no `ServerError` variant.

## File ownership

- `crates/matter-rs-server/src/server.rs`: only the snapshot refresh in `MatterServer::stop()` (lines 1355-1361 at `c3fe3b8`), `MatterServer::diagnostic_snapshot()` (lines 1452-1466), ticket 20's helper `startup_controller_snapshot` (name, doc comment, and warning text), and its call in startup step 5
- `crates/matter-rs-server/tests/e2e_matter_server.rs`: new tests only (they may reuse the helpers of section 7)

## Acceptance criteria

- [x] A new test migrates a scratch copy of the golden storage with `0/51/0` on node 5 (reusing the helpers of section 7), commissions a virtual device, and asserts that:
  - `MatterServer::diagnostic_snapshot()` lists nodes 5, 6, and the new node, and the snapshot validates;
  - `log_diagnostic_dump()` returns the same node list;
  - after `stop()`, `diagnostic_snapshot()` still lists the new node, and so does the Legacy Data Store node file (the flush works today; this guards it).
- [x] A new test commissions a node on a fresh install, applies a `0/51/0` report through `AttributeCache::apply_attribute_report`, commissions a second node, and asserts that `diagnostic_snapshot()` lists both nodes.
- [x] Both tests are written first and fail before the fix (paste the failures into Comments). Only the Legacy Data Store assertion may pass before the fix.
- [x] `MatterServer::diagnostic_snapshot()`, `stop()`, and startup step 5 all use the one helper, and no second copy of the snapshot assembly exists.
- [x] `compat_golden_storage_e2e`, `e2e_matter_server`, and `cli_dashboard_and_logging` pass, and nothing under `fixtures/` changes (`sha256sum -c` passes in `fixtures/compat/golden-storage/`).

## Verification

```sh
cargo test -p matter-rs-server --test e2e_matter_server --test compat_golden_storage_e2e --test cli_dashboard_and_logging
(cd fixtures/compat/golden-storage && sha256sum -c SHA256SUMS)
cargo clippy -p matter-rs-server --all-targets -- -D warnings
rustfmt --edition 2024 --check crates/matter-rs-server/src/server.rs crates/matter-rs-server/tests/e2e_matter_server.rs
```

## Notes

- **Upstream root cause:** the same as ticket 20's; its Comments hold the wording for an upstream session. Once upstream keeps its JSON out of the `0/51/0` record or decodes the TLV, the helper's fallback can go for all three callers.
- **Log noise:** the helper logs a warning on each fallback. SIGUSR2 dumps and `stop()` are rare, but an embedder that polls `diagnostic_snapshot()` would log one warning per call; consider a lower level for the runtime callers or logging once.
- **Silent fallback:** the remaining `Err(_)` arm (line 1461) discards the error. Logging it at debug level would make a stale dump diagnosable; decide here or leave it.
- **Out of scope:** `get_network_topology` still skips the Fabric Topology while the record is cached (`crates/rs-matter-ws-controller/src/handler.rs:6440`), as ticket 20 records.
- **Testing pitfalls:** for two starts in one process, see [ticket 24](24-second-instance-silently-falls-back-to-empty-store.md). A stopped server keeps `controller.redb` locked until the process exits, so check persisted data through the Legacy Data Store files or a store shared through `with_controller_store`, never by reopening `controller.redb` in the same process. Read the SIGUSR2 dump from `--log-file`, and install the handler with `spawn_sigusr2_handler()` before sending SIGUSR2: without it, the signal terminates the test process.

## Comments

On 2026-11-10, `MatterServer::diagnostic_snapshot()` (and so the `SIGUSR2` dump) and the final snapshot of `MatterServer::stop()` stay current while a General Diagnostics `NetworkInterfaces` record (`0/51/0`) is cached. Files changed: `crates/matter-rs-server/src/server.rs` (only the startup step 5 call, the snapshot refresh in `stop()`, `diagnostic_snapshot()` with its doc comment, and ticket 20's helper, renamed `controller_snapshot_tolerating_topology`) and `crates/matter-rs-server/tests/e2e_matter_server.rs` (a new section 9 with five helpers and two tests, after ticket 16's section 8). No `ServerError` variant, persisted format, or `MatterServerSnapshot` validation changed, and nothing under `fixtures/` changed.

- **Root cause**: both runtime callers called upstream `MatterController::diagnostic_snapshot()` directly, and while `0/51/0` is cached it fails on every call in `topology_snapshot()` (ticket 20's root cause). `diagnostic_snapshot()` then silently served `last_controller_snapshot`, which only startup step 5 (through ticket 20's helper) and earlier successful calls had set. `stop()` silently kept that snapshot instead of capturing a final one.
- **Fix**: startup step 5, `diagnostic_snapshot()`, and `stop()` all capture the controller snapshot through `controller_snapshot_tolerating_topology`, the one copy of the assembly code, so a Fabric Topology failure yields a current snapshot with an empty `FabricTopologySnapshot`. Any other failure still fails startup, and the runtime callers keep serving `last_controller_snapshot`, for example after `stop()` has shut the Exchange Actor down. `diagnostic_snapshot()` now logs that error at debug level (Notes, silent fallback), and `stop()` logs a warning when its final snapshot fails.
- **Log noise** (Notes): the helper's warning now reads `Fabric Topology unavailable; using an empty Fabric Topology snapshot` (ticket 20's text without `at startup`). It is logged once per process, for the first fallback; later fallbacks log the same text at debug level (a function-local `AtomicBool`), so a caller that polls `diagnostic_snapshot()` does not flood the log. It is also logged only when the helper returns the fallback snapshot, so a call that fails afterwards (every call after `stop()`) no longer claims an empty Fabric Topology is in use.
- **Tests** (section 9 of `e2e_matter_server.rs`, through `MatterServer` + `MatterWsClient` + `VirtualFabricNetwork`; every snapshot is validated):
  - `e2e_diagnostic_snapshot_and_stop_stay_current_with_migrated_network_interfaces` copies the golden storage with section 7's `copy_golden_storage`, adds section 7's `NetworkInterfaces` value (octet strings as `"hex:<hex>"`) to node 5, and starts with two virtual devices and `with_legacy_debounce_delay(Duration::from_secs(600))`. `diagnostic_snapshot()` lists nodes `[5, 6]`; after `commission_with_code` (node 16) it lists `[5, 6, 16]`, and `log_diagnostic_dump()` returns `[5, 6, 16]`. After commissioning node 17 and `stop()`, `diagnostic_snapshot()` lists `[5, 6, 16, 17]`, and the Legacy Data Store node file lists nodes 5, 6, 16, and 17.
  - `e2e_diagnostic_snapshot_stays_current_after_live_network_interfaces_report` starts on a fresh storage path and commissions node 1 (`diagnostic_snapshot()` lists `[1]`), applies the same `NetworkInterfaces` as TLV through `AttributeCache::apply_attribute_report`, commissions node 2, and asserts that `diagnostic_snapshot()` lists `[1, 2]`.
- **Red before the fix** (both tests written first and run against the unchanged `server.rs`; the startup warning `Fabric Topology unavailable at startup; ... expected value at line 1 column 1` showed that the first test ran through ticket 20's fallback):

  ```text
  thread 'e2e_diagnostic_snapshot_and_stop_stay_current_with_migrated_network_interfaces' (1188513) panicked at crates/matter-rs-server/tests/e2e_matter_server.rs:2650:5:
  assertion `left == right` failed
    left: [5, 6]
   right: [5, 6, 16]

  thread 'e2e_diagnostic_snapshot_stays_current_after_live_network_interfaces_report' (1188514) panicked at crates/matter-rs-server/tests/e2e_matter_server.rs:2722:5:
  assertion `left == right` failed
    left: [1]
   right: [1, 2]
  ```

  With only `diagnostic_snapshot()` switched to the helper, the second test passed and the first failed after `stop()`, so a test covers each runtime caller:

  ```text
  thread 'e2e_diagnostic_snapshot_and_stop_stay_current_with_migrated_network_interfaces' (1191313) panicked at crates/matter-rs-server/tests/e2e_matter_server.rs:2663:5:
  assertion `left == right` failed
    left: [5, 6, 16]
   right: [5, 6, 16, 17]
  ```

- **Verification** (after the fix):
  - `cargo test -p matter-rs-server --test e2e_matter_server --test compat_golden_storage_e2e --test cli_dashboard_and_logging`: 12 (including ticket 16's new test), 2 (plus the ignored generator), and 10 passed. The two new tests also passed 6 runs in a row (about 0.5 s per run).
  - `(cd fixtures/compat/golden-storage && sha256sum -c SHA256SUMS)`: all 10 files OK.
  - `cargo clippy -p matter-rs-server --all-targets -- -D warnings`: clean.
  - `rustfmt --edition 2024 --check crates/matter-rs-server/src/server.rs crates/matter-rs-server/tests/e2e_matter_server.rs`: clean. Both files were edited by hand; `rustfmt` never rewrote them.
  - `cargo test -p rs-matter-ws-client --test repo_guardrails`: 13 passed.
  - No manifest changed and no newly stabilized feature is used, so the MSRV check was not run.
- **Deviations**:
  - The migration test commissions a second device between `log_diagnostic_dump()` and `stop()`. Without it, the earlier `diagnostic_snapshot()` calls already hold node 16, and the assertion after `stop()` would pass even if `stop()` still called upstream directly.
  - The test calls `log_diagnostic_dump()`, which is what the `SIGUSR2` handler runs, instead of sending a real `SIGUSR2` to the shared test process.
  - Beyond the helper's name, doc comment, and warning text, the warning moved below the assembly and logs once per process, as the Notes on log noise invite.
  - The new helpers `add_legacy_network_interfaces_to_node_5` and `network_interfaces_report` repeat the `NetworkInterfaces` values inlined in section 7's tests, which this wave does not touch. Section 7's tests could use them in the pass after the wave.
- **Open questions**:
  - The warning is logged once per process, not once per `MatterServer`: a second server in the same process logs its fallback at debug level only. Per-server state would need a `MatterServer` field outside this ticket's regions.
  - An empty Fabric Topology in a snapshot looks the same as a Fabric without Thread Border Routers, and nothing in `MatterServerSnapshot` marks it; marking it would change the snapshot schema. Each fallback call also still runs upstream's snapshot and then the topology again (two 50 ms border router browses without a `VirtualFabricNetwork`).
  - `CODING_STANDARDS.md` Section 4 and ADR-0001 say the `controller` part comes from `MatterController::diagnostic_snapshot()`. A docs-only follow-up could mention the empty Fabric Topology fallback until upstream changes.
