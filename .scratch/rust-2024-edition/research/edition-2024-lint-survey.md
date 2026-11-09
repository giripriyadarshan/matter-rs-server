# Edition 2024 Lint Survey: matter-rs-server workspace

- On 2026-11-09, base `matter-rs-server@734c889` (`style: reformat workspace with rustfmt style_edition 2024`), clean tree, edition 2021, resolver 2. Toolchain rustc/cargo/clippy 1.99.1, rustfmt 1.10.0; MSRV toolchain 1.92.0.
- Scope: 3 members (`rs-matter-ws-client`, `rs-matter-ws-controller`, `matter-rs-server`), 16 `src/` + 9 `tests/` files, about 62k lines. No Cargo features, no doctests (0 code fences in doc comments).
- Path dependency `rs-matter-controller` (`/home/gp/Projects/matter-rs`, read-only here) was already flipped to edition 2024 / resolver 3 / rust-version 1.92 by the upstream session (uncommitted), with `pub mod r#gen`. It compiled cleanly in every run below; no error originated in upstream sources.
- Line numbers refer to `matter-rs-server@734c889` unless marked otherwise.
- Raw outputs kept next to this file: `survey-short.txt` (short format), `survey-human.txt` (full notes), `survey-condensed.txt` (destructor notes folded).

## 1. Command and totals

`cargo clippy --workspace --all-targets --message-format=short -- -W rust-2024-compatibility` (exit 0, 12.5 s).

| Lint | Hits | Machine fix by `cargo fix --edition` |
| --- | --- | --- |
| `keyword_idents_2024` | 3 (1 `src`, 2 `tests`) | `gen` -> `r#gen` |
| `rust_2024_incompatible_pat` | 2 sites (3 `ref` modifiers), `src` | remove the redundant `ref` |
| `if_let_rescope` | 3, `src` | rewrite to a single-arm `match` (preserves 2021 order) |
| `tail_expr_drop_order` | 20 (18 `src`, 2 `tests`) | none (advisory) |
| **Total** | **28** | |

Per target: `rs-matter-ws-client` lib 2 (lib test identical); `rs-matter-ws-controller` lib 18 (lib test identical), test `config_legacy_and_loaders` 1; `matter-rs-server` lib 4 (lib test identical), test `e2e_matter_server` 3. All other test targets: 0.

Zero hits (12 of the 16 group members): `edition_2024_expr_fragment_specifier`, `impl_trait_overcaptures`, `boxed_slice_into_iter`, `static_mut_refs`, `dependency_on_unit_never_type_fallback`, `never_type_fallback_flowing_into_unsafe`, `deprecated_safe_2024`, `missing_unsafe_on_extern`, `unsafe_attr_outside_unsafe`, `unsafe_op_in_unsafe_fn`, `rust_2024_guarded_string_incompatible_syntax`, `rust_2024_prelude_collisions`.

## 2. All hits

