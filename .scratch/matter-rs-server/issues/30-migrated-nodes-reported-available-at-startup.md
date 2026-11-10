# Report Commissioned Nodes as Available Only While They Are Reachable

Status: closed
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

Triage on 2026-11-10 settled the semantics, named the watcher's wiring site, and revised the acceptance criteria, because at `matter-rs@d7d3ae3` every stored node's Node Subscription is `Connected` at startup with or without a device (see Comments).

## File ownership

Line numbers at `matter-rs-server@794b968`. Tickets 31 and 34 also edit `handler.rs` in this wave; none of their regions overlaps these.

- `crates/rs-matter-ws-controller/src/handler.rs`:
  - `use rs_matter_controller::store::{..}` (lines 37-40): drop `NodeLifecycleState` (line 39) unless another ticket's change uses it by then; at 794b968 its only uses are the `available` computation (lines 3132 and 3134). New code names `NodeEvent`, `tokio::sync::{mpsc, watch}`, and `tokio::task::JoinSet` by full path, so no other import line changes. (Kept in Phase B: ticket 34's `is_migrated_node` uses it.)
  - New free function `next_node_availability` and its attempt-threshold constant, inserted at line 1661, between `impl fmt::Debug for WebSocketControllerHandler` (lines 1651-1660) and `impl WebSocketControllerHandler` (line 1662). The review remediation moved both to `node_availability.rs` and left there a `pub use` that keeps `handler::next_node_availability` and `handler::RECONNECT_ATTEMPTS_KEEPING_AVAILABILITY`, and the handler's `impl NodeAvailabilityHost`.
  - `HandlerMutableState` (lines 1566-1576): one new field, the kept `available` value per node. The review remediation moved it into the watcher, so this struct ends unchanged.
  - `WebSocketControllerHandler` (lines 1623-1649): new fields for the watcher's stop signal and its start-watching channel; after the review remediation, one field, `availability_watcher`.
  - `WebSocketControllerHandler::new` (lines 1665-1793): only the `HandlerMutableState` literal (lines 1735-1745), the channel creation before the `Self` literal, and the `Self` literal (lines 1758-1783); after the review remediation, only the `Self` literal.
  - `spawn_event_bridges` (lines 2080-2255): one call starting the new bridge, after line 2254.
  - New methods inserted after line 2255, before `forward_to_raw_subscriptions` (line 2257): the connectivity watcher bridge, the per-node watch, and the helper that starts watching a node and returns its kept value. The review remediation moved them to `node_availability.rs`, so none remains.
  - `shutdown_all_sessions` (lines 2493-2508): one statement firing the stop signal.
  - `handle_command` (lines 2670-2707), review remediation: the result send (line 2702), which stamps `IcdStateData` replies with the request's node ID.
  - `build_commissioned_node_data` (lines 2906-3155): only the `available` computation (lines 3130-3135). Not steps 1 to 4 (ticket 34) and not steps 5 and 6.
  - `compute_icd_state` (lines 5816-5881): only the real-node result (lines 5872-5880): `awake` (line 5877) from the node's connectivity. The Test Node branch (lines 5817-5841) stays.
  - Not touched: `collect_all_nodes` (lines 3157-3196), `cmd_remove_node` (lines 4257-4314), `cmd_update_node` (lines 6222-6366), the commissioning commands, and `server.rs`.
- `crates/rs-matter-ws-controller/src/node_availability.rs` (new, review remediation): the connectivity watcher (`NodeAvailabilityWatcher` and the `NodeAvailabilityHost` trait), `next_node_availability`, and `RECONNECT_ATTEMPTS_KEEPING_AVAILABILITY`, moved from `handler.rs`.
- `crates/rs-matter-ws-controller/src/lib.rs` (review remediation): one private `mod node_availability;` between lines 11 and 12.
- `crates/rs-matter-ws-controller/src/session.rs`, approved for Phase B by the Chief of Staff on 2026-11-10 (no other agent edits it this wave), for the ordering condition (Comments, closing comment): the import after line 21; `SessionError` and `server_error_code` (lines 358-377); new private helpers before `OutboxEntry`; `OutboxEntry` and its `impl` (lines 501-532); `SessionState` (lines 810-836), `close_internal` (line 888), and the `with_config` initializer (line 989); `set_listening_started` (lines 1038-1045); `drain_outbox_to_wire_locked` (lines 1186-1191); `send_reliable`, `send_result_message`, and `send_success` (lines 1219-1253); `send_ordered` (lines 1270-1337); `send_coalescable_with` (lines 1366-1425); `flush_node_updated_for` and `flush_due_node_updates_at` (lines 1470-1567); `deliver_event` (lines 1570-1643); `try_recv_frame` (lines 2014-2043). New methods: `deliver_availability_announcement`, and, from the review remediation, `record_node_availability` and `send_result_message_for_node`.
- `crates/matter-rs-server/tests/node_availability_e2e.rs` (new), using the shared `crates/matter-rs-server/tests/support/mod.rs` ([ticket 36](36-shared-golden-storage-test-harness.md)) read-only. The review remediation appended two tests at its end; ticket 36 owns its helper section near the top this wave.
- Existing tests: none change. Triage found no assertion that depends on the old rule (Comments, "Existing tests").

## Acceptance criteria

Revised at triage on 2026-11-10. The original first criterion (both migrated nodes `available: false` in `start_listening` without a device) and "after `inject_partition`, the node becomes unavailable" cannot pass at `matter-rs@d7d3ae3` without faking reachability (Comments, upstream items U1 and U2); the test drives the Node Subscription through upstream's public liveness and resubscribe API instead. All end-to-end checks run in the new suite on a scratch copy of `fixtures/compat/golden-storage/` with a `VirtualFabricNetwork` and a listening `MatterWsClient`.

