# Extend the Markdown Link Guardrail to All Trackers

Status: closed
Type: task
Blocked by: .scratch/dependency-major-upgrades/issues/01-manifest-hygiene-and-workspace-dependencies.md

Follow [Parallel Work in One Shared Working Tree](../../../docs/agents/parallel-work.md).

## What to build

Found on 2026-11-10 at d909e52: in `crates/rs-matter-ws-client/tests/repo_guardrails.rs`, `verify_repo_markdown_relative_links` (lines 1208-1231, called from `schedule_1_wiki_lint_and_link_check` at line 1176) checks only `AGENTS.md`, `CODING_STANDARDS.md`, and `GLOSSARY.md` (hard-coded at line 1209) plus the trees `docs/` and `.scratch/matter-rs-server/` (lines 1218-1221). The wiki lint covers `.scratch/wiki/*.md` on its own (lines 1063-1115). No check reads these Markdown files (the first three bullets are 9 of the 48 tracked at d909e52):

- `CLAUDE.md`
- `.scratch/dependency-major-upgrades/spec.md` and `.scratch/dependency-major-upgrades/research/{base64-reqwest-research,crypto-stack-research,dep-usage-survey}.md`
- `.scratch/rust-2024-edition/research/edition-2024-{decisions,followups,lint-survey,review-and-gate}.md`
- added after d909e52 (untracked on 2026-11-10): `.scratch/dependency-major-upgrades/issues/01-*.md` through `09-*.md`, and later the `fixtures/compat/**/README.md` files that upgrade tickets 04 and 06 add

Fix it:

- Discover every `*.md` under the repository root except under `target/` and `.git/`, the way `zero_em_or_en_dashes_across_repository` walks the tree (line 43). No hard-coded list of files or directories to scan.
- Split the checker into pure functions: one picks Markdown files from a file list, and one checks a file's content against an existence check and returns violations.
- Fix every broken link the wider scan surfaces in the same change.
- Keep the wiki-only rules (index coverage, dates, commit citations) as they are.

## File ownership

- `crates/rs-matter-ws-client/tests/repo_guardrails.rs`: only `verify_repo_markdown_relative_links`, `verify_markdown_file_relative_links`, `extract_markdown_link_targets`, the call at line 1176, and new helpers and tests. Leave `collect_files` (lines 17-37) unchanged; ticket 01's `workspace_toolchain_edition_and_msrv_invariants` (line 548) and the other guardrails share it.
- Any Markdown file with a link the wider scan reports as broken, limited to that link. If another active ticket owns the file, report it in Comments instead (rule 1).

## Acceptance criteria

- [x] The link check finds its files by walking the tree; no list of files or directories to scan is hard-coded.
- [x] Every `*.md` outside `target/` and `.git/` is checked, including all files listed above; Comments record the discovered count.
- [x] Permanent synthetic-violation tests call the pure functions without writing to the shared tree (rule 5): an empty or broken relative target is reported with path and line; existing targets, `://` URLs, `mailto:`, and `#anchor`-only links pass; discovery keeps `.md` files at any depth and drops anything under `target/` or `.git/`.
- [x] Every broken link the wider scan surfaces is fixed, and the whole `repo_guardrails` suite passes.

## Verification

```sh
cargo test -p rs-matter-ws-client --test repo_guardrails
cargo clippy -p rs-matter-ws-client --all-targets -- -D warnings
rustfmt --edition 2024 --check crates/rs-matter-ws-client/tests/repo_guardrails.rs
```

## Notes

- Ticket 01 blocks this one because it edits `workspace_toolchain_edition_and_msrv_invariants` and its helpers in this file during the current wave. Start from its result once the wave's tracker edits settle, since the wider scan reads them.
- A dry run on 2026-11-10 with the same extraction rules (lines 976-995) found no broken links: at d909e52 the nine missed files hold 4 link targets, all in the upgrade `spec.md` and all resolving, and the working tree's 58 Markdown files hold 424 targets. Re-run it before relying on that. The extractor does not skip code spans or fenced blocks; if code samples in newly scanned files produce false positives, fix it with a synthetic test rather than excluding files.
- [schedules.md](../../wiki/schedules.md) line 15 still describes the old scope. Wiki pages belong to the Chief of Staff, who updates them on ingest.

## Comments

On 2026-11-10, implemented on top of `matter-rs-server@7417a0d` (uncommitted, parallel wave). Status set to closed.

Files changed: only `crates/rs-matter-ws-client/tests/repo_guardrails.rs` (plus this ticket), limited to the owned functions, the call, and new helpers and tests:

- Removed `verify_repo_markdown_relative_links`, `verify_markdown_file_relative_links`, and their call at the end of `schedule_1_wiki_lint_and_link_check`.
- New pure `markdown_files_to_link_check(relative_files)`: keeps every `.md` file at any depth from a list of repository-relative paths and drops any path with a `target` or `.git` component (the directories `collect_files` skips), sorted.
- New pure `markdown_link_violations(md_file, content, target_exists)`: the old rules (empty target is a violation; `://`, `mailto:`, and `#anchor`-only targets are skipped), but it returns every violation instead of panicking at the first, each naming `path:line`, the target, and the resolved repository-relative path. The helper `normalize_lexically` resolves `.` and `..` without the file system, as a Markdown renderer does, so the existence check receives clean repository-relative paths.
- New live test `schedule_1_markdown_relative_links_resolve_across_repository`: walks the root with the unchanged `collect_files` (as `zero_em_or_en_dashes_across_repository` does), strips the root, picks the Markdown files, and checks each target with `is_file() || is_dir()` under the root. Nothing lists files or directories to scan; the old "required root document must exist" assertion for `AGENTS.md`, `CODING_STANDARDS.md`, and `GLOSSARY.md` stays as a non-vacuity check on the discovered list.
- Three synthetic tests that never touch the tree: `bite_markdown_link_check_rejects_empty_and_broken_relative_targets`, `bite_markdown_link_check_accepts_existing_targets_urls_mailto_and_anchor_only_links` (which also asserts that exactly the relative targets reach the existence check, normalized), and `bite_markdown_discovery_keeps_markdown_at_any_depth_and_drops_target_and_git`.
- `extract_markdown_link_targets`, `collect_files`, and the wiki-only rules are unchanged. No code span or fenced block produced a false positive: the only `](` inside a code span (line 15 of `matter-rs-server` ticket 03) resolves, and no fenced block holds one.

Discovery: 74 Markdown files and 650 link targets on the final run, all resolving (the 72 files tracked at `7417a0d` plus the wiki pages `fleet-lessons.md` and `upstream-coordination.md` that wiki agents added during this run). The old scan read 51 of the 72 (3 root documents, 10 under `docs/`, 29 under `.scratch/matter-rs-server/`, and the 9 wiki pages through the wiki lint) and missed these 21, which hold 49 targets, all resolving:

- `CLAUDE.md`
- `.scratch/dependency-major-upgrades/spec.md`, `research/{base64-reqwest-research,crypto-stack-research,dep-usage-survey}.md`, and `issues/01-*.md` through `issues/09-*.md`
- `.scratch/rust-2024-edition/research/edition-2024-{decisions,followups,lint-survey,review-and-gate}.md`
- `fixtures/compat/README.md`, `fixtures/compat/golden-storage/README.md`, and `fixtures/compat/ota/README.md`

Broken links: none to fix in files this ticket may edit. The wider scan surfaced one, in a file an active wiki agent owns: `.scratch/wiki/schedules.md:8` linked `fleet-lessons.md` before that page existed. The unchanged wiki lint failed on the same link, so it was a mid-edit state, not caused by this change. I left it alone (rule 1), and it resolved about two minutes later when the wiki agent created the page.

Bite evidence:

- The three `bite_` tests pass.
- Mutation check on a throwaway copy under `target/agent-17/`: each of six mutants (no `target`/`.git` filter, no `://` skip, no `mailto:` skip, no `#anchor`-only skip, no empty-target check, no lexical normalization) fails at least one `bite_` test, and the unmutated copy passes.
- Live run on a throwaway copy under `target/agent-17/` (upstream symlinked, wiki pages and `AGENTS.md` reset to HEAD, deleted afterwards; no git worktree, the shared tree untouched), with broken links planted in five formerly missed files and a decoy under the copy's `target/`: HEAD's `schedule_1_wiki_lint_and_link_check` passed (the gap), and the new test failed listing exactly the five and ignoring the decoy:

  ```text
  .scratch/dependency-major-upgrades/issues/09-phase-2-shared-dependency-bump.md:54: empty markdown link target
  .scratch/dependency-major-upgrades/spec.md:267: broken relative markdown link target `research/gone.md`: no file or directory at `.scratch/dependency-major-upgrades/research/gone.md`
  .scratch/rust-2024-edition/research/edition-2024-decisions.md:13: broken relative markdown link target `../gone.md`: no file or directory at `.scratch/rust-2024-edition/gone.md`
  CLAUDE.md:3: broken relative markdown link target `docs/gone.md`: no file or directory at `docs/gone.md`
  fixtures/compat/ota/README.md:41: broken relative markdown link target `../gone/README.md`: no file or directory at `fixtures/compat/gone/README.md`
  ```

Checks (with `CARGO_TARGET_DIR=target/agent-17`, deleted afterwards):

- `cargo test -p rs-matter-ws-client --test repo_guardrails`: 13 passed, 0 failed (the 9 existing plus 4 new).
- `cargo clippy -p rs-matter-ws-client --all-targets -- -D warnings`: clean.
- `rustfmt --edition 2024 --check crates/rs-matter-ws-client/tests/repo_guardrails.rs`: clean.

Deviations:

- The repository-wide check moved out of `schedule_1_wiki_lint_and_link_check` into its own live test, so a wiki lint failure (which panics at its first finding) cannot hide it, and it reports every broken link at once. `cargo test -p rs-matter-ws-client --test repo_guardrails schedule_1` runs both. A broken wiki link is reported by both tests, because the wiki lint keeps its own link check.
- Targets resolve lexically instead of through the file system. That matches how GitHub resolves relative links and differs only for `..` after a symlinked or missing directory; a target that climbs out of the repository still resolves on disk as before.

Open questions:

- The Schedule 1 scope line of `.scratch/wiki/schedules.md` (line 16 on 2026-11-10, line 15 when filed) and `CODING_STANDARDS.md` Section 5 ("Schedule 1 Wiki Lint & Link Check rules on `.scratch/wiki/*.md`") still describe the old scope. Both belong to other owners (the Chief of Staff updates the wiki on ingest); they could name the new test `schedule_1_markdown_relative_links_resolve_across_repository`.
