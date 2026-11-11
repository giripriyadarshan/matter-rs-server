# Split `repo_guardrails.rs` Into One Suite per Concern Over a Shared `tests/support` Module

Status: needs-triage
Type: task
Blocked by: none

Follow [Parallel Work in One Shared Working Tree](../../../docs/agents/parallel-work.md).

## What to build

Found on 2026-11-11 by the Standards review of Wave 6. A45 answered its findings on this file in the remediation comment of [ticket 45](45-docs-cite-only-existing-rust-items.md) (item 4, line 230, and "Notes for the follow-up", lines 242-253) and had named one in the follow-ups of its closing comment (line 204); the file shows them all. Line numbers below are in the working tree at `matter-rs-server@5c7d5a2`, read with upstream `matter-rs@0e4803e` on `## main`, clean (Wave 6 was gated against `matter-rs@438b937`).

[`repo_guardrails.rs`](../../../crates/rs-matter-ws-client/tests/repo_guardrails.rs) grew in Wave 6 from 2,827 lines at `ac9937e` to 7,408 lines (290,017 bytes). It holds 57 tests, one of them ignored, over twelve concerns:

| # | Concern | Lines | Tests |
|---|---|---|---|
| 1 | No em or en dash in the repository | 39-84 | 1 |
| 2 | Workspace lints and panic-free production code | 86-202 | 1 |
| 3 | Toolchain, edition, and MSRV (`CODING_STANDARDS.md` Section 6) | 204-769 | 4 |
| 4 | No forbidden `GLOSSARY.md` synonym in production identifiers | 771-885 | 1 |
| 5 | Serde boundaries, crate layering, snapshot signatures, and the status lines of tickets 01 to 15 and `map.md` | 887-1102 | 1 |
| 6 | Schedule 1 wiki lint | 1104-1340 | 1 |
| 7 | Wiki page budget and verbatim splits (ticket 46) | 1342-2955 | 12, 1 ignored |
| 8 | Relative Markdown links (ticket 17) | 2957-3171 | 4 |
| 9 | The `AGENTS.md` schedule list against the wiki's schedule headings (ticket 35) | 3173-3660 | 5 |
| 10 | Float bit conversions only in `codec/float.rs` (ticket 29) | 3662-3799 | 3 |
| 11 | Reuse of each crate's shared test harness (tickets 36 and 44) | 3801-4933 | 11 |
| 12 | Docs cite only existing Rust items (ticket 45) | 4935-7408 | 13 |

**Why one file hurts.**

- Wave 6 shared it by line regions. [Ticket 46](46-wiki-page-byte-budget-and-verbatim-splits.md) owned "only the new block at line 1358" (its File ownership, line 98), ticket 45 the forbidden-synonym array and "a new block appended at the very end of the file" (lines 56-58), and [ticket 44](44-shared-test-harness-for-rs-matter-ws-controller-suites.md) "only ticket 36's block" (line 63). Each block moved under the others: ticket 45's block started at line 3280 in its closing comment (line 175), at line 4649 in its remediation (line 223), and starts at line 4935 at `matter-rs-server@5c7d5a2`.
- Rule 2 of the parallel-work rules ("Format only your own files") stopped fitting. A45 formatted its block in isolation and spliced it back (ticket 45, lines 187 and 232), A44 met rustfmt reports in A45's region while A45 was mid-edit (ticket 44, line 172), and ticket 46's Verification settles for "only the new block must be clean (rule 2)" (line 127).

**Duplicates and cross-concern helpers.**

