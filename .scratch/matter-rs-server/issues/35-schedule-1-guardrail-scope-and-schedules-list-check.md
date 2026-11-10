# Describe the Whole Schedule 1 Guardrail in the Coding Standards and Check the Schedules List Against the Wiki

Status: closed
Type: task
Blocked by: none

Follow [Parallel Work in One Shared Working Tree](../../../docs/agents/parallel-work.md).

## What to build

Found on 2026-11-10 at `794b968` (upstream `matter-rs@d7d3ae3`): the Schedule 1 section of [schedules.md](../../wiki/schedules.md) records two open scope notes (lines 24 and 27) that no ticket tracks. Line numbers below are at `794b968`.

- **(a) Section 5 of the coding standards describes only the wiki lint.** The guardrail bullet of [CODING_STANDARDS.md](../../../CODING_STANDARDS.md) Section 5 (line 115) says that `tests/repo_guardrails.rs` enforces "Schedule 1 Wiki Lint & Link Check rules on `.scratch/wiki/*.md`". Since [ticket 17](17-extend-markdown-link-guardrail-to-all-trackers.md) (`faa3f94`), the Schedule 1 link check also reads every `*.md` outside `target/` and `.git/`, in its own test `schedule_1_markdown_relative_links_resolve_across_repository` (`crates/rs-matter-ws-client/tests/repo_guardrails.rs:1444`). Ticket 17 left the sentence to its owner (Comments, open questions). A reader of the standards learns that links outside the wiki go unchecked, so an agent who moves or renames a Markdown file there does not expect the guardrail to fail.
- **(b) No guardrail compares the Chief-of-Staff Schedules list with the wiki.** [AGENTS.md](../../../AGENTS.md) lists the schedules as items 1 to 6 of the `Chief-of-Staff Schedules` bullet (lines 19-25), each reading `<k>. **Schedule <k> (<name>)**: ...`. `schedules.md` defines them as the headings `## <k>. Schedule <k>: <name>` (lines 10, 29, 44, 59, 82, and 99). The two agree at `794b968`, but only by hand: no test reads the `AGENTS.md` list, and no test reads `schedules.md` beyond the generic wiki lint of `schedule_1_wiki_lint_and_link_check` (line 1180: index coverage, top-level heading, dates, commit citations, drift words, and relative links). They have drifted before: `04dcfb9` realigned the Schedule 2 to 4 headings with `AGENTS.md`, `AGENTS.md` at `cf7c915` listed Schedule 5 before the page defined it, and the 2026-11-10 Wiki Ingest added Schedule 6 to both by hand (`schedules.md` lines 5, 7, and 8).

Fix it:

- **(a)** Rewrite the Schedule 1 part of the Section 5 sentence to name the three Schedule 1 tests and what each covers: the wiki lint of `.scratch/wiki/*.md`, the relative link check of every `*.md` outside `target/` and `.git/`, and the schedules list check of (b).
- **(b)** Add a pure checker over the text of `AGENTS.md` and `.scratch/wiki/schedules.md` that returns violation messages, and a live test `schedule_1_agents_md_schedule_list_matches_wiki_schedule_headings` that runs it on the two files. It reports:
  - item `<k>` of the list that does not read `<k>. **Schedule <k> (<name>)**`, and schedule heading `<k>` (a `## ` heading that starts with a number, or with `Schedule ` and a number) that does not read `## <k>. Schedule <k>: <name>`: malformed, renumbered, reordered, duplicated, or skipped entries;
  - a schedule number that only one file names, and a schedule number whose names differ (compared exactly);
  - a missing or empty list and a page without schedule headings, so the check cannot pass vacuously.
- Each violation names the file and line, the schedule number, and the names involved. Schedule descriptions, other sections of `schedules.md`, and the number of schedules stay free: adding Schedule 7 takes only the `AGENTS.md` item and the heading.

## File ownership