| # | Lint | Location | Code |
| --- | --- | --- | --- |
| 1 | `keyword_idents_2024` | `crates/rs-matter-ws-controller/src/legacy.rs:22:5` | `gen::{CertBuilder, MatterCertType},` (in `use rs_matter_controller::rs_matter::cert::{..}`) |
| 2 | `keyword_idents_2024` | `crates/rs-matter-ws-controller/tests/config_legacy_and_loaders.rs:16:5` | `gen::{CertBuilder, MatterCertType},` |
| 3 | `keyword_idents_2024` | `crates/matter-rs-server/tests/e2e_matter_server.rs:29:5` | `gen::{CertBuilder, MatterCertType},` |
| 4 | `rust_2024_incompatible_pat` | `crates/rs-matter-ws-controller/src/legacy.rs:1890:41` | `if let (Some(icac_id), Some(ref ica_kp)) = (fabric_cfg.icac_id, &fabric_cfg.ica_key) {` |
| 5 | `rust_2024_incompatible_pat` | `crates/rs-matter-ws-controller/src/legacy.rs:1956:55` | `let rotated_noc = if let (Some(icac_id), Some(ref ica_kp), Some(ref icac_bytes)) =` |
| 6 | `if_let_rescope` | `crates/rs-matter-ws-controller/src/handler.rs:1605:23` | `} else if let Ok(node) = self.controller.node(node_id).await {` |
| 7 | `if_let_rescope` | `crates/rs-matter-ws-controller/src/handler.rs:3126:28` | `let available = if let Ok(node) = self.controller.node(node_id).await {` |
| 8 | `if_let_rescope` | `crates/rs-matter-ws-controller/src/services.rs:842:12` | `if let Ok(rt) = tokio::runtime::Handle::try_current() {` |
| 9 | `tail_expr_drop_order` | `crates/rs-matter-ws-client/src/lib.rs:4444:47` | `if let Some(tx) = map.remove(&success.message_id) {` |
| 10 | `tail_expr_drop_order` | `crates/rs-matter-ws-client/src/lib.rs:4449:47` | `if let Some(tx) = map.remove(&err.message_id) {` |
| 11 | `tail_expr_drop_order` | `crates/rs-matter-ws-controller/src/ble_proxy.rs:2099:40` | `if let Ok((client, res)) = join_handle.await {` |
| 12 | `tail_expr_drop_order` | `crates/rs-matter-ws-controller/src/ble_proxy.rs:2390:64` | `match tokio::time::timeout(Duration::from_secs(5), bin_rx).await {` |
| 13 | `tail_expr_drop_order` | `crates/rs-matter-ws-controller/src/ble_proxy.rs:2563:29` | `if let Ok(rt) = tokio::runtime::Handle::try_current() {` |
| 14 | `tail_expr_drop_order` | `crates/rs-matter-ws-controller/src/handler.rs:1328:62` | `push_node_time(&invokers, &attrs, now_ms, "UTC").await` |
| 15 | `tail_expr_drop_order` | `crates/rs-matter-ws-controller/src/handler.rs:3702:10` | `.await` (of `verify_device_attestation_with_report(&input, &trust_store, .., &AttestationPolicy::WarnAndContinue)`) |
| 16 | `tail_expr_drop_order` | `crates/rs-matter-ws-controller/src/handler.rs:3801:23` | `match tokio::time::timeout(dur, comm_fut).await {` |
| 17 | `tail_expr_drop_order` | `crates/rs-matter-ws-controller/src/handler.rs:3806:26` | `comm_fut.await` |
| 18 | `tail_expr_drop_order` | `crates/rs-matter-ws-controller/src/handler.rs:5467:82` | `match tokio::time::timeout(self.config.case_connection_timeout, sub_fut).await {` |
| 19 | `tail_expr_drop_order` | `crates/rs-matter-ws-controller/src/services.rs:842:25` | `if let Ok(rt) = tokio::runtime::Handle::try_current() {` (same site as #8) |
| 20 | `tail_expr_drop_order` | `crates/rs-matter-ws-controller/src/thread_diag.rs:2699:25` | `if let Ok(rt) = tokio::runtime::Handle::try_current() {` |
| 21 | `tail_expr_drop_order` | `crates/rs-matter-ws-controller/src/thread_diag.rs:2772:35` | `if let Ok(pair) = h.await {` |
| 22 | `tail_expr_drop_order` | `crates/rs-matter-ws-controller/src/thread_diag.rs:3378:31` | `if let Some(handle) = st.debounce_handle.take() {` |
| 23 | `tail_expr_drop_order` | `crates/matter-rs-server/src/server.rs:1327:9` | `self.cert_import_slot.lock().unwrap_or_else(\|e\| e.into_inner()).clone()` (function tail) |
| 24 | `tail_expr_drop_order` | `crates/matter-rs-server/src/server.rs:1736:23` | `match TcpListener::bind(sock_addr).await {` |
| 25 | `tail_expr_drop_order` | `crates/matter-rs-server/src/server.rs:1776:27` | `match UnixListener::bind(&path) {` |
| 26 | `tail_expr_drop_order` | `crates/matter-rs-server/src/logging.rs:1036:31` | `if let Some(fl) = ctrl.file_logger() {` |
| 27 | `tail_expr_drop_order` | `crates/matter-rs-server/tests/e2e_matter_server.rs:118:68` | `send_raw_http_stream(&mut stream, method, path, headers, body).await` |
| 28 | `tail_expr_drop_order` | `crates/matter-rs-server/tests/e2e_matter_server.rs:130:68` | `send_raw_http_stream(&mut stream, method, path, headers, body).await` |

## 3. Analysis (model: upstream survey section 5)

Upstream facts used below (read-only): `MatterController::node(&self, u64) -> Result<CommissionedNode, ControllerError>`; `CommissionedNode { node_id: u64, controller: MatterController }` is a cheap `Arc`-backed handle with no custom `Drop` (the broadcast/mpsc `Sender` destructors in the lint notes are inside the shared controller, which `self.controller` keeps alive); `ControllerError` is a plain `thiserror` enum. `tokio::runtime::TryCurrentError` and `JoinError` have no destructor side effects. A completed future owns nothing (its locals were dropped when it returned `Ready`).

### 3.1 `keyword_idents_2024` (3): keep `r#gen`

All three import `rs_matter_controller::rs_matter::cert::gen::{CertBuilder, MatterCertType}`. Upstream keeps `pub mod r#gen` for path fidelity with `project-chip/rs-matter`, so a 2024 consumer must spell it `cert::r#gen`. Decision 4 allows `r#gen` only for this import. No alias or rename.

### 3.2 `rust_2024_incompatible_pat` (2 sites, 3 modifiers): take the machine fix

- `legacy.rs:1890`: `Some(ref ica_kp)` matches `&fabric_cfg.ica_key` (type `&Option<_>`), so the default binding mode is already by-reference and `ref` is a no-op in 2021; it is an error in 2024. Removing it keeps `ica_kp: &_`.
- `legacy.rs:1956`: same for `Some(ref ica_kp)` and `Some(ref icac_bytes)` against `&fabric_cfg.ica_key` and `&icac_tlv`. Bindings stay `&_`; `icac_bytes.clone()` still clones the `Vec<u8>`.
- Behavior identical; the compiler proves it (a type change would fail to build).

### 3.3 `if_let_rescope` (3): 2024 behavior is safe; no `match` rewrite needed

The lint fires because the scrutinee type has significant destructors. `cargo fix --edition` will rewrite each site to a single-arm `match` to keep the 2021 drop point. That is unnecessary here, so the rewrites are to be reverted to the original `if let` (net zero diff at these sites):

- `handler.rs:1605` (`process_node`, tail of the async block, `else if let` with no trailing `else`): the value is `Result<CommissionedNode, ControllerError>`. `Ok`: the node handle moves into `node`, dropped at the end of the then-block in both editions. `Err`: the error is dropped at the end of the `if let` instead of after `maybe_handler` (which is `None` on this path). No code runs between the two drop points. The std `Mutex` guard `st` inside the then-block is a block-scoped `let` in both editions, and no guard is created by the scrutinee. Safe. (The fixed form `match .. { Ok(node) => {..} _ => {} }` would also trip `clippy::single_match`.)
- `handler.rs:3126` (`let available = if let Ok(node) = .. { .. } else { rec.lifecycle_state == Operational };`): `Ok` as above. `Err`: the error now drops before the `else` block instead of at the end of the `let` statement. The `else` block only compares a field of the local `rec`; no lock, no I/O, no `.await`. Safe.
- `services.rs:842` (`NodeProcessor` LIT batch, function tail, also hit #19): the value is `Result<Handle, TryCurrentError>`. `Ok`: `rt` moves out; the then-block's `self.state` std `Mutex` guard `st` is a block-scoped `let` in both editions. `Err`: the error (no destructor side effects) drops before the `else` block, which only does `flag.store(false, SeqCst)`. Safe.

### 3.4 `tail_expr_drop_order` (20): 2024 drop order is safe at every site; no rewrite, no `#[allow]`

Lock guards and borrows:

- `ws-client lib.rs:4444`, `4449` (reader task, tail of a `match` arm; `map` is a tokio `MutexGuard` local, `guard` a std `RwLockWriteGuard` in a sibling block): the temporary is `Option<oneshot::Sender<..>>` from `map.remove(..)`. `Some`: `tx` is moved out and consumed by `tx.send(..)` inside the block while `map` is held (both editions). `None`: trivial. The moved-from/`None` value now drops before `map` instead of after it; no `Sender` destructor runs at either point, so no waiter is woken differently. Safe.
- `thread_diag.rs:2699` (`schedule_rebuild`, `st` is a std `MutexGuard` held for the whole function): the temporary is `Result<Handle, TryCurrentError>`, moved-from (`Ok`) or a `TryCurrentError`. It now drops before `this` and `st`; `st` is still released at function exit, so the guard is not extended and nothing new runs under it. `rt` (then-block binding) drops under the guard in both editions. Safe.
- `thread_diag.rs:3378` (`stop`, `st` std `MutexGuard`): the temporary is `Option<JoinHandle<()>>` from `take()`. `Some`: moved into `handle`, aborted, dropped at the end of the then-block under the guard (both editions). `None`: trivial. Guard lifetime unchanged. Safe.
- `server.rs:1327` (`wait_for_certificate_import`, tail `self.cert_import_slot.lock()..clone()`): the temporary is a std `MutexGuard`. It is now released before the local `maybe_task: Option<JoinHandle<..>>` is dropped, instead of after. `maybe_task` was already moved out by `if let Some(handle) = maybe_task` or is `None`. The guard is shortened, never extended. Safe and preferable.

Futures, JoinHandles, channels:

- `ble_proxy.rs:2099` (tail of the `for join_handle in handles` body): temporaries are the completed `JoinHandle` awaitee and `Result<(client, res), JoinError>`. `Ok`: both fields move into bindings (`client` drops at the end of the then-block in both editions). `Err`: `JoinError` (no side effects). A completed task's `JoinHandle` drop only releases its reference (no abort). They now drop at the end of the body instead of the end of the iteration; nothing runs in between and the `scan_state` std `Mutex` guard is confined to an earlier block. Safe.
- `ble_proxy.rs:2390` (tail of `read_characteristic_value`): the temporary is `Timeout<oneshot::Receiver<Vec<u8>>>`. It now drops before the local `bin_tx`. `bin_tx` is either moved into the GATT observer map or still local, in which case no one else holds either end, so the close order is unobservable. Both drops happen at function return with no code in between; the `gatt_observers` guard is block-scoped earlier. Safe.
- `ble_proxy.rs:2563` (inside `Drop for WebSocketBleGattConnection`): the temporary is `Result<Handle, TryCurrentError>`; `Ok` moves `rt` out (it spawns the `disconnect` task, which takes `conn`), `Err` has no side effects. On `Err`, `conn` (an `Arc` clone) now drops after the temporary instead of before; `self.connection` keeps the target alive, so the refcount order is unobservable. Safe.
- `handler.rs:1328` (tail of `sync_time` async block), `handler.rs:3702` (tail `match` of the attestation verifier), `e2e_matter_server.rs:118`, `130` (tails of `send_raw_http_tcp` / `send_raw_http_unix`): the temporary is a completed future borrowing locals (`invokers`/`attrs`, `input`/`trust_store`, `stream`). At `3702` the second temporary is `&AttestationPolicy::WarnAndContinue` (fieldless variant). 2024 drops the future before the locals it borrows, which is the natural order; the sockets still close at function exit. Safe.
- `handler.rs:3801`, `3806` (`let comm_res = if let Some(timeout_s) = .. { let dur = ..; match timeout(dur, comm_fut).await {..} } else { comm_fut.await };`): on timeout, dropping the `Timeout` cancels the in-flight `MatterController::commission` future. 2021 dropped it at the end of the `let comm_res` statement, 2024 at the end of the branch block. Only the move of the branch value into `comm_res` happens in between, so cancellation still completes before `match comm_res` runs. The only reordered local is `dur` (`Duration`, no destructor). Safe.
- `handler.rs:5467` (tail of `cmd_enable_auto_subscription`): the temporary is `Timeout<start_subscription future>`. On timeout it is cancelled (releasing any tokio `MutexGuard` it holds on the node subscription) before the local `node` handle drops, instead of after. Both happen at function return with nothing in between; `node` has no custom `Drop`. Safe and natural (the future borrows `node`).
- `thread_diag.rs:2772` (tail of `for h in &mut handles` body): temporaries are the `&mut JoinHandle` awaitee (a reference) and `Result<(u64, Option<..>), JoinError>` (`Ok` moves `pair` into `results`). Safe.
- `server.rs:1736`, `1776` (tails of the bind-loop arm blocks): temporaries are the completed `TcpListener::bind` future and `io::Result<TcpListener>` / `io::Result<UnixListener>`. `Ok` moves the listener into `tcp_listeners` / `unix_listeners`; `Err` returns early with an `io::Error`. They now drop at the end of the arm block instead of the end of the iteration; the only reordered local is `sock_addr` (`Copy`). Safe.
- `logging.rs:1036` (tail of the `for ctrl in controllers.iter().rev()` body in `on_event`): the temporary is `Option<RotatingFileLogger>` (owned clone, moved into `fl`). `fl` is pushed or dropped at the end of the then-block in both editions; the `global_tracing_bridge()` `RwLock` read guard is a temporary of the earlier `let controllers = ..;` statement. Safe.

Verdict: no `match`/`let` rewrite and no `#[allow(tail_expr_drop_order)]` (the lint is inert after the bump). Where 2024 changes anything observable at all, it releases a guard or drops a finished future earlier, never later.

### 3.5 `impl_trait_overcaptures` and never-type fallback: 0 hits

- No return-position `impl Trait` in `crates/` (grep `-> impl `: 0), so nothing can over-capture.
- `dependency_on_unit_never_type_fallback` / `never_type_fallback_flowing_into_unsafe`: 0 hits.

## 4. Grep audit (non-lint edition items)

| Check | Hits | Notes |
| --- | --- | --- |
| `std::env::set_var` / `remove_var`, `static mut`, `extern` blocks, `#[no_mangle]` / `#[export_name]` / `#[link_section]` | 0 | `forbid(unsafe_code)` and the `unsafe` token guardrail stay green |
| `macro_rules!` | 0 | No `expr` fragments to keep |
| Doctests (code fences in `///` / `//!`) | 0 | Merged 2024 doctests have no effect |
| `use std::future::Future;` made redundant by the 2024 prelude | 2 | `rs-matter-ws-controller/src/session.rs:5`, `src/services.rs:4` (both private `use`); no `IntoFuture` imports, no fully qualified `std::future::Future` bounds |
| `#[cfg(not(unix))]` blocks (not compiled on Linux) | 5 | `matter-rs-server/src/lib.rs:118`, `server.rs:153`, `server.rs:1792`, `cli.rs:1813`, `ws-controller/src/ota_upload.rs:992`: checked by hand; no `gen`, `ref` patterns, nested `if`, or scrutinee guards |
| Manifest keys | - | No underscore keys, no `[features]`, no `[workspace.dependencies]`; members already inherit `edition` and `[lints]` |

## 5. Planned resolutions

1. `cargo fix --edition --workspace --all-targets --allow-dirty`: keep 3 `r#gen` and the `ref` removals; revert the 3 `if_let_rescope` `match` rewrites (section 3.3); no `expr_2021` expected (no macros).
2. Manifests: `resolver = "3"`, `edition = "2024"`, `rust-version = "1.92"`, members `rust-version.workspace = true`; `rustfmt.toml` `edition = "2024"`.
3. `cargo clippy --fix` for `clippy::collapsible_if` let chains, then `cargo fmt --all`; review for short-circuit order and scrutinee guard scopes.
4. Optional tidy: drop the 2 redundant `use std::future::Future;`.

## 6. Applied changes (working tree, uncommitted)

| Change class | Count | Notes |
| --- | --- | --- |
| `gen` -> `r#gen` (`cargo fix --edition`) | 3 | `ws-controller/src/legacy.rs:22`, `ws-controller/tests/config_legacy_and_loaders.rs:16`, `matter-rs-server/tests/e2e_matter_server.rs:29`. rustfmt keeps their position in the `use` lists |
| Redundant `ref` removed (`cargo fix --edition`, `rust_2024_incompatible_pat`) | 2 sites, 3 modifiers | `legacy.rs:1890` `Some(ica_kp)`; `legacy.rs:1956` `Some(ica_kp), Some(icac_bytes)` (HEAD line numbers) |
| `if_let_rescope` single-arm `match` rewrites (`cargo fix --edition`) | 3 applied, 3 reverted | `handler.rs:1605`, `handler.rs:3126`, `services.rs:842` restored to the original `if let` (section 3.3); `git diff` of both files was empty after the revert |
| `expr` -> `expr_2021` | 0 | No `macro_rules!` in `crates/` |
| Manifests | 5 files | Root: `resolver = "3"`, `edition = "2024"`, `rust-version = "1.92"` after `edition`; members: `rust-version.workspace = true` after `edition.workspace = true`; `rustfmt.toml`: `edition = "2024"` (`style_edition = "2024"` kept). `cargo fix` manifest migration changed nothing |
| `clippy::collapsible_if` let chains (`cargo clippy --fix`) | 213 fixes -> 180 `if` heads | Pass 1 applied all 213 (equal to the 213 unique pre-fix diagnostics, all `clippy::collapsible_if`); pass 2 applied 0. Every collapsed head has a `let` operand (plain-bool nests were already clean under 2021) |
| `cargo fmt --all` after the fix | 3 token edits | Otherwise whitespace only: `config.rs` and `handler.rs` call argument lists lost a trailing comma (`(.., expected_vendor_id,)`, `(.., &serde_json::Value::Array(filtered),)`), `thread_diag.rs` arm `=> { ThreadDiagnosticsPartialReason::Timeout }` became `=> ThreadDiagnosticsPartialReason::Timeout,` (unit variant, no temporaries) |
| Removed `use std::future::Future;` (2024 prelude) | 2 | `ws-controller/src/session.rs:5`, `src/services.rs:4`; private `use`, no glob imports, no `super::Future` users |
| Manual rewrites | 0 | No real hazard found (sections 3.3, 3.4) |

Let-chain heads per file (fixes in parentheses): `matter-rs-server/src`: `cli.rs` 13 (17), `dashboard.rs` 1 (2), `logging.rs` 2 (2), `server.rs` 9 (10); `rs-matter-ws-client`: `src/lib.rs` 12 (12), `tests/repo_guardrails.rs` 1 (1); `rs-matter-ws-controller/src`: `ble_proxy.rs` 8 (10), `camera.rs` 23 (26), `codec.rs` 23 (28), `config.rs` 7 (11), `custom_clusters.rs` 2 (3), `handler.rs` 30 (36), `legacy.rs` 21 (22), `loaders.rs` 4 (4), `ota_upload.rs` 3 (3), `services.rs` 3 (4), `session.rs` 4 (4), `test_nodes.rs` 5 (9), `thread_diag.rs` 8 (8); `rs-matter-ws-controller/tests/ble_proxy_and_ota_upload.rs` 1 (1).

## 7. Let-chain review

- **Method.** Snapshots of `crates/` were taken right before `cargo clippy --fix` (`pre-clippy-fix/`) and right after it (`post-clippy-fix/`), both in this session folder. A throwaway checker (`letchain-check/`, syn 2.0.119, built offline in this session folder; build output deleted afterwards, rebuild with `cargo build --offline --release`) parses both trees, rewrites every else-less `if` whose condition is an `&&` chain (bool and/or `let` operands, parentheses stripped) into nested else-less `if`s, and compares the token streams.
  - Negative controls: an absorbed `else`, reordered operands, and statements following the inner `if` were all reported as MISMATCH; `a && (b || c)` from `if a { if b || c {..} }` was reported OK.
  - Result on the clippy step: all 25 `.rs` files equal, and the operand delta is exactly 213 joins (= 213 fixes). So no `else` was absorbed, operands keep their original order (short-circuit order unchanged), bodies are token-identical, and parentheses were added only around `||` operands.
  - The fmt step (post-clippy vs final) has exactly the 3 neutral token edits listed in section 6.
- **No `else`:** 0 of the 180 let chains in the final tree have an `else` branch.
- **Comments:** no diff line contains `//`; a multiset comparison of all 3404 comment lines before and after is identical.
- **Drop scopes (empirical):** with `rustc --edition 2024`, a chain drops each bool operand's temporaries right after that operand, and keeps each `let` scrutinee's temporaries until after the body (dropped in reverse order). That is identical to the nested else-less form. So a chain cannot keep a guard or borrow alive longer than the nested code did.
- **Guards and borrows in chain conditions:** 0 of the 180 conditions call `.lock()`, `.read()`, `.write()`, `.borrow()`, `.borrow_mut()`, `try_lock`/`try_read`/`try_write`, or `blocking_*`. 10 read through a guard that is already a named `let` local, so its lifetime is set by that `let` and is unchanged: `config.rs:1890` (`guard`), `handler.rs:1016`, `1076`, `1141` (`guard.get_mut`), `handler.rs:1288` (`sess_guard.get_mut`), `handler.rs:3247` (`st`), `session.rs:1712`, `2018` (`st`), `thread_diag.rs:1942`, `2789` (`st`) (final line numbers).
- **Drop-order sites reshaped by chains** (re-checked on the final tree; the section 3 verdicts still hold):
  - `server.rs:1318` `if let Some(handle) = maybe_task && let Ok(Some(report)) = handle.await`.
  - `logging.rs:1036` `if let Some(fl) = ctrl.file_logger() && !fl.is_closed()`.
  - `handler.rs:1601` `else if let Ok(node) = self.controller.node(node_id).await && node.read_paths(..).await.is_ok()`. There is no trailing `else`; the std `Mutex` guard `st` is still a then-block `let`.

## 8. Manual rewrites

None. Every `tail_expr_drop_order` and `if_let_rescope` site is safe under the 2024 rules (section 3). The only code that differs from what the tools produced is the revert of the 3 conservative `match` rewrites, which restores the original `if let` text.

## 9. Verification (final tree, 2026-11-09)

| Gate | Result |
| --- | --- |
| `cargo clippy --workspace --all-targets -- -D warnings` (1.99.1) | PASS, 0 warnings (this includes `clippy::incompatible_msrv` against `rust-version = "1.92"`) |
| `cargo fmt --all -- --check` | PASS |
| `cargo test --workspace` | PASS, 80 passed, 0 failed, 0 ignored. Unit 3 (`matter-rs-server` lib 2, `rs-matter-ws-controller` lib 1). Integration 77: `cli_dashboard_and_logging` 10, `e2e_matter_server` 7, `repo_guardrails` 5, `ws_client_wire_models` 9, `ble_proxy_and_ota_upload` 8, `codec_and_custom_clusters` 9, `config_legacy_and_loaders` 6, `services_thread_testnodes_and_camera` 13, `ws_session_and_controller_handler` 10. Doctests 0. Same as the 80-test baseline. The Markdown guardrails passed against the concurrent agent's in-progress edits at the time of the run |
| `cargo +1.92 check --workspace --all-targets --locked` (rustc 1.92.0) | PASS, 0 warnings, 0 errors, 30.9 s (upstream path dependency included) |
| `git diff --quiet -- Cargo.lock` | PASS: unchanged; sha256 `20fcc0bd6c431986e3c2be409a106282eb615feb76bf1a771bc987af154f8b87` before and after (resolver 3 re-resolved nothing) |
| ASCII / em-en dashes | 0 non-ASCII characters in added lines (the only non-ASCII in touched files is a pre-existing emoji test literal in `config_legacy_and_loaders.rs:208`, `214`) |
| Upstream untouched | No file under `/home/gp/Projects/matter-rs/crates/rs-matter-controller/src` changed during this work; `cargo fix` / `clippy --fix` only rewrite primary (member) units |

## 10. Final `git diff --stat` (owned files)

```text
 Cargo.toml                                         |   5 +-
 crates/matter-rs-server/Cargo.toml                 |   1 +
 crates/matter-rs-server/src/cli.rs                 | 142 +++---
 crates/matter-rs-server/src/dashboard.rs           |  15 +-
 crates/matter-rs-server/src/logging.rs             |  24 +-
 crates/matter-rs-server/src/server.rs              | 208 ++++----
 crates/matter-rs-server/tests/e2e_matter_server.rs |   2 +-
 crates/rs-matter-ws-client/Cargo.toml              |   1 +
 crates/rs-matter-ws-client/src/lib.rs              | 168 +++---
 .../rs-matter-ws-client/tests/repo_guardrails.rs   |  12 +-
 crates/rs-matter-ws-controller/Cargo.toml          |   1 +
 crates/rs-matter-ws-controller/src/ble_proxy.rs    | 101 ++--
 crates/rs-matter-ws-controller/src/camera.rs       | 519 ++++++++++---------
 crates/rs-matter-ws-controller/src/codec.rs        | 251 +++++----
 crates/rs-matter-ws-controller/src/config.rs       |  99 ++--
 .../rs-matter-ws-controller/src/custom_clusters.rs |  16 +-
 crates/rs-matter-ws-controller/src/handler.rs      | 562 ++++++++++-----------
 crates/rs-matter-ws-controller/src/legacy.rs       | 451 ++++++++---------
 crates/rs-matter-ws-controller/src/loaders.rs      |  38 +-
 crates/rs-matter-ws-controller/src/ota_upload.rs   |  33 +-
 crates/rs-matter-ws-controller/src/services.rs     |  36 +-
 crates/rs-matter-ws-controller/src/session.rs      |  66 ++-
 crates/rs-matter-ws-controller/src/test_nodes.rs   |  58 +--
 crates/rs-matter-ws-controller/src/thread_diag.rs  | 188 ++++---
 .../tests/ble_proxy_and_ota_upload.rs              |  10 +-
 .../tests/config_legacy_and_loaders.rs             |   2 +-
 rustfmt.toml                                       |   2 +-
 27 files changed, 1466 insertions(+), 1545 deletions(-)
```

- Ignoring whitespace (`git diff -w --shortstat`): 27 files changed, 561 insertions(+), 640 deletions(-).
- The full-tree `git diff --stat` also lists 4 Markdown files edited by the concurrent agent and not touched here (31 files, +1517/-1553): `.scratch/matter-rs-server/spec.md`, `AGENTS.md`, `CODING_STANDARDS.md`, `docs/adr/0001-*.md`.

## 11. Risk notes

- The diff is large and mechanical (213 collapses re-indent about 1.5k lines) but proven structure-preserving (section 7). It is not format-only, so it does not belong in `.git-blame-ignore-revs`. Like upstream, the bump and the let chains must land in one commit for `clippy -D warnings` to pass.
- `cert::r#gen` resolves whether upstream spells the module `gen` (2021) or `r#gen` (2024). It breaks only if upstream renames the module (for example to `cert::builder`).
- All builds compiled the upstream path dependency from its uncommitted, already-2024 working tree. Re-run the gate once upstream commits.
