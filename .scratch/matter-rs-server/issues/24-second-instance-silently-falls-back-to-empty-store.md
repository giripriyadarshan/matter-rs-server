# Fail Startup When the Controller Store Is Locked or Unreadable Instead of Falling Back to an Empty Store

Status: closed
Type: task
Blocked by: none

Follow [Parallel Work in One Shared Working Tree](../../../docs/agents/parallel-work.md).

## What to build

Found on 2026-11-10 at d909e52 (with upstream `matter-rs@d7d3ae3`) while reproducing [ticket 20](20-migrated-general-diagnostics-attribute-blocks-server-start.md). Startup opens the Controller's store at `<storage_path>/<server_id>/controller.redb` with `RedbControllerStore::open`. On any error it silently opens a `DirControllerStore` in the same directory instead (`crates/matter-rs-server/src/server.rs:679-688`), discarding the error without logging it.

- **Upstream:** `RedbControllerStore::open` calls `redb::Database::create` and maps every failure to `StorageError::Backend(format!("redb open error: {e}"))` (upstream `crates/rs-matter-controller/src/store.rs:2257-2271`). A second opener gets `redb open error: Database already open. Cannot acquire lock.`, and a damaged file gets `redb open error: I/O error: invalid data`.
- **The fallback store:** `DirControllerStore::open` (`store.rs:1725-1742`) creates `nodes/`, `dcl/`, `ota/`, `rs_matter_kv/`, and `schema_info.json` next to `controller.redb` and starts empty.
- **The rest of startup** then proceeds as if the server had never run. `ConfigStorage` opens the shared `config.json` (`server.rs:690`). First-start migration runs again (lines 697-699), or a new Fabric is created when there is nothing to migrate. The listeners are bound last.

User-visible impact (observed on 2026-11-10 at d909e52; every restart ran in a separate process):

- **Second instance on a fresh install** (no Legacy Data Store): the second server silently creates a new Fabric. Server Info reports a different compressed Fabric ID (`4231138954530078855` instead of `10004096857509726847`) and no nodes, and a device commissioned through it joins that Fabric. After both servers exit, the next start uses `controller.redb` again and sees only the original Fabric and its node. The second Fabric's CA and node survive only in the leftover `fabric.json` and `nodes/`, so that device is orphaned.
- **Second instance on a migrated install:** the second server re-migrates `chip.json` and the Legacy Data Store into the empty store, keeping the compressed Fabric ID but rotating a new Controller NOC. Each server allocates Node IDs from its own in-memory copy of `config.json`, so the two servers commissioned two different devices as Node 16 on the same Fabric. Both `LegacyDataWriter`s then wrote back to the same `<compressed_fabric_id>.json`, which ends with a single entry for node 16. After a restart the server knows only one of the two devices, while the other holds an operational certificate for Node 16 on the same Fabric.
- **Restart racing a still-exiting process** (a supervisor or container restart while the old process still holds the lock): same as a second instance. The lock is released only when the old process exits. Even in-process, `controller.redb` was still locked 1 s after `MatterServer::stop()` and dropping the server.
- **Same port:** a second instance with the same port fails only when binding its listener (`Io("failed to bind TCP address 127.0.0.1:<port>: Address already in use (os error 98)")`), after the fallback store's files were written and migration had run into them. The operator sees a port error, not the cause.
- **Corrupt or unreadable `controller.redb`:** the fallback hides this too. With 4 KiB of garbage in `controller.redb`, the server started with a brand-new Fabric (compressed Fabric ID `9150976724612636100`, no nodes) and left the damaged file in place, orphaning every device of the real Fabric.

Reproduce at d909e52 (a test sketch under `crates/matter-rs-server/tests/`):

