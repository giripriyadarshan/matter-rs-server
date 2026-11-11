# Let `scripts/run-with-pinned-upstream.sh` Show a New Test Failing on the Code Before the Change

Status: needs-triage
Type: task
Blocked by: none

Follow [Parallel Work in One Shared Working Tree](../../../docs/agents/parallel-work.md).

## What to build

Found on 2026-11-11 by the Chief of Staff in Wave 6. To save machine time, the Wave 6 briefs kept agents off [`scripts/run-with-pinned-upstream.sh`](../../../scripts/run-with-pinned-upstream.sh) and left the pinned gate to the Chief of Staff ([ticket 28](28-migration-re-mints-rcac-icac-with-different-key-identifiers.md), line 394: "my brief forbids the script"; [ticket 44](44-shared-test-harness-for-rs-matter-ws-controller-suites.md), line 167; [ticket 45](45-docs-cite-only-existing-rust-items.md), line 234). Agents then showed the red step, a new test failing on the code before the change, in three ways that rules 10 and 11 of the parallel-work rules discourage. Line numbers below are in the working tree at `matter-rs-server@5c7d5a2`, read with upstream `matter-rs@0e4803e` on `## main`, clean.

- **A copy by hand.** A28 built "the pre-fix copy" from `git archive ac9937e`, the fixture set, the harness, and its end-to-end file "reduced to this test", beside a private clone of upstream at `438b937`, touched every file, built into a fresh target dir, and saw the subject test fail (ticket 28's remediation comment, lines 384-393). It says why the script could not do this: "the script copies either this working tree, which has the fix, or a commit, which lacks the test" (line 394).
- **A sibling copy against the live upstream.** A43 ran its new tests "on a copy of `ac9937e` made with `git archive` at `/home/gp/Projects/matter-rs-server-a43tf`", whose suite "held only what compiles against the old API"; four of its eight tests did not compile there and were "not run there" ([ticket 43](43-node-updated-debounce-has-no-production-caller.md), "Failures before the change", lines 227-263). The Chief of Staff accepted that deviation provided each test's outcome was stated (line 361).
- **The live tree.** A42 ran its red step in the shared tree, "`ac9937e` plus the wave's uncommitted edits", against the live upstream, so the result is unverified under rule 10 ([ticket 42](42-persist-interview-version-after-reinterview.md), lines 170-172).

Earlier waves did the same: tickets [30](30-migrated-nodes-reported-available-at-startup.md) (line 141), [31](31-legacy-migration-fidelity-gaps.md) (line 282), [34](34-migrated-nodes-served-synthesized-attributes.md) (line 201), [36](36-shared-golden-storage-test-harness.md) (line 222), and 44 (line 131) each built a copy by hand, and ticket 31's pre-fix and post-fix copies once shared a target dir, so the post-fix run executed the pre-fix binary (line 333), which rule 12 now forbids. "Test first" criteria ask for the red step in tickets 28 (line 127), 40 (line 71), 41 (line 55), 42 (line 62), and 43 (line 63).

**Why the script cannot show it.**

- Without `--commit`, the copy is the working tree: HEAD plus every changed and untracked path (lines 153-170), fix included.
- With `--commit <commit>`, the copy is that commit alone (line 172), which must be on a branch or a tag (lines 149-151), so it lacks the new tests.
- No option lays chosen files over a commit.

**Machine time.** A run clones this repository into a fresh copy, gives every file a fresh modification time (line 177), and builds into `target-<name>` beside the pin, which it deletes afterwards unless `--keep-target` is given (lines 141-144). With `--keep-target`, a second run under the same `--name` and pin reuses that target dir: the fresh modification times make Cargo rebuild the copy's own crates (the sandbox of [ticket 38](38-upstream-checkout-clean-main-guardrail.md) saw `rs-matter-ws-client` rebuilt from the new copy, line 99), while the registry dependencies and the pinned upstream keep their builds. So a red run followed by a green run costs one full build and one rebuild of the workspace's own crates, and commands narrowed to one package and test target keep both small.

Candidate design; triage decides:

1. **`--overlay <path>`**, repeatable, only with `--commit`. After checking out the commit (line 152) and before the modification times are refreshed (line 177), the script copies the working tree's file at `<path>` (repository-relative) into the copy, creating directories. It refuses with exit 2 a path outside the repository or under `.git/` or `target/`, a path that the working tree lacks, and `--overlay` without `--commit`.
2. **`--overlay <path>=<file>`**: the copy's `<path>` gets the content of `<file>`, for example a cut-down copy of a suite, kept outside the shared tree, whose other tests cannot compile against the base (A28's reduced end-to-end file, A43's suite).
3. **The record names what ran.** The source line (line 184) reads `commit <sha> with <n> overlaid paths`, followed by one line per path with its git blob hash (`git hash-object`) and its source, and the summary (line 204) repeats the source, so a ticket can show exactly which test code failed.
4. **Optional `--red`.** Cargo exits 101 both for a compile error and for a failing test. With `--red`, each test command first runs with `--no-run`, the script reports per command "does not compile at <commit>", "fails at <commit>", or "passes at <commit>", and it exits 0 only when every command compiled and failed.
5. **Unchanged:** the pin, its lock and checks, `MATTER_RS_UPSTREAM_COMMIT` (line 181), and the meaning of exit codes 0, 1, and 2.
6. **Landing.** Bash reads a script while it runs, so the change lands when no run is in progress, or by renaming a new file over the old one (ticket 38, line 150).

### Proposed doc text

For the docs pass. The guardrail messages of `dependency_guardrails.rs` cite rules 7, 10, and 11 by number, so the numbers stay.

- `docs/agents/parallel-work.md` rule 11 (line 15): replace "From 2026-11-10 on, every pinned run goes through this script; copies made by hand beside `target/pin/matter-rs` are tolerated only for A30 and A39 until they finish Wave 5, and the script never touches that directory." with "From 2026-11-10 on, every pinned run goes through this script, and no agent builds a copy of the workspace by hand." At filing, `target/pin/` holds only the per-commit pins (`438b9371650e`, `6408f20b2a39`, `d7d3ae303dba`, and `e65bd8df50e6`), so the hand-made `target/pin/matter-rs` that the old sentence protects is gone. Append to the rule: "To show that a new test fails on the code before your change (the red step), run the script on the base commit with your new or changed test files laid over it, `--commit <base> --overlay <path>` once per file, or `--overlay <path>=<file>` for a cut-down copy, kept outside the shared tree, of a suite that cannot compile against the base. The script prints the blob hash of each overlaid file; paste the failures together with it. Run the red step before you write the fix where you can, and say in your ticket when you could not."
- Rule 12 (line 16), appended: "Overlaid files get fresh modification times like every other file of the copy, so a red run and the green run after it can share a kept target dir (`--keep-target` with the same `--name` and pin), which rebuilds only the workspace's own crates."

## File ownership

Candidates at `matter-rs-server@5c7d5a2`; triage sets the exhaustive list:

- `scripts/run-with-pinned-upstream.sh`: the usage comment (lines 1-33), the option parsing (lines 49-71), and the copy and report sections (lines 149-204).
- This ticket.
- Read-only: every other file. The docs pass applies the proposed text; no manifest, no Rust source, and nothing under `fixtures/` changes.

## Acceptance criteria

- [ ] **Overlay.** With `--commit <base> --overlay <path>`, the copy holds the base commit plus the working tree's file at each path, and with `<path>=<file>`, that file's content; every overlaid file gets a fresh modification time.
- [ ] **Refusals.** Exit 2, with a message that names the problem, for `--overlay` without `--commit`, a path outside the repository or under `.git/` or `target/`, a working-tree path that does not exist, and an unreadable `<file>`.
- [ ] **Record.** The output names the base commit, the number of overlaid paths, and each path with its blob hash and source, and the summary line repeats them.
- [ ] **Red, then green.** In a sandbox like ticket 38's (its own clones of upstream and of this repository under `target/agent-55/`, so that no shared pin is touched): a new test laid over a commit that lacks the fix fails with its own assertion; the same test passes in working-tree mode with the fix; and with `--keep-target` and the same `--name`, the second run compiles only the workspace's crates (its `Compiling` lines show it).
- [ ] **Unchanged.** A run without `--overlay` behaves and prints as before, and the exit codes keep their meaning.
- [ ] **Clean.** `bash -n` passes (and `shellcheck`, if installed), the usage comment documents every new option, and no em or en dash appears.

## Verification

```sh
bash -n scripts/run-with-pinned-upstream.sh
scripts/run-with-pinned-upstream.sh --help
git status --short -- scripts
```

Then the sandbox runs of the acceptance criteria, each recorded with the upstream commit and the matter-rs-server source that the script prints (rules 10 and 11). Delete the sandbox afterwards.

## Notes

- **Severity.** Low: a verification script. It turns the red step that "Test first" criteria ask for from a copy made by hand, which rules 10 and 11 discourage, into a pinned and recorded run.
- **Rule 5.** Its live bite run in an isolated `git worktree` at `/home/gp/Projects/matter-rs-server-<name>` (line 9) builds against the live upstream checkout. Triage may route it through `--overlay` too.
- **Wiki.** [Pinned Upstream Verification](../../wiki/pinned-upstream-verification.md) records the script's history and its open questions (lines 44-45); the Chief of Staff records the new option there.
- **Briefs.** Once the option exists, a brief can allow agents one red run each with `--keep-target`, instead of keeping them off the script.

## Comments
