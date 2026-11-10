# Keep a Migrated General Diagnostics `NetworkInterfaces` Attribute from Blocking Matter Server Start

Status: closed
Type: task
Blocked by: none

Follow [Parallel Work in One Shared Working Tree](../../../docs/agents/parallel-work.md).

## What to build

Found on 2026-11-10 at d909e52 (with upstream `matter-rs@d7d3ae3`) by [upgrade ticket 04](../../dependency-major-upgrades/issues/04-golden-storage-fixtures-and-end-to-end-compat-test.md): if a Legacy Data Store node file holds any General Diagnostics `NetworkInterfaces` value (`0/51/0`, even `null`), every Matter Server start fails with `Controller(Storage(Codec("expected value at line 1 column 1")))`.

One cached attribute slot holds two encodings:

- Upstream `crates/rs-matter-controller/src/topology.rs` keeps the controller's hardware interface diagnostics as JSON in the cached attribute record of the real attribute `(endpoint 0, cluster 0x0033, attribute 0x0000)`. `store_node_diagnostics` (line 568) writes `serde_json::to_vec(&diagnostics.hardware_interfaces)` there (line 576), and `load_node_diagnostics` (line 711) parses that record with `serde_json::from_slice` (lines 748-751), returning `StorageError::Codec` on anything else. The Thread, Wi-Fi, and Ethernet snapshots use the private attribute IDs `0xFF00` to `0xFF02` (lines 33-35); this one reuses `ATTR_GENERAL_NETWORK_INTERFACES = 0x0000` (line 32).
- `LegacyDataInjector::inject_node_data` (`crates/rs-matter-ws-controller/src/legacy.rs:2017`) stores every migrated attribute, `0/51/0` included, as TLV (conversion at line 2087, `tlv_bytes` at 2098, `put_attribute` at 2103).
- Startup step 5 calls `controller.diagnostic_snapshot().await?` (`crates/matter-rs-server/src/server.rs:771`), which calls `topology_snapshot` (upstream `controller.rs:550`, `topology.rs:1691-1705`) and so `load_node_diagnostics` for every node. The TLV aborts startup.

The same failure happens without migration (verified on 2026-11-10). The server subscribes with upstream's default `SubscribeConfig` (`crates/rs-matter-ws-controller/src/handler.rs:5446` and 6049). That default subscribes to every attribute with `StructureAndConfigOnly` persistence (upstream `subscription.rs:772-781`), and that policy always persists Endpoint 0 (`store.rs:529-543`). A live `0/51/0` report goes through `AttributeCache::apply_attribute_report` (`subscription.rs:1084`, called for subscription reports at line 1649) and is persisted as TLV (line 1128). From then on `MatterController::diagnostic_snapshot()` fails, and so does the next start. Virtual devices do not serve General Diagnostics, so no test caught this.

User-visible impact:

- Migration: General Diagnostics with `NetworkInterfaces` is mandatory on every node's root endpoint, and python-matter-server persists every attribute it reads. Migrating a real Python Matter Server storage directory therefore leaves a Matter Server that never starts. Later starts skip migration because the controller database already holds the migrated Fabric, and they fail the same way.
- Fresh installs: once a real device has reported `0/51/0`, the next restart fails.
- While the server runs, nothing fails visibly: `MatterServer::diagnostic_snapshot()` serves its last good controller snapshot (`server.rs:1453-1466`), and `get_network_topology` skips the Fabric Topology (`handler.rs:6440`).

Reproduce at d909e52 (both checked on 2026-11-10):

1. Migration: copy `fixtures/compat/golden-storage/storage/` into a scratch directory, copy `fixtures/compat/golden-storage/seal-master.key.bin` there as `seal-master.key`, add `"0/51/0": null` (or `[{"0": "wlan0", "1": true, "2": null, "3": null, "4": "AsD/7gAF", "5": ["wKgBCg=="], "6": [], "7": 1}]`) to node `5`'s `attributes` in `4558762474457838398.json`, and start `MatterServerBuilder` with `--storage-path <scratch> --port 0 --listen-address 127.0.0.1` and a `VirtualFabricNetwork`. The first and the second start both fail with the error above.
2. Live report: open one `RedbControllerStore` at `<scratch>/server-1-fff1/controller.redb` and pass it to two successive builders with `with_controller_store`. In the first server, call `controller().attribute_cache().apply_attribute_report(5, DecodedAttrReport { endpoint_id: 0, cluster_id: 0x0033, attr_id: 0, data_version: 9, value_tlv }, None)` with any `NetworkInterfaces` TLV list, then stop it. The second start fails the same way. Without the report, both starts succeed.

