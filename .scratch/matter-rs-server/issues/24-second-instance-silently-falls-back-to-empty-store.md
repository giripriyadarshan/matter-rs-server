# Fail Startup When the Controller Store Is Locked or Unreadable Instead of Falling Back to an Empty Store

Status: ready-for-agent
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

- [ ] A new test starts Matter Server A on a scratch storage directory, then starts B on the same directory while A runs. B's start fails with the new `ServerError` variant, and its message contains the `controller.redb` path.
- [ ] The test proves that the failed start changed nothing:
  - the storage directory's file list and the bytes of `config.json` are identical before and after, and so are `chip.json` and the Legacy Data Store files when the test runs on a scratch copy of the golden storage set;
  - no `fabric.json`, `nodes/`, `schema_info.json`, `dcl/`, `ota/`, or `rs_matter_kv/` appears;
  - A still serves the same Server Info and nodes.
- [ ] A second test writes non-database bytes into `<scratch>/server-1-fff1/controller.redb` and asserts that startup fails with the same variant, reports the file as unreadable, and leaves its bytes untouched.
- [ ] Both tests are written first and fail before the fix (paste the failures into Comments).
- [ ] `compat_golden_storage_e2e`, `e2e_matter_server`, and `cli_dashboard_and_logging` pass, and nothing under `fixtures/` changes.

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
