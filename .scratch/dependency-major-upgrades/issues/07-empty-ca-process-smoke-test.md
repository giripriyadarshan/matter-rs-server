# Empty-CA Process Smoke Test

Status: closed
Type: task
Blocked by: 03
Spec: [Shared Dependency Major Upgrades](../spec.md), Testing Decisions (the one new process-level seam); US 11, 13, 32

Follow [Parallel Work in One Shared Working Tree](../../../docs/agents/parallel-work.md).

## What to build

Two child-process checks, with no new CLI flags or env vars in production code (Chief of Staff, 2026-11-10):

1. **Server smoke:** run the built `matter-server` binary (`env!("CARGO_BIN_EXE_matter-server")`) as a child with `SSL_CERT_FILE` pointing at an empty file and `SSL_CERT_DIR` at an empty dir, scratch storage, ephemeral ports, and bounded timeouts. Assert that it starts and `GET /health` returns 200.
2. **Factory probe:** a self-re-executing helper, an `#[ignore]` test in the same file that the parent runs via `std::env::current_exe()` with `--ignored --exact <name> --nocapture`. The parent serves a loopback mock Thread Border Router REST endpoint and passes `SSL_CERT_FILE`, `SSL_CERT_DIR`, and the mock's address only through the child `Command` env (reading env in the child is fine; only `std::env::set_var` is unsafe). The helper builds a client through the factory and probes the mock over plain HTTP through the public Thread diagnostics API; the parent asserts the child passed.

Both checks set the environment only on the child `Command` and kill the child on drop.

## File ownership

- `crates/matter-rs-server/tests/compat_empty_ca_smoke.rs` (new)

## Acceptance criteria

- [x] Under the empty CA environment the `matter-server` child starts and `GET /health` returns 200 within a bounded timeout.
- [x] The helper child probes the loopback mock over plain HTTP through a factory-built client, and the parent asserts that the child ran exactly that test and passed (a wrong name runs zero tests and still exits 0).
- [x] No CLI flag or env var is added to production code.
- [x] The test process environment is never mutated, and every child is killed on every exit path, including a panic.
- [x] The test passes on three consecutive runs.

## Verification

```sh
cargo test -p matter-rs-server --test compat_empty_ca_smoke
```

## Notes and decisions

- `--thread-rest-probe-port` is parsed but never wired at d909e52; the Chief of Staff files that separately (no action here).
- Temp dirs: the repo convention is a scoped dir under `target/test-scratch/`.

## Comments

On 2026-11-10, implemented both child-process checks; all acceptance criteria are met.

**Files changed:** `crates/matter-rs-server/tests/compat_empty_ca_smoke.rs` (new) and this ticket. No production code, manifest, upstream file, or git state was touched.

**What each test proves:**

- `matter_server_binary_starts_and_serves_health_under_empty_ca_environment`: the built `matter-server` (`CARGO_BIN_EXE_matter-server`) starts with `SSL_CERT_FILE` naming an empty file and `SSL_CERT_DIR` an empty directory, scratch `--storage-path`, `--listen-address 127.0.0.1 --port 0`, and `--dcl-offline`. `--dcl-offline` keeps the run off the network, but start-up still builds the Thread diagnostics client and upstream's DCL client. The parent reads the ephemeral port from the server's own `Webserver listening on http://<addr>` stderr line, which is race-free. `GET /health` then returns 200 with `HealthStatusResponse { version: CARGO_PKG_VERSION, node_count: 0 }`, and the server is still running afterwards.
- `factory_built_client_probes_thread_border_router_rest_over_plain_http_under_empty_ca_environment`: the parent serves a loopback mock Thread Border Router REST endpoint on an ephemeral port (std threads, `Connection: close`, records each request line). It re-executes `std::env::current_exe()` with `--ignored --exact <helper> --nocapture --test-threads=1`. The helper `helper_probes_thread_border_router_rest_with_factory_built_client` (`#[tokio::test]`, `#[ignore = ..]`) first asserts that it sees an empty CA environment. It then calls `build_outbound_http_client()` and `probe_otbr_rest` (base URL, network name, Extended PAN ID, collection diagnostics API) and `fetch_otbr_active_dataset`. The parent requires exit success plus the libtest lines `running 1 test`, `test <helper> ... ok`, and `test result: ok. 1 passed; 0 failed;`. It also requires that the mock served exactly `GET /node`, `GET /api/diagnostics`, and `GET /node/dataset/active` as plain HTTP/1.1. Only that last check proves the probe ran: a helper started without the mock address returns early, and libtest still reports `1 passed`.
- `bite_helper_run_verification_rejects_a_child_that_ran_zero_tests`: a live child runs a renamed `--exact` filter. The test asserts the premise (exit 0 and `running 0 tests`) and that the verification rejects the run, naming `running 1 test`, the helper name, and `1 passed; 0 failed`.
- Children: each child starts from `env_clear()` and receives only `PATH`, a scratch `HOME`, `TMPDIR`, and working directory, `SSL_CERT_FILE`, and `SSL_CERT_DIR`. The helper also receives the mock address in the test-only `COMPAT_EMPTY_CA_SMOKE_OTBR_REST_ADDR`. As a result, no inherited proxy or Matter Server option (such as `PORT` or `CERTIFICATES_DIR`) can change the outcome. Background threads drain stdout and stderr. Every wait is bounded: 60 s per child, 10 s per HTTP connect, read, or write, and 5 s to drain output. `ChildProcessGuard::drop` kills and reaps the child, and the guard is declared after the scratch dir and the mock, so it drops first.