Fix it in this repository; upstream stays read-only (see Notes):

- Neither a migrated nor a reported `0/51/0` may block startup or a restart. Since the reported value is persisted by upstream's `AttributeCache`, `LegacyDataInjector` cannot prevent it, so startup must tolerate a controller snapshot that fails only because of the topology. For example, log a warning and assemble the startup `MatterControllerSnapshot` from upstream's public parts with `FabricTopologySnapshot::default()`.
- `/ws` keeps serving the migrated `0/51/0` value like any other migrated attribute (its base64 octet strings are [ticket 21](21-legacy-migration-bypasses-cluster-codec-registry.md)'s concern).
- Change no persisted format, and keep `MatterServerSnapshot` validation as it is.

## File ownership

- `crates/matter-rs-server/src/server.rs`: only startup step 5 around `initial_controller_snapshot` (lines 762-771) and any new private helper that builds the fallback snapshot
- `crates/matter-rs-server/tests/e2e_matter_server.rs`: new tests only

## Acceptance criteria

- [x] A new test in `e2e_matter_server.rs` migrates a Legacy Data Store in which one node holds a realistic `0/51/0` value. Build the store at test time, as `e2e_legacy_python_migration_writer_sync_and_startup_directory_ingestion` does, or start from a scratch copy of `fixtures/compat/golden-storage/storage/` (never by editing the committed set). Write the octet strings as `"hex:<hex>"` until [ticket 21](21-legacy-migration-bypasses-cluster-codec-registry.md) lands. The test asserts that:
  - the first start succeeds and migrates the node;
  - `start_listening` serves that node's `0/51/0` with the expected padded base64 literals;
  - a second start on the same `RedbControllerStore`, shared through `with_controller_store`, also succeeds.
- [x] A new test applies a `0/51/0` report through `AttributeCache::apply_attribute_report` on a running server, stops it, and asserts that a second start on the same shared store succeeds.
- [x] Both tests are written first and fail before the fix with the error above (paste the failures into Comments).
- [x] `compat_golden_storage_e2e`, `e2e_matter_server`, and `cli_dashboard_and_logging` pass, and nothing under `fixtures/` changes (`sha256sum -c` passes in `fixtures/compat/golden-storage/`).

## Verification

```sh
cargo test -p matter-rs-server --test e2e_matter_server --test compat_golden_storage_e2e --test cli_dashboard_and_logging
(cd fixtures/compat/golden-storage && sha256sum -c SHA256SUMS)
cargo clippy -p matter-rs-server --all-targets -- -D warnings
rustfmt --edition 2024 --check crates/matter-rs-server/src/server.rs crates/matter-rs-server/tests/e2e_matter_server.rs
```

## Notes

- **Golden storage:** a correct fix changes no file or expectation under `fixtures/compat/golden-storage/` and nothing in `crates/matter-rs-server/tests/compat_golden_storage_e2e.rs`. The set leaves out `0/51/0` because of this finding (see its [README](../../../fixtures/compat/golden-storage/README.md)), so that suite must pass unchanged. Adding `0/51/0` to the set afterwards is optional. It must land in a commit of its own with no dependency change, as guardrail 6 (`dependency_compat_fixtures_pinned_and_never_changed_with_lockfile`, see [`fixtures/compat/README.md`](../../../fixtures/compat/README.md)) enforces.
- **Upstream root cause** (out of scope here, for the upstream tracker): `topology.rs` should keep its JSON under a private attribute ID like the other three snapshots, or decode the real `NetworkInterfaces` TLV in `load_node_diagnostics`. Until then the Fabric Topology lacks every node whose `0/51/0` is cached, which covers all real nodes. Revisit this repository's fallback once upstream changes.
- **Do not move the value elsewhere:** if JSON landed in the slot, the handler would serve it on `/ws` in upstream's `NodeHardwareInterface` shape instead of tag-based Matter JSON, because it falls back to parsing an undecodable cached attribute as JSON (`handler.rs:3053-3070`). Rewriting the migrated value into upstream's JSON is therefore not a fix.
- **Testing pitfall:** for two starts in one process, see [ticket 24](24-second-instance-silently-falls-back-to-empty-store.md).
- Every part of `MatterControllerSnapshot` has a public source upstream: `identity`, `actor_snapshot`, `store`, `dcl`, `authority_snapshot`, `ota_manager`, and `nodes` (`controller.rs:301-534`), plus `attribute_cache` (`subscription.rs:1837`). `FabricTopologySnapshot` derives `Default` (`topology.rs:1247`).

## Comments

On 2026-11-10, Matter Server startup tolerates a Fabric Topology that fails to load, and two new end-to-end tests cover a migrated and a live-reported `0/51/0`. Files changed: `crates/matter-rs-server/src/server.rs` (only the `initial_controller_snapshot` line of startup step 5 and a new private helper, `startup_controller_snapshot`, placed before `build_dcl_source_config`) and `crates/matter-rs-server/tests/e2e_matter_server.rs` (two `use` lines, then a new section 7 with helpers and two tests). No `ServerError` variant was added, and nothing under `fixtures/` changed.

- **Root cause**: upstream `rs-matter-controller` keeps its own JSON in the cached attribute record of the real General Diagnostics `NetworkInterfaces` attribute (`0/51/0`): `store_node_diagnostics` writes it, and `load_node_diagnostics` parses it with `serde_json::from_slice`, returning `StorageError::Codec` for anything else. `LegacyDataInjector` and `AttributeCache::apply_attribute_report` cache the attribute's TLV in that same record. Startup step 5 called `MatterController::diagnostic_snapshot()`, whose `topology_snapshot()` loads node diagnostics for every Commissioned Node, so one cached TLV value aborted every start with `Controller(Storage(Codec("expected value at line 1 column 1")))`.
- **Fix**: step 5 calls `startup_controller_snapshot(&controller)`, which returns upstream's `diagnostic_snapshot()` when it succeeds. When it fails, the helper calls `topology_snapshot()` once more. If the Fabric Topology loads, the original error is returned and startup fails as before. If it fails, the helper logs a warning (`Fabric Topology unavailable at startup; using an empty Fabric Topology snapshot`, with the topology error) and assembles the `MatterControllerSnapshot` from upstream's public parts in upstream's order (`identity`, `actor_snapshot`, `store().diagnostic_snapshot()`, `attribute_cache().snapshot()`, the `ota_manager()` `snapshot` and `blob_store_snapshot`, `dcl().snapshot()`, `authority_snapshot`, and `nodes()` sorted by Node ID with each node's `diagnostic_snapshot`) plus `FabricTopologySnapshot::default()`. An error in any of those parts still fails startup. No persisted format changed: migrated and reported values stay TLV in their record, `/ws` serves them as before, and `MatterServerSnapshot` validation is unchanged.
- **Tests** (section 7 of `e2e_matter_server.rs`, through `MatterServer` + `MatterWsClient` + `VirtualFabricNetwork`; both starts of each test share one `RedbControllerStore` through `with_controller_store`):
  - `e2e_legacy_migration_with_network_interfaces_attribute_starts_and_restarts` copies `fixtures/compat/golden-storage/storage/` and `seal-master.key.bin` (as `seal-master.key`) into a `ScopedE2eDir` under `target/e2e/` and adds a Wi-Fi `0/51/0` to node 5 of the scratch `4558762474457838398.json` (name `wlan0`, both off-premise flags `null`, MAC `hex:02c0ffee0005`, IPv4 `hex:c0a8010a`, IPv6 `hex:fe8000000000000000c0fffffeee0005`, type `1`). The first start migrates node 5, `start_listening` serves its `0/51/0` with `AsD/7gAF`, `wKgBCg==`, and `/oAAAAAAAAAAwP///u4ABQ==` (literals checked with Python `base64.b64encode(bytes.fromhex(..))`, noted in the test), and `MatterServer::diagnostic_snapshot()` validates and still lists nodes 5 and 6. After `stop()`, a second start on the same store succeeds without migrating again and serves the same value.
  - `e2e_live_network_interfaces_report_does_not_block_restart` starts on a fresh storage path, commissions a virtual device with `commission_with_code`, applies the same `NetworkInterfaces` as TLV through `controller().attribute_cache().apply_attribute_report(node_id, DecodedAttrReport { endpoint_id: 0, cluster_id: 0x0033, attr_id: 0, data_version: 9, .. }, None)`, stops, and starts again on the same store. The restart succeeds and serves the reported value with the same literals.
