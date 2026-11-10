# Define the Thread REST Probe Default Port Once

Status: closed
Type: task
Blocked by: none

Follow [Parallel Work in One Shared Working Tree](../../../docs/agents/parallel-work.md).

## What to build

Found on 2026-11-10 by [ticket 16](16-wire-thread-rest-probe-port-into-thread-diagnostics.md) (its Notes and closing comment, "Out of scope") and recorded as unticketed at `0cd4a54` in the last bullet of Schedule 4 in [schedules.md](../../wiki/schedules.md); re-checked at `794b968` with upstream `matter-rs@d7d3ae3`. Line numbers below are at `794b968`.

The 8081 default of `--thread-rest-probe-port` / `THREAD_REST_PROBE_PORT` is defined twice, by two independent literals:

- **CLI.** `DEFAULT_THREAD_REST_PROBE_PORT` (`crates/matter-rs-server/src/cli.rs:36`) is the default of `CliOptions` (`Default`, line 392) and of `RawCliOptions` deserialization (`default_thread_rest_probe_port`, lines 215-217, named at line 283). `matter_rs_server` re-exports it (`crates/matter-rs-server/src/lib.rs:14`), and `cli_dashboard_and_logging.rs` imports it (line 14) and compares the parsed default with it (lines 114-117).
- **Thread diagnostics.** `DEFAULT_REST_PROBE_PORT` (`crates/rs-matter-ws-controller/src/thread_diag.rs:41`) is the default of `ThreadDiagnosticsConfig` (line 1682) and, since ticket 16, of `WebSocketControllerConfig::thread_rest_probe_port` (`crates/rs-matter-ws-controller/src/handler.rs:1558`).

Startup copies the parsed CLI value into `WebSocketControllerConfig` (`crates/matter-rs-server/src/server.rs:962`), so the Matter Server uses the CLI default, while tests and embedders that build `WebSocketControllerConfig::default()` or `ThreadDiagnosticsConfig::default()` use the other one. Nothing ties the two literals together: changing one would silently give the CLI and an embedded `WebSocketControllerHandler` different default ports, and no test would notice, because `cli_dashboard_and_logging.rs` compares the CLI default only with `DEFAULT_THREAD_REST_PROBE_PORT` itself.

Fix it within the strict crate layering ([CODING_STANDARDS.md](../../../CODING_STANDARDS.md) Section 3, [ADR-0001](../../../docs/adr/0001-three-crate-workspace-cli-lifecycle-and-multi-listener-http-server.md)): `matter-rs-server` depends on `rs-matter-ws-controller` (`crates/matter-rs-server/Cargo.toml:26`), never the reverse, and the port is a Thread diagnostics setting, so the one definition stays in `thread_diag.rs`:

- `thread_diag::DEFAULT_REST_PROBE_PORT` stays the only definition (`8081`); its doc comment says that the CLI and `WebSocketControllerConfig` defaults take it from there.
- `cli::DEFAULT_THREAD_REST_PROBE_PORT` keeps its name, type, and visibility, so the `lib.rs` re-export and the test import stay valid, and takes its value from `rs_matter_ws_controller::thread_diag::DEFAULT_REST_PROBE_PORT`. `thread_diag` is a public module (`crates/rs-matter-ws-controller/src/lib.rs:16`); the constant is not re-exported at the crate root (lines 122-136).
- Behavior, CLI parsing, and the `--help` text stay identical: the value stays 8081, and `CliOptions::help_text` (line 1070) does not change.

## File ownership

