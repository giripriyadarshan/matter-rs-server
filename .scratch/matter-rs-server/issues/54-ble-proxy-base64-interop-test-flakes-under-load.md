# Make `e2e_ble_proxy_base64_fields_interoperate_with_an_independent_rfc4648_peer` Deterministic Under Load

Status: needs-triage
Type: task
Blocked by: none

Follow [Parallel Work in One Shared Working Tree](../../../docs/agents/parallel-work.md).

## What to build

Reported by the Chief of Staff on 2026-11-11 from the Wave 6 Spec review: `e2e_ble_proxy_base64_fields_interoperate_with_an_independent_rfc4648_peer` (`crates/matter-rs-server/tests/compat_wire_e2e.rs:836-949`) failed once at line 948 while the machine was busy, then passed six reruns, and three later full gate runs passed. No Wave 6 ticket touched BLE code: against `ac9937e`, Wave 6 changes neither this suite, `crates/rs-matter-ws-controller/src/ble_proxy.rs`, nor `crates/matter-rs-server/src/server.rs`, and its only change to the suite's harness, `crates/matter-rs-server/tests/support/mod.rs`, adds helpers for other suites. It is the second such failure: [ticket 36](36-shared-golden-storage-test-harness.md)'s Step 3 comment recorded one at `794b968` under parallel load and called it "a timing flake of an unchanged test" (line 187). Line numbers below are at `matter-rs-server@5c7d5a2`, with upstream `matter-rs@438b937` (the Wave 6 pin).

Line 948 asserts `report.notifications_sent >= 2`: the test's simulated BLE Proxy sent at least two `characteristic_notification` events. It counts one when it sends the virtual peripheral's BTP handshake response (line 780) and one for each later C2 frame of the virtual peripheral that it forwards (lines 821-831). Every assertion before line 948 passed: the commissioning (lines 890-906), `btp_handshake_completed` and `btp_sdus_received >= 1` (lines 907-909), the BLE Proxy snapshot (lines 911-922), no recorded violation (line 928), and as many unpadded notifications as `write_and_subscribe` calls (lines 943-947). This ticket does not hold what the failing run printed (the `SimulatedBleProxyReport` of the assertion message).

What the test drives:

- **The simulated BLE Proxy** (`run_simulated_ble_proxy`, lines 682-834) answers `start_scan` with two decoys and the device (lines 712-735), bridges `connect` to `VirtualFabricNetwork::connect` (lines 736-747), answers `read_characteristic` with a padded C3 value (lines 754-757), and bridges `write_and_subscribe` to the virtual peripheral after it sends an unpadded decoy notification (lines 758-788). It writes binary `WriteData` frames to the virtual C1 (lines 809-816), forwards C2 frames as padded `characteristic_notification` events from the second branch of an unbiased `tokio::select!` (lines 698 and 821-831), and drops the virtual GATT connection and its C2 receiver on `disconnect` (lines 789-795). The test runs on a current-thread runtime (`#[tokio::test]`, line 836), together with the Matter Server it starts.
- **The Matter Server's BLE Proxy** (`crates/rs-matter-ws-controller/src/ble_proxy.rs`): `WebSocketBleProxy::scan` (lines 2796-2923), `WebSocketBleGattConnection::write_c1` (lines 2397-2442), the decoding of `characteristic_notification.value` (lines 1370-1395), and `WebSocketBleGattConnection::disconnect` (lines 2505-2536).
- **Upstream, at the pin.** `MatterController::commission` runs the commissioning stages in the caller's task (`crates/rs-matter-controller/src/commissioning.rs:624-631`) and hands transport steps to the Exchange Actor, which runs on its own OS thread (`matter-exchange-actor`, `actor.rs:355-398`). Over BLE, the virtual commissioning path sends one BTP SDU (`sdu: vec![0x20, 0x01, 0x02, 0x03]`, `commissioning.rs:807-829`) and later closes the BTP connection (`CloseBtpConnection`, lines 1414-1424); the virtual peripheral answers each complete SDU with an acknowledgement and a short response SDU on C2 (`virtual_net.rs:1521-1608`: `btp_sdus_received` at line 1583, the send at line 1596). So a passing run sends exactly two notifications, and line 948 has no slack.

**Ask.** Find the timing assumption that the failing run broke, by reading the test and the BLE Proxy code it drives; confirm it, for example by forcing the interleaving in an isolated copy or by running the test repeatedly pinned to one CPU (`taskset -c 0`), never by editing the shared tree (parallel-work rules 1 and 5); and make the test deterministic.

**A lead from filing, not confirmed.** Nothing seems to order the forwarding of the virtual peripheral's response to that one SDU before the `disconnect` that ends the BLE connection:

1. `BtpCentralTransport::send_sdu` (upstream `crates/rs-matter-controller/src/btp.rs:810-891`) returns once it has handed each segment to `write_c1` (line 886), without waiting for an acknowledgement, and `WebSocketBleGattConnection::write_c1` only queues the `WriteData` frame (`send_binary_frame`, `ble_proxy.rs:2438-2440` and `1500-1513`). The commissioning goes on without reading C2.
2. `CloseBtpConnection` reaches `WebSocketBleGattConnection::disconnect`, which removes the connection handle's GATT observer and then sends `disconnect` (`ble_proxy.rs:2511-2523`).
3. The simulated BLE Proxy drops its C2 receiver when it handles `disconnect` (line 793), so a response that the virtual peripheral has not produced, or that the proxy has not forwarded, by then is never counted. If the `WriteData` and `disconnect` frames wait on the socket together, the proxy reads `disconnect` before the virtual peripheral task, which `VirtualFabricNetwork::connect` spawned on the test's runtime, has answered; if both the response and `disconnect` are ready, the unbiased `select!` picks either.
4. How far the commissioning gets before the test's runtime runs the proxy and the virtual peripheral depends on how the Exchange Actor's thread and that runtime are scheduled, and a busy machine changes that.