- **Red before the fix** (both tests written first and run against the unchanged `server.rs`):

  ```text
  test e2e_legacy_migration_with_network_interfaces_attribute_starts_and_restarts ... FAILED
  thread 'e2e_legacy_migration_with_network_interfaces_attribute_starts_and_restarts' (1058449) panicked at crates/matter-rs-server/tests/e2e_matter_server.rs:2216:10:
  first start migrates a Legacy Data Store holding 0/51/0: Controller(Storage(Codec("expected value at line 1 column 1")))

  test e2e_live_network_interfaces_report_does_not_block_restart ... FAILED
  thread 'e2e_live_network_interfaces_report_does_not_block_restart' (1059315) panicked at crates/matter-rs-server/tests/e2e_matter_server.rs:2327:10:
  restart after a live 0/51/0 report: Controller(Storage(Codec("expected value at line 1 column 1")))
  ```

  In the second test the first start, commissioning, the report, and `stop()` succeeded; only the restart failed. After the fix the warning is logged on both starts of the first test and on the restart of the second, so both run through the fallback.
- **Verification** (after the fix):
  - `cargo test -p matter-rs-server --test e2e_matter_server --test compat_golden_storage_e2e --test cli_dashboard_and_logging`: 9, 2 (plus the ignored generator), and 10 passed. The two new tests also passed 6 runs in a row (about 0.4 s per run).
  - `(cd fixtures/compat/golden-storage && sha256sum -c SHA256SUMS)`: all 10 files OK, and `git status` shows no change under `fixtures/`.
  - `cargo clippy -p matter-rs-server --all-targets -- -D warnings`: clean.
  - `rustfmt --edition 2024 --check crates/matter-rs-server/src/server.rs crates/matter-rs-server/tests/e2e_matter_server.rs`: clean. Both files were formatted by hand; `rustfmt` never rewrote them.
  - `cargo test -p rs-matter-ws-client --test repo_guardrails`: 13 passed.
  - `cargo +1.92 check -p matter-rs-server --all-targets --locked`: clean (no manifest change; let-else is the newest language feature used).