- `crates/matter-rs-server/src/cli.rs`: only `DEFAULT_THREAD_REST_PROBE_PORT` and its doc comment (lines 35-36); its direct uses (lines 215-217 and 392) need no change
- `crates/rs-matter-ws-controller/src/thread_diag.rs`: only `DEFAULT_REST_PROBE_PORT` and its doc comment (lines 40-41); its direct use (line 1682) needs no change
- Follow-up of 2026-11-10 (Chief of Staff): all of `crates/matter-rs-server/src/cli.rs`, so that `--help` takes every default from its constant
- Second follow-up of 2026-11-10 (Chief of Staff): `crates/matter-rs-server/src/logging.rs`, only `LogLevelValue`'s `Default` and its direct uses
- Third follow-up of 2026-11-10 (Chief of Staff): `crates/matter-rs-server/src/logging.rs`, only `impl Default for DynamicLogController`
- No manifest, test, `docs/`, ADR, `spec.md`, or wiki file (see Notes)

## Acceptance criteria

- [x] `8081` is the value of exactly one Rust constant under `crates/*/src` (`thread_diag::DEFAULT_REST_PROBE_PORT`), and `cli::DEFAULT_THREAD_REST_PROBE_PORT` names that constant.
- [x] `matter_rs_server::DEFAULT_THREAD_REST_PROBE_PORT` keeps its name, type (`u16`), and value, so `lib.rs`, `server.rs`, and every test compile unchanged.
- [x] `matter-server --help` prints byte-identical text before and after the change (same SHA-256).
- [x] `cli_dashboard_and_logging`, `services_thread_testnodes_and_camera`, and the section 8 Thread REST probe test of `e2e_matter_server` pass unchanged.
- [x] No `Cargo.toml` or `Cargo.lock` changes; `matter-rs-server` already depends on `rs-matter-ws-controller`.

## Verification

```sh
cargo test -p matter-rs-server --test cli_dashboard_and_logging
cargo test -p rs-matter-ws-controller --test services_thread_testnodes_and_camera
cargo test -p matter-rs-server --test e2e_matter_server e2e_thread_diagnostics_probe_otbr_rest_on_thread_rest_probe_port
cargo clippy -p rs-matter-ws-controller -p matter-rs-server --lib -- -D warnings
rustfmt --edition 2024 --check crates/matter-rs-server/src/cli.rs crates/rs-matter-ws-controller/src/thread_diag.rs
```

## Notes

- **No new test.** The change adds no behavior, and the compiler now guarantees that the two names hold one value; a test comparing them would only restate the definition.
- **Other places that spell 8081.** They document the default rather than define it: the `--help` line (`cli.rs:1070`), the doc comments at `cli.rs:351`, `handler.rs:1536`, `thread_diag.rs:1696` and 1813, and `crates/rs-matter-ws-controller/src/http_client.rs:10`; [ADR-0001](../../../docs/adr/0001-three-crate-workspace-cli-lifecycle-and-multi-listener-http-server.md) line 16, [ADR-0004](../../../docs/adr/0004-websocket-ble-proxy-ota-upload-tickets-and-background-services.md) line 31, [deployment.md](../../../docs/deployment.md) lines 24 and 37, and [spec.md](../spec.md) lines 28, 57, 107, 246, and 301. `help_text()` spells every default as a literal (`5580`, `5`, `64`, `60`), so changing only this line is out of scope.
- **Names in `docs/`.** No file under `docs/` names `DEFAULT_THREAD_REST_PROBE_PORT` or `DEFAULT_REST_PROBE_PORT`, so keeping both names leaves every documented reference valid.

## Comments

On 2026-11-10, the 8081 default of the Thread REST probe port has one definition, `rs_matter_ws_controller::thread_diag::DEFAULT_REST_PROBE_PORT`, and `matter_rs_server::cli::DEFAULT_THREAD_REST_PROBE_PORT` names it. Verified on top of `794b968` with upstream `matter-rs@d7d3ae3`. Line numbers below are at `794b968` plus this change.

