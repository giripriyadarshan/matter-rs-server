# Wire the Thread REST Probe Port into Thread Diagnostics

Status: ready-for-agent
Type: task
Blocked by: .scratch/dependency-major-upgrades/issues/03-outbound-http-client-factory-and-thread-diagnostics-client-reuse.md

Follow [Parallel Work in One Shared Working Tree](../../../docs/agents/parallel-work.md).

## What to build

Found on 2026-11-10 at d909e52: `--thread-rest-probe-port` / `THREAD_REST_PROBE_PORT` is part of the CLI contract ([ADR-0001](../../../docs/adr/0001-three-crate-workspace-cli-lifecycle-and-multi-listener-http-server.md) line 16; [ADR-0004](../../../docs/adr/0004-websocket-ble-proxy-ota-upload-tickets-and-background-services.md) line 31 says `ThreadDiagnosticsService` probes on it), and `crates/matter-rs-server/src/cli.rs` parses it into `CliOptions::thread_rest_probe_port` (lines 351-352, 668-669, 854-856). Nothing reads it after that. Startup builds `WebSocketControllerConfig` without it (`crates/matter-rs-server/src/server.rs:896-910`), that struct has no such field (`crates/rs-matter-ws-controller/src/handler.rs:1517-1541`), and `WebSocketControllerHandler::new` fills the rest of `ThreadDiagnosticsConfig` from `ThreadDiagnosticsConfig::default()` (`handler.rs:1683-1686`). The service therefore always probes `DEFAULT_REST_PROBE_PORT` 8081 (`crates/rs-matter-ws-controller/src/thread_diag.rs:36`, default at 1669, read at 1872).

Carry the port end to end:

- Add `thread_rest_probe_port` to `WebSocketControllerConfig` (mirroring `CliOptions`), defaulting to `DEFAULT_REST_PROBE_PORT`.
- `WebSocketControllerHandler::new` copies it into `ThreadDiagnosticsConfig::rest_probe_port` and stays infallible (ticket 03's decision).
- Matter Server startup sets it from `CliOptions::thread_rest_probe_port`.

## File ownership

- `crates/rs-matter-ws-controller/src/handler.rs`: only `WebSocketControllerConfig`, its `Default`, and the `ThreadDiagnosticsConfig` built in `WebSocketControllerHandler::new`
- `crates/matter-rs-server/src/server.rs`: only the `WebSocketControllerConfig` literal in startup step 10
- `crates/matter-rs-server/tests/e2e_matter_server.rs`: one new test

## Acceptance criteria

- [ ] A new test binds a loopback mock OTBR REST server on an ephemeral port (asserted to differ from 8081), starts `MatterServerBuilder` with `--thread-rest-probe-port <that port>` and a `VirtualFabricNetwork` holding a `VirtualBorderRouter` at `127.0.0.1`, then sends `get_thread_border_routers` and `get_thread_diagnostics` (its extended PAN ID, `force: true`) through `MatterWsClient`.
- [ ] The mock records `GET /node`, and `get_thread_diagnostics` returns a batch whose source is `otbr-rest`.
- [ ] The test is written first and fails before the wiring change (paste the failure into Comments).
- [ ] `WebSocketControllerConfig::default()` keeps 8081, so tests that build it from `Default` need no change.
- [ ] The existing CLI, handler, and Thread diagnostics suites still pass.

## Verification

```sh
cargo test -p matter-rs-server --test e2e_matter_server --test cli_dashboard_and_logging
cargo test -p rs-matter-ws-controller --test ws_session_and_controller_handler --test config_legacy_and_loaders --test services_thread_testnodes_and_camera
cargo clippy -p rs-matter-ws-controller -p matter-rs-server --all-targets -- -D warnings
rustfmt --edition 2024 --check crates/rs-matter-ws-controller/src/handler.rs crates/matter-rs-server/src/server.rs crates/matter-rs-server/tests/e2e_matter_server.rs
```

## Notes

- Ticket 03 blocks this one because, in the current wave, it rebuilds how the Thread diagnostics service and its HTTP client are constructed, and its escape clause covers callers of `ThreadDiagnosticsService::new` (only `handler.rs:1687` at d909e52). Start from its result.
- Why nothing caught this: the service test sets `rest_probe_port` directly (`crates/rs-matter-ws-controller/tests/services_thread_testnodes_and_camera.rs:735-739`), and `e2e_matter_server.rs:636-643` registers a `VirtualBorderRouter` but never sends a Thread command. The service test's mock routing (lines 659-699) can be reused.
- Seam facts at d909e52: `get_thread_border_routers` ingests virtual Border Routers (`handler.rs:6373-6385`); `upsert_controller_border_router` skips entries without `extended_address` and keeps only IPs (`thread_diag.rs:502`, 527-528), so the configured port alone decides where the probe goes; `get_or_fetch` probes REST when it has no cached capability for the extended PAN ID (`thread_diag.rs:2009-2010`); the default MeshCoP fetcher fails at once (`thread_diag.rs:1509-1520`), so collection falls back to REST without waiting.
- Every other `WebSocketControllerConfig` site uses `Default` (`config_legacy_and_loaders.rs:1312`, `ws_session_and_controller_handler.rs:576` and 1407-1409), so only `server.rs:896` needs the new field.
- The ADRs and [spec.md](../spec.md) line 242 already describe the intended behavior, so no doc change is needed. Upgrade [ticket 07](../../dependency-major-upgrades/issues/07-empty-ca-process-smoke-test.md) recorded the same finding. Out of scope: the 8081 default is defined twice (`cli.rs:36`, `thread_diag.rs:36`).

## Comments
