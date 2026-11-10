# Share One Golden-Storage Test Harness Across the End-to-End Suites

Status: closed
Type: task
Blocked by: none

Follow [Parallel Work in One Shared Working Tree](../../../docs/agents/parallel-work.md).

## What to build

Found on 2026-11-10 at `794b968` (upstream `matter-rs@d7d3ae3`) while planning Wave 5, in which tickets [29](29-unmodeled-float-attributes-served-as-bit-patterns.md), [30](30-migrated-nodes-reported-available-at-startup.md), [31](31-legacy-migration-fidelity-gaps.md), and 34 each add an end-to-end suite on the [golden storage set](../../../fixtures/compat/golden-storage/README.md). A dual-axis review on 2026-11-10 had already flagged a re-implemented scratch-dir helper as a duplication smell. Line numbers below are at `794b968`.

Five suites in `crates/matter-rs-server/tests/` each carry their own copy of one harness, and the copies drift in names, signatures, and details:

- **Workspace root:** `workspace_root` in `compat_golden_storage_e2e.rs` (lines 42-48), `compat_golden_storage_credential_readiness_e2e.rs` (45-51), `legacy_octet_string_migration_e2e.rs` (226-232), and `second_instance_store_lock_e2e.rs` (40-46); `repo_root` in `epoch_wire_parity_e2e.rs` (184-190).
- **Scratch directory:** `ScopedScratchDir` in four suites (63-91, 83-111, 241-269, and `epoch_wire_parity_e2e.rs` 192-220) and `ScratchDir` in `second_instance_store_lock_e2e.rs` (48-71). When a stale directory left by an earlier process cannot be removed, four copies ignore the error (`drop(..)` or `.ok()`) and one panics.
- **Golden set, copy, and snapshot:** `golden_storage_dir` three times (50-55, 53-58, 234-239) and once inline (`second_instance_store_lock_e2e.rs` 86-101); `copy_dir_recursive` four times (93-104, 113-124, 271-282, and `second_instance_store_lock_e2e.rs` 73-84); `snapshot_tree` three times (106-121, 126-140, 284-299).
- **Scratch storage with a seal key:** four signatures for one job: `prepare_scratch_storage(scratch, seal_key_file: &str)` (`compat_golden_storage_e2e.rs` 123-134), `prepare_scratch_storage(scratch, SealKey)` (`compat_golden_storage_credential_readiness_e2e.rs` 142-156), `prepare_scratch_storage(scratch)`, which also replaces the node file (`legacy_octet_string_migration_e2e.rs` 301-316), and `copy_golden_storage(&ScratchDir)` (`second_instance_store_lock_e2e.rs` 86-101).
- **Node file edits:** `legacy_octet_string_migration_e2e.rs` replaces the scratch `4558762474457838398.json` (301-316 and 574-584); `e2e_matter_server.rs` parses and edits it as `serde_json` twice (2185-2202 and 2565-2586).
- **Local options and start:** `local_options` three times (`compat_golden_storage_e2e.rs` 136-147, `legacy_octet_string_migration_e2e.rs` 318-329, `second_instance_store_lock_e2e.rs` 103-114), and the same arguments inline in `GoldenStorageServer::start_with_log_file` (`compat_golden_storage_credential_readiness_e2e.rs` 203-242) and `start_with_commissioned_node` (`epoch_wire_parity_e2e.rs` 222-276), both followed by the same builder, start, and `MatterWsClient::connect` lines.
- **Expected files and devices:** `read_expected` and `expected_str` twice (`compat_golden_storage_e2e.rs` 57-61 and 170-174, `compat_golden_storage_credential_readiness_e2e.rs` 60-64 and 66-70); a Commissionable Node with its QR Onboarding Payload twice (`compat_golden_storage_e2e.rs` 149-168, and inline in `epoch_wire_parity_e2e.rs` 222-276).

Build one documented module, `crates/matter-rs-server/tests/support/mod.rs`, that a suite includes with `mod support;`:

- **Step 1:** extract the API, and prove that it compiles under Clippy `-D warnings` in a suite that uses only part of it by adding nothing but `mod support;` to one suite.
- **Step 2,** after the Chief of Staff's "proceed": move the helper sections of the five suites to the module, with test names, counts, and bodies unchanged.

Constraints: no manifest change (rule 8 of the parallel-work rules); nothing under `fixtures/` changes; `e2e_matter_server.rs` stays untouched (the Wave 5 plan keeps it out of this ticket).

## File ownership

- `crates/matter-rs-server/tests/support/mod.rs` (new)
- `crates/matter-rs-server/tests/compat_golden_storage_e2e.rs`: only the imports (lines 11-34) and the helper section (36-174, `SERVER_ID` to `expected_str`); both tests (180-347 and 353-460) and the generator section (463-991) stay unchanged
- `crates/matter-rs-server/tests/compat_golden_storage_credential_readiness_e2e.rs`: only the imports (10-29), lines 31-185 (`COMMITTED_SEAL_KEY_FILE` to `add_device_off_the_network`), and the body of `GoldenStorageServer::start_with_log_file` (203-242); `readiness` to `seal_key_log_lines` (280-354) and the four tests (360-644) stay unchanged
- `crates/matter-rs-server/tests/legacy_octet_string_migration_e2e.rs`: only the imports (13-27), `NODE_FILE_NAME` and `SEAL_KEY_RAW_FILE` (29-31), lines 224-329 (`SCRATCH_COUNTER` to `local_options`), and `prepare_scratch_storage_with_node_file` and `served_value_mismatches` (574-637); the node file data (33-222 and 455-572), `CapturedWarning` to `rejection_warning_mismatches` (639-739), and both tests stay unchanged
- `crates/matter-rs-server/tests/second_instance_store_lock_e2e.rs`: only the imports (11-21) plus one `mod support;` line, `SERVER_ID` (23), and lines 38-119 (`SCRATCH_SEQ` to `matter_server_builder`); lines 121-191 and the four tests (193-385) stay unchanged
- `crates/matter-rs-server/tests/epoch_wire_parity_e2e.rs`: only the imports (16-31) and lines 182-276 (`NEXT_SCRATCH_ID` to `start_with_commissioned_node`); the data (33-180), lines 278-351 and 520-528, and the three tests stay unchanged
- Step 3 (reopened on 2026-11-10; lines at `794b968`):
  - `crates/matter-rs-server/tests/cli_dashboard_and_logging.rs`: only the imports (3-30) and `SCRATCH_COUNTER` and `ScopedScratchDir` (32-67); the ten tests stay unchanged
  - `crates/matter-rs-server/tests/compat_empty_ca_smoke.rs`: only the imports (26-41) and `SCRATCH_COUNTER` and `ScopedScratchDir` (273-307); the four tests stay unchanged
  - `crates/matter-rs-server/tests/compat_wire_e2e.rs`: only the imports (13-38) and lines 52-119 (`NEXT_SCRATCH_ID` to `start_matter_server`); the five tests stay unchanged
  - `crates/matter-rs-server/tests/e2e_matter_server.rs`: only the imports (3-48), `E2E_DIR_SEQ` and `ScopedE2eDir` (50-86), `copy_golden_storage` (2102-2134), `add_commissionable_device` (2519-2541), and the body of `add_legacy_network_interfaces_to_node_5` (2567-2586); the twelve tests stay unchanged