1. Start `MatterServerBuilder` A with `--storage-path <scratch> --port 0 --listen-address 127.0.0.1` and a `VirtualFabricNetwork`.
2. While A runs, start B with the same options. B starts, its `server_info().compressed_fabric_id` differs from A's, and `<scratch>/server-1-fff1/` now also holds `fabric.json`, `nodes/`, `dcl/`, `ota/`, `rs_matter_kv/`, and `schema_info.json`.
3. While A runs, `RedbControllerStore::open(<scratch>/server-1-fff1/controller.redb)` returns the lock error above.

Starting from a scratch copy of `fixtures/compat/golden-storage/storage/` (with `seal-master.key.bin` copied in as `seal-master.key`) and commissioning one virtual device through each server gives both devices Node ID 16.

Fix it:

- **Remove the fallback:** when the store cannot be opened, startup fails before it opens `ConfigStorage`, runs migration, or binds a listener, and it changes nothing on disk.
- **Typed error:** report the failure as a dedicated `ServerError` variant, for example `ControllerStoreUnavailable { path, reason }`. Its message names the `controller.redb` path and says whether another process holds the store or the file is unreadable.
- **Detecting a held lock:** upstream reports both cases only as a `StorageError::Backend` string, and telling them apart by that text is fragile. Prefer a check of our own, for example a lock file next to `controller.redb` taken with `std::fs::File::try_lock`. That API is stable since Rust 1.89, within MSRV 1.92, and needs no new dependency; it returns `TryLockError::WouldBlock` for a second handle, and the lock file can record the holder's PID for the message.
- Keep `MatterServerBuilder::with_controller_store` as it is: tests and embedders inject a store explicitly.

## File ownership

- `crates/matter-rs-server/src/server.rs`: only the store selection in startup step 3 (lines 676-688), the `ServerError` enum (lines 183-245), and any new private helper for the lock. Tickets 16 and 20 own other regions of this file.
- `crates/matter-rs-server/tests/second_instance_store_lock_e2e.rs` (new)

## Acceptance criteria

- [x] A new test starts Matter Server A on a scratch storage directory, then starts B on the same directory while A runs. B's start fails with the new `ServerError` variant, and its message contains the `controller.redb` path.
- [x] The test proves that the failed start changed nothing:
  - the storage directory's file list and the bytes of `config.json` are identical before and after, and so are `chip.json` and the Legacy Data Store files when the test runs on a scratch copy of the golden storage set;
  - no `fabric.json`, `nodes/`, `schema_info.json`, `dcl/`, `ota/`, or `rs_matter_kv/` appears;
  - A still serves the same Server Info and nodes.
- [x] A second test writes non-database bytes into `<scratch>/server-1-fff1/controller.redb` and asserts that startup fails with the same variant, reports the file as unreadable, and leaves its bytes untouched.
- [x] Both tests are written first and fail before the fix (paste the failures into Comments).
- [x] `compat_golden_storage_e2e`, `e2e_matter_server`, and `cli_dashboard_and_logging` pass, and nothing under `fixtures/` changes.

## Verification

```sh
cargo test -p matter-rs-server --test second_instance_store_lock_e2e --test e2e_matter_server --test compat_golden_storage_e2e --test cli_dashboard_and_logging
(cd fixtures/compat/golden-storage && sha256sum -c SHA256SUMS)
cargo clippy -p matter-rs-server --all-targets -- -D warnings
rustfmt --edition 2024 --check crates/matter-rs-server/src/server.rs crates/matter-rs-server/tests/second_instance_store_lock_e2e.rs
cargo +1.92 check --workspace --all-targets --locked
```

## Notes