- **Files changed**, only in the regions this ticket owns:
  - `crates/rs-matter-ws-controller/src/thread_diag.rs`: the doc comment of `DEFAULT_REST_PROBE_PORT` (lines 40-42) says it is the only definition and that the Matter Server's `--thread-rest-probe-port` / `THREAD_REST_PROBE_PORT` default and the default of `WebSocketControllerConfig` name it. The value (line 43, `8081`) and its use in `ThreadDiagnosticsConfig::default` (line 1684) are unchanged.
  - `crates/matter-rs-server/src/cli.rs`: `DEFAULT_THREAD_REST_PROBE_PORT` (lines 35-38) keeps its name, type, and visibility and is now `rs_matter_ws_controller::thread_diag::DEFAULT_REST_PROBE_PORT`, named by full path so the import block stays as it was. Its direct uses (`default_thread_rest_probe_port`, line 218, and `CliOptions::default`, line 394), the `lib.rs` re-export, and `help_text` are unchanged.
- **Layering**: the new reference follows the existing dependency from `matter-rs-server` to `rs-matter-ws-controller` (`crates/matter-rs-server/Cargo.toml:26`), so no manifest or `Cargo.lock` changed, and `rs-matter-ws-controller` still refers to the CLI only in prose.
- **Verification**:
  - `cargo test -p matter-rs-server --test cli_dashboard_and_logging`: 10 passed.
  - `cargo test -p rs-matter-ws-controller --test services_thread_testnodes_and_camera`: 16 passed.
  - `cargo test -p matter-rs-server --test e2e_matter_server e2e_thread_diagnostics_probe_otbr_rest_on_thread_rest_probe_port` (section 8's only test): 1 passed, 11 filtered out.
  - `cargo test -p matter-rs-server --lib`: 2 passed.
  - `cargo clippy -p rs-matter-ws-controller -p matter-rs-server --lib -- -D warnings`: clean.
  - `rustfmt --edition 2024 --check` on the two files: clean before and after; the line break in the new constant is rustfmt's own.
  - `matter-server --help`: SHA-256 `d831810d4c47aa2c21776aab0f0dd901c03ec8c420d081c022c7096a02dc664e` both before (clean tree at `794b968`) and after; the probe line still ends `default: 8081)`.
  - `cargo doc --no-deps -p rs-matter-ws-controller -p matter-rs-server`: no warnings, and both new intra-doc links resolve.
  - Under `crates/*/src`, `8081` is the value of one constant (`thread_diag.rs:43`); every other hit is a doc comment or the `--help` string.
  - Not run: the MSRV check (no manifest change, no newly stabilized feature) and the full gate (parallel-work rule 3).
- **Names in `docs/`**: no file under `docs/` names `DEFAULT_THREAD_REST_PROBE_PORT` or `DEFAULT_REST_PROBE_PORT`. ADR-0001 line 16, ADR-0004 line 31, and `docs/deployment.md` lines 24 and 37 state the value 8081, which is unchanged. Outside `docs/`, only records name the constants: ticket 16, `map.md` line 30, `.scratch/wiki/schedules.md` line 80, `.scratch/wiki/audit-2026-11-09.md` line 178, and `.scratch/wiki/architecture-baseline.md` lines 91 and 116.
- **Proposed doc text**: none; no ADR, `spec.md`, `docs/deployment.md`, or `GLOSSARY.md` line changes meaning.
- **Upstream items**: none.
- **Deviations**: none. No test was added (see Notes).
- **Open questions**:
  - `help_text()` still spells the default as the literal `default: 8081` (`cli.rs:1072`), as it does every other default, so changing `DEFAULT_REST_PROBE_PORT` would leave `--help` stale. Interpolating `{DEFAULT_THREAD_REST_PROBE_PORT}` (and the other `DEFAULT_*` constants) in its existing `format!` would keep the output byte-identical and drop that copy; it was outside this ticket's File ownership.
  - For the Chief of Staff: the last bullet of Schedule 4 in `.scratch/wiki/schedules.md` (line 80) and `.scratch/wiki/audit-2026-11-09.md` line 178 still list this observation as unticketed, and `map.md` has no pointer to this ticket yet.

On 2026-11-10, in the follow-up the Chief of Staff requested (with ownership of all of `crates/matter-rs-server/src/cli.rs`), `CliOptions::help_text` takes every default it prints from the constant the parser uses, so no default can drift from `--help` any more. This resolves the first open question above. Line numbers below are at `794b968` plus both changes.

- **Files changed**: only `crates/matter-rs-server/src/cli.rs`.
  - `help_text` (from line 1046) interpolates the constants into its existing `format!` string, which already took `BINARY_NAME` and `BINARY_DESCRIPTION` that way. The constants are `DEFAULT_STORAGE_DIR_NAME` (as `~/{..}`), `DEFAULT_VENDOR_ID` (as `{..:#x}`, which renders `0xfff1`), `DEFAULT_FABRIC_ID`, `DEFAULT_PORT`, `DEFAULT_LOG_LEVEL` (its `Display` is `LogLevelValue::as_str`, `info`), `DEFAULT_OTA_UPLOAD_MAX_IN_FLIGHT`, `DEFAULT_OTA_UPLOAD_MAX_SIZE_MB`, `DEFAULT_THREAD_REST_PROBE_PORT`, and `DEFAULT_CUSTOM_CLUSTER_POLL_INTERVAL`, at lines 1050-1053, 1057, 1064-1065, and 1076-1077. No `default:` value in the help text is a literal any more. The parser is hand-written and clap is not a dependency, so `default_value_t` was not an option.
  - The new `pub const DEFAULT_STORAGE_DIR_NAME: &str = ".matter_server"` (lines 20-22) is the only constant added, and it was mechanical: it replaces the three `".matter_server"` literals of the default storage path, in `default_storage_path` (lines 191 and 194) and in the `HOME` / `USERPROFILE` branch of `parse_from_with_env_and_platform` (line 554).
  - The default log level now comes from the existing `crate::logging::DEFAULT_LOG_LEVEL` (imported at line 12) in `default_log_level` (line 210) and `CliOptions::default` (line 379), instead of two `LogLevelValue::Info` literals, so the parser and `--help` share it.
- **Unchanged**: every parsed value (each constant equals the literal it replaced), the public API apart from the new constant, `lib.rs`, and the `CliOptions` field doc comments, which still state the defaults in prose.
- **Verification** (on the final tree):
  - `matter-server --help`: SHA-256 `d831810d4c47aa2c21776aab0f0dd901c03ec8c420d081c022c7096a02dc664e`, identical to the clean `794b968` tree. The binary was rebuilt after the last edit to `cli.rs`.
  - `cargo test -p matter-rs-server --test cli_dashboard_and_logging`: 10 passed. It pins the parsed defaults, including `storage_path` `/home/testuser/.matter_server` and `LogLevelValue::Info`, against independent literals.
  - `cargo test -p rs-matter-ws-controller --test services_thread_testnodes_and_camera`: 16 passed.
  - `cargo test -p matter-rs-server --test e2e_matter_server e2e_thread_diagnostics_probe_otbr_rest_on_thread_rest_probe_port`: 1 passed, 11 filtered out.
  - `cargo test -p matter-rs-server --lib`: 2 passed.
  - `cargo clippy -p rs-matter-ws-controller -p matter-rs-server --lib -- -D warnings`: clean on a fresh check of `matter-rs-server`.
  - `rustfmt --edition 2024 --check` on `cli.rs` and `thread_diag.rs`: clean.
- **Deviations**: none. No test was added: the help text is now built from the constants, and the identical SHA-256 shows that the rendered output equals the old literals.
- **Open questions**:
  - `lib.rs` (outside this ticket) does not re-export `DEFAULT_STORAGE_DIR_NAME`, which is reachable as `matter_rs_server::cli::DEFAULT_STORAGE_DIR_NAME`. Adding it to the `pub use crate::cli::{..}` list would match the other `DEFAULT_*` constants.
  - `LogLevelValue` also derives `Default` with `#[default]` on `Info` (`crates/matter-rs-server/src/logging.rs:77`), a second definition of the default log level next to `DEFAULT_LOG_LEVEL` (line 30), in a file this ticket does not own. No code calls `LogLevelValue::default()` by name.

On 2026-11-10, in the second follow-up the Chief of Staff requested (with `LogLevelValue`'s `Default` and its direct uses in `crates/matter-rs-server/src/logging.rs`), `DEFAULT_LOG_LEVEL` is the only definition of the default log level, and `LogLevelValue::default()` returns it. This resolves the second open question above. Line numbers below are at `794b968` plus all changes.

- **Files changed**: only `crates/matter-rs-server/src/logging.rs`.
  - `LogLevelValue` no longer derives `Default` (line 63), and `Info` lost its `#[default]` attribute (line 75). rustfmt now keeps the shorter derive list on one line.
  - A new `impl Default for LogLevelValue` (lines 157-162) returns `DEFAULT_LOG_LEVEL`, and its doc comment says that constant is the only definition. It sits after the inherent `impl LogLevelValue`, next to the other trait impls.
  - The `Default` was kept on the enum and implemented from the constant, not the other way round: `Default::default()` is not callable in a `const` initializer on stable Rust, so `DEFAULT_LOG_LEVEL` could not be derived from it. Both items stay in `logging.rs`, and `lib.rs` is unchanged (no test needed a new re-export).
  - Direct uses: none to change. No code calls `LogLevelValue::default()`, no `#[derive(Default)]` type in the workspace holds a `LogLevelValue` field (`LogLevelState` derives no `Default`), and `RawCliOptions` fills `log_level` through `default_log_level`, which returns `DEFAULT_LOG_LEVEL` since the first follow-up.
- **Behavior**: unchanged. `LogLevelValue::default()` is `Info` before and after. A throwaway program compiled with `rustc` against the built `libmatter_rs_server.rlib` asserted `LogLevelValue::default() == LogLevelValue::Info == DEFAULT_LOG_LEVEL` and printed `info`. Its binary under `target/` was deleted, and no file was written outside `target/`.
- **Verification** (on the final tree):
  - `cargo clippy -p rs-matter-ws-controller -p matter-rs-server --lib -- -D warnings`: clean on a fresh check of `matter-rs-server`. `clippy::derivable_impls` does not fire because the body names a constant, not a variant.
  - `cargo doc --no-deps -p matter-rs-server`: no warnings.
  - `rustfmt --edition 2024 --check` on `logging.rs`, `cli.rs`, and `thread_diag.rs`: clean (`logging.rs` was clean before as well).
  - `cargo test -p matter-rs-server --test cli_dashboard_and_logging`: 10 passed.
  - `cargo test -p matter-rs-server --lib`: 2 passed.
  - `cargo test -p rs-matter-ws-controller --test services_thread_testnodes_and_camera`: 16 passed.
  - `cargo test -p matter-rs-server --test e2e_matter_server e2e_thread_diagnostics_probe_otbr_rest_on_thread_rest_probe_port`: 1 passed, 11 filtered out.
  - `matter-server --help`: SHA-256 `d831810d4c47aa2c21776aab0f0dd901c03ec8c420d081c022c7096a02dc664e`, still identical to the clean `794b968` tree. The binary was rebuilt after the `logging.rs` edit.
- **Deviations**: none. No test was added, because `Default` returning a constant is a default-only check.
- **Open question**: `impl Default for DynamicLogController` (`logging.rs:290-294`) still starts its console level at the literal `LogLevelValue::Info` (line 292). That is outside this follow-up's region, because it is `DynamicLogController`'s `Default`, not a use of `LogLevelValue`'s. Nothing in the workspace calls it (`MatterServer` builds its controller with `DynamicLogController::new`, `server.rs:1873`). Writing `Self::new(DEFAULT_LOG_LEVEL, None)` there would leave no other spelling of the default log level in production code.

On 2026-11-10, in the third follow-up the Chief of Staff approved, `impl Default for DynamicLogController` (`crates/matter-rs-server/src/logging.rs:290-294`) builds its controller with `Self::new(DEFAULT_LOG_LEVEL, None)` (line 292) instead of the literal `LogLevelValue::Info`. This resolves the open question above and completes this ticket.

- **Files changed**: only that line of `crates/matter-rs-server/src/logging.rs`.
- **Behavior**: unchanged. A throwaway program compiled with `rustc` against the rebuilt `libmatter_rs_server.rlib` asserted that `DynamicLogController::default()` has console level `LogLevelValue::Info` (equal to `DEFAULT_LOG_LEVEL`) and file level `None`, and printed `console=info file=None`. Its binary under `target/` was deleted.
- **Single definition**: `DEFAULT_LOG_LEVEL` (`logging.rs:30`) is now the only place production code spells the default log level. Every default reads it: `LogLevelValue::default()`, `DynamicLogController::default()`, the CLI parser (`default_log_level` and `CliOptions::default`), and `--help`. The remaining `LogLevelValue::Info` literals under `crates/matter-rs-server/src` are not defaults: `server.rs:1572` asks whether Info events reach the log file, and `logging.rs:1089` is a unit test input.
- **Verification** (on the final tree):
  - `cargo clippy -p rs-matter-ws-controller -p matter-rs-server --lib -- -D warnings`: clean on a fresh check of `matter-rs-server`.
  - `rustfmt --edition 2024 --check` on `logging.rs`, `cli.rs`, and `thread_diag.rs`: clean.
  - `cargo test -p matter-rs-server --test cli_dashboard_and_logging`: 10 passed.
  - `cargo test -p matter-rs-server --lib`: 2 passed.
  - `cargo test -p rs-matter-ws-controller --test services_thread_testnodes_and_camera`: 16 passed.
  - `cargo test -p matter-rs-server --test e2e_matter_server e2e_thread_diagnostics_probe_otbr_rest_on_thread_rest_probe_port`: 1 passed, 11 filtered out.
  - `matter-server --help`: SHA-256 `d831810d4c47aa2c21776aab0f0dd901c03ec8c420d081c022c7096a02dc664e`, still identical to the clean `794b968` tree. The binary was rebuilt after this edit.
- **Deviations**: none. No test was added (a default-only check).
- **Ticket summary**: across the ticket and its three follow-ups, `crates/rs-matter-ws-controller/src/thread_diag.rs`, `crates/matter-rs-server/src/cli.rs`, and `crates/matter-rs-server/src/logging.rs` changed. No manifest, `Cargo.lock`, test, `lib.rs`, `docs/`, ADR, spec, or wiki file changed. The open item for the Chief of Staff is the optional `lib.rs` re-export of `DEFAULT_STORAGE_DIR_NAME`, plus the wiki and `map.md` entries listed in the first comment.

On 2026-11-10, a review found that the test, Clippy, rustfmt, and `--help` results quoted in the four comments above do not record the upstream branch and HEAD that [Parallel Work](../../../docs/agents/parallel-work.md) rule 10 requires. Those runs used the live upstream working tree and predate rule 10, which was added after this ticket's work ended, so they are unverified. The wave's first pinned gate verified this ticket's changes. It ran `scripts/run-with-pinned-upstream.sh` (rule 11):

- At the pinned `matter-rs@d7d3ae3`: `cargo test --workspace` passed 204, failed 0, and ignored 3 in two identical runs, and Clippy with `-D warnings`, the rustfmt check, and `cargo +1.92 check --locked` were clean.
- Against upstream `main` at `matter-rs@438b937`: `cargo test --workspace` passed 204, failed 0, and ignored 3, and Clippy was clean.
