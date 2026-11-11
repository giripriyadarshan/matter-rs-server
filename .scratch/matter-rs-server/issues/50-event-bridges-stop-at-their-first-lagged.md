# Keep the Event Bridges Running After `RecvError::Lagged`

Status: needs-triage
Type: task
Blocked by: none

Follow [Parallel Work in One Shared Working Tree](../../../docs/agents/parallel-work.md).

## What to build

Found on 2026-11-10 by [ticket 43](43-node-updated-debounce-has-no-production-caller.md)'s triage for the AttributeCache bridge (its Findings, item 1, line 104), which ticket 43 then fixed (its Q5, line 212). The Chief of Staff asked it to list every other loop with the same defect for a follow-up ticket (line 180); its closing comment listed six on 2026-11-11 ("Bridges that end on `Lagged`", line 298) and drafted this ticket (draft B, line 317). Line numbers below are at `matter-rs-server@5c7d5a2`, with upstream `matter-rs@438b937` (the Wave 6 pin).

Each loop below receives from a `tokio::sync::broadcast` channel with `while let Ok(..) = rx.recv().await` (the last one with `while rx.recv().await.is_ok()`). A receiver that falls more than the channel's capacity behind gets `Err(RecvError::Lagged(skipped))` once and then the oldest message still held. These loops treat that error like `RecvError::Closed` and end without a log line, and nothing starts them again until the Matter Server restarts. Draft B listed six loops; filing found a seventh (the last row).

| Loop | Code | Channel, capacity | What stops when it ends |
|---|---|---|---|
| Bridge 1, Test Node events | `crates/rs-matter-ws-controller/src/handler.rs:2322-2360`, loop at line 2326 | `TestNodeCommandHandler::subscribe_events`, 128 (`test_nodes.rs:388`) | Every `node_added`, `node_updated`, `attribute_updated`, and `node_removed` of a Test Node: `interview_node`, `remove_node`, and `update_node` of a Test Node (`handler.rs:4577-4580`, `4616-4619`, and `6671-6681`) reach no client, and the network topology keeps removed Test Nodes (lines 2330-2331) |
| Bridge 2, Camera Stream Session events | `handler.rs:2362-2389`, line 2366 | `CameraStreamSessionManager::subscribe_events`, 128 (`camera.rs:2200`) | `webrtc_callback`, `camera_session_ended`, and `camera_stream_evicted` |
| Bridge 3, Thread diagnostics batches | `handler.rs:2391-2408`, line 2395 | `ThreadDiagnosticsService::subscribe_batches`, 64 (`thread_diag.rs:1789`) | `thread_diagnostics_updated` |
| Bridge 4, network topology | `handler.rs:2410-2424`, line 2414 | `NetworkTopologyService::subscribe`, 64 (`thread_diag.rs:2698`) | `network_topology_updated` |
| Bridge 5, event-record loop | `handler.rs:2480-2516`, line 2483 | `AttributeCache::subscribe_events`, 256 (upstream `crates/rs-matter-controller/src/subscription.rs:1133`) | Every `node_event`, the 25-entry event history that `diagnostics` serves (`record_and_broadcast_node_event`, lines 2300-2315), and the time sync that a TimeSynchronization `TimeFailure` event triggers (lines 2507-2514) |
| `LegacyDataWriter` bridge | `crates/matter-rs-server/src/server.rs:923-939`, line 926 | `MatterController::subscribe_node_events`, 128 (upstream `crates/rs-matter-controller/src/controller.rs:221`) | The `queue_addition` and `queue_removal` calls that keep `<compressed_fabric_id>.json` in step with commissioned and removed nodes ([ADR-0003](../../../docs/adr/0003-config-storage-legacy-python-migration-and-startup-artifact-ingestion.md) Guardrail 4, line 27) |
| BLE Proxy connection-state bridge, not in draft B | `server.rs:981-990`, line 985 | `BleProxyHandler::subscribe_connection_state`, 64 (`ble_proxy.rs:1821`) | `server_info_updated` on each BLE Proxy connect and disconnect, which no client can notice today: `build_server_info` reads only configuration for the Bluetooth fields (`handler.rs:2593-2594`) |

Already handled: bridge 5's attribute loop, which ticket 43 changed to warn with the count, keep running, and mark every Commissioned Node (`handler.rs:2435-2450`; [ADR-0002](../../../docs/adr/0002-websocket-session-multiplexing-adaptive-backpressure-and-cluster-codec-registry.md) Guardrail 3, line 31); bridge 6, the connectivity watcher of [ticket 30](30-migrated-nodes-reported-available-at-startup.md), which on `Lagged` watches every listed Commissioned Node again and forgets the others (`crates/rs-matter-ws-controller/src/node_availability.rs:162-174`); and the BLE Proxy scan loop, which skips a receive error (`ble_proxy.rs:2895-2896`).

