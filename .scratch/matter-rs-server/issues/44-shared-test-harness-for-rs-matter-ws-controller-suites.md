# Share One Test Harness Across the `rs-matter-ws-controller` Suites and Extend the No-Duplication Guardrail to Them

Status: ready-for-agent
Type: task
Blocked by: none

Follow [Parallel Work in One Shared Working Tree](../../../docs/agents/parallel-work.md).

## What to build

Found on 2026-11-10 by [ticket 36](36-shared-golden-storage-test-harness.md) (its Step 3 report and its Step 4 comment, "Follow-up, not migrated"), with the socket question of [ticket 39](39-keep-test-unix-socket-paths-within-sun-len.md) (its closing comment, "Open questions", second item). Line numbers below are at `36c6997`, with upstream `matter-rs@d7d3ae3`; the five suites below are unchanged since `794b968`.

Five suites in `crates/rs-matter-ws-controller/tests/` each carry their own scratch directory helper, and the copies drift:

| Suite | Helper (lines) | Directory | Stale directory from an earlier process | Failure |
|---|---|---|---|---|
| `ble_proxy_and_ota_upload.rs` | `NEXT_TEST_DIR_ID`, `ScopedTestDir` (42-77) | `<workspace>/target/test-ota-upload-staging/` | removed, error ignored (line 62) | panics |
| `compat_persisted_formats.rs` | `SCRATCH_COUNTER`, `ScopedScratchDir` (40-74) | `<workspace>/target/test-scratch/` | removed, error returned (line 59) | `io::Result`, which four tests take with `?` (lines 275, 453, 555, and 579) |
| `compat_wire_formats.rs` | `NEXT_SCRATCH_ID`, `repo_root`, `ota_fixture_dir`, `ScopedScratchDir` (59-102) | `<workspace>/target/test-scratch/` | removed, error ignored (line 87) | panics |
| `config_legacy_and_loaders.rs` | `TEST_DIR_COUNTER`, `ScopedProjectTempDir` (45-80) | `<workspace>/target/test-workspaces/` | removed, error ignored (line 65) | panics |
| `ws_session_and_controller_handler.rs` | `TempTestDir` (33-59) | `crates/rs-matter-ws-controller/target/test-scratch/` (lines 46-49) | not handled; the name adds a timestamp | panics |

The last one writes under the crate's own `target/`, which the root `.gitignore` does not ignore (its only `target` entry is `/target`, line 1), so files that a killed run leaves there show up as untracked; on 2026-11-10 an empty `crates/rs-matter-ws-controller/target/test-scratch/` sat in this working tree. `codec_and_custom_clusters.rs` and `services_thread_testnodes_and_camera.rs` define no scratch directory.

These suites cannot include `crates/matter-rs-server/tests/support/mod.rs`, which imports `matter_rs_server` (lines 45-46): `matter-rs-server` depends on `rs-matter-ws-controller`, never the reverse ([ADR-0001](../../../docs/adr/0001-three-crate-workspace-cli-lifecycle-and-multi-listener-http-server.md), lines 10-12), and rule 8 of the parallel-work rules leaves manifests alone (`crates/rs-matter-ws-controller/Cargo.toml` has no `[dev-dependencies]`). So the crate needs its own, server-free harness.

Ticket 36's no-duplication guardrail checks only `matter-rs-server`, in `crates/rs-matter-ws-client/tests/repo_guardrails.rs` (its block spans lines 2203-2827):

- `matter_rs_server_suites` (lines 2245-2266) keeps only the `.rs` files directly in `crates/matter-rs-server/tests/`;
- `SUPPORT_HELPERS` (lines 2213-2240) names the items of `MATTER_SERVER_TEST_SUPPORT` (line 2209), `reimplemented_support_helpers` (lines 2387-2431) recognizes each helper by what its code does, and `support_helper_reimplementations` (lines 2439-2458) names that one harness in every message;
- the live test `matter_rs_server_suites_reuse_the_shared_test_support_helpers` (lines 2460-2501) collects only `crates/matter-rs-server/tests/`.

