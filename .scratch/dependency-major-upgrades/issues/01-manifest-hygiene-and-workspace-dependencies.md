# Manifest Hygiene and Workspace Dependencies

Status: closed
Type: task
Spec: [Shared Dependency Major Upgrades](../spec.md), ID 1 and ID 3; US 2-4

Follow [Parallel Work in One Shared Working Tree](../../../docs/agents/parallel-work.md). This is the only Phase 1 ticket that edits manifests or `Cargo.lock`.

## What to build

- Remove the unused declarations from ID 1, after re-verifying that each one is unreferenced in that member's sources: `chacha20poly1305`, `hkdf`, `hmac`, `p256`, and `rand_core` from `rs-matter-ws-controller`, and `sha2` from `matter-rs-server`.
- Also remove nine declarations found unused on 2026-11-10 (Chief of Staff decision): `bytes` in all three members, `hex` and `tracing` in `rs-matter-ws-client`, and `tokio-stream` and `tokio-util` in `rs-matter-ws-controller` and `matter-rs-server`. Re-verify each against sources, tests, and macro use first; anything used only by tests moves to `[dev-dependencies]`. Guardrail 1 of ticket 02 gets no allowlist.
- Move `matter-rs-server`'s `base64` to `[dev-dependencies]` (only its tests use it).
- Declare every crate used by more than one member once in the root `[workspace.dependencies]`, including the path dependencies `rs-matter-ws-client` and upstream `rs-matter-controller`, so the upstream path lives in exactly one place. Members use `workspace = true` and may add features, never a version.
- Keep each member's effective feature set unchanged.
- Make `workspace_toolchain_edition_and_msrv_invariants` in `repo_guardrails.rs` resolve the upstream `rs-matter-controller` manifest when the path dependency is declared once in `[workspace.dependencies]`, preferring `cargo metadata`'s package `manifest_path` over parsing member `path` entries (Chief of Staff, 2026-11-10). Ticket 08 updates `CODING_STANDARDS.md` Section 6 to match.

## File ownership

- `Cargo.toml`
- `crates/rs-matter-ws-client/Cargo.toml`
- `crates/rs-matter-ws-controller/Cargo.toml`
- `crates/matter-rs-server/Cargo.toml`
- `Cargo.lock`
- `crates/rs-matter-ws-client/tests/repo_guardrails.rs`, limited to `workspace_toolchain_edition_and_msrv_invariants` and its helpers

## Acceptance criteria