- **Deviations**:
  - The second test runs on a fresh install with a commissioned virtual device instead of the golden storage copy from reproduction step 2, so each test covers one source of the TLV (migration or live report) and the second needs no Legacy Data Store.
  - The helper confirms the topology failure with one extra `topology_snapshot()` call before it falls back, so it tolerates a Fabric Topology failure and nothing else, as the ticket asks.
  - The helper names `rs_matter_controller::topology::FabricTopologySnapshot` by its full path to stay out of the shared import block. Moving it into the `use` list is a formatting choice for the pass after the wave.
  - Both restarts assert more than success (no second migration, the same `0/51/0` served), so a fallback to an empty store as in ticket 24 cannot make them pass. They rely on `with_controller_store` bypassing ticket 24's store lock, as that ticket plans.
- **Upstream follow-up** (wording for an upstream `matter-rs` session): "In `crates/rs-matter-controller/src/topology.rs`, `store_node_diagnostics` writes `NodeDiagnostics::hardware_interfaces` as JSON into the cached attribute record of the real General Diagnostics `NetworkInterfaces` attribute (endpoint 0, cluster `0x0033`, `ATTR_GENERAL_NETWORK_INTERFACES = 0x0000`), and `load_node_diagnostics` parses that record with `serde_json::from_slice`, returning `StorageError::Codec` for anything else. `AttributeCache::apply_attribute_report` persists each device's own TLV report of that attribute in the same record (`StructureAndConfigOnly` always persists Endpoint 0), and so does any downstream import of cached attributes. From then on `MatterController::topology_snapshot()`, `refresh_diagnostics`, and `diagnostic_snapshot()` fail with `Storage(Codec("expected value at line 1 column 1"))`, which covers every real node. Keep the JSON under a private attribute ID like the Thread, Wi-Fi, and Ethernet snapshots (`0xFF00` to `0xFF02`, for example `0xFF03`), or decode the real `NetworkInterfaces` TLV in `load_node_diagnostics`. Treat JSON that earlier versions left in that record as stale, and skip a node whose diagnostics cannot be decoded (with a warning) instead of failing the whole snapshot. Add a regression test that caches a TLV `NetworkInterfaces` report through `apply_attribute_report` and asserts that `topology_snapshot()` and `diagnostic_snapshot()` succeed." Once that lands, this repository can drop the fallback in `startup_controller_snapshot`, as its doc comment says.
- **Open questions**:
  - `MatterServer::diagnostic_snapshot()` and `stop()` (outside this ticket's region of `server.rs`) still call `controller.diagnostic_snapshot()` directly. With a cached `0/51/0` they keep serving the startup snapshot, with stale actor, node, and cache data, until upstream changes. Reusing `startup_controller_snapshot` there is a small follow-up; should it get a ticket?
  - The golden storage `README.md` lists the set's consumers and does not name the new migration test, which reads a scratch copy of the set. Adding it, and optionally `0/51/0` to the set, belongs in a fixture-only commit.
