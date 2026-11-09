# Edition 2024 Migration: Independent Review and Final Gate (matter-rs-server)

On 2026-11-09, this note recorded the independent read-only review (code-review subagent) of the migration diff `matter-rs-server@734c889..cf7c915` (snapshot patch `edition-2024-code.patch` in the same session folder) and the final verification gate run before commit `matter-rs-server@cf7c915`.

## Independent review (no issues found)

The reviewer did not run cargo; findings come from reading the code, git, grep, and the implementer's saved clippy, test, and MSRV logs.

1. `if_let_rescope` sites (`crates/rs-matter-ws-controller/src/handler.rs:1601`, `handler.rs:3114`, `services.rs:841`, line numbers in the migrated tree): none of the three scrutinees holds a lock guard. The first has no `else`. The other two `else` blocks only compare a field of the local `rec` or call `flag.store(false)`. What drops earlier under 2024 is either a `CommissionedNode` (a reference-counted handle kept alive by `self.controller`) or an error with no side effects, so no lock, send, wakeup, or destructor moves relative to anything observable. Reverting cargo fix's one-arm `match` rewrites back to `if let` is safe.
2. `tail_expr_drop_order` (20 sites): every guard (`crates/matter-rs-server/src/server.rs:1327`, the `thread_diag.rs` `st` guards, the ws-client `map` guard) is released at the same point or earlier, never later. Senders and `JoinHandle`s are either moved out or `None`. A timed-out `Timeout` still cancels its future before `comm_res` is matched. The only custom `Drop` that takes a lock, `InFlightInvokeLeader`, is never dropped while that lock is held.
3. Let chains: 194 condition heads checked in the final tree; no let chain is followed by `else`, operand order is unchanged, every `||` operand is parenthesised, and no chain condition takes a lock. The only conditions with `take()` or `recv()` (`handshake_waiter.take()` and a `recv()` in a test) run at the same point as in the nested form.
4. Removed `ref` modifiers (3, `legacy.rs`), `r#gen` imports (3), and removed `use std::future::Future;` (2, `session.rs` and `services.rs`): bindings stay `&T` (compiler-enforced); upstream `pub mod r#gen` is committed at `matter-rs@8c40f5e`; neither file has glob imports, so `Future` resolves to the 2024 prelude.
5. The 5 `#[cfg(not(unix))]` blocks never compiled on Linux (`crates/matter-rs-server/src/lib.rs`, `server.rs` (2), `cli.rs`, `crates/rs-matter-ws-controller/src/ota_upload.rs`): none contains `gen`, a `ref` or `&` binding pattern, an env-var write, a nested `if`, an `if let ... else`, or a return-position `impl Trait`; the patch changes none of them.
6. Manifests and `rustfmt.toml` match decisions 1 and 2: `resolver = "3"`; `edition = "2024"` and `rust-version = "1.92"` only in root `[workspace.package]`; all three members inherit both plus `[lints] workspace = true`; `rustfmt.toml` sets `edition` and `style_edition` to "2024"; upstream also declares 2024 and 1.92.

## Guardrail bite tests

`workspace_toolchain_edition_and_msrv_invariants` (crates/rs-matter-ws-client/tests/repo_guardrails.rs) failed as expected under temporary mutations, each restored byte-exact: `style_edition = "2021"` in rustfmt.toml; a bogus 40-hex SHA in `.git-blame-ignore-revs`; an uppercase SHA; a wrong subject comment; and a stray `r#gen` probe outside `cert::r#gen`.

## Final gate (before commit cf7c915)

- Upstream `/home/gp/Projects/matter-rs` clean at HEAD `matter-rs@1bcde5e`; the only change under `crates`, `Cargo.toml`, `Cargo.lock`, or `rustfmt.toml` since `matter-rs@8c40f5e` is upstream's own `tests/repo_guardrails.rs` (+11 lines), so the library sources consumed were identical to `matter-rs@8c40f5e`.
- `cargo fmt --all -- --check`: pass.
- `cargo clippy --workspace --all-targets -- -D warnings`: pass.
- `cargo test --workspace`: 81 passed, 0 failed, 0 ignored (78 integration tests across 9 suites plus 3 unit tests): cli_dashboard_and_logging 10, e2e_matter_server 7, repo_guardrails 6, ws_client_wire_models 9, ble_proxy_and_ota_upload 8, codec_and_custom_clusters 9, config_legacy_and_loaders 6, services_thread_testnodes_and_camera 13, ws_session_and_controller_handler 10, matter-rs-server lib 2, rs-matter-ws-controller lib 1.
- `cargo +1.92 check --workspace --all-targets --locked`: pass.
- `Cargo.lock`: unchanged.
