# Guard the Wiki's History as Append-Only on Every Commit: Each Line Stays or Moves Verbatim, and New Lines Pass

Status: needs-triage
Type: task
Blocked by: none

Follow [Parallel Work in One Shared Working Tree](../../../docs/agents/parallel-work.md).

## What to build

Found on 2026-11-11 by the Chief of Staff at the Wave 6 wiki ingest. Line numbers below are at `matter-rs-server@1f6082f`, whose working tree was clean, read with upstream `matter-rs@0e4803e` on `## main`, clean; `repo_guardrails.rs` is [`crates/rs-matter-ws-client/tests/repo_guardrails.rs`](../../../crates/rs-matter-ws-client/tests/repo_guardrails.rs).

**The rule.** No older line of [the wiki](../../wiki/index.md) is ever rewritten: new dated lines are added, and old ones only move verbatim, as [ticket 46](46-wiki-page-byte-budget-and-verbatim-splits.md) moved them. The Chief-of-Staff skill sets it under "Write history, not the present" (`~/.agents/skills/chief-of-staff/SKILL.md`, lines 40-47: "add a new dated claim and mark the old one superseded. Don't rewrite the old one."); [Upstream Coordination](../../wiki/upstream-coordination.md) line 5 has later updates "mark the bullets they supersede instead of rewriting them"; and the continuation of section 3, Historical Wiki Hygiene, of [User Preferences](../../wiki/user-preferences.md) (line 18) records that the split moved history "rewriting no dated line" (`user-preferences-2026-11-11.md`, line 11).

**Nothing enforces it.** The wiki lint (`schedule_1_wiki_lint_and_link_check`, lines 1182-1340) checks each page as it stands, never against a base, and ticket 46's live checks bound page sizes and how pages hang from their hubs. The one check that compares the wiki with a base, `schedule_1_wiki_split_is_verbatim` (lines 2099-2157), is `#[ignore]` and was built for split commits only: ticket 46 kept it on demand "because a permanent run would also reject legitimate edits, such as the link fix that renaming a linked file forces" (line 56). Its checker, `wiki_split_violations` (lines 1882-2097), rejects every new page that claims no move (lines 1928-1931), every changed page other than `index.md` that no page was split from (lines 1936-1950), and every line that a split hub or a new split page adds (the exact rebuild, lines 2019-2039, and lines 2041-2060).

**Evidence.** The Wave 6 ingest `1f6082f` was purely additive: `git diff --shortstat 30e6dbe 1f6082f` prints `27 files changed, 309 insertions(+)`, 221 lines on 10 new pages that continue their hubs and 88 on 17 existing pages. Yet `WIKI_SPLIT_BASE=30e6dbe cargo test -p rs-matter-ws-client --test repo_guardrails schedule_1_wiki_split_is_verbatim -- --ignored` reported 26 violations (reproduced on 2026-11-11 at 04:14 CET): 10 for the continuation pages ("a new page that no hub was split into, such as a page of new entries; commit it apart from the split") and 16 for the existing pages other than `index.md` ("changed although no page was split from it; commit other wiki edits apart from the split"). So the check cannot run on an ingest, the kind of commit that writes most wiki lines, and a rewrite inside one would pass unseen.

**History.** A throwaway prototype of the rule below (Notes) finds no lost line in any commit that changed `.scratch/wiki/` from `818cf8b` on, the split `b6eafe8` (42 new pages) and the ingest `1f6082f` among them, and finds four earlier commits that rewrote lines:

- `2c668d0` (16 lines) and `a4367ab` (13): rewrote `index.md` summaries in place; in `schedules.md`, `2c668d0` swapped Schedules 2 and 3 and renamed the headings of Schedules 2 to 4, and both dated or extended `**Scope**:` lines in place; `a4367ab` also changed one line of `user-preferences.md`.
- `2de8e5d` (14): moved 9 lines of `index.md` verbatim to the new `ingest-log.md`, which no provenance line marked, and rewrote 5 summaries when it compacted the index.
- `c3fe3b8` (1): marked `dependency-policy.md` line 62 superseded by appending "On 2026-11-10, this claim was superseded by ..." to it, the skill's "mark the old one superseded" done in place.

### Candidate design; triage decides