**Tests run** (all pass):

- `cargo test -p matter-rs-server --test compat_empty_ca_smoke`: 3 passed and 1 ignored (the helper), in about 0.1 s. It passed on 17 sequential cargo runs (5 of them on the final bytes) and on 20 concurrent runs of the test binary (4 parallel runs x 5 rounds), with 0 failures.
- `cargo clippy -p matter-rs-server --test compat_empty_ca_smoke -- -D warnings`: clean. `rustfmt --edition 2024 --check` on the file: clean. `cargo +1.92 check -p matter-rs-server --test compat_empty_ca_smoke --locked`: ok. `repo_guardrails` `zero_em_or_en_dashes_across_repository`: passed.
- Manual bite runs of the built test binary, with no tree change:
  - Without the mock address, the helper returns early and libtest reports `1 passed`; the mock-request assertion catches this.
  - With nothing listening at `127.0.0.1:1`, the helper fails (exit 101).
  - With a non-empty `SSL_CERT_FILE`, the helper's precondition fails.
  - With a renamed `--exact` name, libtest runs 0 tests and exits 0.
- Panic path: I inserted a temporary deliberate panic in this file while the `matter-server` child was running, then restored the file byte for byte (checked with sha256). After the panic the child was gone and its scratch dir was removed. After all runs, no `matter-server` or helper process and no scratch dir was left behind.

**Deviations:**

- The helper probes through the public free functions, not `ThreadDiagnosticsService::get_or_fetch`. That way the request sequence the parent asserts follows from public contracts. The service builds its client through the same factory.
- Additions beyond the ticket: the cleared child environment, `--dcl-offline`, the helper's empty-CA precondition, the mock-request assertion, and the `bite_` test.
- The server smoke relies on the `Webserver listening on http://` log line. Without a new flag, it is the only race-free way to learn an ephemeral port across a process boundary. If the message changes, the test fails loudly rather than passing vacuously.

**Open questions:**

- Phase 1's `reqwest` 0.12 (`rustls-tls`) bundles `webpki-roots`, so both checks pass trivially today. They start to bite in Phase 2 (ticket 09).
- Upstream `ReqwestDclTransport::default()` (`rs-matter-controller` `src/dcl.rs`) falls back to `reqwest::Client::new()` when building fails. That call panics, and `DclClient::new` runs at every Matter Server start-up, even with `--dcl-offline`. If upstream's client cannot be built after the Phase 2 bump, the server crashes at start-up. The server smoke would catch this, but the sibling upstream spec should route this transport through the same no-panic policy.
- If the test process is killed with SIGKILL (no unwinding), its children cannot be reaped without the `unsafe` `prctl(PR_SET_PDEATHSIG)`. A Ctrl-C does reach them through the shared process group. The acceptance criteria cover panics, which are handled.
