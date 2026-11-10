# Give the 2 s and 10 s `node_updated` Debounce of ADR-0002 a Production Caller, or Retire It

Status: needs-triage
Type: task
Blocked by: none

Follow [Parallel Work in One Shared Working Tree](../../../docs/agents/parallel-work.md).

## What to build

Found on 2026-11-10 by [ticket 30](30-migrated-nodes-reported-available-at-startup.md): its closing comment ("Open questions", item 1: "The 2 s debounce has no caller in production") found it, and its review remediation comment kept that question open. Line numbers below are at `36c6997`, with upstream `matter-rs@d7d3ae3`.

[ADR-0002](../../../docs/adr/0002-websocket-session-multiplexing-adaptive-backpressure-and-cluster-codec-registry.md) Architectural Guardrail 3 (line 29) says: "Node structure and BasicInformation updates are debounced per node by `2 seconds` up to a `10 second` maximum deferral while subscription reports stream in", and that a pending `node_updated` is flushed ahead of `endpoint_added`. The rule follows matterjs-server's controller-level debounce ([research 01](../research/01-matterjs-server-websocket-and-http-contract.md) section 4.3: `NODE_UPDATE_DEBOUNCE = Seconds(2)` and `NODE_UPDATE_MAX_DEFERRAL = Seconds(10)`, after which it emits `nodeStructureChanged` and any queued `nodeEndpointAdded`). The 2026-11-10 availability amendment of ADR-0002 (lines 90-91) names the debounce too.

The machinery exists, but no production code drives it:

- **Scheduling.** `WebSocketSession::schedule_node_updated` (`crates/rs-matter-ws-controller/src/session.rs:1747-1776`, with `NODE_UPDATED_DEBOUNCE_MS` and `NODE_UPDATED_MAX_DEFERRAL_MS` at lines 24-28) and `WebSocketControllerHandler::schedule_node_updated` (`crates/rs-matter-ws-controller/src/handler.rs:2567-2572`) are called only by tests: `crates/matter-rs-server/tests/node_availability_e2e.rs` (lines 401, 612, 631, and 795) and `crates/rs-matter-ws-controller/tests/ws_session_and_controller_handler.rs` (lines 370-405 in `node_updated_debounce_max_deferral_and_endpoint_added_pre_flush_ordering`, 1627, and 1677).
- **Flushing when due.** `flush_due_node_updates_at` and `flush_due_node_updates` (`session.rs:1856-1886`) are also called only by those two suites. No timer or keepalive tick calls them, so even a scheduled `node_updated` would never be sent when it falls due.
- **Flushing ahead of `endpoint_added`.** `WebSocketSession::deliver_event` (from `session.rs:1953`) flushes a pending `node_updated` ahead of `endpoint_added` (lines 2007-2014, through `flush_node_updated_for`, lines 1785-1854). But `emit_endpoint_added` and `emit_endpoint_removed` (`handler.rs:2574-2598`) have no production caller either: only `node_availability_e2e.rs:411` calls `emit_endpoint_added`, and nothing calls `emit_endpoint_removed`.
- **What production does instead.** The AttributeCache bridge broadcasts every report as `attribute_updated` and schedules no `node_updated` (`handler.rs:2291-2320`). Every production `node_updated` goes out at once through `broadcast_event` (`handler.rs:2552-2557`): Test Node updates (lines 2206-2211), availability changes (ticket 30, lines 1693-1700), `interview_node` (lines 4392-4395), `register_icd` (lines 6138-6141), and `unregister_icd` (lines 6189-6192). A WebSocket Session coalesces a `node_updated` latest-wins per node only when it has to queue it (`send_node_data_event`, `session.rs:1715-1741`).
- **Since when.** No production caller existed when ticket 14 landed the debounce (`f6071cf`) or at `794b968`: `git grep` for these functions under `crates/*/src/` finds only their definitions and the two wrappers' calls of the session methods.
- **Diagnostics.** `WebSocketSessionSnapshot::pending_node_updated_count` (`session.rs:823`) and `WebSocketControllerSnapshot::pending_node_updated_count` (`handler.rs:1382`), the pending debounce count that [CODING_STANDARDS.md](../../../CODING_STANDARDS.md) lists (line 103), are always 0 in production.

User-visible impact, to be confirmed at triage:

- When a node's structure (Descriptor, `<ep>/29/*`) or BasicInformation (`0/40/*`) changes while the Matter Server runs, clients receive only `attribute_updated` events, never the debounced `node_updated`, `endpoint_added`, or `endpoint_removed` that ADR-0002 describes. A client that rebuilds its view of a node from `node_updated`, or adds and removes endpoints from the endpoint events, learns of such a change only when it reads the node again.
- Triage should establish, at the commits that research 01 and [research 04](../research/04-python-matter-server-legacy-data-formats.md) pin, which of these events matterjs-server and python-matter-server 8.1.2 send on such changes, and which of them Home Assistant consumes.

Candidate directions; triage chooses:

1. **Wire it as ADR-0002 describes.** The AttributeCache bridge schedules a debounced `node_updated` when a report changes a Descriptor or BasicInformation attribute, a periodic task calls `flush_due_node_updates` at the debounce's granularity, and a change of a node's `PartsList` emits `endpoint_added` or `endpoint_removed`, flushing the node's pending `node_updated` first. Ticket 30's per-session availability record already keeps a debounced frame from carrying an older `available` (ADR-0002 line 91).
2. **Amend ADR-0002 and retire the unused code**, if the reference servers' behavior does not need it: describe what the server sends, and remove `schedule_node_updated`, `flush_due_node_updates_at`, `flush_due_node_updates`, the pending map, and the snapshot counts, with the tests that drive them, keeping the `endpoint_added` ordering only if something emits `endpoint_added`.

## File ownership

Set at triage from the chosen direction. Candidates, at `36c6997`:

- `crates/rs-matter-ws-controller/src/handler.rs`: the AttributeCache bridge (lines 2291-2320), `schedule_node_updated`, `emit_endpoint_added`, and `emit_endpoint_removed` (lines 2567-2598), and the snapshot count (around line 1382)
- `crates/rs-matter-ws-controller/src/session.rs`: the debounce section (lines 1743-1886), the `endpoint_added` flush in `deliver_event` (lines 2007-2014), and the snapshot count (around line 823)
- `crates/matter-rs-server/tests/node_structure_updates_e2e.rs` (new), using `crates/matter-rs-server/tests/support/mod.rs` read-only
- Direction 2 only: the tests that drive the debounce in `ws_session_and_controller_handler.rs` and `node_availability_e2e.rs` (listed above), changed only with triage's approval

## Acceptance criteria

- [ ] **ADR-0002 and the code agree.** Either the debounce has a production caller, or an ADR-0002 amendment describes what the server sends and the unused API is gone.
- [ ] **Direction 1: observable through the seam.** A new test commissions a `VirtualCommissionableDevice` through `MatterServer` + `MatterWsClient` + `VirtualFabricNetwork`, applies AttributeCache reports that change BasicInformation and the Descriptor `PartsList`, and asserts one debounced `node_updated` per node within the 2 s and 10 s bounds (on a controllable clock or with timing margins that cannot flake), and `endpoint_added` only after the node's `node_updated`.
- [ ] **Test first.** The new test is written first and fails before the change (paste the failure into Comments).
- [ ] **No regression.** `node_availability_e2e` (including `a_debounced_node_updated_never_delivers_an_older_available_after_a_newer_one`, unless direction 2 removes what it tests), `ws_session_and_controller_handler`, `e2e_matter_server`, and `compat_wire_e2e` pass.

## Verification

```sh
scripts/run-with-pinned-upstream.sh --upstream d7d3ae3 --name a43 \
    'test -p matter-rs-server --test node_structure_updates_e2e --test node_availability_e2e --test e2e_matter_server --test compat_wire_e2e --no-fail-fast' \
    'test -p rs-matter-ws-controller --test ws_session_and_controller_handler --no-fail-fast' \
    'clippy -p rs-matter-ws-controller -p matter-rs-server --all-targets -- -D warnings'
```

Use the upstream commit that the brief names if it is not `d7d3ae3` (parallel-work rule 11).

## Notes

- **Severity.** Medium if a reference server sends these events and Home Assistant consumes them (triage checks); otherwise Low, an ADR rule that no production code follows.
- **Upstream.** At `matter-rs@d7d3ae3` nothing delivers subscription reports outside tests (ticket 30's triage comment, "Rejected alternatives"), so direction 1 is testable through `AttributeCache::apply_attribute_report` today, and devices exercise it only once upstream delivers reports.
- **Docs.** ADR-0002 Guardrail 3 (line 29), the availability amendment (lines 90-91), `spec.md`, and `CODING_STANDARDS.md` (line 103) change with direction 2; put proposed doc text in Comments.

## Comments