- Step 4 (reopened on 2026-11-10): the tail of `crates/rs-matter-ws-client/tests/repo_guardrails.rs`, after line 2201 (the last test of ticket 29), which this ticket owns since ticket 29 closed; from Step 4 on, `crates/matter-rs-server/tests/support/mod.rs` belongs to ticket 39 (agent A39)
- Review remediation (Standards review, 2026-11-10): `crates/matter-rs-server/tests/support/mod.rs` again (ticket 39 has closed); the helper sections and imports of `legacy_octet_string_migration_e2e.rs`, `legacy_migration_fidelity_e2e.rs`, `legacy_float_migration_e2e.rs`, `epoch_wire_parity_e2e.rs`, `compat_wire_e2e.rs`, `compat_golden_storage_credential_readiness_e2e.rs`, and `node_availability_e2e.rs` (only `add_device_for_node_5` and its imports, since ticket 30 may append a test); the tail of `crates/rs-matter-ws-client/tests/repo_guardrails.rs` from line 2202
- No manifest, nothing under `fixtures/` or `docs/`, and no `CODING_STANDARDS.md` (see Proposed doc text in Comments)

## Acceptance criteria

- [x] **One documented API.** `tests/support/mod.rs` makes a scratch copy of `fixtures/compat/golden-storage/storage/` under `target/` with a choice of seal key, edits the scratch node file as `serde_json` before start, and starts `MatterServer` + `MatterWsClient` + `VirtualFabricNetwork` on it with the usual local options.
- [x] **Partial use compiles.** A suite with nothing but `mod support;` added passes Clippy `-D warnings` and its tests, with no manifest change.
- [x] **Five suites migrated.** Each of the five suites has `mod support;` and no copy of a helper that the module provides. What stays local is suite-specific, or an adapter with the signature its test bodies call.
- [x] **Tests unchanged.** Every `#[test]` and `#[tokio::test]` function of the five suites is textually identical to `794b968`, and the counts stay 3 (one of them ignored), 4, 2, 4, and 3.
- [x] **Step 3: no duplicates left.** `cli_dashboard_and_logging.rs`, `compat_empty_ca_smoke.rs`, `compat_wire_e2e.rs`, and `e2e_matter_server.rs` take their scratch directories, and `e2e_matter_server.rs` its golden storage copy and Commissionable Node, from the module; their tests are textually unchanged.
- [x] **Step 4: guardrail.** `matter_rs_server_suites_reuse_the_shared_test_support_helpers` fails when a suite in `crates/matter-rs-server/tests/*.rs` re-implements a helper of `tests/support/mod.rs`, passes with today's thin same-named wrappers, and is proven by permanent `bite_` tests.
- [x] **All pass, fixtures untouched.** The five suites pass; Clippy `-D warnings` and `rustfmt --check` are clean on them; nothing under `fixtures/` changes; no `Cargo.toml` or `Cargo.lock` changes.

## Verification

```sh
cargo test -p matter-rs-server --test compat_golden_storage_e2e --test compat_golden_storage_credential_readiness_e2e --test legacy_octet_string_migration_e2e --test second_instance_store_lock_e2e --test epoch_wire_parity_e2e
cargo clippy -p matter-rs-server --test compat_golden_storage_e2e --test compat_golden_storage_credential_readiness_e2e --test legacy_octet_string_migration_e2e --test second_instance_store_lock_e2e --test epoch_wire_parity_e2e -- -D warnings
rustfmt --edition 2024 --check crates/matter-rs-server/tests/support/mod.rs crates/matter-rs-server/tests/compat_golden_storage_e2e.rs crates/matter-rs-server/tests/compat_golden_storage_credential_readiness_e2e.rs crates/matter-rs-server/tests/legacy_octet_string_migration_e2e.rs crates/matter-rs-server/tests/second_instance_store_lock_e2e.rs crates/matter-rs-server/tests/epoch_wire_parity_e2e.rs
(cd fixtures/compat/golden-storage && sha256sum -c SHA256SUMS)
git status --short -- fixtures Cargo.toml Cargo.lock crates/matter-rs-server/Cargo.toml
cargo test -p rs-matter-ws-client --test repo_guardrails
```

## Notes

- **Out of scope:** `e2e_matter_server.rs` keeps its own `ScopedE2eDir` (52-86, under `target/e2e/` to keep Unix socket paths short), `copy_golden_storage` (2102-2134), `add_commissionable_device` (2519-2541), and node file edits. The module's `add_commissionable_device` has the same signature, so a later ticket that owns that file can switch it over.
- **Kept in their suites:** `CapturedWarning`, `WarningCapture`, and `rejection_warning_mismatches`, because only `legacy_octet_string_migration_e2e.rs` captures warnings (move them to the module when a second suite needs them); `snapshot_storage` of `second_instance_store_lock_e2e.rs`, which also records directories and skips a live `controller.redb`; and the generator helpers of `compat_golden_storage_e2e.rs`.
- **New suites:** the golden-storage suites of tickets 29, 30, 31, and 34 use the module instead of redefining any of its helpers (Wave 5 plan).

