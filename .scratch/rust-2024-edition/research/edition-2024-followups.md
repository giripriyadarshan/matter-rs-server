# Edition 2024 Follow-ups: Bite Tests, Member Discovery, and Dependency Baseline (matter-rs-server)

On 2026-11-10, this note recorded the follow-up verification after the wiki ingest commit `matter-rs-server@2de8e5d`.

## Follow-up bite tests at `matter-rs-server@2de8e5d` (task agent; each mutation restored with matching sha256 and `git status`)

1. Root `resolver = "2"`: failed with "root Cargo.toml `[workspace]` must declare `resolver = \"3\"`".
2. `rust-version.workspace = true` removed from `crates/rs-matter-ws-controller/Cargo.toml`: failed with "crates/rs-matter-ws-controller/Cargo.toml `[package]` must declare `rust-version.workspace = true`".
3. Root `rust-version = "1.93"`: failed on the upstream lockstep check ("workspace `rust-version` is `1.93` but upstream `rs-matter-controller` ... resolves `rust-version` to `1.92`; ADR-0001's 2026-11-09 amendment requires changing `edition` and `rust-version` in lockstep with upstream").
4. A comment line `// probe: $x:expr_2021` in `crates/rs-matter-ws-client/src/lib.rs` did NOT fail: by design the hygiene scan strips `//` comments before matching (so comments and docs may mention the rule); the probe was invalid, not the check. A real-code probe was run in the next step.

## Member discovery via `cargo metadata` at `matter-rs-server@16bb685` ("test(guardrails): discover workspace members via cargo metadata")

- Before: as of `matter-rs-server@cf7c915`, the guardrail listed `crates/*/Cargo.toml` and the hygiene scan walked only `crates/**/*.rs`, so a member outside `crates/` escaped both checks. Control runs proved it: the old guardrail passed with a `tools/toolchain-probe` member lacking `rust-version.workspace`, and passed with a compliant probe member holding an `expr_2021` macro arm.
- After: mirroring upstream `matter-rs@8c40f5e`, the guardrail reads `workspace_members` and each `manifest_path` from `cargo metadata --no-deps --offline --format-version 1` (via `env!("CARGO")`), fails loudly if cargo metadata fails or reports no members, and scans the `.rs` files under every member directory (deduplicated, sorted).
- Bite tests after the change (each restored byte-exact): the out-of-tree member without `rust-version.workspace` failed with "tools/toolchain-probe/Cargo.toml `[package]` must declare `rust-version.workspace = true`"; the compliant out-of-tree member with an `expr_2021` macro arm failed with "tools/toolchain-probe/src/lib.rs:1: `expr_2021` fragment specifier; use plain `expr`"; a real-code `macro_rules! edition_probe { ($x:expr_2021) => { $x }; }` in `crates/rs-matter-ws-client/src/lib.rs` failed with the same violation.
- Docs in the same commit: `CODING_STANDARDS.md` Section 6 and the ADR-0001 amendment Enforcement bullet describe member discovery via `cargo metadata` and the per-member scan.
- Verified at `matter-rs-server@16bb685`: repo_guardrails 6/6, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo fmt --all -- --check`, `cargo +1.92 check --workspace --all-targets --locked`, `Cargo.lock` unchanged.

## Schedule 5 dependency baseline at `matter-rs-server@2de8e5d`

- `cargo update --dry-run --verbose` (resolver 3, MSRV-aware): "Locking 0 packages to highest Rust 1.92 compatible versions"; `Cargo.lock` unchanged.
- 10 dependencies unchanged behind latest: `base64` 0.22.1 (0.23.1 available), `chacha20poly1305` 0.10.1 (0.11.0), `generic-array` 0.14.7 (0.14.9), `getrandom` 0.2.17 (0.4.3), `hkdf` 0.12.4 (0.13.0), `hmac` 0.12.1 (0.13.0), `p256` 0.13.2 (0.14.0), `rand_core` 0.6.4 (0.10.1), `reqwest` 0.12.28 (0.13.5), `sha2` 0.10.9 (0.11.1).
- All are semver-major bumps except `generic-array` 0.14.7 to 0.14.9, which is semver-compatible but was not selected (cause not verified; a likely candidate is an exact version pin by a dependent such as `crypto-common`).
- These crates mirror the crypto and HTTP stack of upstream `rs-matter-controller` (`matter-rs@8c40f5e`), so major upgrades belong in a coordinated upstream-first change rather than a downstream-only bump.