- [ ] The six ID 1 declarations and the nine found on 2026-11-10 are gone from `[dependencies]` (test-only ones moved to `[dev-dependencies]`), and `base64` appears in `matter-rs-server` only under `[dev-dependencies]`.
- [ ] Every crate used by more than one member (including `rs-matter-ws-client` and `rs-matter-controller`) is declared once in `[workspace.dependencies]`; no member states a version or path for it.
- [ ] The `Cargo.lock` diff adds no package and changes no version of any remaining package (removed packages and removed entries in the members' own `dependencies` lists are the only changes).
- [ ] `cargo check --workspace --all-targets` and `cargo +1.92 check --workspace --all-targets --locked` pass.
- [ ] `cargo tree -d` shows no new duplicates (at d909e52: `base64` 0.22 and 0.23, `syn` 2 and 3).
- [ ] `workspace_toolchain_edition_and_msrv_invariants` passes with the upstream path declared once in `[workspace.dependencies]`, and still fails loudly when the upstream manifest cannot be resolved.
- [ ] Once ticket 02's suite exists, guardrails 1 and 2 pass.

## Verification

```sh
git diff -- Cargo.lock
cargo check --workspace --all-targets
cargo +1.92 check --workspace --all-targets --locked
cargo tree -d -e normal,build
cargo test -p rs-matter-ws-client --test repo_guardrails workspace_toolchain_edition_and_msrv_invariants
cargo test -p rs-matter-ws-client --test dependency_guardrails -- dependency_no_unused_or_misplaced_direct_dependencies dependency_versions_inherited_from_workspace
```

The last command needs ticket 02's suite.

## Notes and decisions

- Declarations, call sites, and resolved features: [dependency usage survey](../research/dep-usage-survey.md) sections 1.1, 1.2, and 4.2. Upstream still declares every crate removed here, so `Cargo.lock` may lose no package at all.
- Crates used by a single member (for example `reqwest`, `getrandom`, `tracing-subscriber`) may keep their version in that member until Phase 2 (ID 7, ticket 09).
- The toolchain guardrail change belongs here because, at d909e52, that test finds upstream through a `rs-matter-controller = { path = "..." }` entry in a member manifest, which this ticket moves. Run full `cargo metadata` with `--filter-platform <host triple from rustc -vV>`, as ticket 02 does; without it, an offline run fails here on the wasm-only `js-sys`.

## Comments

On 2026-11-10, implemented on top of `matter-rs-server@d909e52` (uncommitted, parallel wave). Status set to closed; guardrails 1 and 2 of ticket 02 still need confirming at the gate (see open questions).

Files changed:

- `Cargo.toml`: new `[workspace.dependencies]` holding the 10 crates used by more than one member: the path dependencies `rs-matter-ws-client` and upstream `rs-matter-controller` (the upstream path now lives only here), plus `base64`, `hex`, `serde`, `serde_json`, `sha2`, `thiserror`, `tokio`, and `tracing`, each with the exact version and features every member declared before.
- `crates/rs-matter-ws-client/Cargo.toml`: removed `bytes`, `hex`, and `tracing`; the rest inherit with `{ workspace = true }`.
- `crates/rs-matter-ws-controller/Cargo.toml`: removed `bytes`, `chacha20poly1305`, `hkdf`, `hmac`, `p256`, `rand_core`, `tokio-stream`, and `tokio-util`; shared crates inherit; `getrandom` and `reqwest` (single member) keep their member versions until ticket 09.
- `crates/matter-rs-server/Cargo.toml`: removed `bytes`, `sha2`, `tokio-stream`, and `tokio-util`; `base64` moved to a new `[dev-dependencies]`; shared crates inherit; `rs-matter-ws-controller` (path) and `tracing-subscriber` (single member) stay member-local.
- `Cargo.lock`: 15 deleted lines, all in the three members' own `dependencies` lists. No package added, removed, or re-versioned (upstream still declares every removed crate).
- `crates/rs-matter-ws-client/tests/repo_guardrails.rs`: `workspace_toolchain_edition_and_msrv_invariants` now runs full `cargo metadata --offline --locked --format-version 1 --filter-platform <host from rustc -vV>` and resolves upstream through the new pure helper `upstream_controller_manifests` (the `manifest_path` of each `rs-matter-controller` package that a member depends on directly in the resolve graph), so it no longer parses member `path` entries. Removed the now unused `toml_inline_table_value`. Added `host_target_triple`, `synthetic_cargo_metadata`, and three synthetic tests: `toolchain_guardrail_resolves_upstream_manifest_from_cargo_metadata_resolve_graph`, `bite_toolchain_guardrail_fails_loudly_when_no_member_depends_on_upstream`, and `bite_toolchain_guardrail_fails_loudly_without_resolve_graph`. The guardrail change landed first and passed on both the old and the new manifest layout.

Re-verification: before removal, and again after the sibling test files `compat_golden_storage_e2e.rs`, `compat_persisted_formats.rs`, and `compat_wire_formats.rs` appeared, no member `src` or `tests` file references any removed crate as a path (`name::`, `use name`, `extern crate name`), and upstream exports no `#[macro_export]` macros that could expand to one. None was test-only, so the only `[dev-dependencies]` entry is the server's `base64`.

Checks:

- `git diff -- Cargo.lock`: 0 additions, 15 deletions (members' lists only).
- `cargo check --workspace --all-targets`: pass (re-run against the current shared tree at the end: pass).
- `cargo +1.92 check --workspace --all-targets --locked`: pass (re-run at the end: pass).
- `cargo tree -d -e normal,build`: unchanged, `base64` 0.22.1 and 0.23.1, `syn` 2.0.119 and 3.0.10.
- Feature sets (`cargo tree -e normal,build` and `-e normal,build,dev`, format `{p} [{f}]`, before and after): identical for `rs-matter-ws-controller`, `matter-rs-server`, and `--workspace`. `rs-matter-ws-client` built alone only loses `hex`, `tracing`, `tracing-core`, `tracing-attributes`, `once_cell`, and `syn` 2; no remaining package changed features.
- `cargo test -p rs-matter-ws-client --test repo_guardrails`: 9 passed, 0 failed. `cargo clippy -p rs-matter-ws-client --test repo_guardrails -- -D warnings` and `rustfmt --edition 2024 --check` on the test file: clean.
- Live bite run on a throwaway copy under the ignored `target/` (with a symlink so `../matter-rs` resolves; never the shared tree; deleted afterwards), running the prebuilt test binary: an unresolvable `[workspace.dependencies]` upstream path failed with "cargo metadata failed, so neither the workspace members nor the upstream `rs-matter-controller` manifest can be resolved" plus Cargo's "failed to read `.../rs-matter-controller-missing/Cargo.toml`"; dropping upstream from both members failed with "no workspace member depends on `rs-matter-controller` according to cargo metadata, so the upstream edition and rust-version lockstep cannot be verified"; `rust-version = "1.93"` failed with the lockstep message naming both dependents.
- Ticket 02's `dependency_guardrails` suite did not exist yet after about 20 minutes of polling. A read-only emulation of guardrails 1 and 2 over `cargo metadata` and the sources found no violation: every `[dependencies]` entry is referenced from its member's `src`, the server's `base64` only from tests, and the crates used by more than one member are exactly the `[workspace.dependencies]` set.

Deviations:

- The guardrail's `cargo metadata` adds `--locked` (next to the existing `--offline`): full metadata resolves the graph, and `--locked` guarantees the test never rewrites `Cargo.lock`.
- `host_target_triple` honors `RUSTC` before `rustc` on `PATH`, as Cargo does.
- Members inherit with the inline form `name = { workspace = true }`, and features stay in the root declaration because every member requested the same ones. The root comment avoids `=` so naive line parsers of raw manifests are not misled.

Open questions:

- Confirm `dependency_no_unused_or_misplaced_direct_dependencies` and `dependency_versions_inherited_from_workspace` at the verification gate once ticket 02 lands.
- `rs-matter-ws-controller` stays a member-local path dependency of `matter-rs-server` (its only user). Move it into `[workspace.dependencies]` too if every internal path should be declared once.
- For siblings (parallel-work rule 8): `matter-rs-server` tests no longer get `sha2`, `bytes`, `tokio-stream`, or `tokio-util`, and `rs-matter-ws-client` tests no longer get `hex` or `tracing`. A test-only need (for example `p256` to verify ECDSA signatures in `rs-matter-ws-controller` tests) belongs in that member's `[dev-dependencies]` with upstream's release line; it would add no `Cargo.lock` package.

On 2026-11-10, Chief of Staff follow-up from the code review: dropped `reqwest`'s unused `stream` feature in `crates/rs-matter-ws-controller/Cargo.toml` (now `features = ["json", "rustls-tls"]`, still `default-features = false`), per `CODING_STANDARDS.md` Section 7. No other file changed.

- Call sites: in `reqwest` 0.12.28, `stream` gates only `Response::bytes_stream`, `Body::wrap_stream`, `impl From<tokio::fs::File> for Body`, and the multipart file helpers. No `crates/*/src` or `crates/*/tests` file calls any of them, and no file names `reqwest::Body`, `multipart`, or a request `.body(..)`. Every production `reqwest` use is in `http_client.rs` (client builder and `RequestBuilder`), and the responses use only `status`, `json`, and `text`.
- `Cargo.lock`: byte-identical before and after this edit (cargo-resolved, never hand-edited); against HEAD it is still 0 additions and 15 deletions.
- Effective features: `cargo tree -e normal,build,dev -f '{p} [{f}]'` is identical before and after for `rs-matter-ws-controller`, `matter-rs-server`, and `--workspace`, because upstream `rs-matter-controller` still requests `stream` and Cargo unifies features (`cargo tree -e features -i reqwest` now shows upstream as the only requester). Our declaration is now honest, and the graph changes only if upstream drops the feature too.
- Checks: `cargo check --workspace --all-targets` pass; `cargo +1.92 check --workspace --all-targets --locked` pass; `dependency_no_unused_or_misplaced_direct_dependencies` and `dependency_versions_inherited_from_workspace` (ticket 02's suite, now present) pass, which resolves this ticket's first open question; `workspace_toolchain_edition_and_msrv_invariants` pass.