## Comments

On 2026-11-10, Step 1 is done; Step 2 waits for the Chief of Staff's "proceed".

- **Files changed:** `crates/matter-rs-server/tests/support/mod.rs` (new) and one `mod support;` line in `crates/matter-rs-server/tests/second_instance_store_lock_e2e.rs`, which uses none of the module yet.
- **Choice: `#![allow(dead_code, reason = ...)]` at the top of `support/mod.rs`, no manifest change.** Each file under `tests/` is its own crate, and behind a private `mod support;` every module item that a suite does not use is `dead_code`, an error under `-D warnings`. A throwaway probe crate under `target/` (rustc 1.99.1, removed afterwards) showed five `dead_code` errors for `mod support;` with unused items, and a clean run with the module-level allow. Alternatives considered:
  - a support crate as a dev-dependency or workspace member: the usual fix, but a manifest change (rule 8);
  - `pub mod support;` in every suite: also clean without an allow in the probe, because rustc treats `pub` items reachable from a test crate's root as used; but it relies on that rustc behavior, hides unused items all the same, and every suite must remember the `pub`;
  - `#[expect(dead_code)]`: fails with `unfulfilled_lint_expectations` in a suite that uses every item it covers;
  - `#[allow(dead_code)] mod support;` in each suite: the same allow, repeated in every suite.

  The allow covers only `dead_code` in the module: suites keep full linting, and the module gets every other rustc and Clippy lint (a run with a restriction lint added reported findings inside `tests/support/mod.rs`, so Clippy does check it). The cost: an item that no suite uses any more goes unreported. The module also allows `clippy::unwrap_used` and `clippy::expect_used` itself, as `CODING_STANDARDS.md` Section 2 permits for tests, so it does not depend on the including suite's attributes.
- **Making the wrong path impossible:** every helper that writes, or starts a Matter Server (`copy_dir_recursive`, `prepare_scratch_storage`, `edit_node_file`, `local_options`, `local_options_with`), panics on a path outside `<workspace>/target/`, so no test can edit or migrate the committed set in place.
- **API** (all `pub` in `support`; every helper panics with the path or value on failure):

  ```rust
  pub const SERVER_ID: &str = "server-1-fff1";
  pub const NODE_FILE_NAME: &str = "4558762474457838398.json";
  pub const SEAL_KEY_RAW_FILE: &str = "seal-master.key.bin";
  pub const SEAL_KEY_HEX_FILE: &str = "seal-master.key.hex";
  pub const WRONG_SEAL_KEY: [u8; 32] = [0x42; 32];
  pub fn workspace_root() -> PathBuf;
  pub fn golden_storage_dir() -> PathBuf; // fixtures/compat/golden-storage/
  pub fn read_expected(file_name: &str) -> serde_json::Value; // expected/<file_name>
  pub fn expected_str<'a>(value: &'a serde_json::Value, field: &str) -> &'a str;
  pub fn snapshot_tree(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>>;
  pub fn copy_dir_recursive(src: &Path, dst: &Path);
  pub struct ScopedScratchDir; // target/test-scratch/<prefix>-<pid>-<seq>, removed on drop
  impl ScopedScratchDir { pub fn new(prefix: &str) -> Self; pub fn path(&self) -> &Path; }
  pub enum SealKey { CommittedRaw, CommittedHex, Wrong }
  pub fn prepare_scratch_storage(scratch: &Path, seal_key: SealKey) -> PathBuf; // <scratch>/storage
  pub fn edit_node_file(storage_dir: &Path, edit: impl FnOnce(&mut serde_json::Value));
  pub fn local_options(storage_dir: &Path) -> CliOptions; // --port 0 --listen-address 127.0.0.1
  pub fn local_options_with(storage_dir: &Path, extra_args: &[&str]) -> CliOptions;
  pub struct LocalMatterServer {
      pub server: Arc<MatterServer>,
      pub client: MatterWsClient,
      pub vnet: Arc<VirtualFabricNetwork>,
  }
  impl LocalMatterServer {
      pub async fn start(storage_dir: &Path, vnet: Arc<VirtualFabricNetwork>) -> Self;
      pub async fn start_with(builder: MatterServerBuilder, vnet: Arc<VirtualFabricNetwork>) -> Self;
  }
  pub fn add_commissionable_device(
      vnet: &VirtualFabricNetwork,
      instance_name: &str,
      discriminator: u16,
      product_id: u16,
      ip_address: &str,
  ) -> String; // QR Onboarding Payload; passcode 20202021, vendor 0xFFF1
  pub async fn served_value_mismatches(
      ws_client: &MatterWsClient,
      expected: &[(u64, &str, serde_json::Value)],
  ) -> Vec<String>; // start_listening and read_attribute against (node_id, Attribute Path, value)
  ```

  `edit_node_file` writes the edited file back with `serde_json::to_vec_pretty`; the workspace's `arbitrary_precision` feature keeps every number as written. `ScopedScratchDir::new` panics when it cannot remove a stale directory, so no test runs on leftover files. `start_with` sets the builder's Virtual Fabric Network to `vnet`, so `vnet` is always the one the server runs on; build the builder from `local_options_with` for extra flags (`--log-file`, `--disable-auto-subscription`) and add settings such as `with_legacy_debounce_delay`.