- **Golden storage:** this changes no file or expectation under `fixtures/compat/golden-storage/` and nothing in `crates/matter-rs-server/tests/compat_golden_storage_e2e.rs`, whose tests run one server at a time.
- **Docs:** [ADR-0003](../../../docs/adr/0003-config-storage-legacy-python-migration-and-startup-artifact-ingestion.md) (line 10) names `RedbControllerStore` as the store. [spec.md](../spec.md) line 198 lists `DirControllerStore` as an alternative, and the [dependency usage survey](../../dependency-major-upgrades/research/dep-usage-survey.md) (line 216) records the fallback. No flag selects `DirControllerStore`, so after this change startup never reaches it; offering it as an explicit choice is out of scope.
- **Earlier fallbacks:** existing deployments may already hold `DirControllerStore` files from an earlier fallback, possibly with nodes commissioned onto a second Fabric. Recovering them is out of scope; consider logging a warning when `<server_dir>` contains `fabric.json` or `nodes/` (a follow-up ticket if wanted).
- **Lock held after `stop()`:** `MatterServer::stop()` leaves `controller.redb` locked until the process exits. Once the fallback is gone, an in-process restart fails loudly instead of silently running on an empty store; making `stop()` release the store is a separate question.
- **Testing pitfall:** a test that needs two starts on the same data in one process should share one store through `with_controller_store`, which bypasses the code changed here.
- **Upstream:** a typed "already open" error from `RedbControllerStore::open` (instead of a `StorageError::Backend` string) would belong in the upstream tracker.

## Comments

On 2026-11-10, startup step 3 stopped falling back to `DirControllerStore`: it opens `controller.redb` behind a lock file and fails with a new `ServerError::ControllerStoreUnavailable` variant. Files changed: `crates/matter-rs-server/src/server.rs` (the `rs_matter_controller::store` import, which drops `DirControllerStore` and `RedbControllerStore`; the new variant and the public `ControllerStoreUnavailableReason` enum right after `ServerError`; the store selection in startup step 3; and a new private module `controller_store_lock` before the "Internal Helpers" section) and the new `crates/matter-rs-server/tests/second_instance_store_lock_e2e.rs`. No other file changed, and I did not run `rustfmt` on `server.rs`.

