# Wire the Thread REST Probe Port into Thread Diagnostics

Status: closed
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

- [x] A new test binds a loopback mock OTBR REST server on an ephemeral port (asserted to differ from 8081), starts `MatterServerBuilder` with `--thread-rest-probe-port <that port>` and a `VirtualFabricNetwork` holding a `VirtualBorderRouter` at `127.0.0.1`, then sends `get_thread_border_routers` and `get_thread_diagnostics` (its extended PAN ID, `force: true`) through `MatterWsClient`.
- [x] The mock records `GET /node`, and `get_thread_diagnostics` returns a batch whose source is `otbr-rest`.
- [x] The test is written first and fails before the wiring change (paste the failure into Comments).
- [x] `WebSocketControllerConfig::default()` keeps 8081, so tests that build it from `Default` need no change.
- [x] The existing CLI, handler, and Thread diagnostics suites still pass.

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

On 2026-11-10, `--thread-rest-probe-port` reaches `ThreadDiagnosticsService`, and a new end-to-end test proves that a non-default port is probed. Files changed, only in the regions this ticket owns (line numbers at `542e426` plus this change):

- `crates/rs-matter-ws-controller/src/handler.rs`: new field `WebSocketControllerConfig::thread_rest_probe_port` (line 1537, after `thread_diagnostics_enabled`, documented like `CliOptions`), its `Default` value `crate::thread_diag::DEFAULT_REST_PROBE_PORT` (line 1558, so 8081), and `rest_probe_port: config.thread_rest_probe_port` in the `ThreadDiagnosticsConfig` that `WebSocketControllerHandler::new` builds (line 1700). `new` stays infallible.
- `crates/matter-rs-server/src/server.rs`: `thread_rest_probe_port: self.options.thread_rest_probe_port` in the startup step 10 `WebSocketControllerConfig` literal (line 961).
- `crates/matter-rs-server/tests/e2e_matter_server.rs`: a new section 8 appended at the end (from line 2343): the mock constants, `MockOtbrRestServer`, and the test `e2e_thread_diagnostics_probe_otbr_rest_on_thread_rest_probe_port`. No `use` line changed.

Details:

- **Root cause**: as the ticket describes. `WebSocketControllerConfig` had no probe port field, so `WebSocketControllerHandler::new` took `rest_probe_port` from `ThreadDiagnosticsConfig::default()` and every OTBR REST probe went to 8081 whatever the CLI said.
- **Test** (through `MatterServer` + `MatterWsClient` + `VirtualFabricNetwork`): `MockOtbrRestServer` binds `127.0.0.1:0` (the test asserts the port is not 8081), serves the service test's routing (`GET /node`, `GET /api/diagnostics`, `GET /node/dataset/active`) with `Connection: close`, and records each request line. The test starts `MatterServerBuilder` with `--port 0 --listen-address 127.0.0.1 --thread-rest-probe-port <mock port>` and a `VirtualFabricNetwork` holding a `VirtualBorderRouter` at `127.0.0.1:49154` (extended PAN ID `deadbeefcafefeed`; the registry keeps only the IP). It sends `get_thread_border_routers` and asserts the Border Router is listed with addresses `["127.0.0.1"]`, so a failure cannot come from ingestion. It then sends `get_thread_diagnostics` with `{"ext_pan_id": "deadbeefcafefeed", "force": true}` and asserts that the mock recorded `GET /node` and that the batch has `source` `otbr-rest`, `extPanIdHex` `DEADBEEFCAFEFEED`, no `partialReason`, and one node.
- **Red before the fix** (test written first and run against the unchanged `handler.rs` and `server.rs`):

  ```text
  test e2e_thread_diagnostics_probe_otbr_rest_on_thread_rest_probe_port ... FAILED
  thread 'e2e_thread_diagnostics_probe_otbr_rest_on_thread_rest_probe_port' (1184056) panicked at crates/matter-rs-server/tests/e2e_matter_server.rs:2499:5:
  the OTBR REST probe must reach --thread-rest-probe-port 45117; mock requests: [], batch: {"collectedAt":1794286603723,"extPanIdHex":"DEADBEEFCAFEFEED","networkName":"OpenThread-Mock","nodes":[],"partialReason":"no_credentials","source":"none"}
  test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 9 filtered out; finished in 0.10s
  ```

  The Border Router assertion passed. The probe went to 8081, where nothing listened, so no REST capability or bootstrapped dataset existed and the batch fell back to `no_credentials` with source `none`.
- **Verification** (after the fix):
  - `cargo test -p matter-rs-server --test e2e_matter_server --test cli_dashboard_and_logging`: 10 and 10 passed.
  - `cargo test -p rs-matter-ws-controller --test ws_session_and_controller_handler --test config_legacy_and_loaders --test services_thread_testnodes_and_camera`: 10, 7, and 16 passed, with no test changed (they build the config from `Default`).
  - `cargo clippy -p rs-matter-ws-controller -p matter-rs-server --all-targets -- -D warnings`: clean.
  - `rustfmt --edition 2024 --check` on the three files: clean. The test was formatted by hand to match rustfmt's output; `rustfmt` never rewrote a shared file.
  - `cargo test -p rs-matter-ws-client --test repo_guardrails`: 13 passed.
  - `cargo +1.92 check -p rs-matter-ws-controller -p matter-rs-server --all-targets --locked`: clean (no manifest change).
- **Deviations**:
  - `Default` names `crate::thread_diag::DEFAULT_REST_PROBE_PORT` by its full path, as `handler.rs` already does for `crate::camera::IM_STATUS_*`, to stay out of the shared `use crate::thread_diag::{..}` block. The test likewise names `std::sync::Mutex`, `tokio::net::TcpListener`, and `tokio::task::JoinHandle` by full path to stay out of the shared import block. Moving them into `use` lists is a formatting choice for the pass after the wave.
  - The test sits in a new section 8 at the end of the file instead of next to section 2, so the existing section numbers stay intact. Ticket 25's new tests may land before or after it.
- **Open questions**:
  - `.scratch/wiki/architecture-baseline.md` line 90 still records the probe port as unwired at `7417a0d`. A dated follow-up line there (outside this ticket's files) could record that this ticket closed it.
  - Out of scope, as the ticket says: the 8081 default stays defined twice (`cli.rs:36` `DEFAULT_THREAD_REST_PROBE_PORT` and `thread_diag.rs:41` `DEFAULT_REST_PROBE_PORT`, which was at line 36 at `d909e52`).
