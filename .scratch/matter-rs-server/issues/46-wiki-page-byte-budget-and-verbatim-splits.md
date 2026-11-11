# Keep Each Wiki Page Within 20,000 Bytes by Splitting History Verbatim as Upstream Did

Status: closed
Type: task
Blocked by: none

Follow [Parallel Work in One Shared Working Tree](../../../docs/agents/parallel-work.md).

## What to build

Found by the Chief of Staff on 2026-11-10 at `ac9937e` (upstream pin `matter-rs@438b937`): agent file viewers truncate files over 20 KB, and 10 of the 12 pages of [the wiki](../../wiki/index.md) exceed that, so each session start reads truncated history. Nothing bounds growth: the Wave 5 ingest alone added about 18 KB to `architecture-baseline.md`. Bytes at `ac9937e`: `architecture-baseline.md` 92,992, `schedules.md` 81,743, `audit-2026-11-09.md` 80,717, `pit-of-success-standards.md` 77,745, `upstream-coordination.md` 54,605, `dependency-policy.md` 46,644, `ingest-log.md` 39,019, `fleet-lessons.md` 31,061, `toolchain-and-edition.md` 30,627, `user-preferences.md` 23,625; within budget: `pinned-upstream-verification.md` 19,028 and `index.md` 3,341. Line numbers below are at `ac9937e`.

On 2026-11-10, after this base, upstream's Chief of Staff split upstream's wiki, docs only and without a guardrail: `matter-rs@29bf006` split the architecture, audit, and standards pages by date, and `matter-rs@3e41606` split the schedules per schedule and the ingest log per month, every page ending under about 16 KB (read them with `git -C /home/gp/Projects/matter-rs show <commit>:<path>`). This ticket follows both commits; section 4 records each deviation.

### 1. Budget

Every `.md` file directly in `.scratch/wiki/` holds at most 20,000 bytes (`str::len`, bytes, not characters), so any viewer shows it whole; split pages aim at 16,000 bytes, as upstream's do, and only the 20,000 is enforced. The guardrail is ours alone and later becomes an upstream coordination item: W46 drafts it in its closing comment for the open items of [Upstream Coordination](../../wiki/upstream-coordination.md). This ticket stays within 20,000 bytes too.

### 2. Names (as upstream)

- `<page>-<YYYY-MM-DD>.md` holds the sections of `<page>.md` dated that day: the ISO date in the section's heading, else its first entry's date (this rule reproduces all 42 placements of `29bf006`). A page named by date has peers instead: `audit-<YYYY-MM-DD>.md`.
- `schedule-<N>-<slug>.md` holds schedule N of `schedules.md`, with the slugs `wiki-lint`, `wire-contract`, `migration-integrity`, `boundary-verification`, `toolchain-drift`, and `upstream-drift` (upstream uses the same three slugs for its Schedules 1, 4, and 5).
- `ingest-log-<YYYY-MM>.md` holds the `WaveIngest Log` entries of that month.
- When one date, schedule, or month holds more than 16,000 bytes, its pages are `-1`, `-2`, and on, filled in order with whole sections (whole entries for a schedule or month) while a page stays within 16,000 bytes.
- Titles: `# <hub title> (<date>)` or `(<date>, Part N)`; `# Codebase Audit (<date>[, Part N])`; `# Schedule N: <name>`, plus ` (Part N)` for a part; `# Wiki Ingest Log (<YYYY-MM>[, Part N])`.

### 3. What moves and what stays (as upstream)

- Sections move whole and in order. A date page copies each section's `## ` heading above its lines; a schedule or month page has no heading copy, since its title names it.
- The page a split comes from, its *hub*, keeps its `# ` heading, its whole introduction, and every `## ` heading, with one stub under each moved section's heading. It keeps a section whole only where upstream did: a page named by date keeps its own-date sections, and `ingest-log.md` keeps its `Index Header History`. So `schedules.md` keeps each `## N. Schedule N: <name>` heading with a stub that names its cadence, while the Cadence, Scope, amendments, and run log move to the schedule's page, as `3e41606` describes.
- Templates, with `<date>` as `date +%F` prints it, `<base>` the 7-digit commit split over, and links labeled with their target's title:

```text
Stub:        On <date>, as of `matter-rs-server@<base>`, this section moved verbatim to <link>.
Spanning:    On <date>, as of `matter-rs-server@<base>`, this section moved verbatim, in order, to <link> and <link>.
Schedule:    On <date>, as of `matter-rs-server@<base>`, this schedule (cadence: <cadence>) moved verbatim, with its amendments and run log, to <link>.
WaveIngest:  On <date>, as of `matter-rs-server@<base>`, this section moved verbatim, in order, to <links>, the last of which held the newest entries.
Split page:  On <date>, as of `matter-rs-server@<base>`, these sections moved verbatim from <hub link> to keep each wiki page under the 20 KB single-read limit.
Index:         - <link> - On <date>, split out over base `matter-rs-server@<base>` to hold <what the page holds>.
```

A split page with one section, and each schedule page, says "this section"; a month page says "these `WaveIngest Log` entries". Each split page's index entry nests under its hub's entry, as upstream's do, in at most 200 characters.

### 4. Deviations from upstream, and why

1. **Sections over the budget split at entry boundaries.** No page can hold audit section 11 (28,432 bytes), Schedule 4 (25,436), or the "Upstream Defects Found Downstream" section of `upstream-coordination.md` (24,504), so each continues on consecutive parts, repeating its heading on date pages. Upstream's largest section had 11,152 bytes.
2. **A section of 16,000 to 20,000 bytes fills a page alone**, above the aim but within budget and whole: two sections each of `architecture-baseline.md` and `pit-of-success-standards.md`, and audit section 10.
3. **`audit-2026-11-09.md` cannot keep all its own-date sections** (with its introduction they hold 35,569 bytes; upstream's audit page ended at 14,539): it keeps sections 1 and 2, the most that fit within 16,000 bytes beside the stubs, and continues on `audit-2026-11-09-2.md` and `-3.md`, counting itself as part 1.
4. **Topic pages have no upstream precedent** (upstream's `toolchain-and-edition.md` and `user-preferences.md` were under 16 KB), so ours follow the date rule: section 3 of `user-preferences.md` (Historical Wiki Hygiene), for one, moves to `user-preferences-2026-11-09-1.md`.
5. **Ingest log parts fill in order**, since 26,925 bytes of entries share 2026-11-10; upstream split its month at a date boundary.
6. **Checks.** Upstream proved its split with a one-off Python script; ours is an on-demand Rust test (section 5) beside permanent guardrails (section 6).
7. **Later growth.** Upstream set only that each audit gets its own dated page from 2026-11-10. Here, a hub's new sections and entries are written on the hub as before and move by these rules when it passes the budget, each move adding a stub; new runs go on the schedule's page and new `WaveIngest Log` entries on their month's page; a page that would pass 16,000 bytes continues on its next part (`-2` after an unsuffixed page), so no page is ever renamed.

### 5. Verbatim check

A pure checker, `wiki_split_violations`, compares the wiki at a base commit with the working tree, as upstream's script did: inlining each new split page at its new stub (its lines under the matching heading copy, or all lines after the provenance line of a schedule or month page) rebuilds every base page's non-blank lines exactly and in order; every line of a new split page is its title, its provenance line (citing the base), a heading copy, or an inlined line; `index.md` loses or changes no line; no page is deleted. The on-demand test `schedule_1_wiki_split_is_verbatim` (`#[ignore]`) reads the base from `WIKI_SPLIT_BASE` (default `HEAD`) and, with `WIKI_SPLIT_HUBS=<hub>,...`, checks only those hubs and their pages. The Chief of Staff runs it before committing any split. It stays on demand because a permanent run would also reject legitimate edits, such as the link fix that renaming a linked file forces.

### 6. Guardrails

One block in [repo_guardrails.rs](../../../crates/rs-matter-ws-client/tests/repo_guardrails.rs) between `schedule_1_wiki_lint_and_link_check` (ends at line 1357) and the doc comment of `markdown_files_to_link_check` (line 1359): pure checkers over the `(file name, text)` pairs of the `.md` files directly in `.scratch/wiki/`, each with a live test and permanent `bite_schedule_1_wiki_*` tests, so the filter `schedule_1` runs them all. They are their own tests, not more asserts in the existing lint: that lint stops at its first finding and needs `git`, while these are pure, report every page at once, and fail under their own names.

- `wiki_page_budget_violations` and `schedule_1_wiki_pages_fit_the_byte_budget`: one violation per page over 20,000 bytes, naming the file, its size, the excess, and the fix. For a hub: move its sections whole to `<page>-<YYYY-MM-DD>.md` pages (per schedule for `schedules.md`, per month for the `WaveIngest Log`, peers for an audit page) with a stub under each heading and a nested index entry. For a split page: continue on its next part, which the message names. For `index.md`: keep each entry to one line. The failure header cites this ticket.
- `wiki_split_page_violations` and `schedule_1_wiki_split_pages_hang_from_their_hubs`: a split page (one whose provenance line says "moved verbatim from" a page) whose hub is missing, whose hub does not link it, or whose index entry is missing or not nested under its hub's entry; a page named `-<date>[-N].md` or `-<YYYY-MM>[-N].md` whose title does not end with `(<date>)` or `(<date>, Part N)`; a schedule page whose title does not name the schedule that its hub heading `## N. Schedule N: <name>` names.
- `wiki_split_violations` and the on-demand `schedule_1_wiki_split_is_verbatim` (section 5).

### 7. Existing Schedule 1 rules

None changes; a simulated split (Notes) passed each.

- `schedule_1_agents_md_schedule_list_matches_wiki_schedule_headings` reads only the `## ` lines of `schedules.md` that start with a number (lines 1694-1746). The split keeps those six lines byte for byte, so it passes unchanged and stays out of this ticket's ownership; the schedule page title rule of section 6 covers the one new place a schedule's name appears.
- `# ` heading (line 1273), dates (1305), commit citations (1320-1355), drift words (1313): moved lines keep theirs; new lines are dated, cite the base, and avoid `currently`, `now`, `today`, and `presently`.
- Wiki links resolve against `.scratch/wiki/` (1290), where split pages sit, so moved links resolve unchanged. Links into the wiki from tickets target hubs, which stay; the one anchor link (`pinned-upstream-verification.md` to `schedules.md#6-schedule-6-upstream-drift-and-coordination-watch`) targets a heading that stays.
- Index coverage (1216-1267), 300-character lines (1205-1214), required sections: nested entries are ordinary entries.

## Phase B plan at `ac9937e`

Each new page holds the moved lines of its hub between the given base lines. Names drop `.md`; a name that starts with `-` continues the hub's stem, and a bare `-N` continues the name before it. The largest page is 18,193 bytes (`architecture-baseline-2026-11-10-3.md`); `index.md` gains 42 nested entries and stays under about 12 KB.

| Split | Hub (bytes after) | New pages (base lines) |
|---|---|---|
| 1 | `architecture-baseline.md` (10,503) | `-2026-11-09-1` (14-30), `-2` (34-62), `-3` (66-79); `-2026-11-10-1` (83-102), `-2` (106-122), `-3` (126-141) |
| 1 | `toolchain-and-edition.md` (3,682) | `-2026-11-09-1` (11-47), `-2` (51-80), `-3` (84-97) |
| 1 | `user-preferences.md` (2,734) | `-2026-11-09-1` (10-32), `-2` (36-43) |
| 2 | `audit-2026-11-09.md` (13,736; keeps sections 1-2) | `audit-2026-11-09-2` (32-62), `-3` (66-83); `audit-2026-11-10-1` (87-125), `-2` (129-155), `-3` (157-182) |
| 2 | `dependency-policy.md` (5,218) | `-2026-11-09` (11-12); `-2026-11-10-1` (16-50), `-2` (54-71), `-3` (75-95), `-4` (99-107) |
| 3 | `pit-of-success-standards.md` (8,601) | `-2026-11-09-1` (17-46), `-2` (50-80); `-2026-11-10-1` (84-105), `-2` (109-125), `-3` (129-147) |
| 3 | `upstream-coordination.md` (4,555) | `-2026-11-10-1` (13-36), `-2` (40-56), `-3` (60-74), `-4` (75-96) |
| 4 | `schedules.md` (7,398) | `schedule-1-wiki-lint` (12-29), `schedule-2-wire-contract` (33-44), `schedule-3-migration-integrity` (48-59), `schedule-4-boundary-verification-1` (63-79) and `-2` (80-88), `schedule-5-toolchain-drift` (92-106), `schedule-6-upstream-drift` (110-120) |
| 4 | `ingest-log.md` (5,060; keeps `Index Header History`) | `ingest-log-2026-11-1` (14-20), `-2` (21-23), `-3` (24) |
| 4 | `fleet-lessons.md` (2,230) | `-2026-11-10-1` (11-27), `-2` (31-61) |

Cadences for the schedule stubs: (1) after every ticket resolution and weekly during active development; (2) before promoting releases and after any change under ADR-0002 or ADR-0004; (3) weekly and after any change to the configuration storage, legacy data, or startup loaders of ADR-0003; (4) on every pull request and ticket completion; (5) on each new stable Rust release, about every six weeks, or monthly; (6) at the start of each Chief-of-Staff session and before each verification gate.

## File ownership

At `ac9937e`; exhaustive, wiki paths under `.scratch/wiki/`. Phase A changed only this ticket.

- **W46:** `crates/rs-matter-ws-client/tests/repo_guardrails.rs`, only the new block at line 1358 (the existing lint and helpers, the schedule list check, ticket 36's block at lines 2203-2827 that A44 owns, and the end of the file where A45 appends stay untouched); `index.md`, only the 42 nested entries; this ticket.
- **Split 1** to **Split 4:** the hubs of their rows above and the new pages those rows name.
- A split agent changes a hub only by replacing each moved section's lines with its stub, and copies lines mechanically (for example `git show ac9937e:.scratch/wiki/<page> | sed -n '<a>,<b>p'`), never by retyping. It edits neither this ticket nor `index.md` (one writer per file) and reports rule 9's contents to the Chief of Staff by message.
- Read-only: `pinned-upstream-verification.md` and every other file, among them `AGENTS.md`, `CODING_STANDARDS.md`, `docs/`, every manifest, and `fixtures/`.

## Acceptance criteria

- [ ] **Budget.** `schedule_1_wiki_pages_fit_the_byte_budget` fails for each `.md` directly in `.scratch/wiki/` over 20,000 bytes with the message of section 6, and passes on the split tree.
- [ ] **Hubs.** `schedule_1_wiki_split_pages_hang_from_their_hubs` reports each violation of section 6 with its file and fix, and passes on the split tree.
- [ ] **Verbatim.** `schedule_1_wiki_split_is_verbatim` passes with `WIKI_SPLIT_BASE=ac9937e`, and `git diff -U0 --diff-filter=M ac9937e -- .scratch/wiki` adds only stubs to the ten hubs and the 42 entries to `index.md`.
- [ ] **Split.** The ten hubs and 42 new pages match the plan; every wiki page is 20,000 bytes or less; `pinned-upstream-verification.md` is unchanged.
- [ ] **One block.** Only the new block changes in `repo_guardrails.rs`.
- [ ] **Bites.** Permanent pure `bite_schedule_1_wiki_*` tests prove each violation kind with every part of its message, and passing cases: a page of exactly 20,000 bytes, a page of 10,001 two-byte characters (20,002 bytes) that fails, a well-formed split of each kind (date, schedule, month, own-date audit part), and a verbatim split. The verbatim bites cover a changed character, a dropped, duplicated, or reordered line, a line under the wrong heading copy, a missing heading copy, an edited hub line, an invented line, a removed stub, and a changed index line.
- [ ] **Clean.** All `schedule_1` tests pass with the split landed; Clippy `-D warnings` is clean; `rustfmt --edition 2024 --check` reports nothing in the new block.

## Verification

```sh
git -C /home/gp/Projects/matter-rs --no-optional-locks status --short --branch
git -C /home/gp/Projects/matter-rs rev-parse --short HEAD
CARGO_TARGET_DIR=target/agent-46 cargo test -p rs-matter-ws-client --test repo_guardrails schedule_1
WIKI_SPLIT_BASE=ac9937e CARGO_TARGET_DIR=target/agent-46 cargo test -p rs-matter-ws-client \
    --test repo_guardrails schedule_1_wiki_split_is_verbatim -- --ignored --nocapture
CARGO_TARGET_DIR=target/agent-46 cargo clippy -p rs-matter-ws-client --all-targets -- -D warnings
rustfmt --edition 2024 --check crates/rs-matter-ws-client/tests/repo_guardrails.rs
git diff -U0 --diff-filter=M ac9937e -- .scratch/wiki | grep '^+[^+]'
wc -c .scratch/wiki/*.md | sort -n | tail -3
```

`repo_guardrails` compiles no upstream code (ticket 36, Step 4), so it runs in the working tree with a private target dir; delete `target/agent-46` afterwards. Record the upstream state with each result (rule 10). `rustfmt --check` reads the whole shared file; only the new block must be clean (rule 2).

## Notes

- **Severity.** Medium for every session that reads the wiki; low risk: documents and a test-only guardrail.
- **Trade-offs.** Hubs become maps: a session reads a hub, then its newest page. Schedule 6's next `<last recorded>` sits on `schedule-6-upstream-drift.md`, and the work lists of `upstream-coordination.md` (defects, open items) on its 2026-11-10 parts. A moved line that says "above" may point to another page; history is never rewritten to fix that.
- **Growth.** Each split page adds up to 200 bytes to `index.md` (about 12 KB after Phase B), and each wave adds a line to a hub's introduction (about 1 KB on `architecture-baseline.md`), which never moves; upstream has no precedent for either outgrowing the budget, and the budget check reports both.
- **Not split.** `pinned-upstream-verification.md` is within budget; the next ingest will likely split it.
- **Order.** Commit the split (hubs, new pages, `index.md`) before the guardrail, so each commit passes its own gate. Until the split lands, the budget test fails by design, and the coverage check fails while new pages await their index entries; A44 and A45 run the whole `repo_guardrails` suite and will see that.
- **Validation.** On 2026-11-10, W46's throwaway Python prototypes of the planner and the rebuild check (not committed) produced the plan, split a copy of the wiki at `ac9937e` in an ignored scratch directory (every page within budget, every Schedule 1 rule of section 7 passing, the six schedule headings unchanged), and rejected each mutation that the verbatim bites list.
- **Docs.** W46 proposes doc text in its closing comment: `AGENTS.md` (the Schedule 1 entry gains the budget; the results of Schedules 5 and 6, and Schedule 5's Drift Log, move off `schedules.md` and `toolchain-and-edition.md`; Workflow step 1 reads `schedules.md`), `CODING_STANDARDS.md` Section 5 (line 119), and a dated rule for [User Preferences](../../wiki/user-preferences.md) section 3.

## Comments

On 2026-11-10, the Chief of Staff approved this ticket as filed, with its four deviations from upstream's split (sections over 20,000 bytes split at entry boundaries, sections of 16,000 to 20,000 bytes kept whole, the audit page's overflow continued on `-2` and `-3` pages, and the date rule for topic pages), and changed one plan item: W46 applies the split itself from its prototype for every page instead of handing groups to four page-split agents, because the split is mechanical and one script keeps the pages consistent; an independent reviewer then checks the verbatim proof, the pointer lines, and the index before the Chief of Staff commits. Pointer lines cite `matter-rs-server@ac9937e`, the commit whose text moved. The split lands in a commit before the guardrail's commit, or in the same one, so that every commit passes on its own.

On 2026-11-11, W46 finished Phase B over `ac9937e` (uncommitted, Wave 6), applying every split itself as approved. Status set to closed. This comment takes the file past 20,000 bytes; the spec above stays within it, so read from `## Comments` with a line range.

**Files.** `.scratch/wiki/`: the ten hubs and `index.md`, whose only new lines are 70 stubs and 42 nested entries, and 42 new pages, as the plan sets except for one split point (deviation 1). A throwaway Python script wrote them from each page at `ac9937e` and was deleted afterwards. `crates/rs-matter-ws-client/tests/repo_guardrails.rs`: one block right after `schedule_1_wiki_lint_and_link_check`, anchored on the doc comment of `markdown_files_to_link_check`, with the checkers `wiki_page_budget_violations`, `wiki_split_page_violations`, and `wiki_split_violations` and their helpers, the live tests `schedule_1_wiki_pages_fit_the_byte_budget` and `schedule_1_wiki_split_pages_hang_from_their_hubs`, the ignored `schedule_1_wiki_split_is_verbatim`, and six `bite_schedule_1_wiki_*` tests. This ticket.

**Tests** (2026-11-11 00:23, HEAD `ac9937e`; upstream printed `## main` with no changed path at `matter-rs@6408f20` before and after, which is informational, as this suite compiles no upstream code):

- `CARGO_TARGET_DIR=target/agent-46 cargo test -p rs-matter-ws-client --test repo_guardrails`: 52 passed, 1 ignored (the on-demand check), among them every `schedule_1` test.
- `schedule_1_wiki_split_is_verbatim -- --ignored` against `HEAD`: passed and listed the 42 pages. With `WIKI_SPLIT_BASE=d263508` it failed as it should for the seven hubs that `ac9937e` changed (their pages rebuild differently and cite a commit at which the hub differs), and passed the three that `ac9937e` left alone.
- `cargo clippy -p rs-matter-ws-client --all-targets -- -D warnings`: clean. `rustfmt --edition 2024 --check` on the file: clean.
- `git diff -U0 --diff-filter=M HEAD -- .scratch/wiki` adds the 70 stubs and 42 entries and nothing else. The largest page is `pinned-upstream-verification.md` (19,028 bytes, not split), the largest split page `architecture-baseline-2026-11-10-3.md` (18,193).

**Deviations.**

1. Audit section 11 splits before line 155, not 157: a lead-in line that ends with a colon (155, "made these triage decisions, each recorded in its ticket:") stays with the list it introduces, so `audit-2026-11-10-2.md` holds lines 129-153 (15,461 bytes) and `-3` holds 155-182 (13,587).
2. 38 of the 42 index entries fit in 200 characters; the four for Schedules 2, 3, and 4 take 220 to 260, since their titles alone take up to 96 characters. All stay under the lint's 300.
3. A provenance line passes when it cites any commit at which its hub reads as at the base, so the check still holds if `HEAD` moves before the commit without touching the wiki.
4. The check also reports a date page that holds a section without its heading copy; schedule and month pages carry none.
5. New lines say `On 2026-11-11`, the date that `date +%F` printed when they were written.

**Open questions.**

- The Wave 6 ingest will push hubs over budget again: `architecture-baseline.md` is 10,503 bytes, and its Wave 5 section alone was 17,956. Writing a new wave's section straight onto its date page, with a stub on the hub, keeps hubs small; the budget message names that move.
- `index.md` is 11,591 bytes and grows about 200 bytes per split page, and hub introductions never move (about 1 KB per wave on `architecture-baseline.md`); upstream has no rule for either.
- `pinned-upstream-verification.md` will need a split when it next grows.

**Proposed doc text** (for the docs pass and the final ingest; not applied):

- `AGENTS.md`, item 1 of the Chief-of-Staff Schedules: replace "; and zero em/en dashes across the repository." with "; the 20,000-byte budget of each `.scratch/wiki/*.md` page and how split pages hang from their hubs, with `schedule_1_wiki_split_is_verbatim` run before a split is committed (ticket 46); and zero em/en dashes across the repository." Items 5 and 6: replace "record results in `.scratch/wiki/schedules.md`" with "record results on the schedule's page, which `.scratch/wiki/schedules.md` links". Workflow step 1: replace "`.scratch/wiki/schedules.md` (every Chief-of-Staff Schedule)" with "`.scratch/wiki/schedules.md` and the page that each schedule's heading links".
- `CODING_STANDARDS.md` Section 5, the bullet on repository guardrail tests: after "in `schedule_1_agents_md_schedule_list_matches_wiki_schedule_headings`" insert ", the 20,000-byte budget of each `.scratch/wiki/*.md` page in `schedule_1_wiki_pages_fit_the_byte_budget`, and the provenance line, hub link, nested index entry, and title of each split wiki page in `schedule_1_wiki_split_pages_hang_from_their_hubs`, with the ignored `schedule_1_wiki_split_is_verbatim` proving a split verbatim before it is committed".
- `user-preferences.md`, under `## 3. Historical Wiki Hygiene` after its stub: "- On <date>, over base `matter-rs-server@<base>`, every `.scratch/wiki/*.md` page was bounded at 20,000 bytes so that an agent's file viewer shows it whole: history over the budget moves verbatim, as upstream's `matter-rs@29bf006` and `matter-rs@3e41606` did, to pages by date, schedule, or month that hang from their hubs through dated stubs and nested index entries, enforced by `schedule_1_wiki_pages_fit_the_byte_budget` and `schedule_1_wiki_split_pages_hang_from_their_hubs` and proved by `schedule_1_wiki_split_is_verbatim`, as ticket 46 describes." (link the ticket in the wiki.)
- `schedule-1-wiki-lint.md`, after its last run: "  - On <date>, `matter-rs-server@<commit>` (ticket 46) added the wiki page budget and split page checks to this schedule and split the ten pages over 20,000 bytes into 42 dated, schedule, and month pages, every `schedule_1` test passing."
- `upstream-coordination.md`, under `## Open Items for Schedule 6` after its stub, the coordination item of section 1: "- On <date>, over base `matter-rs-server@<base>`, this repository split its wiki as upstream did at `matter-rs@29bf006` and `matter-rs@3e41606` and added what upstream lacks: a 20,000-byte page budget guardrail, a guardrail on how split pages hang from their hubs, and an on-demand verbatim split check (ticket 46); an upstream session could adopt them, since nothing upstream stops a page from growing past the 20 KB single-read limit again."

On 2026-11-11, the Chief of Staff ruled on the Wave 6 review of this ticket: deviation 2 (four index entries of 220 to 260 characters) is not approved, so the entries are shortened to at most 200 characters and the guardrail checks the limit; and the rule that every date, month, or schedule page says it moved verbatim from its hub must also admit a page that holds only new entries, whose dated introduction names the hub it continues without claiming a move, so that the next ingest can open a new month or part.

On 2026-11-11, W46 remediated the Wave 6 review as the Chief of Staff's ruling above sets (uncommitted, Wave 6, over `ac9937e`), changing only its block of `repo_guardrails.rs`, the body of `schedule_1_wiki_lint_and_link_check` (item 4), `.scratch/wiki/index.md`, and this ticket. Status stays closed. This comment amends section 6 and the **One block** criterion above, which stay as written.

1. **Continuation pages.** `wiki_split_page_violations` admits a date, month, or schedule page whose first line after its title does not say "moved verbatim from": the page hangs from the hub that its name extends (`<stem>.md`, or `schedules.md` for a schedule page); its dated introduction must link that hub and must not say "moved verbatim"; its title follows its name; its `index.md` entry nests under the hub's; and the hub need not link it. A page that a split creates still says that it moved verbatim from its hub, which must link it. Three findings are new: a named page whose provenance line names another hub, a move claim that does not say "moved verbatim from" the named hub, and a named page that neither says so nor links its hub. For any page that hangs from a hub, continuation pages included, the budget message says "continue this page on" its next part. `wiki_split_violations` still rejects a new page without a provenance line, to be committed apart from a split, and now names a page of new entries as an example. Bites: `bite_schedule_1_wiki_split_page_check_names_unhung_and_misnamed_split_pages` expects the three findings (`lessons-2026-11-12.md`, `-13`, and `-14`); the new `bite_schedule_1_wiki_split_page_check_accepts_pages_that_continue_their_hub` passes a new `ingest-log-2026-12.md` and a `schedule-1-wiki-lint-2.md`; and the budget bite names `ingest-log-2026-12-2.md` as the next part of a full `ingest-log-2026-12.md`.
2. **Missing bites.** `bite_schedule_1_wiki_split_page_check_fails_loudly_without_an_index` expects exactly "index.md: missing, so no split page can be nested under its hub", and `bite_schedule_1_wiki_split_check_names_edits_losses_and_inventions` expects exactly "gone-2026-11-10.md: split from `gone.md`, which the base does not have".
3. **Index entries.** Deviation 2 is withdrawn. The Schedule 2 to 4 entries take 171, 183, 195, and 196 characters: their link titles are page titles shortened after the page names (`Schedule 2: Wire Contract Audit`, `Schedule 3: Migration Integrity Audit`, and `Schedule 4: Boundary Verification (Part 1)` and `(Part 2)`), and the two Schedule 4 summaries read "its cadence, scope, and first runs" and "its runs from the ADR amendments on". Every nested entry takes at most 200 characters (the longest exactly 200), and `index.md` is 11,367 bytes and still only gains lines over `ac9937e`. `wiki_split_page_violations` names, with its line, each entry nested under a hub that takes more than `WIKI_NESTED_ENTRY_MAX_CHARS` (200) characters; top-level entries keep the lint's 300. `bite_schedule_1_wiki_split_page_check_limits_nested_index_entries_to_200_characters` passes an entry of 200 characters and names one of 201.
4. **Shared helpers.** `wiki_markdown_files`, `parse_wiki_index_entry`, and `cited_commits` were extracted from `schedule_1_wiki_lint_and_link_check`, which calls them with its messages and behavior unchanged; `wiki_pages`, `wiki_split_page_violations`, and `wiki_split_violations` call them too.
5. **Page names.** The enum `WikiPageName` (`Index`, `Dated`, `Monthly`, `Schedule`, `Other`) parses each file name once, with `hub`, `title_ending`, `series`, and `next_part`, replacing `wiki_dated_name`, `wiki_schedule_name`, `wiki_next_part`, and the date-length test of the verbatim check.
6. **Fixtures.** `synthetic_wiki_page`, `synthetic_wiki_split_base`, `synthetic_wiki_split_after`, and `synthetic_wiki_hub_at` replace the four `bite_wiki_*` names.

**Tests** (2026-11-11 01:41 CET, HEAD `ac9937e`; upstream printed `## main` at `matter-rs@e65bd8d` with modified and untracked paths only under its `.scratch/`, which is informational, as this suite compiles no upstream code):

- `CARGO_TARGET_DIR=target/agent-46 cargo test -p rs-matter-ws-client --test repo_guardrails`: 56 passed, 1 ignored (the on-demand check), among them every `schedule_1` test and the nine `bite_schedule_1_wiki_*` tests.
- `WIKI_SPLIT_BASE=ac9937e` with `schedule_1_wiki_split_is_verbatim -- --ignored`: passed against `HEAD`, which is `ac9937e`, and listed the 42 pages.
- `cargo clippy -p rs-matter-ws-client --all-targets -- -D warnings`: clean. `rustfmt --edition 2024 --check` on the whole file: clean.
- `git diff -U0 --diff-filter=M ac9937e -- .scratch/wiki` adds 112 lines, the 70 stubs and the 42 entries, and `index.md` loses no line.

**Open question.** A hub need not link a page that continues it: `index.md` nests that page under the hub, and a dated line under the hub's heading may link it.

**Proposed doc text** (final, superseding the closing comment's; for the final ingest, not applied; `<date>`, `<base>`, and `<commit>` are the ingest's):

- `AGENTS.md`, item 1 of the Chief-of-Staff Schedules: replace "; and zero em/en dashes across the repository." with "; the 20,000-byte budget of each `.scratch/wiki/*.md` page and how each page split from a hub, or continuing one, hangs from it with an `index.md` entry nested under the hub's within 200 characters, running `schedule_1_wiki_split_is_verbatim` before a split is committed (ticket 46); and zero em/en dashes across the repository."
- `AGENTS.md`, items 5 and 6: replace "record results in `.scratch/wiki/schedules.md`" with "record results on the schedule's newest page, nested under `.scratch/wiki/schedules.md` in `.scratch/wiki/index.md`". Item 5: replace "the Schedule 5 Drift Log (`.scratch/wiki/toolchain-and-edition.md`)" with "the Schedule 5 Drift Log (on the page that `.scratch/wiki/toolchain-and-edition.md` links under that heading)". Workflow step 1: replace "and `.scratch/wiki/schedules.md` (every Chief-of-Staff Schedule)" with ", `.scratch/wiki/schedules.md` (every Chief-of-Staff Schedule), and each schedule's newest page".
- `CODING_STANDARDS.md` Section 5, the bullet on repository guardrail tests: after "in `schedule_1_agents_md_schedule_list_matches_wiki_schedule_headings`" insert ", the 20,000-byte budget of each `.scratch/wiki/*.md` page in `schedule_1_wiki_pages_fit_the_byte_budget`, and in `schedule_1_wiki_split_pages_hang_from_their_hubs` how each split or continuation page hangs from its hub (the first line after its title says that it moved verbatim from its hub, which links it, or links the hub it continues without claiming a move; its title follows its name; and its `index.md` entry nests under the hub's within 200 characters), with the ignored `schedule_1_wiki_split_is_verbatim` proving each split verbatim before it is committed".
- `user-preferences.md`, under `## 3. Historical Wiki Hygiene` after its stub: "- On <date>, over base `matter-rs-server@<base>`, every `.scratch/wiki/*.md` page was bounded at 20,000 bytes so that an agent's file viewer shows it whole: history over the budget moves verbatim, as upstream's `matter-rs@29bf006` and `matter-rs@3e41606` did, to pages by date, schedule, or month that hang from their hubs through dated stubs; a page that holds only new entries, such as a new month or part, links the hub it continues on its dated first line and claims no move; and each such page nests under its hub in the index within 200 characters, enforced by `schedule_1_wiki_pages_fit_the_byte_budget` and `schedule_1_wiki_split_pages_hang_from_their_hubs`, with each split proved by `schedule_1_wiki_split_is_verbatim`, as ticket 46 describes." (Link the index and the ticket in the wiki.)
- `schedule-1-wiki-lint.md`, after its last run: "  - On <date>, `matter-rs-server@<commit>` (ticket 46) added the wiki page budget and split page checks to this schedule, which admit continuation pages and keep nested index entries within 200 characters, and split the ten pages over 20,000 bytes into 42 dated, schedule, and month pages, every `schedule_1` test passing."
- `upstream-coordination.md`, under `## Open Items for Schedule 6` after its stub: "- On <date>, over base `matter-rs-server@<base>`, this repository split its wiki as upstream did at `matter-rs@29bf006` and `matter-rs@3e41606` and added what upstream lacks: a 20,000-byte page budget guardrail, a guardrail on how split and continuation pages hang from their hubs with nested index entries within 200 characters, and an on-demand verbatim split check (ticket 46); an upstream session could adopt them, since nothing upstream stops a page from growing past the 20 KB single-read limit again."