- **Root cause**: any `RedbControllerStore::open` error (redb's `flock` held by another opener, or a file that is not a database) was discarded in favor of an empty `DirControllerStore`. A second cause surfaced while testing: upstream keeps a store open after its `MatterController` is gone. `MatterController::attribute_cache()` (upstream `subscription.rs:1837`), which `diagnostic_snapshot()` and so every start's step 5 calls, puts an `AttributeCache` holding an `Arc` of the store into the process-wide `CONTROLLER_SUBSCRIPTION_REGISTRY` (`subscription.rs:1764`). `registry_entry()` (`subscription.rs:1776-1781`) drops a dead controller's entry only when some controller next calls it. So neither `stop()` nor the startup failure cleanup releases `controller.redb` in-process: in a throwaway experiment it stayed locked for over 60 s after a step 6 failure and after `stop()` plus drop. The existing `e2e_startup_failure_cleanup_after_controller_start` passed only because its second start silently fell back to `DirControllerStore` (its fallback files appeared).
- **Fix**:
  - `ServerError::ControllerStoreUnavailable { path, reason }` names the `controller.redb` path. `ControllerStoreUnavailableReason` is `HeldByAnotherMatterServer { holder_pid: Option<u32> }` ("another Matter Server (PID n) holds it"), `Unreadable { detail }` ("the file is unreadable: <redb error>"), or `LockFileUnusable { lock_path, detail }`.
  - `controller_store_lock::open_controller_store` (step 3, only when no store is injected) locks `controller.redb.lock` next to the store with `std::fs::File::try_lock` and records its PID there once the store opens. Another process holding the lock reports the PID read from the file. A per-process registry (canonical path to a `Weak` store, the locked lock file, and a lease) makes a second Matter Server in the same process fail with this process's PID, and lets a later start in this process reuse the store that upstream still holds instead of failing on redb's own lock. The running server's lease lives in a task in `background_tasks`, so `stop()` and the startup failure cleanup end it.
  - A start waits up to 2 s (polling every 25 ms) for a holder to go away before it fails. That absorbs the asynchronous abort of an earlier lease task and a store that is still closing. redb's `Database::drop` (redb 2.6.4 `db.rs:1067`) commits and syncs on whichever thread drops the last reference: another test's upstream registry prune, or the exiting ExchangeActor thread. A `Weak` store can therefore be dead while `controller.redb` is still locked, so a probe (`File::try_lock` on `controller.redb`, which conflicts with redb's `flock` on Unix and `LockFile` on Windows) counts a still-locked file as held. A dead registry entry is dropped before the lock file is reopened.
  - An attempt that fails removes a lock file it created, so a failed start leaves the storage directory as it found it. `with_controller_store` is unchanged and bypasses all of this, so ticket 20's injected-store restarts are unaffected.
- **Tests** (`second_instance_store_lock_e2e.rs`, each on a scratch copy of the golden storage set under `target/test-scratch/`, removed on drop):
  - `second_matter_server_on_a_running_servers_storage_path_fails_and_changes_nothing`: while A runs, B fails with `ControllerStoreUnavailable { path: <scratch>/server-1-fff1/controller.redb, reason: HeldByAnotherMatterServer { holder_pid: Some(<this PID>) } }`, the message names the path and `PID <this PID>`, no fallback entry appears, the file list and the bytes of every file except A's live `controller.redb` (`config.json`, `chip.json`, the Legacy Data Store, `seal-master.key`, and A's lock file) are unchanged, and A still serves the same Server Info and Commissioned Node IDs.
  - `unreadable_controller_store_fails_startup_and_changes_nothing`: 4,100 non-database bytes in `controller.redb` fail with `Unreadable` ("the file is unreadable: database backend error: redb open error: I/O error: invalid data"), the message names the path, and the whole storage tree, `controller.redb` included, keeps every file and byte.
  - `controller_store_locked_by_another_process_fails_startup_naming_its_pid` (added after the fix): the test holds `controller.redb.lock` with `4242` recorded, as a server in another process does; startup fails with `holder_pid: Some(4242)` and `PID 4242` in the message, and nothing changes (no `controller.redb` is created).
  - `matter_server_restarted_in_the_same_process_reopens_the_same_store` (added after the fix): after `stop()` and drop, a restart in the same process does not migrate again and serves the same Server Info and Commissioned Node IDs.
- **Red before the fix**: the first two tests were written first, against the new error types only, and failed because the fallback let the servers start:

  ```text
  test unreadable_controller_store_fails_startup_and_changes_nothing ... FAILED
  test second_matter_server_on_a_running_servers_storage_path_fails_and_changes_nothing ... FAILED

  thread 'unreadable_controller_store_fails_startup_and_changes_nothing' (1111810) panicked at crates/matter-rs-server/tests/second_instance_store_lock_e2e.rs:263:24:
  a Matter Server started on an unreadable controller.redb; fallback store entries next to it: ["fabric.json", "nodes", "schema_info.json", "dcl", "ota", "rs_matter_kv"]

  thread 'second_matter_server_on_a_running_servers_storage_path_fails_and_changes_nothing' (1111809) panicked at crates/matter-rs-server/tests/second_instance_store_lock_e2e.rs:210:26:
  Matter Server B started on the storage path of running Matter Server A; fallback store entries next to controller.redb: ["fabric.json", "nodes", "schema_info.json", "dcl", "ota", "rs_matter_kv"]

  test result: FAILED. 0 passed; 2 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.43s
  ```

  All four tests also fail against pristine HEAD `7417a0d` plus only the new error types (extracted with `git archive` under `target/`, built with a private target dir, removed afterwards):

  ```text
  a Matter Server started while another process holds controller.redb.lock; fallback store entries next to controller.redb: []
  a Matter Server started on an unreadable controller.redb; fallback store entries next to it: ["fabric.json", "nodes", "schema_info.json", "dcl", "ota", "rs_matter_kv"]
  Matter Server B started on the storage path of running Matter Server A; fallback store entries next to controller.redb: ["fabric.json", "nodes", "schema_info.json", "dcl", "ota", "rs_matter_kv"]
  the restart finds the migrated Fabric in controller.redb
  test result: FAILED. 0 passed; 4 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.65s
  ```

- **Verification** (final code):
  - `cargo test -p matter-rs-server --test second_instance_store_lock_e2e --test e2e_matter_server --test compat_golden_storage_e2e --test cli_dashboard_and_logging`: 4, 9, 2 (1 ignored), and 10 passed.
  - Full `e2e_matter_server` and `second_instance_store_lock_e2e` suites, unfiltered: 5 consecutive `cargo test` runs, then 20 more runs of both test binaries, all passed (9 and 4 each time). Before the probe and the early drop of dead registry entries, `e2e_startup_failure_cleanup_after_controller_start` failed intermittently at its third start with `Unreadable { detail: "database backend error: redb open error: Database already open. Cannot acquire lock." }` (1 of my 2 runs; the Chief of Staff saw 4 of 5).
  - `cargo test -p matter-rs-server` (every suite, including `compat_wire_e2e`, `compat_empty_ca_smoke`, and the other agents' new suites): all passed. `cargo test -p rs-matter-ws-client --test repo_guardrails`: 13 passed.
  - `(cd fixtures/compat/golden-storage && sha256sum -c SHA256SUMS)`: all OK. `cargo clippy -p matter-rs-server --all-targets -- -D warnings`: clean. `rustfmt --edition 2024 --check` on both files: clean.
  - `cargo +1.92 check --workspace --all-targets --locked`: clean (`File::try_lock` and `TryLockError` are stable since 1.89).
- **Deviations**:
  - An in-process restart reuses the still-open store instead of failing loudly as the Notes expected. `e2e_startup_failure_cleanup_after_controller_start`, which must pass unchanged, restarts twice on one storage path after failed starts, and upstream keeps the store open, so failing would break it. Reusing the same `RedbControllerStore`, as `with_controller_store` does, never opens an empty store.
  - "Releases the store and lock on every failed or stopped start" holds only partly. A failed or stopped start always ends its lease. A start that fails before it builds its `MatterController` also closes the store, and dropping its lease unlocks the lock file at once. After a controller exists, upstream keeps the store open, so this process keeps the lock file locked (correctly, since redb's own lock is held too) until the store closes (unlocked at the next lease drop or start in this process) or the process exits. Other processes can take over only then.
  - Two tests beyond the acceptance criteria were written after the fix; both fail against HEAD as shown.
  - A second instance reports its error after the 2 s wait.
  - The still-closing-store probe relies on redb locking with `flock` and `LockFile` (redb 2.6.4 `file_backend/unix.rs` and `windows.rs`). If a later redb stops doing so, that window surfaces as `Unreadable` again, never as a fallback.
- **Open questions and follow-ups** (outside this ticket's files):
  - Upstream: `CONTROLLER_SUBSCRIPTION_REGISTRY` could drop a controller's entry on `shutdown()` or hold the store weakly; then `stop()` would release `controller.redb` and the reuse path could go. The typed "already open" error from the Notes still applies.
  - Docs: ADR-0003 guardrail 1 and ADR-0001 step 3 could record `controller.redb.lock`, the no-fallback rule, the 2 s wait, and in-process reuse. `spec.md` line 198 and the dependency usage survey line 216 still describe `DirControllerStore` as an alternative or fallback. The `with_controller_store` docs could say an injected store bypasses the lock.
  - The comment in `e2e_startup_failure_cleanup_after_controller_start` ("released the RedbControllerStore lock") is no longer accurate: its later starts reuse the store that the earlier ones left open. The test itself passes unchanged.
  - Should the 2 s wait be configurable for supervisors that restart before the old process has exited?