- [x] **One transition rule.** `next_node_availability(previous, connectivity)` returns, for literal rows whose expected values come from python-matter-server's code (PMS `device_controller.py#L93`, `#L218-L219`, `#L1287-L1328`, `#L1373`, `#L1661-L1672`, `#L1697-L1710`): `(false, Connecting)` false, `(true, Connecting)` true, `(false, Connected)` true, `(false, SleepingIcd)` true, `(true, Reconnecting 1)` true, `(true, Reconnecting 2)` true, `(true, Reconnecting 3)` false, `(false, Reconnecting 1)` false, `(true, Disconnected)` false.
- [x] **Unavailable from the third failed reconnect.** Migrated node 5 starts `available: true` (at `d7d3ae3` its Node Subscription is `Connected` at startup, U1; the test states this precondition in a comment). Two `trigger_liveness_watchdog()` calls on node 5 leave it `true` with no `node_updated`; the third sends exactly one `node_updated` for node 5 with `available: false`. Then `get_node` serves `false`, `get_nodes` with `only_available: true` returns only node 6, `get_icd_state` reports `available: false`, and `update_node` fails with `UpdateError` (`11`) and "Node 5 is not connected".
- [x] **Available again only once resubscribed.** While node 5 has no device, `resubscribe_with_backoff()` fails and no `node_updated` is sent. After `VirtualCommissionableDevice::pre_commission_for_fabric(<compressed Fabric ID>, 5)` (upstream `virtual_net.rs:659`) and `add_device`, it succeeds and exactly one `node_updated` with `available: true` follows. Then `inject_partition(5)` plus three watchdog calls make node 5 unavailable with one `node_updated`, `resubscribe_with_backoff()` fails while partitioned, and after `heal_partition(5)` it succeeds and node 5 is available again with one `node_updated`.
- [x] **A sleeping LIT ICD stays available.** A node commissioned over `/ws` from a `VirtualCommissionableDevice` with an IP address and `with_icd_support(true)` stays `available: true` after `trigger_liveness_watchdog()` (`SleepingIcd`) with no `node_updated`, and `get_icd_state` reports `available: true` and `awake: false`.
- [x] **No flap on re-establishment.** `resync_icd` on an available node (`Connecting`, then `Connected`) sends no `node_updated`.
- [x] **No older `available` after a newer one** (added by the Chief of Staff for Phase B on 2026-11-10). No client receives an older `available` for a Commissioned Node after a newer one, including from a coalesced or debounced `node_updated` flushed after the immediate announcement; a test proves it. Since the review remediation on 2026-11-10 this also covers the `IcdStateData` replies of `get_icd_state`, `register_icd`, and `unregister_icd`.
- [x] **Test first.** The test is written first and fails at 794b968 (paste the failure into Comments); the triage probe showed node 5 still served `available: true` after `Reconnecting { attempt: 3 }`.
- [x] **No regression.** `e2e_matter_server`, `compat_wire_e2e`, `compat_golden_storage_e2e`, and `ws_session_and_controller_handler` pass with no assertion changed. Nothing under `fixtures/` changes.

## Verification

```sh
cargo test -p matter-rs-server --test node_availability_e2e --test e2e_matter_server --test compat_wire_e2e --test compat_golden_storage_e2e
cargo test -p rs-matter-ws-controller --test ws_session_and_controller_handler
cargo clippy -p rs-matter-ws-controller -p matter-rs-server --all-targets -- -D warnings
rustfmt --edition 2024 --check crates/rs-matter-ws-controller/src/handler.rs crates/matter-rs-server/tests/node_availability_e2e.rs
```

`handler.rs` is shared with tickets 31 and 34 in this wave: fix only this ticket's hunks.

## Notes

- **Severity.** Medium.
- **Not specific to migration.** Migration only makes the flag visible at the first start, because every migrated node is `Operational` before any session exists.
- **Golden set.** `fixtures/compat/golden-storage/expected/nodes.json` does not pin `available`, so the golden set needs no change.
- **matterjs-server.** Its `get_nodes` filters on `available === true` ([research 01](../research/01-matterjs-server-websocket-and-http-contract.md)). Triage read how it computes the flag at `matter-js/matterjs-server@0bd06f2` (Comments, decisions 1, 3, and 4).

## Comments

On 2026-11-10, triage (agent A30, Wave 5, Phase A) at `matter-rs-server@794b968` with upstream `matter-rs@d7d3ae3`. Every line number below is at those commits. PMS is `home-assistant-libs/python-matter-server@8dd49d5` (8.1.2) and MJS `matter-js/matterjs-server@0bd06f2`, as in [research 04](../research/04-python-matter-server-legacy-data-formats.md).

### Decisions

1. **`available` follows the node's Node Subscription through one rule.** A new pure function, `next_node_availability(previous: bool, connectivity: &NodeConnectivity) -> bool`, is the only place that turns upstream `NodeConnectivity` (`subscription.rs:646-661`) into `available`. It applies python-matter-server's rules to upstream's states:

   | `NodeConnectivity` | Next `available` | Source |
   |---|---|---|
   | `Connected { .. }` | `true` | PMS sets it once the subscription succeeds (`#L1373`, `#L1387`) and on a successful resubscription (`#L1317-L1328`) |
   | `SleepingIcd { .. }` | `true` | A LIT ICD between check-ins is reachable by design. MJS counts a registered ICD available until it misses a check-in (`Nodes.ts#L122-L129`). Upstream enters this state only for LIT ICDs on liveness expiry (`subscription.rs:1694-1705`). PMS registers no check-in clients, so it defines nothing here |
   | `Reconnecting { attempt, .. }`, `attempt <= 2` | unchanged | PMS `NODE_RESUBSCRIBE_ATTEMPTS_UNAVAILABLE = 2` (`#L93`) is compared with a 0-based attempt index (`#L1287-L1306`); upstream counts attempts from 1 (`subscription.rs:1707-1714`) |
   | `Reconnecting { attempt, .. }`, `attempt >= 3` | `false` | Same lines: the third resubscription attempt makes the node unavailable |
   | `Connecting` | unchanged | Establishing or re-establishing changes nothing: at startup the value is still `false`, during a resubscription it stays `true`. This avoids a `false`, `true` flap on every `start_subscription`, which passes through `Connecting` (`subscription.rs:1550`, `1582-1585`), for example from `resync_icd` or `enable_auto_subscription` |
   | `Disconnected` | `false` | No Node Subscription (PMS `_node_offline`, `#L1697-L1710`) |

