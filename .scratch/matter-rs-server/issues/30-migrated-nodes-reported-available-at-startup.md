# Report Commissioned Nodes as Available Only While They Are Reachable

Status: needs-triage
Type: task
Blocked by: none

Follow [Parallel Work in One Shared Working Tree](../../../docs/agents/parallel-work.md).

## What to build

Found on 2026-11-10 at 7417a0d by [ticket 23](23-validate-legacy-migration-against-real-python-matter-server-data.md) ([research 04](../research/04-python-matter-server-legacy-data-formats.md), finding F5); re-checked at af17b39 with upstream `matter-rs@d7d3ae3`.

Every migrated node is served with `available: true` from the first start on, before any CASE session or subscription exists. It stays `true` while the device is unreachable. The cause is not specific to migration:

- **The computation.** `build_commissioned_node_data` (`crates/rs-matter-ws-controller/src/handler.rs:2907`) computes `available` as `!matches!(node.connectivity(), NodeConnectivity::Disconnected) || rec.lifecycle_state == NodeLifecycleState::Operational`. If the node handle cannot be read, it uses the lifecycle test alone (lines 3130-3135).
- **Why it is always `true`.** Every Commissioned Node, migrated or commissioned here, is `NodeLifecycleState::Operational` (upstream `crates/rs-matter-controller/src/store.rs:234-242`). So the expression never depends on connectivity: `Connecting`, `Reconnecting`, and `Disconnected` (upstream `src/subscription.rs:646-661`) all serve `true`.
- **No change is ever announced.** No code in this repository reacts to connectivity changes (the only reference is line 3131). Upstream offers `CommissionedNode::watch_connectivity()` (`src/subscription.rs:1906`), a watch channel fed by every transition (`set_connectivity`, line 1530).
- **python-matter-server does the opposite.** It marks every node unavailable at startup until its subscription is set up (`home-assistant-libs/python-matter-server@8dd49d5`, `matter_server/server/device_controller.py:219`). [ADR-0002](../../../docs/adr/0002-websocket-session-multiplexing-adaptive-backpressure-and-cluster-codec-registry.md) line 14 lists `available` in `MatterNodeData` without defining it.

User-visible impact:

- **Home Assistant shows offline devices as available.** After migration and after every restart, every device appears available, including devices that are switched off or out of range. Their entities show the last cached state as current.
- **`get_nodes` ignores reachability.** With `only_available: true` it returns unreachable nodes, because `collect_all_nodes` filters on this flag (`handler.rs:3181`).
- **OTA updates start toward unreachable nodes.** `update_node` refuses unavailable nodes with "Node ... is not connected" (`cmd_update_node`, `handler.rs:6222`, lines 6244-6248), but that check can never fire for an `Operational` node.
- **ICD state reports the same flag.** `get_icd_state` reports this flag as `available` and `awake` (`compute_icd_state`, `handler.rs:5816`, lines 5877-5878).

Reproduce at af17b39 (checked on 2026-11-10):

1. Copy `fixtures/compat/golden-storage/storage/` into a scratch directory under `target/`, and copy `fixtures/compat/golden-storage/seal-master.key.bin` there as `seal-master.key`.
2. Start `MatterServerBuilder` with `--storage-path <scratch> --port 0 --listen-address 127.0.0.1` and an empty `VirtualFabricNetwork`. No device answers for nodes 5 and 6.
3. `start_listening` serves both nodes with `available: true`. `get_nodes` with `{"only_available": true}` returns both. `VirtualFabricNetwork::inject_partition(5)` (upstream `src/virtual_net.rs:984`) changes nothing.

Fix it in this repository (proposed; triage confirms the semantics):

- **Derive `available` from connectivity only.** It is `true` while the node's subscription is `Connected`, and `false` while it is `Connecting`, `Reconnecting`, or `Disconnected`. Triage decides `SleepingIcd`: a registered LIT ICD between check-ins is reachable by design.
- **Start unavailable.** At startup every Commissioned Node starts unavailable, as in python-matter-server.
- **Announce every change.** When `available` changes, broadcast the node the way other node changes are broadcast (`node_updated`), using `CommissionedNode::watch_connectivity()`. Upstream stays unmodified.
- **No stored format changes.**

## File ownership

- `crates/rs-matter-ws-controller/src/handler.rs`: only the `available` computation in `build_commissioned_node_data` and a new connectivity watcher that broadcasts `node_updated`
- `crates/matter-rs-server/tests/node_availability_e2e.rs` (new)
- Existing tests that assert the old semantics: listed in Comments and changed only with triage's approval

## Acceptance criteria

- [ ] **Unreachable after migration.** A new end-to-end test migrates a scratch copy of `fixtures/compat/golden-storage/storage/` with no virtual device for its nodes. It asserts `available: false` for both nodes in `start_listening`, and that `get_nodes` with `only_available: true` returns neither.
- [ ] **Reachable, then partitioned.** The same test adds a virtual device for one migrated node (`VirtualCommissionableDevice::pre_commission_for_fabric`, upstream `src/virtual_net.rs:659`). It asserts that the node becomes `available: true` with a `node_updated` event once its subscription is connected. After `inject_partition`, the node becomes `available: false` with another `node_updated`.
- [ ] **OTA refuses unreachable nodes.** `update_node` toward an unreachable node fails with "Node ... is not connected".
- [ ] **Test first.** The test is written first and fails before the fix (paste the failure into Comments).
- [ ] **No regression.** `e2e_matter_server`, `compat_wire_e2e`, `compat_golden_storage_e2e`, and `ws_session_and_controller_handler` pass. Assertions that relied on the old semantics are listed in Comments. Nothing under `fixtures/` changes.

## Verification

```sh
cargo test -p matter-rs-server --test node_availability_e2e --test e2e_matter_server --test compat_wire_e2e --test compat_golden_storage_e2e
cargo test -p rs-matter-ws-controller --test ws_session_and_controller_handler
cargo clippy -p rs-matter-ws-controller -p matter-rs-server --all-targets -- -D warnings
```

## Notes

- **Severity.** Medium.
- **Not specific to migration.** Migration only makes the flag visible at the first start, because every migrated node is `Operational` before any session exists.
- **Golden set.** `fixtures/compat/golden-storage/expected/nodes.json` does not pin `available`, so the golden set needs no change.
- **matterjs-server.** Its `get_nodes` filters on `available === true` ([research 01](../research/01-matterjs-server-websocket-and-http-contract.md)); this ticket does not verify how matterjs-server computes the flag.

## Comments