- **Repository walk.** `repo_root` and `collect_files` (lines 8-37) are copies of those in [`dependency_guardrails.rs`](../../../crates/rs-matter-ws-client/tests/dependency_guardrails.rs) (lines 45-73); every concern uses `repo_root`, and nine use `collect_files`.
- **Rust lexer.** Ticket 45's `RustToken`, `rust_string_literal_at`, `rust_quote_token_end`, and `lex_rust`, with its nested block comment scan inline (lines 5113-5270), duplicate the `TokenKind`, `Token`, `block_comment_end`, `quoted_literal`, and `lex_rust` of `dependency_guardrails.rs` (lines 243-438). Those tokens carry a kind, text, and line; ticket 45's carry no line and drop `r#` without a flag (ticket 45, line 248). Two more tokenizers exist: `is_identifier_char` and `token_offsets` (lines 374-387) for the Edition 2024 hygiene check, and the split on non-identifier characters of the panic check (line 184).
- **`cargo metadata`.** `workspace_toolchain_edition_and_msrv_invariants` runs it inline (lines 446-470) and lists the member manifests inline (lines 471-494). `cargo_metadata_with_resolve` and `workspace_member_packages` (lines 6607-6664) repeat both, and `workspace_metadata`, cached in a `OnceLock`, and `workspace_members` repeat them a third time in `dependency_guardrails.rs` (lines 98-183). `host_target_triple` (lines 238-256) repeats the `rustc -vV` call of `workspace_metadata`. `UPSTREAM_CONTROLLER_PACKAGE` (line 258) and `UPSTREAM_PACKAGE` (`dependency_guardrails.rs:28`) name the same package, and `upstream_controller_manifests` (lines 266-325, through the resolve graph) and `upstream_controller_dir` (`dependency_guardrails.rs:4067-4099`, by package name) find it two ways.
- **Production code, three cut rules.**
  1. By line, copied twice (the panic check, lines 150-161, and the synonym check, lines 855-866): a path that contains `/src/`, each line cut at its first `//` (also inside a string literal such as `"http://"`), up to the first line whose trimmed text is `#[cfg(test)]`, at any indentation.
  2. By byte (`RustItemIndex::from_sources`, lines 5503-5515, with `workspace_source_kind`, lines 6597-6605): a file under a member's `src/`, up to the first `#[cfg(test)]` at column 0.
  3. By token (`split_cfg_test`, `dependency_guardrails.rs:556-583`): every item that `#[cfg(test)]` gates, and a whole file under `#![cfg(test)]`.

  The float check applies none: it reads any path with a `src` component, test modules included, and skips only lines that start with `//` (lines 3685-3687, 3704-3743). The serde boundary check reads every `/src/` file whole (lines 917-925).
- **Markdown and wiki readers.** Concerns 7 and 8 read link targets with concern 6's `extract_markdown_link_targets` (line 1161); concern 6 reads the wiki index with concern 7's `wiki_markdown_files`, `parse_wiki_index_entry`, and `cited_commits` (lines 1363, 1379, and 1396); concern 7 parses schedule headings with concern 9's `parse_decimal` and `parse_schedule_heading` (lines 3185 and 3211). The wiki lint resolves wiki links itself, without lexical normalization (lines 1270-1288), beside the repository-wide check (`markdown_link_violations`, lines 3007-3039). Only ticket 45's `markdown_code_spans` (lines 6291-6378) knows fenced code blocks.
- **Constants across concerns.** Concern 12 reads concern 3's `host_target_triple`, `upstream_controller_manifests`, and `UPSTREAM_CONTROLLER_PACKAGE`, and concern 4's `FORBIDDEN_GLOSSARY_SYNONYMS` (lines 774-844).

**What a split must carry.**

- Ticket 45's form "`X` in `P.rs`" requires `P.rs` to declare `X`, and four citations name this file: `workspace_toolchain_edition_and_msrv_invariants` at [ADR-0001](../../../docs/adr/0001-three-crate-workspace-cli-lifecycle-and-multi-listener-http-server.md) line 47 and [`CODING_STANDARDS.md`](../../../CODING_STANDARDS.md) line 153, `float_bit_patterns_only_in_codec_float_module` at [ADR-0002](../../../docs/adr/0002-websocket-session-multiplexing-adaptive-backpressure-and-cluster-codec-registry.md) line 83, and `NON_ITEM_NAMES` at `CODING_STANDARDS.md` line 134. Moving those items fails `schedule_1_docs_cite_only_existing_rust_items` unless the cited paths change in the same commit.
- `DOCS_CITE_GUARDRAIL_PATH` (line 4943) names this file for the fix hints and the check that each `NON_ITEM_NAMES` entry sits on the line it records (lines 6789-6803); ticket 45 suggests deriving it from `file!()` (line 251).
- The Edition 2024 hygiene check rejects the tokens `expr_2021` and `r#gen` in every member source, so the `concat!` workarounds move with the code that needs them (ticket 45, line 252).

Candidate design; triage decides:

1. **Support module.** `crates/rs-matter-ws-client/tests/support/mod.rs`, with submodules if triage wants, included by each suite with `mod support;` and allowing `dead_code` with a reason, as the other two harnesses do (line 32 of each `tests/support/mod.rs`). It holds:
   - the repository walk (`repo_root`, `collect_files`, `relative_path`, `read_text`);
   - one `cargo metadata` call (`--offline --locked --format-version 1 --filter-platform <host>`), cached per test binary, with the workspace members, the upstream package name, and one way to find upstream;
   - one Rust lexer whose tokens carry kind, text, line, literal kind, and a raw-identifier flag, and one production-code rule built on it;
   - the Markdown and wiki readers: link targets, lexical normalization, code spans outside fenced blocks, ISO dates and months, wiki pages, index entries, commit citations, and schedule headings;
   - `FORBIDDEN_GLOSSARY_SYNONYMS`.
2. **Suites.** One per concern, or fewer where concerns share inputs, for example `typography_guardrails.rs` (1), `production_code_guardrails.rs` (2, 4, 10), `toolchain_guardrails.rs` (3), `boundary_guardrails.rs` (5), `wiki_guardrails.rs` (6, 7, 9), `markdown_link_guardrails.rs` (8), `test_harness_guardrails.rs` (11), and `docs_citation_guardrails.rs` (12, A45's name, line 250). `repo_guardrails.rs` goes, or keeps the repository-wide checks so that `--test repo_guardrails` still names a suite.
3. **Mechanical moves.** Each test keeps its name and body, only the paths of moved helpers change, and each block moves whole.
4. **One production-code rule.** Triage picks it. Each check whose verdict could change, such as the line rule's `//` cut, gets `bite_` tests for the difference.
5. **`dependency_guardrails.rs`** takes the same helpers; its seven guardrails, bites, and messages stay.
6. **Optional.** A third entry in `TEST_HARNESSES` (lines 3930-3944) for `crates/rs-matter-ws-client/tests/`, so that a suite re-implementing a support helper fails, as tickets 36 and 44 did for the other two crates.

### Proposed doc text

For the docs pass, which lands with the split.

- `CODING_STANDARDS.md` Section 5, the guardrail bullet (line 124): replace "Keep repository guardrail tests (`tests/repo_guardrails.rs`) passing in `cargo test --workspace` to enforce" with "Keep the repository guardrail suites of `crates/rs-matter-ws-client/tests/`, one per concern over the shared `crates/rs-matter-ws-client/tests/support/mod.rs`, passing in `cargo test --workspace` to enforce".
- `CODING_STANDARDS.md` Section 5, a fourth sub-bullet of the **Guardrail Design Rule** (after line 129): "Put each guardrail in the suite of its concern under `crates/rs-matter-ws-client/tests/`, or in a new `<concern>_guardrails.rs` there, and take the repository walk, the `cargo metadata` call, the Rust lexer, the production-code rule, and the Markdown and wiki readers from `crates/rs-matter-ws-client/tests/support/mod.rs` instead of copying them, so that a ticket that adds a guardrail owns whole files instead of line regions of a shared one."
- `docs/agents/parallel-work.md` rule 2 (line 6): "2. **Format only your own code.** Format each file that your ticket owns whole with `rustfmt --edition 2024 <file>` (it picks up `rustfmt.toml`). Never run rustfmt on the whole of a file that your ticket shares with others by line regions: format your regions in a copy outside the shared tree, splice back only your regions after checking that the rest of the file is unchanged since you read it, and check that `rustfmt --edition 2024 --check <file>` reports no hunk inside them; name any hunk outside them in your ticket instead of fixing it. Never run `cargo fmt --all` during a parallel wave; the verification gate runs it. A wave plan that gives several tickets regions of one file is the exception: where possible, split the file by concern first."
- The cited paths of ADR-0001 line 47, ADR-0002 line 83, and `CODING_STANDARDS.md` lines 134 and 153 change in the split's own commit (File ownership).

## File ownership

Candidates at `matter-rs-server@5c7d5a2`; triage sets the exhaustive list:

- `crates/rs-matter-ws-client/tests/repo_guardrails.rs`, whole.
- New: `crates/rs-matter-ws-client/tests/support/mod.rs` and any submodules, and the new suites.
- `crates/rs-matter-ws-client/tests/dependency_guardrails.rs`: only the shared helpers (lines 43-198 and 243-583), replaced by calls of `support`.
- Only the cited path at ADR-0001 line 47, ADR-0002 line 83, and `CODING_STANDARDS.md` lines 134 and 153.
- This ticket.
- Read-only: every other file. No manifest changes (the package has no `[dev-dependencies]`, and the guardrail suites use only `serde_json` and `sha2` beyond `std`, which its `[dependencies]` hold), and nothing under `fixtures/` or any `src/`.

## Acceptance criteria

- [ ] **Same tests.** `cargo test -p rs-matter-ws-client --tests -- --list` lists each of the 57 tests of `repo_guardrails` at the base exactly once (one ignored), and every test of `dependency_guardrails` and `ws_client_wire_models` as before. A scripted comparison, as ticket 44 made for its suites, shows each test function with its attributes and doc comment identical to the base except for the paths of moved helpers.
- [ ] **One copy each.** The repository walk, the `cargo metadata` call, the Rust lexer, the production-code rule, the Markdown and wiki readers, and `FORBIDDEN_GLOSSARY_SYNONYMS` exist once, under `crates/rs-matter-ws-client/tests/support/`, and no suite of `crates/rs-matter-ws-client/tests/` defines its own.
- [ ] **One `cargo metadata` per test binary,** shared by the toolchain check, the docs-citation check, and the dependency guardrails.
- [ ] **One lexer.** The docs-citation index and the dependency guardrails read the same tokens, and every existing `bite_` test keeps each assertion.
- [ ] **One production-code rule** for concerns 2, 4, and 10, the data names of concern 12, and the dependency guardrails, with a `bite_` test for each changed verdict; every live check passes on the tree as before.
- [ ] **Docs citations resolve.** `schedule_1_docs_cite_only_existing_rust_items` passes with the four cited paths changed and no `NON_ITEM_NAMES` entry or historical marker added.
- [ ] **Clean.** Clippy `-D warnings` and `rustfmt --edition 2024 --check` pass on every file under `crates/rs-matter-ws-client/tests/`, and no em or en dash appears.

## Verification

```sh
scripts/run-with-pinned-upstream.sh --upstream 438b937 --name a51 \
    'test -p rs-matter-ws-client --tests --no-fail-fast' \
    'clippy -p rs-matter-ws-client --all-targets -- -D warnings'
CARGO_TARGET_DIR=target/agent-51 cargo test -p rs-matter-ws-client --tests -- --list
rustfmt --edition 2024 --check crates/rs-matter-ws-client/tests/*.rs crates/rs-matter-ws-client/tests/support/*.rs
git status --short -- Cargo.toml Cargo.lock crates/rs-matter-ws-client/Cargo.toml fixtures
```

Compare the `--list` output with the base's, `matter-rs-server@5c7d5a2`, from `scripts/run-with-pinned-upstream.sh --upstream 438b937 --commit <base> --name a51-base 'test -p rs-matter-ws-client --test repo_guardrails -- --list'`. The docs-citation check reads upstream sources, so the pinned run is the one that counts (parallel-work rules 10 and 11). Use the upstream commit that the brief names if it is not `438b937`, and delete `target/agent-51` afterwards.

## Notes

- **Severity.** Low: test code only. Production code and the verdict of every check on the tree stay the same.
- **Benefit.** In Wave 6, three tickets (44, 45, and 46) had to share this one file by line regions, with ownership lists whose line numbers moved under each other and formatting done through copies. After the split, a ticket that adds or changes a guardrail owns whole files, and a wave can run such tickets side by side without region contracts.
- **Cost.** Each suite is its own test binary; the debug `repo_guardrails` binary takes 22,430,256 bytes at `matter-rs-server@5c7d5a2`. Triage weighs one suite per concern against fewer suites that join related concerns.
- **Procedures that name the suite.** The filter `schedule_1` ran every Schedule 1 check in one suite (ticket 46, line 60); after the split, `cargo test -p rs-matter-ws-client --tests schedule_1` does. [Schedule 6](../../wiki/schedule-6-upstream-drift.md) (line 8) re-runs `workspace_toolchain_edition_and_msrv_invariants` with `--test repo_guardrails`; the Chief of Staff records the new command on that page. Closed tickets keep their commands as history.
- **Order.** Before [ticket 52](52-docs-citation-check-composite-spans-derived-methods-and-wider-scope.md) and [ticket 56](56-agent-facing-documents-within-the-read-limit.md), so that their guardrails own whole suites. If either lands first, its regions move here with their concern.

## Comments
