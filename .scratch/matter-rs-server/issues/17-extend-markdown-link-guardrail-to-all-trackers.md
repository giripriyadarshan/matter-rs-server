# Extend the Markdown Link Guardrail to All Trackers

Status: ready-for-agent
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

- [ ] The link check finds its files by walking the tree; no list of files or directories to scan is hard-coded.
- [ ] Every `*.md` outside `target/` and `.git/` is checked, including all files listed above; Comments record the discovered count.
- [ ] Permanent synthetic-violation tests call the pure functions without writing to the shared tree (rule 5): an empty or broken relative target is reported with path and line; existing targets, `://` URLs, `mailto:`, and `#anchor`-only links pass; discovery keeps `.md` files at any depth and drops anything under `target/` or `.git/`.
- [ ] Every broken link the wider scan surfaces is fixed, and the whole `repo_guardrails` suite passes.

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