It also does not know `support::ShortSocketDir` (`crates/matter-rs-server/tests/support/mod.rs:192-301`), which ticket 39 added for every Unix domain socket path of a `matter-rs-server` suite (`CODING_STANDARDS.md` Section 5, line 116). A helper that re-implements a socket directory under the system temporary directory is flagged, if at all, as a scratch-dir lifecycle and pointed to `support::ScopedScratchDir`, whose paths under `target/` grow with the workspace path and can exceed `SUN_LEN`. A test body that joins a socket file name onto a scratch path is not checked at all, because the guardrail skips test functions (ticket 39's open question).

Build:

1. **A server-free harness**, `crates/rs-matter-ws-controller/tests/support/mod.rs`, that a suite includes with `mod support;`, modeled on the `matter-rs-server` harness:
   - `workspace_root()`, and `ScopedScratchDir` with `new(prefix)` (under `target/test-scratch/`), `new_in(dir_name, prefix)` (under another directory of `target/`), `path()`, and removal on drop;
   - one stale-directory rule, as in the `matter-rs-server` harness: remove the directory that an earlier process with the same ID left, and panic with the path if that fails; refuse any path outside `<workspace>/target/`;
   - `std` only, and `#![allow(dead_code, reason = ...)]` as the `matter-rs-server` harness has it (lines 32-35), so a suite that uses part of it passes Clippy.
2. **Migrate the five suites.** Each includes `mod support;` and keeps no copy of a harness helper. What stays local is a thin same-named adapter with the signature that its test bodies or helpers call, or suite-specific:
   - `compat_persisted_formats.rs`: a `ScopedScratchDir::new` that returns `io::Result`, because its tests call it with `?`;
   - `compat_wire_formats.rs`: `repo_root`, which the ignored fixture generator calls (line 983), as a call of `support::workspace_root`, and `ota_fixture_dir`;
   - `ws_session_and_controller_handler.rs`: `TempTestDir`, or `build_test_controller_and_handler` (line 96) reading `path()` instead of the `path` field (lines 130 and 132); its directory moves under the workspace's `target/`.
   - A suite may keep its directory name through `new_in`.
3. **Extend the guardrail per crate.** One table entry per harness gives the crate's suites directory, the harness path, and the helpers that harness provides. The checker applies to each crate's suites only the helpers of that crate's harness and names that harness in its messages:
   - `rs-matter-ws-controller`: the scratch-dir lifecycle, recognized as today (an `impl Drop` that calls `remove_dir_all`, the `test-scratch` directory, or `CARGO_MANIFEST_DIR`), pointing to its `support::ScopedScratchDir` and `support::workspace_root`. The other six helpers are not checked there: the crate's only log capture, `ErrorEventRecorder` and `EventFieldText` in `services_thread_testnodes_and_camera.rs` (lines 1157-1207), stays local, as ticket 36 kept a single suite's capture local until a second suite needed it.
   - `matter-rs-server`: today's seven helpers, plus a Unix socket directory helper that points to `support::ShortSocketDir` (`new` and `socket_path`). It flags a non-test item that calls `env::temp_dir(` or names `"/tmp`, and any item, test functions included, that joins a socket file name onto a path (`.join("<name>.sock")`), which brings back the coupling that ticket 39 removed. The scratch-dir lifecycle entry's advice also names `support::ShortSocketDir` for Unix domain sockets, which answers ticket 39's question.
   - The live test `matter_rs_server_suites_reuse_the_shared_test_support_helpers` keeps its name, which `CODING_STANDARDS.md` Section 5 cites (line 119), and a new live test `rs_matter_ws_controller_suites_reuse_the_shared_test_support_helpers` runs the same pure checker on the other crate.

Today's `matter-rs-server` suites already pass the socket check: every socket they bind or connect to comes from `socket_path` (`cli_dashboard_and_logging.rs:598-599`, `e2e_matter_server.rs:305-307`, `1861-1863`, and `2030-2031`), and their other `.sock` literals are CLI or peer strings that are never joined onto a path (`cli_dashboard_and_logging.rs:97`, `137`, `203`, `260`, `482`, `484`, and `508`). No suite of either crate calls `env::temp_dir` or names `/tmp`.

## File ownership

At `36c6997`; the list is exhaustive:

- `crates/rs-matter-ws-controller/tests/support/mod.rs` (new)
- `crates/rs-matter-ws-controller/tests/ble_proxy_and_ota_upload.rs`: only the imports (lines 3-40) and lines 42-77 (`NEXT_TEST_DIR_ID`, `ScopedTestDir`); the eight tests stay unchanged
- `crates/rs-matter-ws-controller/tests/compat_persisted_formats.rs`: only the imports and lines 40-74 (`SCRATCH_COUNTER`, `ScopedScratchDir`); the seven tests stay unchanged
- `crates/rs-matter-ws-controller/tests/compat_wire_formats.rs`: only the imports and lines 59-102 (`NEXT_SCRATCH_ID`, `repo_root`, `ota_fixture_dir`, `ScopedScratchDir`); the ten tests, one of them ignored, stay unchanged
- `crates/rs-matter-ws-controller/tests/config_legacy_and_loaders.rs`: only the imports and lines 45-80 (`TEST_DIR_COUNTER`, `ScopedProjectTempDir`); the seven tests stay unchanged
- `crates/rs-matter-ws-controller/tests/ws_session_and_controller_handler.rs`: only the imports, lines 33-59 (`TempTestDir`), and the two `temp_dir.path` reads of `build_test_controller_and_handler` (lines 130 and 132); the ten tests stay unchanged
- `crates/rs-matter-ws-client/tests/repo_guardrails.rs`: only ticket 36's block (lines 2203-2827), including its section header
- Read-only: `crates/matter-rs-server/tests/support/mod.rs` and every `matter-rs-server` suite, which must pass the extended check as they are
- No manifest, nothing under `fixtures/` or `docs/`, and no `CODING_STANDARDS.md` (put proposed doc text for Section 5, lines 118-119, in Comments)

## Acceptance criteria

- [ ] **Server-free harness.** `crates/rs-matter-ws-controller/tests/support/mod.rs` provides `workspace_root` and `ScopedScratchDir` (`new`, `new_in`, `path`, removal on drop) under `<workspace>/target/`, with `std` only. It imports nothing from `matter_rs_server`, and no `Cargo.toml` or `Cargo.lock` changes.
- [ ] **Partial use compiles.** Each suite that includes `mod support;` passes Clippy `-D warnings`.
- [ ] **Five suites migrated.** Each of the five suites has `mod support;` and no copy of a harness helper; what stays local is a thin adapter that only calls `support`, or suite-specific.
- [ ] **Tests unchanged.** Every `#[test]` and `#[tokio::test]` function of the five suites is textually identical to `36c6997`, and the counts stay 8, 7, 10 (1 ignored), 7, and 10.
- [ ] **Only the workspace `target/`.** No suite of the crate writes under `crates/rs-matter-ws-controller/target/` any more.
- [ ] **Guardrail per crate.** `rs_matter_ws_controller_suites_reuse_the_shared_test_support_helpers` fails when a suite directly in `crates/rs-matter-ws-controller/tests/` re-implements the scratch-dir lifecycle, naming the file, line, item, helper, `crates/rs-matter-ws-controller/tests/support/mod.rs`, and its items. `matter_rs_server_suites_reuse_the_shared_test_support_helpers` keeps its seven checks and adds the socket check. Neither crate is checked for the other harness's helpers. Both pass on the migrated tree, and the new check fails on the five suites as they are at `36c6997`: show that once in an isolated copy, never in the shared tree (parallel-work rule 5), as ticket 36 did.
- [ ] **Short socket directories.** The `matter-rs-server` check flags a re-implemented socket directory and a socket file name joined onto a path, test functions included, and names `support::ShortSocketDir` in the message; today's `matter-rs-server` suites pass.
- [ ] **Bites.** Permanent pure `bite_` tests (parallel-work rule 5) prove each new violation, with its file, line, item, helper, harness path, and `support` items, and each passing case: thin wrappers, `ShortSocketDir::socket_path`, CLI socket strings such as `"/run/matter.sock"` and `PathBuf::from("/var/run/matter.sock")`, and a controller suite's log capture. The four existing `bite_support_helper_guardrail_*` tests keep every assertion; only their calls may change for the per-crate API.
- [ ] **All pass.** The five suites and `repo_guardrails` pass, Clippy `-D warnings` and `rustfmt --edition 2024 --check` are clean on every changed file, and nothing under `fixtures/` changes.

## Verification

```sh
scripts/run-with-pinned-upstream.sh --upstream d7d3ae3 --name a44 \
    'test -p rs-matter-ws-controller --test ble_proxy_and_ota_upload --test compat_persisted_formats --test compat_wire_formats --test config_legacy_and_loaders --test ws_session_and_controller_handler --no-fail-fast' \
    'clippy -p rs-matter-ws-controller --tests -- -D warnings'
CARGO_TARGET_DIR=target/agent-44 cargo test -p rs-matter-ws-client --test repo_guardrails
CARGO_TARGET_DIR=target/agent-44 cargo clippy -p rs-matter-ws-client --all-targets -- -D warnings
rustfmt --edition 2024 --check crates/rs-matter-ws-controller/tests/support/mod.rs \
    crates/rs-matter-ws-controller/tests/ble_proxy_and_ota_upload.rs crates/rs-matter-ws-controller/tests/compat_persisted_formats.rs \
    crates/rs-matter-ws-controller/tests/compat_wire_formats.rs crates/rs-matter-ws-controller/tests/config_legacy_and_loaders.rs \
    crates/rs-matter-ws-controller/tests/ws_session_and_controller_handler.rs crates/rs-matter-ws-client/tests/repo_guardrails.rs
git status --short -- fixtures Cargo.toml Cargo.lock crates/rs-matter-ws-controller/Cargo.toml
```

Use the upstream commit that the brief names if it is not `d7d3ae3` (parallel-work rule 11). `repo_guardrails` compiles no upstream code (ticket 36, Step 4), so it runs in the working tree with a private target dir; delete `target/agent-44` afterwards.

## Notes

- **Severity.** Low: test code and a guardrail only; production code is unchanged.
- **Sockets in this crate.** No suite of `rs-matter-ws-controller` binds a Unix domain socket ([ticket 39](39-keep-test-unix-socket-paths-within-sun-len.md) Notes; `ble_proxy_and_ota_upload.rs` passes socket path strings only to `normalize_peer_ip` and `reserve_ticket`), so its harness needs no `ShortSocketDir`. A suite that needs one later adds it to that harness and to the crate's table entry.
- **Out of scope.** The leftover empty directory `crates/rs-matter-ws-controller/target/test-scratch/` in a working tree is not tracked by git; remove it by hand if wanted.
- **Proposed doc text.** `CODING_STANDARDS.md` Section 5 (lines 118-119) names only the `matter-rs-server` harness and its guardrail; propose the wording for both harnesses and both live tests in Comments for the docs pass.

## Comments
