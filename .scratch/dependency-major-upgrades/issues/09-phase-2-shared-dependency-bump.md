# Phase 2: Shared Dependency Bump

Status: ready-for-agent
Type: task
Blocked by: 01, 02, 03, 04, 05, 06, 07, 08
Blocked by (external): the upstream rs-matter-controller manifest declaring the new release lines (ID 2, ID 7)
Blocked by (external): the upstream DCL transport building its `reqwest` client without the platform verifier (same provider and bundled Mozilla roots as ID 5), because on 2026-11-10 ticket 08 found that it falls back to `reqwest::Client::new()`, which panics under `reqwest` 0.13 on a host without a CA bundle, and the Matter Server builds that client at startup (Chief of Staff decision, 2026-11-10)
Spec: [Shared Dependency Major Upgrades](../spec.md), ID 7 and ID 8; US 1, 9, 11, 12, 33, 35, 36, 42

Not to be started now. When it is, follow [Parallel Work in One Shared Working Tree](../../../docs/agents/parallel-work.md).

## What to build

Move the shared crates in lockstep with upstream per ID 7 (`base64` 0.23, `sha2` 0.11, `getrandom` 0.4, `reqwest` 0.13, each declared once in `[workspace.dependencies]`), apply the call-site changes ID 7 lists, and configure the HTTP client factory as ID 5 decides (aws-lc-rs provider, bundled Mozilla roots from `webpki-root-certs` applied with `tls_certs_only`, `default-features = false`).

## File ownership

- `Cargo.toml`, the member `Cargo.toml` files, and `Cargo.lock`
- the call sites ID 7 lists ([survey](../research/dep-usage-survey.md) section 1.3)
- `crates/rs-matter-ws-controller/src/http_client.rs`
- `crates/rs-matter-ws-client/tests/dependency_guardrails.rs`, only to flip guardrail 4's expected provider (confirmed by the Chief of Staff, 2026-11-10)
- `docs/adr/0005-dependency-policy-upstream-lockstep-tls-and-compat-fixtures.md`, only to append the Phase 2 amendment that ADR-0005 itself calls for (added by the Chief of Staff, 2026-11-10)

## Acceptance criteria

ID 8's definition of done:

- [ ] None of the 10 crates resolves behind its latest release anywhere in the graph, checked per crate with `cargo tree -i <crate> --depth 0` (or the `cargo metadata` resolve) against the latest release on crates.io, except entries in an exceptions table in the Schedule 5 drift log of [Toolchain, Edition, and MSRV](../../wiki/toolchain-and-edition.md), each naming the newest dependent crate whose latest release still requires the older line. On 2026-11-10 the wiki ingest found that `cargo update --dry-run --verbose` alone names only the 5 crates that are still direct dependencies after ticket 01, so it cannot see the 5 crypto crates that became transitive (Chief of Staff correction, 2026-11-10).
- [ ] No shared crate appears in two semver-incompatible lines because of this workspace.
- [ ] `cargo test --workspace`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo fmt --all -- --check`, and `cargo +1.92 check --workspace --all-targets --locked` all pass.
- [ ] Every Phase 1 fixture passes unchanged, and no file under `fixtures/compat/` changes.
- [ ] Guardrail 4 flips its expected provider from `ring` to `aws-lc-rs`.
- [ ] Ticket 07's empty-CA smoke test passes unchanged on the bumped graph, proving that neither this workspace's clients nor the upstream DCL client need a system CA bundle at startup.

## Verification

```sh
cargo update --dry-run --verbose
cargo tree -d -e normal,build
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all -- --check
cargo +1.92 check --workspace --all-targets --locked
```

## Notes and decisions

- Must-move-together groups and RustCrypto deltas: ID 2 and [crypto-stack research](../research/crypto-stack-research.md) section 3. `reqwest` features and TLS defaults: [base64 and reqwest research](../research/base64-reqwest-research.md) section 3.
- A fixture drift blocks the upgrade; it is never resolved by migrating data or refreshing a fixture (ID 8). Keep secret-handling hygiene at least as strong as before (US 42).
- The exceptions table lives in the wiki, which the Chief of Staff ingests, so report its rows in Comments. Guardrail 4 walks the `cargo metadata` resolve (ticket 02), which can include crates that are never compiled; its reported dependency path shows why a provider is present.

## Comments
