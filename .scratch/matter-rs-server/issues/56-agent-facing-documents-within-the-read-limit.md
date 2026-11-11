# Keep `AGENTS.md`, `CODING_STANDARDS.md`, and the Other Agent-Facing Documents Within the 20,000-Byte Read Limit

Status: needs-triage
Type: task
Blocked by: none

Follow [Parallel Work in One Shared Working Tree](../../../docs/agents/parallel-work.md).

## What to build

Found on 2026-11-11 by the Chief of Staff after Wave 6. Agent file viewers show at most 20 KB of a file in one read ([ticket 46](46-wiki-page-byte-budget-and-verbatim-splits.md), line 11), and [`AGENTS.md`](../../../AGENTS.md) loads into every agent session (`CLAUDE.md` is the one-line import `@AGENTS.md`). Ticket 46 bounded the wiki; nothing bounds the guides and records that `AGENTS.md` sends every agent to. Sizes are `wc -c` in the working tree at `matter-rs-server@5c7d5a2`, read with upstream `matter-rs@0e4803e` on `## main`, clean; line numbers are in the same tree.

| Document | Bytes | At `ac9937e` | Read when (`AGENTS.md` line) |
|---|---|---|---|
| [`CODING_STANDARDS.md`](../../../CODING_STANDARDS.md) | 43,608 | 37,041 | before writing or reviewing code (6, and Workflow step 2, line 30) |
| `AGENTS.md` | 14,049 | 13,211 | every session |
| ADR-0002 | 51,792 | 39,706 | before touching its boundary (15) |
| ADR-0003 | 51,608 | 34,371 | (16) |
| ADR-0005 | 27,696 | 24,507 | (18) |
| ADR-0001 | 24,145 | 24,134 | (14) |
| [`spec.md`](../spec.md) | 66,208 | 65,428 | before writing code (10, and line 30) |
| [`map.md`](../map.md) | 33,231 | 33,231 | at the start of work (11, and Workflow step 1, line 29) |

Within 20,000 bytes: ADR-0004 (11,132), `docs/deployment.md` (14,497), `docs/agents/parallel-work.md` (6,998), `GLOSSARY.md` (5,466), and the other three pages of `docs/agents/` (under 2,000 each).

- **`CODING_STANDARDS.md` takes at least three reads.** It grew from 16,940 bytes at `9af34c6` to 37,041 at `ac9937e` and by 6,567 more in Wave 6, mostly in Section 5 (5,863 to 10,242 bytes) and Section 3 (6,730 to 8,551). Its line 124, the guardrail bullet of Section 5, is a single line of 2,547 bytes. Line 3 asks "All contributors, automated agents, and `/code-review` passes" to verify compliance with it, yet a reader that stops at the first 20,000 bytes stops near the end of Section 4 and misses Sections 5 to 7. Bytes per section: title and introduction 364 (lines 1-4), Section 1 6,179 (lines 5-40), 2 2,034 (41-61), 3 8,551 (62-96), 4 3,099 (97-115), 5 10,242 (116-140), 6 6,346 (141-172), and 7 6,793 (173-199).
- **`AGENTS.md` is in every session.** It grew from 9,009 bytes at `9af34c6` to 14,049. Its Context Pointers take 12,424 bytes, and most of them restate other documents: line 6 (1,667 bytes) lists 19 constrained types and 6 snapshot methods that `CODING_STANDARDS.md` Sections 3 and 4 hold, lines 14-18 (4,296 bytes) describe each ADR's boundary in detail, and lines 20-25 (4,613 bytes) hold each schedule's procedure, which its wiki page holds.
- **Upstream compacted its `AGENTS.md`.** `matter-rs@5bd53f8` (2026-11-10, "docs(agents): compact AGENTS.md context pointers to section references"; read it with `git -C /home/gp/Projects/matter-rs show 5bd53f8`) took it from 20,387 to 5,934 bytes, docs only and without a guardrail: "Each context pointer now says what the file is, when to read it, and which sections matter. Each ADR gets one line naming its guarded boundary in GLOSSARY.md terms, and each schedule one line with its scope", "Every removed rule sentence was confirmed to live in CODING_STANDARDS.md, an ADR, GLOSSARY.md, or .scratch/wiki/schedules.md", and the title, the typography rule, Workflow steps 2 and 3, and the Agent skills section stayed byte-identical. By `matter-rs@0e4803e` it had grown back to 7,203 bytes; upstream's `CODING_STANDARDS.md` holds 47,593 bytes there, unsplit.