**How a channel lags.** Its producer sends more messages than the capacity before the loop receives them:

- **Bridge 1, reachable today.** `import_test_node` stores every Test Node of a dump and then sends one `TestNodeEvent::NodeAdded` per node in a tight loop (`test_nodes.rs:559-566`), with no limit on the size of the dump, so one dump of more than 128 nodes overflows the channel unless the bridge runs in between, which it cannot on a current-thread runtime.
- **Bridge 5's event-record loop.** A burst of more than 256 events, for example many Switch presses across nodes at once, or one report that carries a node's buffered events. The loop also awaits the time sync of a `TimeFailure` event inline under `--enable-time-sync` (lines 2507-2514; `TimeSyncManager::sync_node` awaits the device at `crates/rs-matter-ws-controller/src/services.rs:2498`), and receives nothing meanwhile. At the pin, upstream delivers no subscription report outside tests (ticket 43's triage, Findings item 2): `AttributeCache::record_event` (upstream `subscription.rs:1607-1617`) is reached only through `NodeSubscription::handle_report_chunk` (line 2035), so in production this loop waits on upstream.
- **Bridge 2.** `release_starting_session` sends at once every event held while a Camera Stream Session was starting (`camera.rs:2555-2559`).
- **The others** lag only when their task stalls through a burst.

**Which loops need a resync after a lag, and how** (proposed; triage decides):

- **Bridge 1: yes.** A missed `node_removed` leaves a Test Node in every client, and a missed `node_updated` or `attribute_updated` leaves one stale (`cmd_import_test_node` also sends `node_added` itself, Notes). The bridge can send the served `MatterNodeData` of every Test Node that `TestNodeCommandHandler::get_nodes` returns (`test_nodes.rs:573`) and `node_removed` for every Test Node it announced that is gone, which takes a record of the announced IDs (ticket 43 keeps such a record for Commissioned Nodes), and refresh the network topology as lines 2330-2331 do.
- **Bridge 3: yes.** Each batch is the latest state of one Thread network, which a WebSocket Session coalesces per `thread:<ext_pan_id_hex>`, so a lag can drop one network's latest batch while newer batches of other networks are kept. The bridge can broadcast every batch that `ThreadDiagnosticsService::list_cached` returns (`thread_diag.rs:1859-1875`).
- **`LegacyDataWriter` bridge: yes.** A missed `NodeEvent::Commissioned` or `NodeEvent::Decommissioned` leaves the Legacy Data Store without a node or with a removed one, which a rollback to python-matter-server would then load. The bridge can reconcile the Controller's Commissioned Nodes (`MatterController::nodes()`, as the connectivity watcher's `watch_listed` reads them, `node_availability.rs:245-255`) with the node file (`LegacyDataLoader::load_server_file_by_compressed_fabric_id`, `crates/rs-matter-ws-controller/src/legacy.rs:3064`) and queue an addition or a removal for each difference, as the connectivity watcher reconciles after `Lagged`.
- **Bridge 4: no.** Each message is the whole topology, and a lag drops only the oldest messages, so the next message received is current. An immediate resend, if triage wants one, broadcasts `NetworkTopologyService::get_topology` (`thread_diag.rs:2894`), not `rebuild_and_emit_if_changed`, whose hash check (lines 2794-2802) suppresses a topology that was already sent to the channel.
- **BLE Proxy connection-state bridge: no.** It only has to keep running.
- **Bridge 2 and bridge 5's event-record loop: not possible today.** Their messages are transient, and nothing keeps the missed ones where the bridge can read them: the signalling in `webrtc_callback` cannot be replayed, and upstream keeps the last 256 events per node in `AttributeCache::record_event` but offers no reader of them. Both log the count and keep running. Replaying missed `node_event`s would need an upstream reader of the cached events after an event number, an item for [upstream coordination](../../wiki/upstream-coordination.md) if triage wants it. For bridge 2, triage also weighs whether a missed `camera_session_ended` or `camera_stream_evicted` needs a record of ended Camera Stream Sessions (the manager tracks the active ones, `camera.rs:2208`).

**Candidate shape.** One helper for every loop: it receives from a `broadcast::Receiver`, on `Lagged(skipped)` warns once with `skipped` and the loop's name and runs the loop's resync, and returns only on `Closed`; a pure test over its own small `broadcast::channel` proves it. Raising a capacity is no fix: it only moves the size of the burst.

## File ownership

Set at triage from the chosen design. Candidates, at `matter-rs-server@5c7d5a2`:

- `crates/rs-matter-ws-controller/src/handler.rs`: in `spawn_event_bridges` (lines 2317-2523), bridges 1 to 4 (lines 2322-2424) and the event-record loop (lines 2480-2516); bridge 5's attribute loop (lines 2426-2478) only if the shared helper replaces its `match`; bridges 6 and 7 (lines 2518-2522) stay unchanged.
- A new private module for the shared helper, if triage adopts it (for example `crates/rs-matter-ws-controller/src/event_bridges.rs`), with its `mod` line in `crates/rs-matter-ws-controller/src/lib.rs`.
- `crates/matter-rs-server/src/server.rs`: the `LegacyDataWriter` bridge (lines 923-939) and the BLE Proxy connection-state bridge (lines 981-990). [Ticket 49](49-keepalive-ping-and-flush-watchdog-have-no-production-caller.md) proposes edits in another region of this file (`handle_ws_controller_connection`, lines 2520-2657).
- `crates/rs-matter-ws-controller/src/legacy.rs`: only if the reconcile needs a new method of `LegacyDataWriter` (the type and its `impl` are at lines 3357-3658).
- `crates/matter-rs-server/tests/event_bridge_lag_e2e.rs` (new; triage sets its name): the end-to-end lag tests, using `crates/matter-rs-server/tests/support/mod.rs` read-only.
- Read-only: `test_nodes.rs`, `camera.rs`, `thread_diag.rs`, `node_availability.rs`, `node_updates.rs`, and `ble_proxy.rs` in `crates/rs-matter-ws-controller/src/`, and upstream.
- No manifest, nothing under `fixtures/`, and no ADR (put proposed doc text in Comments).

## Acceptance criteria

- [ ] **No loop ends at `Lagged`.** On `RecvError::Lagged`, each of the seven loops warns with the count of skipped messages and the loop's name and keeps running; it ends only on `RecvError::Closed` or when the handler is gone.
- [ ] **Resync where a lag leaves state wrong.** Bridge 1, bridge 3, and the `LegacyDataWriter` bridge resync as triage decides. For every other loop, Comments say what a lag loses and why no resync is needed or possible.
- [ ] **Test first.** A test that fails before the change proves each lag path (paste the failures into Comments). Where public API can overflow the channel on a current-thread runtime, the test runs end to end through `MatterServer` + `MatterWsClient` + `VirtualFabricNetwork`, as `a_lagging_attribute_cache_bridge_warns_keeps_running_and_resyncs_every_node` does (`crates/matter-rs-server/tests/node_structure_updates_e2e.rs:662-750`): bridge 1 through one `import_test_node` dump of more than 128 Test Nodes, after which the `remove_node` of one still reaches the client as `node_removed`; the event-record loop through more than 256 `AttributeCache::record_event` calls, after which a later event still reaches the client as `node_event`. Each test also checks the warning and its count. The other loops are proved by a pure test of the shared helper over its own channel, or by a test that triage names.
- [ ] **No regression.** The suites in Verification pass, and Clippy `-D warnings` and `rustfmt --edition 2024 --check` are clean on every changed file.

## Verification

```sh
scripts/run-with-pinned-upstream.sh --upstream 438b937 --name a50 \
    'test -p matter-rs-server --test event_bridge_lag_e2e --test node_structure_updates_e2e --test node_availability_e2e --test e2e_matter_server --test compat_golden_storage_e2e --test legacy_migration_fidelity_e2e --test migrated_interview_version_e2e --no-fail-fast' \
    'test -p rs-matter-ws-controller --lib --test services_thread_testnodes_and_camera --test ws_session_and_controller_handler --test config_legacy_and_loaders --no-fail-fast' \
    'clippy -p rs-matter-ws-controller -p matter-rs-server --all-targets -- -D warnings'
```

Use the upstream commit that the brief names if it is not `438b937` (parallel-work rule 11), and the suite name that triage sets.

## Notes

- **Severity.** High: after one burst, node events such as button presses silently stop reaching clients until the Matter Server restarts, and nothing logs it. For `node_event` this stays latent until upstream delivers subscription reports (above); bridge 1 can be hit today with one `import_test_node` dump of more than 128 Test Nodes.
- **Precedents.** Ticket 43's attribute loop (`handler.rs:2435-2450`, proved by `node_structure_updates_e2e.rs:662-750`) and ticket 30's connectivity watcher (`node_availability.rs:162-174`).
- **Upstream.** `MatterController::emit_node_event` is `pub(crate)` (upstream `controller.rs:345`), so no test here can overflow the `LegacyDataWriter` bridge's channel directly; the helper's pure test covers that loop, or a test drives real producers of `NodeEvent`.
- **Neighbouring defect, out of scope.** Each imported Test Node reaches clients as two `node_added` frames: one from bridge 1 (`handler.rs:2333-2339`) and one from `cmd_import_test_node` itself (lines 4958-4965), and no WebSocket Session drops the second. Bridge 1's resync should not add a third; triage decides whether to settle the single producer here or in its own ticket.
- **Docs.** ADR-0002 states the lag rule only for the AttributeCache bridge (Guardrail 3, line 31), and ADR-0003 Guardrail 4 (line 27) says that the `LegacyDataWriter` "subscribes to node additions and decommissions"; propose the wording for every loop in Comments.

## Comments