2. **Startup and new nodes start unavailable.** The handler keeps the last served or announced value per node. A node without one starts from `previous = false`, so it is served `true` only once its Node Subscription reports `Connected` or `SleepingIcd`, as PMS marks every node unavailable at startup until its subscription is set up (`#L218-L219`). There is no separate startup flag. A node whose handle cannot be read is `false`; the lifecycle test goes, because every Commissioned Node is `Operational` and that test hid connectivity.
3. **`--disable-auto-subscription` uses the same rule.** Without a server-held Node Subscription (ADR-0002 Guardrail 3), a node is `Disconnected` and so unavailable, until `enable_auto_subscription` (`handler.rs:5440-5482`) or `resync_icd` (`6051-6070`) establishes one. A client's own `subscribe` (`handle_subscribe_command`, `5308-5414`) or `read` does not change it, because neither touches the server's Node Subscription. MJS applies its connection-state rule under the flag too (`autoSubscribe: !this.#autoSubscriptionDisabled`, `ControllerCommandHandler.ts#L2036`; "Without auto subscription a node is usually not connected", `#L1084`), and its `update_node` refuses a node that is not available (`#L2767-L2769`). At `d7d3ae3` upstream subscribes every stored and every new node anyway (U1, U4), so under the flag nodes stay available until upstream honors it.
4. **`node_updated` goes out at once on each change, and only then.** When a node's value changes, the connectivity watcher broadcasts `node_updated` built by `build_commissioned_node_data` through `broadcast_event`, so each WebSocket Session gates it on `start_listening` and coalesces it latest-wins per node (`session.rs:475-484`). It does not go through `schedule_node_updated` (2 s debounce, 10 s at most). A node's first observed state is not announced, because `start_listening`, `get_nodes`, and `node_added` already serve it. PMS signals `NODE_UPDATED` on each change (`#L1326-L1328`, `#L1669-L1670`). MJS sends availability changes within the same tick (`WebSocketControllerHandler.ts#L511-L538`, `#L613-L618`), not through its structure-change debounce.
5. **One served value, no race.** Only a node's watch changes its kept value. `build_commissioned_node_data` serves the kept value; for a node without one, it first starts the node's watch (takes `watch_connectivity()`, marks the current state seen, keeps `next_node_availability(false, state)`, and hands the receiver to the watcher) and serves that value. So no value is served without a watch that announces its next change. This covers a `start_listening` that runs before the watcher has listed the nodes, and the `node_added` of a node whose `NodeEvent::Commissioned` the watcher has not handled yet.
6. **`get_icd_state`.** `available` reports the node's value. `awake` is `true` only while the Node Subscription is `Connected`, so `false` in `SleepingIcd`. Today `awake` copies `available` (`handler.rs:5877`), and the probe below saw a sleeping LIT ICD reported `awake: true`. MJS reports the ICD client's `awake` and `available` separately (`ControllerCommandHandler.ts#L2580-L2608`).
7. **Consumers need no change.** `collect_all_nodes` (`only_available`, `handler.rs:3181`), `cmd_update_node` ("Node ... is not connected", lines 6242-6248), and `compute_icd_state` read `build_commissioned_node_data`'s value. Test Nodes keep their dump's `available`. No stored format changes.

### Rejected alternatives