- `CODING_STANDARDS.md`: only the Schedule 1 part of the repository guardrail sentence in Section 5 (line 115)
- `crates/rs-matter-ws-client/tests/repo_guardrails.rs`: append only (new helpers and tests after line 1573); existing functions unchanged
- `AGENTS.md` and `.scratch/wiki/` stay with the Chief of Staff (see Notes)

## Acceptance criteria

- [x] `CODING_STANDARDS.md` Section 5 describes the Schedule 1 guardrail as the wiki lint of `.scratch/wiki/*.md`, the relative link check of every `*.md` outside `target/` and `.git/`, and the schedules list check, naming the three tests.
- [x] A pure checker takes the two files' text and returns violation messages; the live test runs it on `AGENTS.md` and `.scratch/wiki/schedules.md` and passes (6 items, 6 headings at `794b968`).
- [x] Permanent synthetic tests never touch the tree ([parallel work](../../../docs/agents/parallel-work.md) rule 5, `CODING_STANDARDS.md` Section 5 Guardrail Design Rule) and assert whole messages: `bite_` tests for a renamed schedule, a schedule that only one file names (both directions), misnumbered and malformed items and headings, and a missing list, an empty list, and a page without schedule headings; and a synthetic passing case with a loose list, a wrapped item, a nested bullet, the list ending at the next top-level bullet, and `schedules.md` sections that are not schedules.
- [x] `repo_guardrails` passes in full.

## Verification

```sh
CARGO_TARGET_DIR=target/agent-35 cargo test -p rs-matter-ws-client --test repo_guardrails
CARGO_TARGET_DIR=target/agent-35 cargo clippy -p rs-matter-ws-client --all-targets -- -D warnings
rustfmt --edition 2024 --check crates/rs-matter-ws-client/tests/repo_guardrails.rs
```

## Notes

- **Severity.** Low: documentation drift, no runtime behavior.
- **Other Schedule 1 descriptions.** `AGENTS.md` item 1 (line 20) also describes Schedule 1 as checks on `.scratch/wiki/*.md` plus the dash scan. It belongs to the Chief of Staff, so proposed wording goes in Comments. `schedules.md` already records the wider link scope (line 26) after its original scope bullet (line 16). The checker compares only numbers and names, so item descriptions stay free.
- **Not covered.** Workflow step 1 of `AGENTS.md` (line 29) names the range "Schedules 1-6"; this ticket does not check it.

## Comments

On 2026-11-10, implemented on top of `matter-rs-server@794b968` (uncommitted, Wave 5 agent A35) with upstream `matter-rs@d7d3ae3`. Status set to closed.

Before any edit, the two Schedule 6 guardrails passed: `dependency_shared_crates_in_lockstep_with_rs_matter_controller` (1 passed, 23 filtered out) and `workspace_toolchain_edition_and_msrv_invariants` (1 passed, 12 filtered out).

Files changed:

- `CODING_STANDARDS.md` Section 5, line 115: only the Schedule 1 part of the repository guardrail sentence. It names the three Schedule 1 tests and what each covers: the wiki lint of `.scratch/wiki/*.md` (`schedule_1_wiki_lint_and_link_check`), the relative link check of every `*.md` outside `target/` and `.git/` (`schedule_1_markdown_relative_links_resolve_across_repository`), and the new schedules list check (`schedule_1_agents_md_schedule_list_matches_wiki_schedule_headings`).
- `crates/rs-matter-ws-client/tests/repo_guardrails.rs`: append only (lines 1-1573 stay byte-identical to `794b968`, checked by `sha256sum`):
  - Pure parsers `parse_schedule_list_item` and `parse_schedule_heading` with `parse_decimal` (ASCII digits only, so `Schedule +6` is malformed), and collectors `schedule_list_items` and `schedule_headings`. The list is every line indented under the `- **Chief-of-Staff Schedules` bullet, up to the next non-blank line that is not, whose text starts with `<k>. `; blank lines, wrapped lines, and nested bullets are skipped. A schedule heading is a `## ` heading that starts with a number, or with `Schedule ` and a number; `## Run Log` or `### ...` are not.
  - The pure checker `schedule_list_violations(agents_md, schedules_md)` returns every violation at once: item or heading `<k>` that is malformed or not numbered `<k>` (ordinal or section number and schedule number checked separately), a schedule that only one file names (both directions), names that differ (exact comparison, so `&` versus `and` is a rename), a missing or empty list, and a page without schedule headings. Each message names the file and line, the number, and the names.
  - The live test `schedule_1_agents_md_schedule_list_matches_wiki_schedule_headings` runs it on `AGENTS.md` and `.scratch/wiki/schedules.md` (6 items, 6 headings, no violations).
  - Four synthetic tests that never touch the tree and assert whole message lists: `bite_schedule_list_check_rejects_renamed_and_one_sided_schedules`, `bite_schedule_list_check_rejects_misnumbered_and_malformed_items_and_headings`, `bite_schedule_list_check_fails_loudly_without_list_or_headings`, and the passing case `bite_schedule_list_check_accepts_matching_list_and_headings`, which also asserts the exact line, number, and name parsed from each file.