1. **One check** replaces `wiki_split_violations` and `schedule_1_wiki_split_is_verbatim`: a pure checker over the wiki pages at a base and after it, for example `wiki_history_violations`, and a test, for example `schedule_1_wiki_history_is_append_only`, which the filter `schedule_1` runs.
   - **Passes** when every non-blank line of each page at the base survives, byte for byte and in order, on that page after inlining at each new stub the lines of the page split from it, as ticket 46 rebuilds a hub (lines 1952-2017). Every other line counts as added, wherever it sits, and every new page passes, whether it continues its hub or was split from it.
   - **Fails** on each deleted page and on each base line that the comparison loses: deleted, altered, moved within its page, or moved to a page that no new stub on its page links or whose provenance line names another hub. Each finding names the page, the base line number and an excerpt (`wiki_excerpt`, line 1873), the commits compared, the new form of an altered line where the diff pairs one, and the fix: "restore the line byte for byte and record the change on a new dated line instead; a line leaves its page only by a verbatim split (ticket 46)". The failure header cites this ticket.
   - **A diff, not a greedy scan.** Find lost lines with a minimal line diff, as `git diff` computes one, since identical lines mislead a greedy subsequence scan: `user-preferences.md` lines 10, 16, and 20 hold one stub three times, and with line 16 deleted, a greedy scan blames line 18 (`## 3. Historical Wiki Hygiene`) where a diff names line 16.
   - **Kept from ticket 46:** a date page copies the heading of each section it holds (lines 1988-1998), and a provenance line cites a commit at which its hub reads as at the base (lines 2061-2070). Triage decides whether a page that the change splits off may also hold new lines: the rule above admits them, though its provenance line claims that its sections moved verbatim.
   - **Moves into an existing page,** such as a hub's new 2026-11-11 lines moving to the continuation page `architecture-baseline-2026-11-11.md`, are not inlined, since ticket 46 inlines only pages that the change creates (lines 1916-1919). Unless triage extends that, such a move goes to the page's next part (ticket 46, deviation 7, line 52).
2. **How it runs for every commit.** Each copy that [`scripts/run-with-pinned-upstream.sh`](../../../scripts/run-with-pinned-upstream.sh) makes is a full clone (`git clone --no-local`, line 149) detached at the commit (line 152), with the working tree's changed paths laid over it unless `--commit` is given (lines 153-173), so `HEAD~1` resolves there. Three checks already need that history in every gate: the `.git-blame-ignore-revs` check (lines 559-611), the wiki lint's commit citations (lines 1316-1331), and `dependency_compat_fixtures_pinned_and_never_changed_with_lockfile`, which walks `git log --full-history` (`lockfile_and_fixture_commits`, `dependency_guardrails.rs:3612-3630`); [Schedule 1](../../wiki/schedule-1-wiki-lint.md) line 25 records `repo_guardrails` passing in a `--commit 30e6dbe` run. A copy without a `.git` of its own, made with `git archive` as in [ticket 55](55-pinned-upstream-script-red-step-overlay.md) (lines 13-14), fails those checks already, unless it sits inside this tree, where git reads this repository's history instead. Options:
   - **a. Live, the last commit and the pending change** (recommended): compare `HEAD~1` with `HEAD`, and `HEAD` with the working tree. In working-tree mode the second step checks the change about to be committed; with `--commit <sha>`, as the Chief of Staff verifies each commit, the first step checks that commit. It never fails for good, but a commit that skips its gate is checked only while it is `HEAD`. In the shared tree during a wave, the second step also sees other agents' unfinished wiki edits, which rule 3 of the parallel-work rules covers.
   - **b. Live, every commit since a fixed start:** walk the first-parent commits after a start that follows `c3fe3b8`, each against its parent, as the fixture guardrail walks its history. It catches a commit that skipped its gate, but a rewrite that lands fails every later gate until history is rewritten, as [Fleet Lessons](../../wiki/fleet-lessons-2026-11-10-2.md) line 27 warns of the fixture guardrail.
   - **c. On demand,** `#[ignore]` with a base variable, required in the Chief of Staff's commit verification, for example `WIKI_HISTORY_BASE=HEAD~1 scripts/run-with-pinned-upstream.sh ... --commit <sha> ... 'test -p rs-matter-ws-client --test repo_guardrails schedule_1_wiki_history -- --ignored'` (the script passes its environment to cargo, line 191). It runs only when remembered, which is the gap this ticket closes.
   - In each option, an on-demand range, for example `WIKI_HISTORY_RANGE=<from>..<to>`, checks each first-parent commit in it against its parent, for audits and for this ticket's verification. The test fails loudly when it cannot read its base: without a parent (a root commit or a shallow clone), or when `git rev-parse --show-toplevel` is not the repository root, as in such a copy inside this tree.