Candidate design; triage decides:

1. **Compact `AGENTS.md`** as `matter-rs@5bd53f8` did. Each pointer says what the file is, when to read it, and which sections matter, as a relative link, so the link check covers it. Each ADR gets one line naming its guarded boundary in `GLOSSARY.md` terms, and each schedule one line with its scope, in the form `<k>. **Schedule <k> (<name>)**:` that `schedule_1_agents_md_schedule_list_matches_wiki_schedule_headings` reads (`schedule_list_items`, `repo_guardrails.rs:3226`). The title, the typography rule (line 8), Workflow steps 2 and 3, and the Agent skills section stay byte-identical. Every removed sentence must live in `CODING_STANDARDS.md`, an ADR, `GLOSSARY.md`, `docs/agents/parallel-work.md`, or a schedule page, and the closing comment maps each one to its home.
2. **Split `CODING_STANDARDS.md` verbatim,** as ticket 46 split the wiki. It keeps its title, its introduction, Sections 1 and 2, and every `## N.` heading with its number, and under each moved heading a link to the section's page and a one-sentence summary; Sections 3 to 7 move whole to pages such as `docs/coding-standards/3-constrained-apis.md`, each under 11,000 bytes. The section numbers stay because 47 lines in 12 files under `crates/` mention `CODING_STANDARDS.md`, such as the doc comment at `crates/rs-matter-ws-controller/src/session.rs:882` and the guardrail messages at `crates/rs-matter-ws-client/tests/repo_guardrails.rs:658` and `crates/rs-matter-ws-client/tests/dependency_guardrails.rs:204`. Alternative or addition: compact the sections that restate an ADR, such as Section 7, which ADR-0005 records (line 175 says so).
3. **A budget guardrail** like ticket 46's: a pure checker over `(path, text)` pairs returns one violation per document over its budget, naming the path, its size (`str::len`), the excess, the budget, and the fix for that kind of document, and a live test, `schedule_1_agent_documents_fit_the_byte_budget`, runs it beside `schedule_1_wiki_pages_fit_the_byte_budget`. One 20,000-byte constant serves both checks (`WIKI_PAGE_BUDGET_BYTES`, `repo_guardrails.rs:1350`), and `AGENTS.md` gets a tighter budget of its own, for example 8,000 bytes, since every session loads it.
4. **Scope of the guardrail.** At least `AGENTS.md`, `CODING_STANDARDS.md` and its pages, `GLOSSARY.md`, `docs/deployment.md`, and `docs/agents/*.md`. For ADRs 0001, 0002, 0003, and 0005, `spec.md`, and `map.md`, triage picks one:
   - split them here: each ADR's dated amendments move verbatim to amendment pages (ADR-0002's Architectural Guardrails take 18,303 bytes and its five amendments 5,000 to 7,330 each; ADR-0003's nine amendments take 852 to 9,633 each);
   - an exceptions table whose entries name a follow-up ticket and fail once their document fits, as an unused `NON_ITEM_NAMES` entry fails;
   - a ratchet that also fails when a listed document grows, which blocks the next ADR amendment until that ADR is split.
5. **Couplings.**
   - `schedule_1_docs_cite_only_existing_rust_items` reads the `.md` files directly in `docs/adr/` (`repo_guardrails.rs:6702-6711`) and the two guides of `DOCS_CITING_RUST_ITEMS` (line 4940). New pages of `CODING_STANDARDS.md` join that list in the same change, or the text they hold leaves the check; ADR pages in a subdirectory would leave it too.
   - A `NON_ITEM_NAMES` entry whose last citation the compaction removes fails until the entry goes as well (`CODING_STANDARDS.md` line 134); a rough scan found no entry cited only in `AGENTS.md`.
   - `FORBIDDEN_GLOSSARY_SYNONYMS` mirrors the list of Section 1 (its doc comment, `repo_guardrails.rs:771-773`), one more reason for Section 1 to stay.

## File ownership