- This ticket.

Bite evidence (scratch harness under `target/agent-35/`, compiled with `rustc --test` from the appended section alone, deleted afterwards; the shared tree untouched):

- Mutation check: each of 21 mutants of the checker fails at least one synthetic test, and the unmutated harness passes. The mutants drop each numbering check (list ordinal, list number, heading section, heading number), the one-sided reports in each direction, the exact name comparison (replaced by a substring test), each empty-name check, the signed-number rejection, the empty-list, missing-list, and missing-headings reports, and the early return; and they widen or narrow detection (the list never ends, a blank line ends it, any line holding `. ` or any indented line is an item, every `## ` or deeper heading is a schedule, `## Schedule <n>` is not). One mutant (any line holding `. ` is an item) first survived, so the passing case's nested bullet now holds a `. `.
- History replay: the checker over `AGENTS.md` and `schedules.md` (read with `git show`) at each of the 13 commits that touched either file reports exactly the drifts the wiki records (`schedules.md` lines 5 and 7): at `92386f2` and `04dcfb9`, Schedules 2, 3, and 4 have different names in the two files (3 violations each); at `cf7c915`, `AGENTS.md:22` lists Schedule 5 without a heading (1 violation); at `9af34c6`, where `schedules.md` did not exist yet, no schedule headings (1 violation). From `2c668d0` through `794b968`, no violations.

Checks (with `CARGO_TARGET_DIR=target/agent-35`, deleted afterwards):

- `cargo test -p rs-matter-ws-client --test repo_guardrails`: 18 passed, 0 failed (13 existing plus 5 new). The repository-wide dash and link checks passed with other Wave 5 agents' edits in the tree.
- `cargo clippy -p rs-matter-ws-client --all-targets -- -D warnings`: clean (rerun after `cargo clean -p rs-matter-ws-client` in the private target dir, so the test target was checked again).
- `rustfmt --edition 2024 --check crates/rs-matter-ws-client/tests/repo_guardrails.rs`: clean.

Deviations: none. Following ticket 17, the passing case also carries the `bite_` prefix.

### Proposed doc text

For the Chief of Staff (`AGENTS.md` and the wiki are not this ticket's files):

- `AGENTS.md` item 1 (line 20), keeping the name the checker compares: "1. **Schedule 1 (Wiki Lint & Link Check)**: Verify `.scratch/wiki/*.md` index coverage, explicit `On YYYY-MM-DD` dates, and git commit citations; relative Markdown links in every `*.md` outside `target/` and `.git/`; this list against the schedule headings of `.scratch/wiki/schedules.md`, by number and name; and zero em/en dashes across the repository."
- `AGENTS.md` Workflow step 1 (line 29): replace "(Schedules 1-6)" with "(every Chief-of-Staff Schedule)", so the range cannot drift from the list.
- `schedules.md`: on ingest, record both scope notes of line 27 as closed by this ticket.

Open questions:

- Should a guardrail check the Workflow step 1 range instead of the wording change above? Removing the duplicated range is simpler than guarding it.