3. **Repairs that other guardrails force.** The wiki lint fails on a broken link (lines 1270-1288), so renaming a linked file forces a line change, ticket 46's reason for staying on demand. Either admit and report a line whose only change is its link targets, when each old target no longer resolves and each new one does, or rename no file that the wiki links. At `1f6082f`, the wiki's links that leave it target tracker documents, ADRs, guides, READMEs under `fixtures/compat/`, `scripts/run-with-pinned-upstream.sh`, and `crates/rs-matter-ws-client/tests/dependency_guardrails.rs` (`pinned-upstream-verification.md` line 28), and no open ticket renames one ([ticket 51](51-split-repo-guardrails-into-suites-per-concern.md) keeps `dependency_guardrails.rs`, its item 5).
4. **Supersession** goes on a new dated line that names the claim it supersedes, as the "Superseded on" sub-bullets of the Active Frontier in [the map](../map.md) do, so `c3fe3b8`'s form fails. Triage may instead admit an old line kept whole as the prefix of its new form, followed by a dated sentence.
5. **Ticket 51.** The check belongs to concern 7 of its table (line 23) and reuses that concern's helpers (`wiki_pages`, `WikiPageName`, `wiki_split_hub`, `wiki_link_paths`, `cited_commits`, `wiki_excerpt`). After ticket 51, it lands in the wiki suite (`wiki_guardrails.rs` in its example, line 63) with one `git` helper in `tests/support` for the git calls of both suites, which drops the inherited repository variables as `run_upstream_git` does (`dependency_guardrails.rs:4265-4274`, with `GIT_REPOSITORY_ENV` at line 3858). If this ticket lands first, ticket 51 moves its block with concern 7, and with option a or b its "Same tests" criterion (line 91) counts no ignored test.

### Proposed doc text

For the docs pass. The check's own commit changes both cited names, or `schedule_1_docs_cite_only_existing_rust_items` fails; use the test name that triage picks.

- [`AGENTS.md`](../../../AGENTS.md) line 20, item 1: replace "running `schedule_1_wiki_split_is_verbatim` before a split is committed (ticket 46)" with "and that no commit deletes or alters a wiki line, each staying on its page or moving verbatim to a page split from it, in `schedule_1_wiki_history_is_append_only` (tickets 46 and 57)".
- [`CODING_STANDARDS.md`](../../../CODING_STANDARDS.md) line 124: replace "with the ignored `schedule_1_wiki_split_is_verbatim` proving each split verbatim before it is committed" with "with `schedule_1_wiki_history_is_append_only` proving that no commit deletes or alters a wiki line, each line staying on its page or moving verbatim to a page split from it while new lines and pages pass".
- The Chief of Staff records the rule as a dated line under `## 3. Historical Wiki Hygiene` of `user-preferences.md` and the check on the Schedule 1 page at the next ingest.

## File ownership

Candidates at `matter-rs-server@1f6082f`; triage sets the exhaustive list:

- `repo_guardrails.rs`: only ticket 46's verbatim check, `wiki_split_violations` and `schedule_1_wiki_split_is_verbatim` (lines 1882-2157), its fixtures (lines 2318-2477, which the split page bites share and must keep passing), and its two bites (lines 2479-2678); or, after ticket 51, the wiki suite and a `git` helper in `tests/support`.
- Only the phrases that cite `schedule_1_wiki_split_is_verbatim` in `AGENTS.md` line 20 and `CODING_STANDARDS.md` line 124.
- This ticket.
- Read-only: every other file, `.scratch/wiki/` included; no manifest, and nothing under `fixtures/` or any `src/`.

## Acceptance criteria