- **Step 2 plan:**
  - `compat_golden_storage_e2e.rs` imports the module's helpers and keeps two adapters with the signatures its tests call: `prepare_scratch_storage(scratch, seal_key_file: &str)`, which maps the file name to a `SealKey`, and `add_commissionable_device(vnet)`, with its fixed name, discriminator, product ID, and address.
  - `compat_golden_storage_credential_readiness_e2e.rs` keeps its two-variant `SealKey` (its tests name `SealKey::Committed`), mapped to `support::SealKey::CommittedHex` and `Wrong`, and keeps `expected_credential`, `add_device_off_the_network` (a device reachable over BLE only), and `GoldenStorageServer`, whose `start_with_log_file` uses `prepare_scratch_storage`, `local_options_with`, and `LocalMatterServer::start_with`.
  - `legacy_octet_string_migration_e2e.rs` turns `prepare_scratch_storage(scratch)` and `prepare_scratch_storage_with_node_file` into two-line adapters over `prepare_scratch_storage(.., SealKey::CommittedRaw)` and `edit_node_file`, and takes `served_value_mismatches` from the module.
  - `second_instance_store_lock_e2e.rs` imports `ScopedScratchDir as ScratchDir` and keeps `copy_golden_storage` and `matter_server_builder` as one-line adapters.
  - `epoch_wire_parity_e2e.rs` builds `start_with_commissioned_node` from `add_commissionable_device`, `local_options_with`, and `LocalMatterServer::start_with`.
  - A script compares the text of every test function with `794b968`.
- **Tests run** (Step 1): `rustfmt --edition 2024 --check` on both files: clean. `cargo clippy -p matter-rs-server --test second_instance_store_lock_e2e -- -D warnings`: clean. `cargo test -p matter-rs-server --test second_instance_store_lock_e2e`: 4 passed. `cargo +1.92 check -p matter-rs-server --test second_instance_store_lock_e2e --locked`: clean. `git status` lists nothing under `fixtures/` and no manifest.
- **Deviations:** none.
- **Open questions:** none.
- **Proposed doc text** (for the docs pass after the wave; A35 owns `CODING_STANDARDS.md` Section 5 in this wave):
  - `CODING_STANDARDS.md` Section 5, a new sub-bullet under "Single Highest Testing Seam": "End-to-end suites in `crates/matter-rs-server/tests/` that start a Matter Server on scratch storage include the shared harness `tests/support/mod.rs` with `mod support;`, and take their scratch directories, golden storage copies (`prepare_scratch_storage` with a `SealKey`), node file edits (`edit_node_file`), local options, and started `LocalMatterServer` from it instead of redefining them. Its helpers write only under `target/`."
  - `fixtures/compat/golden-storage/README.md`, Consumers, after "Each one copies the files it needs into a scratch directory and works on the copy.": "Except `e2e_matter_server.rs`, they make that copy with the shared harness `crates/matter-rs-server/tests/support/mod.rs` (`prepare_scratch_storage`, `edit_node_file`)." Apply it only in a commit that changes no `Cargo.lock` (guardrail 6).
- **Upstream items:** none.