Candidates at `matter-rs-server@5c7d5a2`; triage sets the exhaustive list:

- `AGENTS.md` and `CODING_STANDARDS.md`, whole, and the new pages of `CODING_STANDARDS.md` (under `docs/coding-standards/`, or where triage puts them).
- The budget guardrail and `DOCS_CITING_RUST_ITEMS` (`repo_guardrails.rs:4940`): new blocks of `crates/rs-matter-ws-client/tests/repo_guardrails.rs`, or, after [ticket 51](51-split-repo-guardrails-into-suites-per-concern.md), the suites of the wiki checks and of the docs-citation check.
- If triage puts them in scope: the ADRs, `spec.md`, and `map.md`, and their new pages.
- This ticket.
- Read-only: every other file, among them the doc comments that cite `CODING_STANDARDS.md` sections; no manifest, and nothing under `fixtures/` or any `src/`.

## Acceptance criteria

- [ ] **Budget.** `schedule_1_agent_documents_fit_the_byte_budget` fails for each document in scope over its budget, naming the path, size, excess, budget, and fix, and passes on the tree.
- [ ] **`AGENTS.md`.** It fits its own budget, keeps the title, the typography rule, Workflow steps 2 and 3, and the Agent skills section byte-identical, links every pointer, and passes the schedule list check; the closing comment maps every removed sentence to the document that holds it.
- [ ] **`CODING_STANDARDS.md`.** It and each of its pages fit 20,000 bytes; a scripted comparison shows the moved lines byte-identical and in order; every `## N.` heading keeps its number; and the docs-citation check reads every page.
- [ ] **Bites.** Pure, permanent `bite_` tests: a document of exactly 20,000 bytes passes; one of 20,001 bytes fails; one of 10,001 two-byte characters (20,002 bytes) fails; `AGENTS.md` over its own budget fails with its own fix; a missing named document fails loudly; and, if triage picks the exceptions table, an entry whose document fits fails.
- [ ] **Clean.** Every `schedule_1` test passes, Clippy `-D warnings` and `rustfmt --edition 2024 --check` are clean on the changed Rust files, and no em or en dash appears.

## Verification

```sh
wc -c AGENTS.md CODING_STANDARDS.md docs/coding-standards/*.md GLOSSARY.md docs/agents/*.md docs/deployment.md
scripts/run-with-pinned-upstream.sh --upstream 438b937 --name a56 \
    'test -p rs-matter-ws-client --test repo_guardrails' \
    'clippy -p rs-matter-ws-client --all-targets -- -D warnings'
CARGO_TARGET_DIR=target/agent-56 cargo test -p rs-matter-ws-client --test repo_guardrails schedule_1
rustfmt --edition 2024 --check crates/rs-matter-ws-client/tests/repo_guardrails.rs
```

After ticket 51, name the suites instead of `repo_guardrails`. The docs-citation check reads upstream sources, so the pinned run is the one that counts (parallel-work rules 10 and 11). Use the upstream commit that the brief names if it is not `438b937`, and delete `target/agent-56` afterwards.

## Notes

- **Severity.** Medium for every session, which loads `AGENTS.md`, and for every agent and review that reads `CODING_STANDARDS.md`; low risk, since the change is documents and a test-only guardrail.
- **Order.** After ticket 51, so that the guardrail lands in a suite. Tickets 51 and [52](52-docs-citation-check-composite-spans-derived-methods-and-wider-scope.md) propose doc text for `CODING_STANDARDS.md` Section 5 (lines 124, 129, 131, 132, and 134); if Section 5 moves to a page first, that text applies there.
- **Upstream coordination.** Upstream has no budget guardrail for its guides. The Chief of Staff can record this one as an open item for Schedule 6, as ticket 46 proposed for the wiki budget.
- **Docs.** This ticket owns `AGENTS.md` and `CODING_STANDARDS.md`, so it adds the new check to item 1 of the Chief-of-Staff Schedules of `AGENTS.md` (line 20) and to the guardrail bullet of Section 5 (line 124) itself; the Chief of Staff records it on the Schedule 1 page of the wiki.
- **Not proposed:** tickets and research notes, which are dated history. A ticket over 20,000 bytes can keep the part above `## Comments` within it, as ticket 46 does (line 143).

## Comments