- [ ] **One check.** One pure checker and one test replace `wiki_split_violations` and `schedule_1_wiki_split_is_verbatim`, the test runs as triage decides (option a, b, or c), and `cargo test -p rs-matter-ws-client --test repo_guardrails schedule_1` runs it.
- [ ] **Admits.** It passes `1f6082f` over `30e6dbe` (no finding where ticket 46's check gave 26), `b6eafe8` over its parent (ticket 46's split), every commit that changed `.scratch/wiki/` from `818cf8b` to `1f6082f`, and the tree.
- [ ] **Rejects.** It fails on `2c668d0`, `a4367ab`, and `2de8e5d` over their parents, and on `c3fe3b8` unless triage admits its form (item 4), naming each lost line with every part that item 1 sets.
- [ ] **Bites.** Pure, permanent `bite_schedule_1_wiki_history_*` tests: a line appended to a section, a line inserted mid-section, a new section, a continuation page, a new `index.md` entry, and a verbatim split pass; a changed character, a deleted line, a line moved within its page, a deleted page, a removed or edited stub, a changed `index.md` line, a line moved to a page that claims no move from its page, and the middle one of three identical stubs deleted each fail, naming the right line with every part of the message; a link repair and a line extended in place behave as items 3 and 4 decide. Each case of ticket 46's two split bites stays, with the verdicts that the rule changes (a duplicated or invented line on a split page, `extra.md`, and `gone-2026-11-10.md`) set as triage decides.
- [ ] **Git.** The test fails loudly, naming the problem, without a parent commit or when `git rev-parse --show-toplevel` is not the repository root, and the chosen option runs in both modes of the script, the working tree and `--commit`.
- [ ] **Docs citations.** `schedule_1_docs_cite_only_existing_rust_items` passes, with the cited names in `AGENTS.md` and `CODING_STANDARDS.md` changed in the same commit.
- [ ] **Clean.** Every `schedule_1` test passes, Clippy `-D warnings` and `rustfmt --edition 2024 --check` are clean on the changed Rust file, and no em or en dash appears.

## Verification

```sh
git -C /home/gp/Projects/matter-rs --no-optional-locks status --short --branch
CARGO_TARGET_DIR=target/agent-57 cargo test -p rs-matter-ws-client --test repo_guardrails schedule_1
WIKI_HISTORY_RANGE=818cf8b~1..1f6082f CARGO_TARGET_DIR=target/agent-57 \
    cargo test -p rs-matter-ws-client --test repo_guardrails schedule_1_wiki_history -- --nocapture
WIKI_HISTORY_RANGE=92386f2..c3fe3b8 CARGO_TARGET_DIR=target/agent-57 \
    cargo test -p rs-matter-ws-client --test repo_guardrails schedule_1_wiki_history -- --nocapture
scripts/run-with-pinned-upstream.sh --upstream 438b937 --name a57 \
    'test -p rs-matter-ws-client --test repo_guardrails' \
    'clippy -p rs-matter-ws-client --all-targets -- -D warnings'
rustfmt --edition 2024 --check crates/rs-matter-ws-client/tests/repo_guardrails.rs
```

The first range must pass and the second must fail, naming the lines of the four commits; with option c, add `--ignored`. The docs-citation check reads upstream sources, so the pinned run is the one that counts (parallel-work rules 10 and 11), and the Chief of Staff's `--commit` gate of the check's own commit shows the `--commit` mode. Use the upstream commit that the brief names if it is not `438b937`, and delete `target/agent-57` afterwards.

## Notes

- **Severity.** Medium: the wiki is the cross-session memory that each Chief-of-Staff session reads first, and a silent rewrite loses history that no later session can recover from the wiki itself. Low risk: a test-only guardrail and two cited names.
- **Prototype** (rough, not the guardrail). Python over `git show` of each commit that changed `.scratch/wiki/` and of its parent: each base page's non-blank lines against its page after inlining, at each new line that links a page newly split from it, that page's lines under the matching heading copy (or after its provenance line), with `difflib` standing in for a minimal diff. It found no lost line in 8 of the 12 such commits, among them all five from `818cf8b` on (`818cf8b`, `794b968`, `ac9937e`, `b6eafe8`, and `1f6082f`), and the counts above in the other four. It stays in the ticket writer's session folder; nothing was written to the tree.
- **Cost.** The ignored check read the 54 pages at `30e6dbe` with one `git show` each and finished in 0.11 s; option a reads two commits, option b about two per wave.
- **Order.** After ticket 51, so that this ticket owns the wiki suite whole, as tickets 52 and 56 say of theirs. If [ticket 56](56-agent-facing-documents-within-the-read-limit.md) compacts item 1 of `AGENTS.md` or moves Section 5 of `CODING_STANDARDS.md` first, the doc text applies wherever those phrases go.
- **Not proposed:** the same rule for the `## Comments` of tickets and the frontier sub-bullets of the map, which are dated history too but share their files with status lines and specs that change by design.

## Comments
