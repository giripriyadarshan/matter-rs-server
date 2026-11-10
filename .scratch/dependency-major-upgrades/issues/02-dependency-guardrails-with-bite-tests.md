# Dependency Guardrails with Bite Tests

Status: closed
Type: task
Spec: [Shared Dependency Major Upgrades](../spec.md), ID 4 (with ID 2's release-line definition and ID 6's never-regenerate rule); US 5-8, 10, 14, 28, 44

Follow [Parallel Work in One Shared Working Tree](../../../docs/agents/parallel-work.md). Use a private target dir: `CARGO_TARGET_DIR=target/agent-02`.

## What to build

A new guardrail suite with six guardrails under these exact test names:

1. `dependency_no_unused_or_misplaced_direct_dependencies` (ID 4 bullet 1): match hyphenated package names by their underscore crate names and renamed dependencies by the name in use; `[dev-dependencies]` must be referenced from tests, benches, or examples; a crate referenced only from tests must not sit in `[dependencies]`. No allowlist (Chief of Staff, 2026-11-10).
2. `dependency_versions_inherited_from_workspace` (ID 4 bullet 2).
3. `dependency_shared_crates_in_lockstep_with_rs_matter_controller` (ID 4 bullet 3, using ID 2's semver-compatible release line). The failure message names the crate, both release lines, `.scratch/dependency-major-upgrades/spec.md`, and `docs/adr/0005-dependency-policy-upstream-lockstep-tls-and-compat-fixtures.md`. It fails loudly if the upstream `rs-matter-controller` package cannot be resolved.
4. `dependency_single_tls_crypto_provider`: the resolved graph holds at most one of `ring` and `aws-lc-rs`; the message states that `ring` is expected before Phase 2 and `aws-lc-rs` after. Decided 2026-11-10 (Chief of Staff): use `cargo metadata --format-version 1 --filter-platform <host triple from rustc -vV>`, walk the resolve from the workspace members over all dependency kinds, and report the dependency path to each provider found. Guardrail 3 may use the same metadata.
5. `dependency_outbound_http_clients_built_only_by_factory`: production sources under `crates/*/src/`, outside `crates/rs-matter-ws-controller/src/http_client.rs`, never construct a `reqwest` client (`Client::new`, `Client::builder`, `ClientBuilder`, qualified or imported). Avoid false positives on unrelated `Client` types.
6. `dependency_compat_fixtures_pinned_and_never_changed_with_lockfile`, a Chief-of-Staff addition beyond ID 4 that mechanically enforces US 28 and ID 6's never-regenerate rule:
   - every file under each fixture set directory `fixtures/compat/<set>/` (except `SHA256SUMS` and `README.md`) is listed in that set's `SHA256SUMS` (`sha256sum` format, paths relative to the set directory) with a matching digest, with no unlisted, missing, or extra entries;
   - `git log` shows no commit that changes both `Cargo.lock` and any path under `fixtures/compat/`;
   - it fails if `fixtures/compat/` is missing or has no sets.

Bite tests: each guardrail's logic is a pure function over its inputs (manifest text, source text, metadata JSON, digests, per-commit file lists) that returns violation messages. Each guardrail gets at least one permanent synthetic-violation test (name prefix `bite_`) asserting the violation and the required message parts, plus one synthetic passing case. No tree mutation (rule 5 of the parallel-work guide).

## File ownership

- `crates/rs-matter-ws-client/tests/dependency_guardrails.rs` (new). Do not edit `repo_guardrails.rs`; duplicate small helpers instead.

## Acceptance criteria

- [ ] The six tests above exist and each runs its pure checker over the live repository.
- [ ] Every guardrail has at least one `bite_` test asserting its violation and message parts, and one synthetic passing case.
- [ ] Guardrail 3's message contains the crate, both release lines, the spec path, and the ADR-0005 path, and the guardrail fails loudly when upstream cannot be resolved.
- [ ] Guardrail 4 reports the dependency path to each provider it finds.
- [ ] No new crates and no manifest edits: std, `serde_json`, `cargo metadata --format-version 1` (as the toolchain guardrail in `repo_guardrails.rs` uses it), and hand parsing of raw member manifests where `cargo metadata` hides information (it resolves `workspace = true` away, so guardrail 2 reads raw manifests).
- [ ] The suite never writes to the working tree.
- [ ] Comments record the observed pre-landing failure messages as natural bite evidence.

## Verification

```sh
CARGO_TARGET_DIR=target/agent-02 cargo test -p rs-matter-ws-client --test dependency_guardrails bite_
CARGO_TARGET_DIR=target/agent-02 cargo test -p rs-matter-ws-client --test dependency_guardrails
CARGO_TARGET_DIR=target/agent-02 cargo clippy -p rs-matter-ws-client --all-targets -- -D warnings
```

## Notes and decisions

- Expected during the parallel wave: guardrails 1, 2, and 5 fail until tickets 01 and 03 land, and guardrail 6 fails until tickets 04 and 06 land.
- Found 2026-11-10 while writing this ticket (re-verify):
  - The resolve also reaches crates that are never compiled (`quinn`, `quinn-proto`, `getrandom` 0.4.3, `rand_core` 0.10.1; [survey](../research/dep-usage-survey.md) section 4.4); guardrail 4's reported dependency path makes such hits explainable.
  - Ticket 01 removes `bytes`, `hex`, and `tracing` from `rs-matter-ws-client`, so use only crates its `src` already uses (`serde_json`, `sha2`) or shell out (`git`, `sha256sum`).
  - After ticket 01, members inherit `rs-matter-controller` with `workspace = true`; locate upstream through the `cargo metadata` package list, not member manifest paths.

## Comments

On 2026-11-10, ticket 02 was implemented in the new `crates/rs-matter-ws-client/tests/dependency_guardrails.rs`, the only file changed besides this ticket.

- **Design.** Each guardrail is a pure checker over its inputs that returns violation messages. Each message names what is wrong, where (member manifest and table, `file:line`, `SHA256SUMS:line`, or commit), the fix, and the rule (`.scratch/dependency-major-upgrades/spec.md` Implementation Decision and `docs/adr/0005-dependency-policy-upstream-lockstep-tls-and-compat-fixtures.md`); each live failure header also points to `CODING_STANDARDS.md` Section 7. Shared inputs: one `cargo metadata --format-version 1 --locked --offline --filter-platform <host from rustc -vV>` per test binary (`--locked` fails instead of rewriting `Cargo.lock`, so the suite only reads the tree), a small Rust lexer (comments, strings, raw strings, and character literals never read as code; `#[cfg(test)]` items are split off), and a TOML subset parser for raw manifests (guardrail 2). Only std, `serde_json`, and `sha2` are used; no manifest changed.
- **Tests.** The six `dependency_*` tests under the exact names, and 16 `bite_*` tests: every guardrail has one to three synthetic violations asserted with their message parts, and a synthetic passing case (named `bite_*_accepts_*`, so the `bite_` filter runs the whole synthetic suite).
- **Verification** (`CARGO_TARGET_DIR=target/agent-02`):
  - `cargo test -p rs-matter-ws-client --test dependency_guardrails bite_`: 16 passed.
  - `cargo test -p rs-matter-ws-client --test dependency_guardrails`: 22 passed on the final working tree, after tickets 01, 03, 04, and 06 had landed. The live checks are not vacuous: guardrail 4 reports `ring 0.17.14: rs-matter-ws-controller 0.1.0 -> reqwest 0.12.28 -> rustls 0.23.46 -> ring 0.17.14`, guardrail 5 finds `reqwest` construction only in the exempt factory, and guardrail 6 verifies the 12 pinned files of `golden-storage/` and `ota/` (as `sha256sum -c` does).
  - `cargo clippy -p rs-matter-ws-client --all-targets -- -D warnings`: clean. `rustfmt --edition 2024 --check` on the file: clean. `cargo +1.92 check -p rs-matter-ws-client --all-targets --locked`: passes (the file uses let chains and `Option::is_none_or`). In `repo_guardrails`, `zero_em_or_en_dashes_across_repository` and `workspace_toolchain_edition_and_msrv_invariants` pass with the new file.
- **Natural bite evidence.** The siblings landed before this suite existed, so the live tree no longer showed the pre-landing failures. The unchanged suite was therefore also run against a read-only `git archive d909e52` export under `target/agent-02/`, with its own target dir and upstream reached through a symlink (no change to the shared tree, git state, or upstream; removed afterwards). Guardrails 3 and 4 passed; 1, 2, 5, and 6 failed exactly as this ticket predicted:
  - Guardrail 1 (16 lines), the same set that ticket 01 verified by hand (the six from ID 1, the nine found on 2026-11-10, and the misplaced `base64`): "crates/matter-rs-server/Cargo.toml [dependencies] `base64`: only test code of `matter-rs-server` (`tests/`, `benches/`, `examples/`, or `#[cfg(test)]` items) references `base64`; move the declaration to `[dev-dependencies]` so production builds stop compiling it", and "no source of `<member>` references `<crate>` (...); remove the declaration" for `matter-rs-server` `bytes`, `sha2`, `tokio-stream`, and `tokio-util`; `rs-matter-ws-client` `bytes`, `hex`, and `tracing`; and `rs-matter-ws-controller` `bytes`, `chacha20poly1305`, `hkdf`, `hmac`, `p256`, `rand_core`, `tokio-stream`, and `tokio-util`.
  - Guardrail 2 (13 lines): "`<crate>` is declared by <n> members (...) but not in the root `Cargo.toml` `[workspace.dependencies]`; declare its version or path once there and inherit it in each member with `<crate> = { workspace = true }`" for `base64`, `bytes`, `hex`, `rs-matter-controller`, `rs-matter-ws-client`, `serde`, `serde_json`, `sha2`, `thiserror`, `tokio`, `tokio-stream`, `tokio-util`, and `tracing`.
  - Guardrail 5 (3 lines, the sites that ticket 03 lists): "crates/rs-matter-ws-controller/src/thread_diag.rs:890: constructs a `reqwest` client (`reqwest::Client::builder`) outside the HTTP client factory; build every outbound HTTP client through `crates/rs-matter-ws-controller/src/http_client.rs` ...", and the same for lines 955 and 1529.
  - Guardrail 6 (1 line): "`fixtures/compat/` does not exist; commit the known-answer fixture sets there (`golden-storage/` and `ota/`), each pinned by a `SHA256SUMS` file".
  - A scratch probe in the same export lexed all 66 `.rs` files of both repositories (667,665 tokens) with balanced brackets, so mislexed literals cannot hide or invent references.
- **Deviations and interpretations.**
  - Guardrail 1 counts `#[cfg(test)]` items in `src/` as test code (they compile with dev-dependencies, like `tests/`), checks `[build-dependencies]` against the build script, honors library target names that differ from the package name (`rustls-webpki` is used as `webpki`), and counts paths in path-valued attribute strings (`#[serde(with = "hex")]`).
  - Guardrail 3 compares only upstream's normal and build dependencies, because upstream dev-dependencies never enter this workspace's graph (upstream declares `tracing-subscriber` only as a dev-dependency). Release lines follow Cargo's caret rule (`0.0.x` is one line per patch); a requirement with several comparators, `*`, `>=`, or `<` fails with a request for a caret requirement.
  - Guardrail 4 also fails when the single provider present is not `EXPECTED_TLS_CRYPTO_PROVIDER` (`ring` now), which gives ticket 09's flip to `aws-lc-rs` its meaning.
  - Guardrail 5 also flags `Client::default` and the `reqwest::get` and `reqwest::blocking::get` convenience functions (each builds a client), resolves imports, aliases, globs, and `type` aliases by block scope, and skips `#[cfg(test)]` items, which are not production code.
  - Guardrail 6 also flags plain files directly in `fixtures/compat/` other than `README.md`, which no set pins, and reads `git log --full-history --no-renames` from `HEAD` only (merge commits list no files).
- **Open questions.**
  - For the Chief of Staff: commit ticket 01's `Cargo.lock` change separately from the fixtures of tickets 04 and 06. A commit that holds both fails guardrail 6 for good unless that history is rewritten.
  - Root `[workspace.dependencies]` entries that no member inherits are not flagged: `cargo metadata` hides them, and ID 4 does not ask for it. Add that rule to guardrail 2 if dead entries should fail too.

On 2026-11-10, following the Chief of Staff's decision on the second open question, guardrail 2 (`dependency_versions_inherited_from_workspace`) also rejects root `[workspace.dependencies]` entries that no member inherits with `workspace = true` in any dependency table. Its message names `Cargo.toml:<line>`, the entry, and the fix (remove it, or inherit it in each member that uses it). The rule is skipped while a member manifest fails to parse, because that manifest may be the one that inherits. New tests: `bite_workspace_inheritance_rejects_workspace_dependencies_no_member_inherits` and the passing case `bite_workspace_inheritance_accepts_entries_inherited_through_any_dependency_table`. Results with `CARGO_TARGET_DIR=target/agent-02`: the `bite_` filter passes 18 tests, the full suite passes 24 on the live tree, and `cargo clippy -p rs-matter-ws-client --all-targets -- -D warnings` and `rustfmt --edition 2024 --check` on the file are clean. The first open question is settled: `Cargo.lock` and `fixtures/compat/` go in different commits. `CODING_STANDARDS.md` Section 7 (ticket 08's file) does not mention the new rule yet.

On 2026-11-10, following the Chief of Staff's standards review, each guardrail's rule citation lives in exactly one function (`unused_or_misplaced_dependencies_citation`, `workspace_inheritance_citation`, `upstream_lockstep_citation`, `tls_crypto_provider_citation`, `http_client_factory_citation`, and `compat_fixtures_citation`). Each checker's violation messages and its live test's `guardrail_report` call the same function, so the two can no longer drift. Where the copies had drifted, the richer wording was kept: guardrail 1's rule summary and guardrail 6's `fixtures/compat/README.md`. Guardrail 6's commit half held a third copy, which now carries the same citation. Through the new `assert_every_violation_cites`, every rejection `bite_` test also asserts that each violation carries its guardrail's shared citation (guardrail 2's parse errors excepted), alongside the message parts it already asserted. Results with `CARGO_TARGET_DIR=target/agent-02`: the `bite_` filter passes 18 tests and the full suite passes 24; `cargo clippy -p rs-matter-ws-client --all-targets -- -D warnings` and `rustfmt --edition 2024 --check` on the file are clean.