That would explain the failure exactly: the virtual peripheral still processes the frame already in its C1 pipe (`btp_sdus_received` is 1), but its response is never forwarded (`notifications_sent` is 1). Even in a passing run, line 948 counts notifications that the proxy sent, not ones the Matter Server decoded: the Matter Server drops a `characteristic_notification` whose connection handle has no GATT observer (`ble_proxy.rs:1389-1393`), and step 2 removes the observer.

Candidate fixes, once the cause is confirmed; triage chooses:

1. **Order the simulated BLE Proxy.** On `disconnect`, close the virtual C1 first and forward every C2 frame that the virtual peripheral still produces until its C2 channel ends, then reply, so the count no longer depends on scheduling; this still proves only what the proxy sent.
2. **Assert what the flow guarantees.** The padded handshake response alone proves that the Matter Server decodes a padded `characteristic_notification.value` (the BTP handshake fails otherwise), and the unpadded decoy proves that it ignores an unpadded one (lines 650-652). Keep those, and prove the decoding of later padded notifications with a deterministic SDU round trip if it is still needed.
3. Whatever triage finds, if the lead is wrong.

Not fixes: a longer timeout, a sleep, a retry, or `#[ignore]`.

## File ownership

Set at triage. Candidates, at `matter-rs-server@5c7d5a2`:

- `crates/matter-rs-server/tests/compat_wire_e2e.rs`: `run_simulated_ble_proxy` (lines 682-834) and the test (lines 836-949); `read_unmasked_ws_frame` (lines 209-241) only if triage changes how the proxy reads frames (Notes).
- `crates/matter-rs-server/tests/e2e_matter_server.rs`: `e2e_ble_proxy_websocket_handshake_and_btp_device_commissioning` (lines 902-1283), only if triage finds that it relies on the same ordering (Notes).
- Read-only: `crates/matter-rs-server/tests/support/mod.rs`, `crates/rs-matter-ws-controller/src/ble_proxy.rs`, `crates/matter-rs-server/src/server.rs`, and upstream. If triage finds that the Matter Server, not the test, breaks a BLE Proxy rule, it says so in Comments, and the Chief of Staff files that fix.
- No manifest and nothing under `fixtures/`.

## Acceptance criteria

- [ ] **The timing assumption is named.** Comments name the ordering that the test assumes and nothing guarantees, with code lines, and show it on demand: a forced interleaving in an isolated copy that fails at line 948 (or where the analysis predicts), or the pre-change test failing under the load of the stress run below.
- [ ] **Deterministic, not rarer.** The test passes because the order it needs is guaranteed (by the simulated BLE Proxy, by what it asserts, or by waiting for an event that must happen), not because of a longer timeout, a sleep, a retry, or `#[ignore]`.
- [ ] **The same proof.** The test still proves every base64 field it covers: the padded standard `device_discovered.service_data` creates the only peripheral (lines 911-922), the padded `read_characteristic.value` is accepted (line 938), `write_and_subscribe.write_value` is strict padded standard base64 (lines 761-762 and 940), the unpadded notification never reaches C2 (lines 943-947), and padded notifications are decoded. If triage changes what proves the last one, Comments say why.
- [ ] **Stress run.** The changed test passes 100 consecutive runs pinned to one CPU (`taskset -c 0`), or under another load that triage names, with the numbers and the upstream state (parallel-work rule 10) in Comments.
- [ ] **No regression.** `compat_wire_e2e` and `e2e_matter_server` pass, and Clippy `-D warnings` and `rustfmt --edition 2024 --check` are clean on every changed file.

## Verification

```sh
scripts/run-with-pinned-upstream.sh --upstream 438b937 --name a54 \
    'test -p matter-rs-server --test compat_wire_e2e --test e2e_matter_server --no-fail-fast' \
    'clippy -p matter-rs-server --tests -- -D warnings'
cargo test -p matter-rs-server --test compat_wire_e2e --no-run
for i in $(seq 1 100); do
    taskset -c 0 cargo test -p matter-rs-server --test compat_wire_e2e \
        e2e_ble_proxy_base64_fields_interoperate_with_an_independent_rfc4648_peer -q || break
done
rustfmt --edition 2024 --check crates/matter-rs-server/tests/compat_wire_e2e.rs
```

Use the upstream commit that the brief names if it is not `438b937` (parallel-work rule 11). The stress loop runs in the working tree, so record the upstream state next to its result (rule 10).

## Notes

- **Severity.** Low to Medium: test code only, but a flaky test in the verification gate erodes trust in every gate result, and this one has failed twice under load.
- **A second hazard in the same loop, not the observed failure.** `read_unmasked_ws_frame` (lines 209-241) reads one frame with several `read_exact` calls, so it is not cancel-safe, and the simulated BLE Proxy polls it as a `tokio::select!` branch (line 699): if the C2 branch wins after a partial read, the bytes already read are lost and the frame stream falls out of step. One write per frame over loopback makes this rare, and it would fail elsewhere (at line 909 or 928, for example), but a deterministic proxy should not have it.
- **The sibling test.** `e2e_ble_proxy_websocket_handshake_and_btp_device_commissioning` (`crates/matter-rs-server/tests/e2e_matter_server.rs:902-1283`) drives the same path with its own simulated BLE Proxy (its `select!` at lines 1019-1021, `disconnect` at lines 1138-1146, and the C2 branch at lines 1162-1167) but asserts only the virtual device's counters after commissioning (lines 1213-1215). Triage checks whether those, and lines 907-909 here, rely on the same kind of ordering.

## Comments