On 2026-11-10, Step 2 is done: the five suites take their harness from `tests/support/mod.rs`, whose API has not changed since Step 1 and is frozen for the wave (later changes are additive and made only by this ticket's owner).

- **Files changed** (helper sections only; 80 lines added and 597 removed across the five suites; line numbers in the working tree):
  - `compat_golden_storage_e2e.rs` imports `SEAL_KEY_HEX_FILE`, `SEAL_KEY_RAW_FILE`, `SERVER_ID`, `ScopedScratchDir`, `SealKey`, `copy_dir_recursive`, `expected_str`, `golden_storage_dir`, `local_options`, `read_expected`, `snapshot_tree`, and `workspace_root`, and keeps two adapters: `prepare_scratch_storage(scratch, seal_key_file: &str)` (line 41), which maps the file name to a `SealKey`, and `add_commissionable_device(vnet)` (line 51). The generator helpers stay.
  - `compat_golden_storage_credential_readiness_e2e.rs` imports `LocalMatterServer`, `ScopedScratchDir`, `expected_str`, `golden_storage_dir`, `local_options_with`, `prepare_scratch_storage`, `read_expected`, and `snapshot_tree`. Its two-variant `SealKey` (line 40) converts into `support::SealKey` (`Committed` to `CommittedHex`), and `GoldenStorageServer::start_with_log_file` uses `local_options_with` and `LocalMatterServer::start_with`.
  - `legacy_octet_string_migration_e2e.rs`: `prepare_scratch_storage(scratch)` (line 226) and `prepare_scratch_storage_with_node_file` (line 475) are adapters over `support::prepare_scratch_storage(.., SealKey::CommittedRaw)` and `edit_node_file`; `served_value_mismatches` comes from the module.
  - `second_instance_store_lock_e2e.rs` imports `ScopedScratchDir as ScratchDir`; `copy_golden_storage` (line 44) and `matter_server_builder` (line 48) are one-line adapters.
  - `epoch_wire_parity_e2e.rs`: `start_with_commissioned_node` (line 183) uses `add_commissionable_device`, `local_options_with`, and `LocalMatterServer::start_with`.
- **Upstream hazard.** Another session changed the upstream working tree (`/home/gp/Projects/matter-rs`) from 17:50 on; from 18:17 its `main` is `1d2b70d`, two commits after `d7d3ae3`, with 1,533 staged lines in 8 files under `crates/rs-matter-controller/`. I polled from 18:19 to 18:29 (rule 3) and clean `main` at `d7d3ae3` did not come back, so the Step 1 runs (17:55 to 18:08) and the working-tree runs of suites 1 to 4 (18:13 to 18:18) are superseded. To verify against `d7d3ae3` exactly without touching upstream, I built a pinned copy under `target/agent-36-pin/` (removed afterwards): `git archive 794b968` of this repository plus this ticket's six files, next to the read-only export `git -C /home/gp/Projects/matter-rs archive d7d3ae3`, so the relative path dependency resolved to `d7d3ae3`.
- **Tests run** (upstream state in brackets):
  - [`d7d3ae3`, pinned copy] `cargo test --offline --locked -p matter-rs-server` on the five suites: 15 passed, 1 ignored (`compat_golden_storage_e2e` 2 and 1 ignored, `compat_golden_storage_credential_readiness_e2e` 4, `legacy_octet_string_migration_e2e` 2, `second_instance_store_lock_e2e` 4, `epoch_wire_parity_e2e` 3).
  - [`d7d3ae3`, pinned copy] `cargo clippy --offline --locked -p matter-rs-server` with the five `--test` targets and `-D warnings`: clean.
  - [`d7d3ae3`, pinned copy] the ignored generator, `--test compat_golden_storage_e2e generate_golden_storage_fixture_set -- --ignored`: passed, writing only to the copy's `target/`.
  - [`d7d3ae3`, pinned copy] `cargo +1.92 check --offline --locked -p matter-rs-server` with the five `--test` targets: clean.
  - [`1d2b70d` plus 8 staged files, working tree, 18:27] the five suites: 15 passed, 1 ignored (for information only).
  - [`1d2b70d` plus 8 staged files, working tree, 18:24] `cargo test -p rs-matter-ws-client --test repo_guardrails` (it compiles no upstream code, and no upstream manifest has changed since `d7d3ae3`): 19 passed and 2 failed, both on other agents' in-flight files: `schedule_1_markdown_relative_links_resolve_across_repository` (ticket 30, line 171) and `float_bit_patterns_only_in_codec_float_module` (`crates/rs-matter-ws-controller/src/codec.rs` and `legacy.rs`). No guardrail objects to `tests/support/mod.rs`, its `dead_code` allow, or this ticket.
  - [no upstream code involved] `rustfmt --edition 2024 --check` on the six files: clean. A script comparing every `#[test]` and `#[tokio::test]` function, with its attributes and doc comments, against `794b968`: all 16 identical, with the same names and order. `sha256sum -c SHA256SUMS` in `fixtures/compat/golden-storage/` and `fixtures/compat/ota/`: OK. `git status` lists nothing under `fixtures/` and no manifest. No em or en dash in the seven files.
- **Deviations:**
  - When the credential readiness suite's Matter Server fails to start, the panic reads `start MatterServer: <error>` (from `LocalMatterServer::start_with`) and no longer names the seal key; the test bodies are unchanged.
  - `ScopedScratchDir::new` panics when it cannot remove a stale directory, as the copy in `second_instance_store_lock_e2e.rs` did; the other four copies ignored that error.
  - `legacy_octet_string_migration_e2e.rs` writes its node file once instead of twice, with the same final bytes.
- **Suites that still define a helper the module provides** (working-tree lines; all four files are unchanged since `794b968`):
  - `cli_dashboard_and_logging.rs`: `SCRATCH_COUNTER` (32) and `ScopedScratchDir` (34-67, with the workspace root computed inline at 40).
  - `compat_empty_ca_smoke.rs`: `SCRATCH_COUNTER` (273) and `ScopedScratchDir` (276-307, with the workspace root computed inline at 282).
  - `compat_wire_e2e.rs`: `NEXT_SCRATCH_ID` (52), `repo_root` (54-61), and `ScopedScratchDir` (67-95).
  - `e2e_matter_server.rs`: `ScopedE2eDir` (50-86, under `target/e2e/` to keep Unix socket paths short), `copy_golden_storage` (2104-2134, with a nested `copy_dir` at 2105), `add_commissionable_device` (2520-2541, the module's signature), `add_legacy_network_interfaces_to_node_5` (2567-2586, an `edit_node_file` equivalent), and an inline node file edit in a test body (2185).
  - The same-named adapters in the five migrated suites (listed under Files changed) delegate to `support::`; the Phase B suites `legacy_float_migration_e2e.rs`, `legacy_migration_fidelity_e2e.rs`, and `migrated_node_attributes_e2e.rs` include `mod support;` and define none of these names (checked at 18:30).
- **Open questions:** none for this ticket. For the proposed no-duplication guardrail: a pure checker over `crates/matter-rs-server/tests/*.rs` could flag these names, scratch-directory structs, and the literals `4558762474457838398.json` and `seal-master.key.bin` outside `tests/support/`, accepting a same-named function whose body calls `support::` and, until a ticket migrates them, the four files above.

On 2026-11-10, the Chief of Staff reopened this ticket for Step 3: move the remaining duplicates listed above to `tests/support/mod.rs` (`ScopedScratchDir` in `cli_dashboard_and_logging.rs` and `compat_empty_ca_smoke.rs`; `repo_root` and `ScopedScratchDir` in `compat_wire_e2e.rs`; `ScopedE2eDir`, `copy_golden_storage`, and `add_commissionable_device` in `e2e_matter_server.rs`, keeping `add_legacy_network_interfaces_to_node_5` local if it is suite-specific), with test bodies, names, and counts unchanged and only additive API changes. `e2e_matter_server.rs` must compile at every step, because tickets 30, 31, and 34 run it as a regression check. Verification runs in the pinned layout (`target/pin/matter-rs`, a read-only upstream clone at `d7d3ae3`, with this ticket's copy at `target/pin/matter-rs-server-a36` and `CARGO_TARGET_DIR=target/pin/target`). Also report whether a suite in `crates/rs-matter-ws-controller/tests/` duplicates these helpers. No guardrail in this wave.

On 2026-11-10, Step 3 is done: no suite in `crates/matter-rs-server/tests/` defines its own copy of a helper that `tests/support/mod.rs` provides any more, apart from same-named adapters that the unchanged test bodies call.

- **Additive API change** in `tests/support/mod.rs`: `ScopedScratchDir::new_in(dir_name: &str, prefix: &str) -> Self` creates `target/<dir_name>/<prefix>-<pid>-<seq>`, and `new(prefix)` is now `new_in("test-scratch", prefix)`. The private `assert_under_target` now also rejects a `..` component, which `Path::starts_with` let through (`target/../fixtures` starts with `target`); no suite passes one, including the three Phase B suites.
- **Files changed** (helper sections only; the nine migrated suites now have 120 lines added and 829 removed against `794b968`):
  - `cli_dashboard_and_logging.rs` and `compat_empty_ca_smoke.rs`: `SCRATCH_COUNTER` and `ScopedScratchDir` are replaced by `use support::ScopedScratchDir`. In `compat_empty_ca_smoke.rs`, the re-executed helper child still runs from the same test binary.
  - `compat_wire_e2e.rs`: `NEXT_SCRATCH_ID`, `repo_root`, and `ScopedScratchDir` come from the module; `ota_fixture_dir` stays local over `workspace_root()`, and `start_matter_server` builds its options with `local_options_with`. It still connects no `MatterWsClient`, so the WebSocket Session counts in that suite's diagnostic snapshots do not change.
  - `e2e_matter_server.rs`: `ScopedE2eDir` is a two-method wrapper over `ScopedScratchDir::new_in("e2e", ..)` and keeps `target/e2e/`, whose short paths keep the Unix domain socket paths of its sections 1, 6, and 7 within `SUN_LEN`. `copy_golden_storage` is a one-line adapter over `prepare_scratch_storage(.., SealKey::CommittedRaw)`, and the local `add_commissionable_device` is gone, since the module's has the same signature. `add_legacy_network_interfaces_to_node_5` stays local, because the `0/51/0` value is specific to the suite, and now edits the node file through `edit_node_file`.
- **Tests run in the pinned layout** (upstream `d7d3ae3` exactly): the read-only clone `target/pin/matter-rs`, beside `target/pin/matter-rs-server-a36` (`git archive 794b968` plus this ticket's ten test files), with the private `CARGO_TARGET_DIR=target/pin/target-a36`. The copy and the private target are removed. The runs that I took with the shared `target/pin/target` between 18:37 and 18:42, before the Chief of Staff's correction, are superseded by these, and that shared directory may still hold units built from this copy.
  - Baseline, the four suites at `794b968`: `cli_dashboard_and_logging` 9 passed and 1 failed, `compat_empty_ca_smoke` 3 passed and 1 ignored, `compat_wire_e2e` 5 passed, `e2e_matter_server` 12 passed. The failure, `prepare_unix_socket_path_handles_missing_stale_active_and_regular_files`, is environmental: under the 66-byte copy root its socket path exceeds `SUN_LEN` (`bind active UnixListener: ... "path must be shorter than SUN_LEN"`).
  - After Step 3: the same results for the four suites (the same environmental failure and nothing else), and the five Step 2 suites 15 passed and 1 ignored. The ignored generator passed. `cargo clippy --offline --locked` with the nine `--test` targets and `-D warnings`: clean. `cargo +1.92 check --offline --locked` with them: clean.
  - An earlier run with the shared target saw `e2e_ble_proxy_base64_fields_interoperate_with_an_independent_rfc4648_peer` fail once at `794b968` under parallel load; it passed three times alone and in every later run, so it is a timing flake of an unchanged test.
- **Tests run in the working tree** (upstream `da137b7`, then with 3 changed files, from another session; for information):
  - From 18:46 to 18:53 the tree did not compile because of another agent's in-flight edits of `crates/rs-matter-ws-controller/src/session.rs` and `handler.rs`; I promoted each of the four files after its pinned verification and retried per rule 3.
  - 18:53: `cargo clippy -p matter-rs-server` with the four Step 3 `--test` targets and `-D warnings`: clean (the five Step 2 suites and the three Phase B suites were checked clean with the additive module at 18:42).
  - 18:54: the nine suites: `cli_dashboard_and_logging` 10 passed, with the `SUN_LEN` test passing on the short path, `compat_empty_ca_smoke` 3 and 1 ignored, `compat_wire_e2e` 5, `e2e_matter_server` 12, and the five Step 2 suites 15 and 1 ignored.
  - 18:54: `cargo test -p rs-matter-ws-client --test repo_guardrails`: 21 passed.
  - No compile involved: `rustfmt --edition 2024 --check` on the ten files: clean. Every test function of the nine suites is identical to `794b968`, with names, order, and counts unchanged (10, 4 with 1 ignored, 5, and 12; 3 with 1 ignored, 4, 2, 4, and 3). `sha256sum -c` passes in `fixtures/compat/golden-storage/` and `fixtures/compat/ota/`, nothing under `fixtures/` and no manifest changed, and the files hold no em or en dash.
- **`crates/rs-matter-ws-controller/tests/` (report only):** five suites define their own scratch directory, all unchanged since `794b968`: `ble_proxy_and_ota_upload.rs` `ScopedTestDir` (44-77); `compat_persisted_formats.rs` `SCRATCH_COUNTER` and `ScopedScratchDir` (40-74); `compat_wire_formats.rs` `NEXT_SCRATCH_ID`, `repo_root`, `ota_fixture_dir`, and `ScopedScratchDir` (59-102); `config_legacy_and_loaders.rs` `TEST_DIR_COUNTER` and `ScopedProjectTempDir` (45-80); `ws_session_and_controller_handler.rs` `TempTestDir` (33-59). None copies the golden storage set. They cannot include `crates/matter-rs-server/tests/support/mod.rs`, which imports `matter_rs_server`, a crate that `rs-matter-ws-controller` must not depend on (strict layering), so sharing them needs a second, server-free module in that crate.
- **Deviations:** none beyond Step 2.
- **Open questions:** whether to clear the shared `target/pin/target`.
- **Proposed doc text** (replaces the second Step 2 proposal): `fixtures/compat/golden-storage/README.md`, Consumers, after "Each one copies the files it needs into a scratch directory and works on the copy.": "They make that copy with the shared harness `crates/matter-rs-server/tests/support/mod.rs` (`prepare_scratch_storage`, `edit_node_file`)." Apply it only in a commit that changes no `Cargo.lock` (guardrail 6). The Step 2 proposal for `CODING_STANDARDS.md` Section 5 stands, plus: "Use `ScopedScratchDir::new_in` for a suite that needs short paths."

On 2026-11-10, the Chief of Staff reopened this ticket for Step 4: append to the tail of `crates/rs-matter-ws-client/tests/repo_guardrails.rs` (owned by this ticket since ticket 29 closed) a guardrail, written as a pure checker with permanent bite tests (rule 5 of the parallel-work rules), that fails when a suite in `crates/matter-rs-server/tests/*.rs` re-implements a helper of `tests/support/mod.rs` (scratch-dir lifecycle, recursive copy, golden storage preparation, local options, commissionable-device setup), passes with today's thin same-named wrappers, and fails on a re-implementation. Record the five `rs-matter-ws-controller` suites as a follow-up without migrating them. From now on `crates/matter-rs-server/tests/support/mod.rs` belongs to agent A39 (ticket 39), so this ticket no longer edits it.

On 2026-11-10, Step 4 is done: the guardrail `matter_rs_server_suites_reuse_the_shared_test_support_helpers` fails when a suite in `crates/matter-rs-server/tests/*.rs` re-implements a helper of `tests/support/mod.rs`.

- **Files changed:** only the tail of `crates/rs-matter-ws-client/tests/repo_guardrails.rs`, 570 new lines after line 2201 (the section header is at line 2204). `tests/support/mod.rs` is unchanged and now belongs to ticket 39.
- **The check** (a pure checker, `CODING_STANDARDS.md` Section 5 and rule 5 of the parallel-work rules):
  - `matter_rs_server_suites(relative_files)` keeps the `.rs` files directly in `crates/matter-rs-server/tests/`, so the harness under `tests/support/` is not checked.
  - `suite_items(text)` splits a rustfmt-formatted suite into its top-level items, with `//` comments cut off, and marks `#[test]` and `#[tokio::test]` functions.
  - `support_helper_reimplementations(suites)` returns one violation per helper that a non-test item re-implements, naming the file, the line, the item, the helper, `crates/matter-rs-server/tests/support/mod.rs`, and the `support` items to use. It recognizes code by what it does, not by its name:
    - scratch-dir lifecycle: a `Drop` impl that calls `remove_dir_all`, the `test-scratch` directory, or `CARGO_MANIFEST_DIR`;
    - recursive copy: a `read_dir` call and a `copy` call in one item;
    - golden storage preparation: the golden set's path (`"golden-storage"` or `compat/golden-storage`), `seal-master.key.bin`, `seal-master.key.hex`, or `4558762474457838398`;
    - local options: `CliOptions` with the literals `"--listen-address"` and `"127.0.0.1"`;
    - commissionable-device setup: a device built with `new_with_valid_attestation` and bound with `let`, whose only change is `ip_addresses = vec![..]`, with its QR Onboarding Payload.
  - A wrapper that only calls `support` contains none of these and passes, whatever its name. Test functions are not checked, so a test may build inline what it tests (the ignored fixture generator does). A device variant that `support::add_commissionable_device` cannot build also passes: a builder call chained to the constructor, or another field or method of the device, as in `add_device_off_the_network` (BLE only) and `legacy_migration_fidelity_e2e.rs`'s `add_root_endpoint_only_commissionable_device` (root endpoint only).
- **Tests** (pure; no `bite_` test touches the tree):
  - `bite_support_helper_guardrail_names_file_line_item_helper_and_support_items`: renamed copies of the pre-ticket helpers (`workspace_dir`, `TempDir` and its `Drop`, `copy_tree`, `golden_copy`, `options`, `add_device`) give exactly seven violations, each checked for its file and line, item, helper, the harness path, and the `support` items.
  - `bite_support_helper_guardrail_accepts_thin_wrappers_device_variants_and_test_bodies`: today's wrappers (`ScopedE2eDir`, `copy_golden_storage`, `add_commissionable_device`, `matter_server_builder`), the scratch prefix `"golden-storage-credential-readiness"`, both device variants, comments that name the golden set, and a test that builds everything inline give no violation.
  - `bite_support_helper_guardrail_checks_only_the_suites_directly_in_matter_rs_server_tests`: only the two suites at the top of `crates/matter-rs-server/tests/` are kept, not `tests/support/mod.rs`, other directories, `src/`, or another crate's tests.
- **Verification** (19:07 to 19:09; this package does not depend on upstream, whose `matter-rs` HEAD was `da137b7` with 13 changed files):
  - `CARGO_TARGET_DIR=target/agent-36 cargo test -p rs-matter-ws-client --test repo_guardrails`: 25 passed, 0 failed (21 before, plus the live check and three `bite_` tests).
  - `cargo clippy -p rs-matter-ws-client --all-targets -- -D warnings`: clean.
  - `rustfmt --edition 2024 --check` on the file: clean. No em or en dash.
  - Real history, once and outside the shared tree: in an isolated copy under `target/` (`git archive 794b968`, the new `repo_guardrails.rs` and `support/mod.rs`, and a read-only export of upstream `d7d3ae3`, removed afterwards), the live check fails with exactly 50 violations across the nine suites as they were before this ticket: 25 scratch-dir lifecycle, 5 recursive copy, 11 golden storage preparation, 6 local options, and 3 commissionable-device setup.
- **Follow-up, not migrated (report only):** five suites in `crates/rs-matter-ws-controller/tests/` keep their own scratch directory, all unchanged since `794b968`: `ble_proxy_and_ota_upload.rs` `ScopedTestDir` (44-77); `compat_persisted_formats.rs` `SCRATCH_COUNTER` and `ScopedScratchDir` (40-74); `compat_wire_formats.rs` `NEXT_SCRATCH_ID`, `repo_root`, `ota_fixture_dir`, and `ScopedScratchDir` (59-102); `config_legacy_and_loaders.rs` `TEST_DIR_COUNTER` and `ScopedProjectTempDir` (45-80); `ws_session_and_controller_handler.rs` `TempTestDir` (33-59). They cannot include `crates/matter-rs-server/tests/support/mod.rs`, which imports `matter_rs_server`, a crate that `rs-matter-ws-controller` must not depend on, so a follow-up ticket needs a second, server-free harness (`crates/rs-matter-ws-controller/tests/support/mod.rs`) and can then widen `matter_rs_server_suites` to that directory.
- **Follow-up for ticket 39:** an additive `support` helper that adds a commissionable device after a caller's change (for example a closure over `&mut VirtualCommissionableDevice`) would let both device variants become thin wrappers.
- **Deviations:** none.
- **Proposed doc text:** `CODING_STANDARDS.md` Section 5, in the bullet "Keep repository guardrail tests (`tests/repo_guardrails.rs`) passing", after "Schedule 1 Wiki Lint & Link Check rules on `.scratch/wiki/*.md`,": "the reuse of the shared `matter-rs-server` test harness `crates/matter-rs-server/tests/support/mod.rs` by every suite in `crates/matter-rs-server/tests/`,".

On 2026-11-10, the remediation of the Standards review is done, with upstream `matter-rs` pinned at `d7d3ae303dba889a0a9ab6aba93170f3f9fb2ff1` (rule 10): the log capture, the single-attribute read, and the hand-built devices of the suites now come from `tests/support/mod.rs`, and the no-duplication guardrail covers them.

- **Additive `support` API:**
  - `LEGACY_MIGRATION_LOG_TARGET`; `CapturedEvent` (`level`, `target`, `fields`, and `field(name)`); `EventCapture`, a `tracing` layer that records every info, warning, and error event, with `install()`, `take()`, and `migration_events(level)`.
  - `read_attribute_value(client, node_id, path) -> Option<serde_json::Value>`: the reconciled return type, which tells a path that `read_attribute` does not serve apart from a served `null`.
  - `CommissionableDeviceBuilder`, with `new(instance_name, discriminator, product_id)`, `ip_address`, `customize_device`, `customize_payload`, and `add_to(vnet) -> (VirtualCommissionableDevice, String)`, where the returned device shares its state with the added one. `add_commissionable_device` now builds through it.
- **Migrated** (helper sections and imports only; working-tree lines):
  - Log capture: `legacy_migration_fidelity_e2e.rs` drops `CapturedEvent`, `EventCapture`, `FieldText`, and its `LEGACY_MIGRATION_LOG_TARGET`, and imports the first two from `support`. `legacy_octet_string_migration_e2e.rs` drops `CapturedWarning`, `WarningCapture`, `FieldText`, and its `LEGACY_MIGRATION_LOG_TARGET`, and imports `EventCapture as WarningCapture` (its test body names that type). `rejection_warning_mismatches` (line 484) now keeps only `Level::WARN` events, because the shared capture also records info and error events.
  - `read_attribute_value`: `legacy_float_migration_e2e.rs` uses the shared one, which has the same signature. `epoch_wire_parity_e2e.rs` (line 258) and `compat_wire_e2e.rs` (line 621) keep same-named adapters that return `serde_json::Value` through `unwrap_or_default()` (`null` when absent, as before), because their unchanged test bodies compare with a bare value.
  - Devices: `add_root_endpoint_only_commissionable_device` (`legacy_migration_fidelity_e2e.rs:491`), `add_device_for_node_5` (`node_availability_e2e.rs:157`), and `add_device_off_the_network` (`compat_golden_storage_credential_readiness_e2e.rs:65`) are thin wrappers over `CommissionableDeviceBuilder`, with `customize_device` (endpoints, `pre_commission_for_fabric`, BLE address) and `customize_payload` (BLE discovery).
- **Left unchanged:** the device at `node_availability_e2e.rs:308` lies inside the test body of `sleeping_lit_icd_stays_available_and_is_reported_not_awake`, and test bodies stay unchanged; the guardrail does not check test bodies. A change that may edit that body can write `CommissionableDeviceBuilder::new("lit-icd", 3500, 0x8002).ip_address("192.168.77.20:5540").customize_device(|device| device.with_icd_support(true)).add_to(&running.vnet)`.
- **Guardrail** (tail of `repo_guardrails.rs`; `SUPPORT_HELPERS` grows from 5 to 7 entries):
  - Commissionable-device setup now flags every `new_with_valid_attestation` call in a helper. The Step 4 exemption for device variants is gone, because the builder takes any change.
  - Log capture flags an `impl` of `Visit`, or of a `Layer` with an `on_event` method; attribute read flags `ApiCommand::ReadAttribute` in a helper.
  - The new `bite_support_helper_guardrail_names_customized_devices_log_captures_and_attribute_reads` checks the four violations of a root-endpoint-only device, a read helper, a capture layer, and a field visitor, each for its file and line, item, helper, harness path, and `support` items.
  - The passing case is renamed `bite_support_helper_guardrail_accepts_thin_wrappers_and_test_bodies`; it now holds builder-based device wrappers, the read adapter, the renamed `EventCapture` import, and a test that builds its device and reads inline.
- **Verification**, only through `scripts/run-with-pinned-upstream.sh --upstream d7d3ae3 --name a36-fix`, from 20:21 to 20:23. The script reported the pin `target/pin/d7d3ae303dba/matter-rs` clean and detached at `d7d3ae303dba889a0a9ab6aba93170f3f9fb2ff1` (upstream `main` was then `438b9371650e`), and the copy as the working tree on `794b968` with 43 changed paths. All four commands passed:
  - `cargo test -p matter-rs-server --tests --no-fail-fast`: `cli_dashboard_and_logging` 10, `compat_empty_ca_smoke` 3 and 1 ignored, `compat_golden_storage_credential_readiness_e2e` 4, `compat_golden_storage_e2e` 2 and 1 ignored, `compat_wire_e2e` 5, `e2e_matter_server` 12, `epoch_wire_parity_e2e` 3, `legacy_float_migration_e2e` 4, `legacy_migration_fidelity_e2e` 6, `legacy_octet_string_migration_e2e` 2, `migrated_node_attributes_e2e` 2, `node_availability_e2e` 11, and `second_instance_store_lock_e2e` 4 passed; nothing failed.
  - `cargo test -p rs-matter-ws-client --test repo_guardrails`: 26 passed.
  - `cargo clippy -p matter-rs-server --tests -- -D warnings` and `cargo clippy -p rs-matter-ws-client --all-targets -- -D warnings`: clean.
  - Without a build: `rustfmt --edition 2024 --check` on the nine edited files is clean, and none holds an em or en dash. Nothing under `fixtures/` and no manifest changed in this round. The kept target dir is deleted.
- **Tests unchanged:**
  - The comparison with `794b968` finds identical test functions in the seven tracked suites of this ticket, with the same names, order, and counts. It also lists the body changes that ticket 39 made in `cli_dashboard_and_logging.rs` and `e2e_matter_server.rs`, files that this round does not touch.
  - The three untracked suites have no committed baseline. My edits there were exact replacements of helper items and imports, each matched once, and their counts equal the last results recorded in tickets 29 and 30: `legacy_float_migration_e2e` 4, `legacy_migration_fidelity_e2e` 6, and `node_availability_e2e` 11.
- **Deviations:** the device at `node_availability_e2e.rs:308` stays, as above.
- **Open questions:** none.