- **Keeping `|| lifecycle_state == Operational`.** Every Commissioned Node is `Operational`, so it never reports an unreachable node.
- **Unavailable on any `Reconnecting`** (the ticket's proposal). One missed report would flap Home Assistant entities; neither reference server does that.
- **Available on every `Reconnecting`** (MJS, `Nodes.ts#L122-L129`). MJS relies on a terminal `WaitingForDeviceDiscovery`. Upstream has no terminal state after `Reconnecting` (U3), so an unplugged device would stay available.
- **A stateless rule with `Connecting` unavailable.** It flaps on every resubscription and on `resync_icd`.
- **Waiting for a first report after startup** (MJS `awaitFirstReport`, `Nodes.ts#L68-L79`, `#L131-L137`). `Connected` already means an established subscription (`subscription.rs:649-653`), and at `d7d3ae3` nothing delivers reports outside tests, so every node would stay unavailable and `update_node` would refuse all of them.
- **A reachability probe or resolve gate of the server's own** (for example `discover_operational` before counting a node available). It sends traffic no client asked for (against ADR-0002 Guardrail 3) and duplicates the liveness and resubscription that the upstream Node Subscription owns (ADR-0004; upstream ticket `matter-js-parity/18`). At `d7d3ae3` it would also test only facade artifacts: `discover_operational_impl` falls back to the stored `last_known_addresses` (`actor.rs:826-849`), so it resolves every node commissioned here and no migrated node in production.
- **`schedule_node_updated` for availability.** It stores the `MatterNodeData` when scheduled, so a debounced frame could carry an outdated `available` after a newer one. It also delays the change by up to 10 s, and ADR-0002 Guardrail 3 reserves the debounce for structure and BasicInformation updates.
- **Unavailable on a BasicInformation `ShutDown` event** (PMS `#L1267-L1271`). Deferred: without an upstream resubscription loop (U2), the `false` would stick.
- **Gating `device_command`, `read_attribute`, `write_attribute`, and `open_commissioning_window` on availability with `NodeNotReady`** (PMS `#L489`, `#L700`, `#L741`, `#L809`). A separate wire behavior change; out of scope (candidate ticket).
- **Keying `TimeSyncManager`'s reconnect sync and the Custom Cluster Poller on availability** (ADR-0004 Guardrail 3; `ControllerTimeSyncConnector::node_connected`, `handler.rs:1328-1333`). Follow-up candidates; out of scope.
- **A new `WebSocketControllerSnapshot` field for the watcher.** The tests do not need it, and it would change a `deny_unknown_fields` diagnostic schema.

### Harness: nodes reach `Connected` with or without a device

Yes, every one does.

- `MatterControllerBuilder::build()` calls `start_subscription` for every stored `Operational` node (`controller.rs:254-263`). Startup step 5 runs it after the step 3 migration and before the handler exists (`server.rs:753`, `818`, and `970`).
- `start_subscription` (`subscription.rs:1949-1966`) checks reachability only with `read_basic_vendor_id`, which the ExchangeActor answers from the ControllerStore (`actor.rs:631-685`). `activate_subscription` then sets `Connecting` and `Connected` (`subscription.rs:1543-1593`). Commissioning ends the same way before it emits `NodeEvent::Commissioned` (`commissioning.rs:1566-1579`).
- Nothing leaves `Connected` by itself: `check_liveness_timeout` (`subscription.rs:1684-1734`) runs only from `trigger_liveness_watchdog()` (`2011-2032`), and `inject_partition` (`virtual_net.rs:984-995`) only empties the virtual network's `discover_operational` answer (`1330-1360`).
- Probe at `794b968`, in an isolated `git archive` copy at `/home/gp/Projects/matter-rs-server-a30probe` with its own target dir (deleted afterwards; upstream clean at `d7d3ae3`), on golden storage with an empty virtual network:
  - nodes 5 and 6 were `Connected { subscription_id: 1, .. }` with `report_count: 0` and served `available: true`;
  - `inject_partition(5)` left node 5 `Connected`, and `read_basic_vendor_id` still answered `65521`;
  - three `trigger_liveness_watchdog()` calls gave `Reconnecting { attempt: 1 }` to `{ attempt: 3 }`, each seen by `watch_connectivity()`, and node 5 was still served `true`;
  - `resubscribe_with_backoff()` failed with `Discovery(Timeout)` without a device and while partitioned, and succeeded (`Connected { subscription_id: 2, .. }`) after `pre_commission_for_fabric` and `add_device`;
  - a node commissioned over `/ws`, then partitioned, still resolved through its stored address;
  - a node commissioned from `with_icd_support(true)` went `SleepingIcd { last_check_in_counter: 0 }`, and `get_icd_state` served `available: true` and `awake: true`.
- So the original first criterion cannot pass at `d7d3ae3` without faking reachability, and `inject_partition` alone changes nothing. The revised criteria drive the Node Subscription through upstream's public API, as upstream's own loop will once U1 and U2 are fixed; the startup case can be added then.

### Wiring site of the connectivity watcher

- **Where it starts.** A new private bridge started by `spawn_event_bridges` (`handler.rs:2080-2255`) beside bridges 1 to 5, so it starts in `WebSocketControllerHandler::new` (lines 1665-1793, call at line 1791): in the server at startup step 10 (`server.rs:970`), after the migration and `build()`, and in the `ws_session_and_controller_handler` suite through `build_test_controller_and_handler`. Like the other bridges it needs a Tokio runtime (lines 2081-2083).
- **How it learns about nodes.** It subscribes to `controller.subscribe_node_events()` before it lists `controller.nodes()`, so no node falls between the two. `NodeEvent::Commissioned` starts a node's watch (idempotent with the start in decision 5). `NodeEvent::Decommissioned`, emitted after the purge (`admin.rs:1318-1320`), aborts the node's watch and drops its kept value. `RecvError::Lagged` re-lists and reconciles; `Closed` ends the bridge. A node's watch also ends when `changed()` fails because `purge_node_subscription_state` dropped the sender, and it never calls `watch_connectivity()` or `connectivity()` for that node again (U5).
- **How it stops.** The handler owns a stop signal that `shutdown_all_sessions()` (lines 2493-2508) fires and that closes when the handler is dropped; `MatterServer::stop()` already calls `shutdown_all_sessions()` (`server.rs:1430`). The node watches belong to a `tokio::task::JoinSet` that the bridge task owns, so they end with it, and the tasks hold `Weak<Self>` like the other bridges. Channel closure alone would not stop them: the watch senders live in upstream's process-wide registry (`subscription.rs:1764-1799`) until the controller's authority is dropped.

### Existing tests

No assertion changes. Every node in today's suites stays `Connected` (commissioned over the virtual network, or migrated and connected by `build()`), no test moves one out, and decision 1 keeps `resync_icd` silent, so the watcher sends nothing. Checked and unchanged:

- `e2e_matter_server.rs`: `e2e_commissioning_attributes_commands_dedup_custom_clusters_and_test_nodes` (line 683), `e2e_ble_proxy_websocket_handshake_and_btp_device_commissioning` (line 1228), and `e2e_two_step_ota_upload_http_statuses_and_node_firmware_update` (`update_node`, lines 1480-1490). Lines 809 and 1652 are input JSON.
- `compat_wire_e2e.rs`: `e2e_ble_proxy_base64_fields_interoperate_with_an_independent_rfc4648_peer` (line 959).
- `ws_session_and_controller_handler.rs`: `all_44_api_commands_over_virtual_fabric_network_and_test_nodes` (`only_available`, lines 840-847; `get_icd_state`, lines 1087-1094; `resync_icd`, lines 1105-1111; `update_node`, lines 1171-1181).
- `compat_golden_storage_e2e.rs`: `golden_storage_migration_serves_committed_server_info_nodes_and_legacy_data_store_name`, because `expected/nodes.json` does not pin `available`.
- `legacy_octet_string_migration_e2e.rs` (lines 146, 187, and 542) and `config_legacy_and_loaders.rs` (lines 601, 1066, 1323, and 1347) hold `available` only in Legacy Data Store input.

### Proposed doc text

For the docs pass after the wave. Nothing for `spec.md`, `GLOSSARY.md`, `docs/deployment.md`, or ADR-0004, which states no availability rule.

ADR-0002, Architectural Guardrail 1, `MatterNodeData` bullet: replace "`available`," with "`available` (whether the node's Node Subscription is established, as the 2026-11-10 availability amendment at the end of this ADR defines),".

ADR-0002, new section at the end. In the ADR, link "ticket 30" to `../../.scratch/matter-rs-server/issues/30-migrated-nodes-reported-available-at-startup.md`; the quote below leaves the link out, because the same relative path does not resolve from this ticket:

> ## Amendment (2026-11-10): `available` Follows the Node Subscription
>
> On 2026-11-10 we decided what `MatterNodeData.available` means (ticket 30), which Architectural Guardrail 1 listed without defining. Until then the server served `available: true` for every Commissioned Node whose lifecycle state was `Operational`, which every Commissioned Node is, so the flag never depended on reachability and no change of it was announced. The wire format, schema version 14, and everything else in this ADR stand.
>
> - **Decision**: `available` follows the node's `rs-matter-controller` Node Subscription (`NodeConnectivity`) through one transition function, `next_node_availability` in `crates/rs-matter-ws-controller/src/handler.rs`, which applies python-matter-server 8.1.2's rules: `Connected` makes a node available, and so does `SleepingIcd`, the state of a LIT ICD between check-ins; `Reconnecting` keeps the previous value for its first two attempts and makes the node unavailable from the third on; `Connecting` keeps the previous value; `Disconnected` makes it unavailable. Every Commissioned Node starts unavailable, at startup and when commissioned, until its Node Subscription first reports `Connected` or `SleepingIcd`. A connectivity watcher, started with the other event bridges of `WebSocketControllerHandler` and stopped with its sessions, keeps each node's value and broadcasts `node_updated` at once, outside the 2-second debounce, whenever the value changes; it does not announce a node's first observed state, which `start_listening`, `get_nodes`, and `node_added` already serve. `get_nodes` with `only_available`, `update_node` (which refuses an unavailable node with "Node ... is not connected"), and the `available` of `get_icd_state` use the same value, and the `awake` of `get_icd_state` is `true` only while the Node Subscription is `Connected`. With `--disable-auto-subscription` the same rule holds: a node without a server-held Node Subscription is unavailable until `enable_auto_subscription` establishes one, and a client's own `read` or `subscribe` does not change that. Test Nodes keep the `available` value of their imported dump.
> - **Rationale**: python-matter-server marks every node unavailable at startup until its subscription is set up, available when the subscription succeeds, and unavailable on the third failed resubscription attempt (`NODE_RESUBSCRIBE_ATTEMPTS_UNAVAILABLE = 2`), and announces each change as `node_updated`. matterjs-server also derives the flag from the node's connection state, counts a registered ICD available until it misses a check-in, refuses `update_node` for a node that is not available, and sends an availability change within the same tick. Home Assistant marks a device unavailable from this flag. Rejected: the lifecycle test (it never reports an unreachable node); unavailable on any `Reconnecting` (one missed report would flap entities, which neither reference server does); available on every `Reconnecting`, as matterjs-server does (`rs-matter-controller` has no terminal unreachable state after `Reconnecting`, so an unplugged device would stay available); waiting for a first report after startup (`Connected` already means an established subscription); a reachability probe of the server's own (traffic no client asked for, and a second liveness check beside the one the Node Subscription owns); and the 2-second `node_updated` debounce (it would delay the flag by up to 10 seconds and could resend an outdated value).
> - **Enforcement**: `crates/matter-rs-server/tests/node_availability_e2e.rs` starts a Matter Server on a scratch copy of `fixtures/compat/golden-storage/`, drives the Node Subscriptions of migrated node 5 and of a commissioned LIT ICD through the public liveness and resubscription API of `rs-matter-controller` (`trigger_liveness_watchdog`, `resubscribe_with_backoff`) with and without a `VirtualCommissionableDevice` and under `inject_partition`, and pins `available` in `get_node`, `get_nodes` with and without `only_available`, and `get_icd_state`, the `update_node` refusal, exactly one `node_updated` per change, and none for a re-established subscription (`resync_icd`). It also checks `next_node_availability` against a table whose expected values come from python-matter-server's code (`matter_server/server/device_controller.py` at `8dd49d5`).
> - **Consequences**: A client can see `available` change in a `node_updated` that changes no attribute. At `matter-rs@d7d3ae3`, `rs-matter-controller` establishes every stored node's Node Subscription in `MatterControllerBuilder::build()` without contacting the device and runs no liveness timer, so a node that cannot be reached is still served available until the upstream Node Subscription reports otherwise (the upstream items of ticket 30); this server needs no change when upstream fixes that. Once upstream honors `--disable-auto-subscription`, `update_node` refuses a node under the flag until `enable_auto_subscription` for it, as matterjs-server does.

### Upstream items

For the Chief of Staff to turn into upstream issue text; upstream stays read-only here. Upstream ticket `matter-js-parity/18` (open, blocked by 01, 06, and 07) already asks how Node Subscription should sit on real `ImClient` subscriptions, with the `max_interval` watchdog and resubscription with backoff, and states that it has only consumed simulated reports. It does not name U1 to U5 or their effect on consumers.

- **U1. A Node Subscription reports `Connected` without contacting the device.** `start_subscription` (`subscription.rs:1949-1966`) checks reachability only with `read_basic_vendor_id`, which the ExchangeActor answers from the ControllerStore (`actor.rs:631-685`), and `MatterControllerBuilder::build()` runs it for every stored `Operational` node (`controller.rs:254-263`). Every stored node is therefore `Connected` before any consumer exists (probe: golden nodes 5 and 6, `report_count: 0`, no device), and no consumer can tell an unreachable node at startup.
- **U2. No liveness timer and no resubscription loop.** `check_liveness_timeout` (`subscription.rs:1684-1734`) runs only from `trigger_liveness_watchdog()` (lines 2011-2032), and nothing waits `LivenessTimeoutOutcome::backoff_delay` and calls `resubscribe_with_backoff()` (lines 2036-2049). `inject_partition` (`virtual_net.rs:984-995`) only empties the virtual network's `discover_operational` answer (lines 1330-1360), and `discover_operational_impl` (`actor.rs:826-849`) then falls back to the stored `last_known_addresses`, so a partitioned commissioned node still resolves (probe).
- **U3. No terminal unreachable state.** `Reconnecting { attempt }` grows without bound and nothing moves a node to `Disconnected`, and no missed ICD check-in is detected, so a dead LIT ICD stays `SleepingIcd`, which ticket 30 serves as available. matter.js reports `WaitingForDeviceDiscovery` in both cases.
- **U4. `--disable-auto-subscription` cannot be honored.** `MatterControllerBuilder` has no option to skip the subscriptions of U1, and the only way to end a Node Subscription, `purge_node_subscription_state` (`subscription.rs:1843-1861`), also drops the node's Attribute Cache. Stored nodes are therefore subscribed under the flag (ADR-0002 Guardrail 3), and `disable_auto_subscription` cannot end the server's subscription.
- **U5. Reading connectivity re-creates purged state.** `CommissionedNode::connectivity()` and `watch_connectivity()` (`subscription.rs:1893-1921`) call `node_subscription()` (lines 1873-1889), which inserts a new `NodeSubscription` for a node that `decommission_node` purged (`admin.rs:1318-1320`). A consumer must not call them after `NodeEvent::Decommissioned`.
- **U6. Coordination, not a defect.** At about 17:44 on 2026-11-10 the upstream checkout held uncommitted changes in six files (`btp.rs`, `discovery.rs`, `subscription.rs`, `virtual_net.rs`, `tests/actor_discovery_and_btp.rs`, and `tests/subscription_and_clusters.rs`, 1021 lines added and 11 removed); by 18:03 it was clean at `d7d3ae3` again. Builds of this workspace in that window compiled against those changes. Worth recording in the next Schedule 6 run.

### Regions of other agents

None needed. Beyond the literal text of the plan's row for A30 (the `available` computation and the watcher), this ticket adds the `awake` line of `compute_icd_state` (lines 5872-5880) and the `NodeLifecycleState` import (line 39); the plan gives neither to another agent, and tickets 31 and 34 do not list them.

On 2026-11-10, implementation (agent A30, Wave 5, Phase B) on top of `matter-rs-server@794b968`, closing this ticket.

**What the fix does not change at `matter-rs@d7d3ae3`.** An unreachable node still reads as available in practice until upstream items U1 to U3 land. Upstream connects every stored node's Node Subscription in `MatterControllerBuilder::build()` without contacting the device (U1), runs no liveness timer or resubscription loop (U2), and has no terminal unreachable state (U3), so nothing moves an unreachable node out of `Connected`. This ticket makes `available` follow the Node Subscription, announces every change, and keeps each client's view in order. Clients see a change only when the Node Subscription changes, which today happens only through upstream's public API (`trigger_liveness_watchdog`, `resubscribe_with_backoff`), as the tests drive it. The map must not say more than that.

**Files changed.** Line numbers are at `794b968`; the File ownership section lists every region.

- `crates/rs-matter-ws-controller/src/handler.rs`, only the regions approved at triage:
  - new free items at line 1661: `RECONNECT_ATTEMPTS_KEEPING_AVAILABILITY` (`2`), `pub fn next_node_availability(previous: bool, connectivity: &NodeConnectivity) -> bool`, and the `NodeConnectivityWatch` alias;
  - `HandlerMutableState`: `node_availability: BTreeMap<u64, bool>`, the value last served or announced per node;
  - `WebSocketControllerHandler`: `node_availability_stop` (a `tokio::sync::watch::Sender<bool>`) and the unbounded channel of node watches (`node_availability_watch_tx`, `node_availability_watch_rx`), set up in `new()`;
  - `spawn_event_bridges`: bridge 6, `spawn_node_availability_bridge`, with the new methods `watch_listed_nodes`, `watch_node`, `watch_node_connectivity`, `apply_node_connectivity`, `kept_availability`, `forget_node_availability`, and `kept_node_availability`;
  - `shutdown_all_sessions`: fires the stop signal;
  - `build_commissioned_node_data`: `available` is `kept_node_availability(&node)`, or `false` when the node handle cannot be read;
  - `compute_icd_state`: `awake` is `true` only while the Node Subscription is `Connected`;
  - the `use` block keeps `NodeLifecycleState`, because ticket 34's `is_migrated_node` uses it.
- `crates/rs-matter-ws-controller/src/session.rs`, approved for this wave by the Chief of Staff: the ordering guarantee below, with the new `pub fn deliver_availability_announcement` and `SessionError::InvalidAvailabilityAnnouncement` (mapped to `InvalidArguments`). Every existing public method keeps its signature, and `send_coalescable_with` still coalesces latest-wins in place.
- `crates/matter-rs-server/tests/node_availability_e2e.rs` (new, 11 tests). No existing test, fixture, or manifest changed.

**Ordering (no client receives an older `available` after a newer one).**

- Each WebSocket Session keeps an availability record per Commissioned Node. The connectivity watcher updates a node's kept value and calls `deliver_availability_announcement` on every session in one step under the handler state lock. So each session records the new value before any `MatterNodeData` built afterwards can reach it.
- Every frame that carries a Commissioned Node's `MatterNodeData` takes `available` from the session's record at the moment it enters the wire buffer:
  - `node_added` and `node_updated` from any producer; queued ones are kept as `OutboxEntry::NodeData` and serialized at drain time;
  - the 2 s debounce and its flush ahead of `endpoint_added`;
  - in-place coalescing;
  - command results through `send_result_message`, which bypass the outbox.
- The wire buffer is first in, first out, and only announcements move the record, so a node's values reach the client in announcement order.
- While the `start_listening` gate is closed, the session holds the latest announcement per node and sends it when the gate opens, so a change between the `start_listening` snapshot and the gate opening is not lost.
- A session records a node's first value from its first frame. That value is current, because events stay gated until the `start_listening` result has recorded every node. Test Nodes are left alone.
- Proof:
  - `session_never_sends_an_older_available_after_a_newer_one_under_random_interleavings`: four seeds of 2,000 random steps each. The steps mix announcements, producers with old values, the debounce and its flushes, `endpoint_added`, results, `node_added`, and switches between `Direct` and `Queued`. The test checks that the received values read as a non-decreasing walk over the announcements and that the client ends on the last announcement.
  - three deterministic session tests;
  - the end-to-end `a_debounced_node_updated_never_delivers_an_older_available_after_a_newer_one`.
  - Bite check, in the private pinned copy only: with the alignment disabled, these five tests failed ("seed 0x5eed0001: an older available followed a newer one").
- One reply is not covered: `get_icd_state`. Its `available` and `awake` are read without an await before the reply is sent, but the reply names no node, so the session cannot align it. A reply that races an announcement on another thread can still carry the previous value. Closing this needs either the node ID in the reply or alignment in `handle_command`, which is not this ticket's region.

**Test-first failure.** Pinned run on 2026-11-10 at 18:43, `matter-rs@d7d3ae3` (pinned), private target dir, on a copy of the tree before the fix. `cargo test -p matter-rs-server --test node_availability_e2e`:

```text
test resync_icd_on_an_available_node_sends_no_node_updated ... ok
test a_debounced_node_updated_never_delivers_an_older_available_after_a_newer_one ... FAILED
test migrated_node_is_available_again_only_once_resubscribed_also_after_a_partition ... FAILED
test migrated_node_turns_unavailable_from_the_third_failed_reconnect_and_ota_refuses_it ... FAILED
thread 'sleeping_lit_icd_stays_available_and_is_reported_not_awake' panicked at crates/matter-rs-server/tests/node_availability_e2e.rs:347:5:
assertion `left == right` failed
  left: Bool(true)
 right: Bool(false)
thread 'migrated_node_turns_unavailable_from_the_third_failed_reconnect_and_ota_refuses_it' panicked at crates/matter-rs-server/tests/node_availability_e2e.rs:100:17:
no node_updated for node 5 within 5s
test result: FAILED. 1 passed; 4 failed; 0 ignored; 0 measured; 0 filtered out; finished in 7.73s
```

The other two failures panicked at the same line 100. The upstream log of that run showed `transitioning to Reconnecting node_id=5 attempt=3`, and `get_icd_state` served `awake: true` for a sleeping LIT ICD. The rule-table and session tests were added with the API they test.

**Pinned results.** `matter-rs@d7d3ae3` (pinned), clean, on a fresh copy of the tree with the fix taken at 19:06 on 2026-11-10, with a fresh private target dir (`CARGO_TARGET_DIR=$P/target-a30`):

- `cargo test -p matter-rs-server --no-fail-fast`:
  - `node_availability_e2e`: 11 passed;
  - `e2e_matter_server`: 12 passed;
  - `compat_wire_e2e`: 5 passed;
  - `compat_golden_storage_e2e`: 2 passed, 1 ignored (the fixture generator);
  - `compat_golden_storage_credential_readiness_e2e`: 4 passed;
  - `compat_empty_ca_smoke`: 3 passed, 1 ignored;
  - `epoch_wire_parity_e2e`: 3 passed;
  - `legacy_float_migration_e2e`: 3 passed;
  - `legacy_migration_fidelity_e2e`: 6 passed;
  - `legacy_octet_string_migration_e2e`: 2 passed;
  - `migrated_node_attributes_e2e`: 2 passed;
  - `second_instance_store_lock_e2e`: 4 passed;
  - the library unit tests: 2 passed;
  - `cli_dashboard_and_logging`: 9 passed, 1 failed. The failure is `prepare_unix_socket_path_handles_missing_stale_active_and_regular_files`, at its own `UnixListener::bind` (`path must be shorter than SUN_LEN`). The scratch socket path in the pinned copy is 117 bytes, longer than the 108 that a Unix socket path allows, so the test cannot pass from that directory. It passes in the shorter live tree, this ticket touches neither the test nor the code under it, and ticket 39 tracks the failure.
- `cargo test -p rs-matter-ws-controller --no-fail-fast`: every target passed:
  - unit tests: 2;
  - `ble_proxy_and_ota_upload`: 8;
  - `codec_and_custom_clusters`: 12;
  - `compat_persisted_formats`: 7;
  - `compat_wire_formats`: 9, 1 ignored;
  - `config_legacy_and_loaders`: 7;
  - `services_thread_testnodes_and_camera`: 16;
  - `ws_session_and_controller_handler`: 10, unchanged.
- `cargo test -p rs-matter-ws-client --no-fail-fast`: `dependency_guardrails` 30, `repo_guardrails` 21, and `ws_client_wire_models` 9 passed.
- `cargo clippy -p rs-matter-ws-controller -p matter-rs-server --all-targets -- -D warnings`: clean.
- `rustfmt --edition 2024 --check` on `handler.rs` (formatted by hand, shared), `session.rs`, and the new suite: clean.
- An earlier pinned run at 18:59 gave the same results for the suites it ran.
- One run is not quoted: a run at 19:05 that reused the copy of the bite check. `rsync -a` had restored `session.rs` with its older timestamp, so Cargo kept the bite's build. That copy and its target dir were deleted, and the run above started from scratch.
- Runs in the live tree (upstream `main` at `1d2b70d` and later, with uncommitted changes) are unverified iterations and back no claim here.

**Upstream `e16d2f4` (`cos/2026-11-10-fix-subscription`), read-only.**

- `git diff d7d3ae3 e16d2f4 -- subscription.rs virtual_net.rs` changes none of the APIs the watcher and the tests use: `watch_connectivity`, `connectivity`, `trigger_liveness_watchdog`, `resubscribe_with_backoff`, `start_subscription`, `purge_node_subscription_state`, `NodeConnectivity`, `inject_partition`, `heal_partition`, and `pre_commission_for_fabric`.
- What `e16d2f4` does change:
  - it adds the public field `rejected_report_records` to `ReportChunkOutcome` and `SubscriptionSnapshot` (no code here builds either struct with a literal);
  - it skips and counts an invalid report record instead of aborting its chunk;
  - in `virtual_net.rs`, it only adds validation to `VirtualProtocolTraceEntry`.
- Upstream `main` at `da137b7` changes none of these APIs either.

**Deviations from triage.**

- `session.rs` was edited, as the Chief of Staff approved for the ordering condition.
- `NodeLifecycleState` stays imported.
- `send_result_message` now serializes under the session lock, so that it reads the record and enters the wire buffer in one step.
- `get_icd_state` is outside the ordering guarantee, as described above.

**Open questions.**

1. The 2 s debounce has no caller in production. `schedule_node_updated` is called only by tests, and nothing calls `flush_due_node_updates` periodically, so the debounce flushes only ahead of `endpoint_added`. This predates this ticket; the debounce is now safe for `available` either way.
2. Should `get_icd_state` replies be aligned too (see above)?
3. Docs pass, addendum to the proposed ADR-0002 amendment.
   - Add to its Decision: "Every WebSocket Session records the latest announced `available` of each Commissioned Node and gives it to every frame that carries the node's `MatterNodeData` (`node_added` and `node_updated` from any producer, the debounce, outbox coalescing, and command results) when the frame reaches the wire buffer, and holds announcements while the `start_listening` gate is closed, so no client receives an older value after a newer one; `get_icd_state` replies, which name no node, are not aligned."
   - Add to its Enforcement: "`session_never_sends_an_older_available_after_a_newer_one_under_random_interleavings` checks the ordering over random interleavings."

On 2026-11-10, review remediation (agent A30, Wave 5) of the dual-axis review of the wave, on top of `matter-rs-server@794b968` with upstream `matter-rs@d7d3ae3` (pinned). It answers the five review items; the closing comment above still holds except where this comment says otherwise.

**1. A change whose `node_updated` cannot be built is no longer dropped.**

- What changed: when the watcher cannot build the `node_updated` that announces a change, it still keeps the new value. Every WebSocket Session records the value without a frame (new `WebSocketSession::record_node_availability`). Then a warning names `node_id`, the new `available`, and the error (`WatchedNodes::apply` in `node_availability.rs`).
- So the handler serves the new value, and every session's availability record gives it to every later frame that carries the node: a later `node_updated` from any producer, `get_node`, `get_nodes`, `start_listening`, and `IcdStateData` replies. No frame serves the stale value.
- Why this choice. The build fails only when the node's stored record cannot be read: a storage error, or the node removed in between. The alternatives were rejected:
  - A `node_updated` without the node's `MatterNodeData` would wipe the node's attributes in clients, which replace a node's data with each `node_updated`.
  - Retrying the build repeats the failing store read, and a removed node gets `node_removed` anyway. Until a retry succeeded, every session would keep serving the old value.
  - Keeping the old value (the Phase B behavior) serves it in every later frame although the Node Subscription changed.
- The cost: such a client learns the new value from the next frame that carries the node, not at once. The warning says why.

**2. `kept_node_availability` is now `NodeAvailabilityWatcher::watch_and_read`.**

- `build_commissioned_node_data` still starts a watch for a node that the watcher has not reached yet, and a comment at the call site says why.
- The watcher covers every node only eventually:
  - after its first listing, a task that awaits `MatterController::nodes()`;
  - after `NodeEvent::Commissioned`, which it receives while the commissioning command, running at the same time, builds the node's result and `node_added` right after commissioning;
  - after it re-lists on a lagged event stream.
- Without the watch in the build, such a node would be served in one of two ways:
  - with a default `false`, corrected by an extra `node_updated`, whereas python-matter-server's `node_added` carries `available: true`;
  - with a value that no watch backs, so a change in between would go unannounced.

**3. The availability record in `session.rs`.**

- `NodeAvailabilityRecord` replaces the bare `BTreeMap<u64, bool>`. It has `announce`, and `align`, which records a node's first value.
- `OutboxEntry::NodeData { event, delivery }` takes `NodeDataDelivery::{Pinned, Coalescable { key }}`, with the constructors `coalescable` and `node_updated`, instead of `Option<String>`.
- `availability_sites` is now the one walk over payload shapes and returns a JSON pointer per site. `align_node_availability` patches through those pointers, so `visit_commissioned_node_data` and `patch_commissioned_node_data` are gone.

**4. The watcher moved to its own module, `crates/rs-matter-ws-controller/src/node_availability.rs`.**

- The module is private and declared in `lib.rs`.
- `NodeAvailabilityWatcher` owns the kept values, the stop signal, and the start-watching channel. The handler implements `NodeAvailabilityHost` (`controller`, `node_updated`, `for_each_session`).
- `handler::next_node_availability` and `handler::RECONNECT_ATTEMPTS_KEEPING_AVAILABILITY` stay public through a `pub use`. The public API is unchanged except for the two new `WebSocketSession` methods of items 1 and 5.
- Behavior is unchanged, but the kept values moved from the handler's state lock to the watcher's own lock. An announcement holds that lock while it delivers to every session under the handler's state lock. The lock order is kept values, then handler state, then session; nothing takes them in another order. So, as before, no `MatterNodeData` built after the change carries the old value before every session has recorded the new one.

**5. `IcdStateData` replies are aligned.**

- `handle_command` stamps the replies of `get_icd_state`, `register_icd`, and `unregister_icd` with the request's node ID. `WebSocketSession::send_result_message_for_node` aligns their `available` like every other frame.
- The change was small, so the ordering criterion stays ticked, with a note. The residual named in the closing comment above (open question 2) is closed.
- `awake` is not aligned: it stays what the Node Subscription reported when the reply was computed.

**Tests** (two, appended at the end of `node_availability_e2e.rs`):

- `a_change_whose_node_updated_cannot_be_built_is_logged_and_still_reaches_later_frames`, on a current-thread runtime so that `support::EventCapture` sees the watcher:
  - Node 5's stored record is removed between its second and third missed report. The third is driven on the Node Subscription itself, because `trigger_liveness_watchdog()` reads the record.
  - The test expects no `node_updated` and exactly one warning, with `node_id` 5 and the error "Node 5 does not exist".
  - A `node_updated` built before the change then reaches the client with `available: false`.
- `an_icd_state_reply_carries_the_available_last_announced_to_its_session`:
  - A session has recorded an announcement (`false`) that the handler's kept value (`true`) has not reached. That is the race of a reply with an announcement.
  - `handle_command` with `get_icd_state` for node 5 computes `true` and sends `false`.

**Test-first failure.** Pinned run on 2026-11-10 at about 20:31 (`scripts/run-with-pinned-upstream.sh --upstream d7d3ae3 --name a30-fix --keep-target`), upstream `d7d3ae303dba` (pinned clone, clean), on the working tree with the new tests and the code before this remediation. `cargo test -p matter-rs-server --test node_availability_e2e`:

```text
test an_icd_state_reply_carries_the_available_last_announced_to_its_session ... FAILED
test a_change_whose_node_updated_cannot_be_built_is_logged_and_still_reaches_later_frames ... FAILED
thread 'an_icd_state_reply_carries_the_available_last_announced_to_its_session' (368639) panicked at crates/matter-rs-server/tests/node_availability_e2e.rs:965:5:
assertion `left == right` failed: the reply carries the announced value
  left: Bool(true)
 right: Bool(false)
thread 'a_change_whose_node_updated_cannot_be_built_is_logged_and_still_reaches_later_frames' (368637) panicked at crates/matter-rs-server/tests/node_availability_e2e.rs:919:5:
assertion `left == right` failed: one warning: []
  left: 0
 right: 1
test result: FAILED. 11 passed; 2 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.37s
```

Its upstream log showed `transitioning to Reconnecting node_id=5 attempt=3`.

**Pinned results.** Taken on 2026-11-10 at about 20:55 with `scripts/run-with-pinned-upstream.sh --upstream d7d3ae3 --name a30-fix` on the working tree with this remediation. Upstream was `d7d3ae303dba889a0a9ab6aba93170f3f9fb2ff1` (pinned clone, clean; upstream `main` at `438b937`), and the script deleted its copy and target dir afterwards.

- `cargo test -p matter-rs-server --test node_availability_e2e --test e2e_matter_server --test compat_wire_e2e`:
  - `node_availability_e2e`: 13 passed;
  - `e2e_matter_server`: 12 passed;
  - `compat_wire_e2e`: 5 passed.
- `cargo test -p rs-matter-ws-controller --test ws_session_and_controller_handler`: 10 passed, unchanged.
- `cargo clippy -p rs-matter-ws-controller -p matter-rs-server --all-targets -- -D warnings`: clean.
- An earlier pinned run of the same commands failed only Clippy (`manual_async_fn` on the handler's `NodeAvailabilityHost::node_updated`), which now uses `async fn`.
- `rustfmt --edition 2024 --check` found nothing to change in:
  - the shared files, formatted by hand: `handler.rs`, `lib.rs` (its own lines), and `node_availability_e2e.rs`;
  - the files owned here, formatted with `rustfmt`: `session.rs` and `node_availability.rs`.
  - Formatting does not depend on upstream.
- In the live tree (upstream `main` at `438b937`, clean, so unverified), `node_availability_e2e` also passed with 13 tests. So the upstream APIs that the new test uses (`node_subscription`, `liveness_timeout`, `check_liveness_timeout`, and `ControllerStore::remove_node`) still exist there.

**Proposed doc text** (the docs pass applied the ADR-0002 availability amendment; amend it again):

- In the Decision's first bullet, replace "`next_node_availability` in `crates/rs-matter-ws-controller/src/handler.rs`" with "`next_node_availability` in `crates/rs-matter-ws-controller/src/node_availability.rs` (public as `rs_matter_ws_controller::handler::next_node_availability`)".
- In the connectivity watcher bullet, after "A connectivity watcher", insert "(`NodeAvailabilityWatcher` in `crates/rs-matter-ws-controller/src/node_availability.rs`)". Append: "When it cannot build a node's `node_updated` (the node's stored record cannot be read), it logs a warning that names the node and the error, keeps the new value, and has every WebSocket Session record the value without a frame, so later frames carry it."
- In the WebSocket Session bullet, replace "`get_icd_state` replies, which name no node, are not aligned." with "the `IcdStateData` replies of `get_icd_state`, `register_icd`, and `unregister_icd`, which do not name the node, are stamped with the request's node ID and aligned as well."
- Append to its Enforcement: "`a_change_whose_node_updated_cannot_be_built_is_logged_and_still_reaches_later_frames` and `an_icd_state_reply_carries_the_available_last_announced_to_its_session` check the warning fallback and the `IcdStateData` alignment."

**Upstream items.** None new. At `matter-rs@d7d3ae3` an unreachable node still reads as available in practice until upstream items U1 to U3 land, as the closing comment above says.

**Open questions.** Open question 1 above (the 2 s debounce has no caller in production) stands; questions 2 and 3 are answered here.
