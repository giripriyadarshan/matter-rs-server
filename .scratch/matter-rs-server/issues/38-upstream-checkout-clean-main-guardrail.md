# Fail the Guardrails While the Upstream Checkout We Build Is Not Clean `main`, and Verify Against a Pinned Upstream

Status: closed
Type: task
Blocked by: none

Follow [Parallel Work in One Shared Working Tree](../../../docs/agents/parallel-work.md).

## What to build

Found on 2026-11-10 by the Chief of Staff at `794b968`, while upstream moved from `matter-rs@d7d3ae3` to `matter-rs@da137b7` during Wave 5. Line numbers below are at `794b968` plus this change.

The root `Cargo.toml` declares `rs-matter-controller = { path = "../matter-rs/crates/rs-matter-controller" }` (line 18), so every build and test of this workspace compiles whatever the working tree of `/home/gp/Projects/matter-rs` holds at that moment. On 2026-11-10 (`git -C /home/gp/Projects/matter-rs reflog --date=iso`), another session working upstream:

- left uncommitted edits in six upstream files from about 17:44 to 18:03;
- checked out `cos/2026-11-10-wave2-wip` at 17:50 and committed the work-in-progress `matter-rs@cea22f2` on it before returning to `main`;
- checked out `cos/2026-11-10-wave2-integration` at 18:11 and made the octopus merge `matter-rs@04793cc` (about 1,500 changed lines under `crates/rs-matter-controller/src`), then returned to clean `main` at `matter-rs@d7d3ae3`;
- then, observed by this ticket: fast-forwarded `main` to `matter-rs@1d2b70d` at 18:17, held 8 staged and 3 unstaged changes at 18:24 (9 of them under `crates/rs-matter-controller/`), committed them as `matter-rs@da137b7` at 18:46, and from about 18:55 edited 12 files under `.scratch/`.

Every downstream build and test in that window silently compiled other upstream code, and nothing flagged it. By 19:02, `cea22f2` and `04793cc` were on no upstream branch any more; only the upstream reflog names them.

Build:

- **Guardrail.** Append to [dependency_guardrails.rs](../../../crates/rs-matter-ws-client/tests/dependency_guardrails.rs) a guardrail that fails, with a message naming the branch, HEAD, and dirty paths, unless the upstream checkout that `cargo metadata` resolves for `rs-matter-controller` is a clean working tree, at least under the inputs our build reads (`crates/rs-matter-controller/` and the upstream manifests), whose HEAD is reachable from upstream `main`. Write it as a pure checker over its inputs (`git status` porcelain text, ancestry result, branch name) with permanent synthetic-violation bite tests (parallel-work rule 5). Fail closed with a clear message when the upstream directory is not a git checkout. Never modify the upstream repository.
- **Rule.** Add a rule to [parallel-work.md](../../../docs/agents/parallel-work.md): record the upstream branch and HEAD next to every test result, and treat a result taken while upstream is not clean `main` at the commit the brief names as unverified (wait and re-run). Proposed `AGENTS.md` and Schedule 6 wording goes under Proposed doc text in Comments.
- **Follow-up of 2026-11-10 (Chief of Staff): pinned upstream.** Verification uses a pinned layout: `target/pin/matter-rs` is a clone of upstream detached at the commit under test (on 2026-11-10, `matter-rs@d7d3ae3`, with the clone's own `main` at `matter-rs@1d2b70d`), and copies of this workspace sit beside it as `target/pin/matter-rs-server-<name>`, so their `../matter-rs` resolves to the pin. The guardrail passes in that layout and fails on the live upstream while it is mid-wave; show both, the pinned run copying our tree beside the pin. Add one small script that (re)creates the pin for a given upstream commit by cloning upstream (never a worktree, which would write into upstream's `.git`), makes a fresh copy of the working tree or of a given matter-rs-server commit beside it, runs the given cargo commands, and deletes the copy afterwards. Document it next to the new rule and propose the `AGENTS.md` Workflow step 3 wording here.
- **Second follow-up of 2026-11-10 (Chief of Staff, from a finding by A29): one target dir per copy.** A shared `CARGO_TARGET_DIR` across copies of the workspace is unsafe: Cargo reuses a test binary built from another copy, and that binary still reads the other copy's tree through its baked `CARGO_MANIFEST_DIR`. The script gives each copy its own target dir keyed by the copy name and removes both afterwards unless the caller asks to keep the target dir for the next run with the same name. It refuses to proceed while the pin's working tree is dirty or its HEAD is not the requested upstream commit. `parallel-work.md` documents the reason.
- **Third follow-up of 2026-11-10 (Chief of Staff): only the script, coexisting pins, per-commit runs.** Every pinned run goes through the script from now on; hand-made copies are tolerated only until A30 and A39 finish this wave, and `parallel-work.md` says so. Pins of different upstream commits must coexist (a pin-directory option, or pins keyed by commit), so that the Chief of Staff can run a Schedule 6 compatibility gate against upstream `main` (`matter-rs@da137b7` or later) while `target/pin/matter-rs` stays at `matter-rs@d7d3ae3` for agents still running; repinning must never move a pin that another run holds. Confirm that the script works for a given matter-rs-server commit, which per-commit verification of the wave will use. Prove coexisting pins in a sandbox, and never touch `target/pin/matter-rs`.
- **Fourth follow-up of 2026-11-10 (Chief of Staff, from findings by A30 and A31): fresh modification times.** `rsync -a` keeps the source's old modification times, so a re-synced copy with a kept target dir can reuse a stale build although its content changed. The script's copies get fresh modification times (or rebuilds are forced otherwise) whenever a target dir is reused, and `parallel-work.md` says so.

## File ownership

- `crates/rs-matter-ws-client/tests/dependency_guardrails.rs`: append only (after line 3841); lines 1-3841 unchanged
- `docs/agents/parallel-work.md`: rules 10 to 12, added by this ticket; rules 1-9 unchanged
- `scripts/run-with-pinned-upstream.sh` (new)
- This ticket
- `AGENTS.md`, `.scratch/wiki/`, `CODING_STANDARDS.md`, and ADR-0005 stay with the Chief of Staff (Proposed doc text in Comments)
- Never modified: `/home/gp/Projects/matter-rs` (rule 7) and the hand-made pin `target/pin/matter-rs`, which the runs here only read; the script's own pins live in `target/pin/<commit>/`

## Acceptance criteria

- [x] `dependency_rs_matter_controller_built_from_clean_upstream_main` runs a pure checker over the `git status --porcelain=v2 --branch -z --untracked-files=all` text (which carries the branch name and HEAD), the ancestry result, and the build-input scope that `cargo metadata` gives, and fails with one message naming the branch, HEAD, every dirty build input, and the number of changed paths outside them, unless the build inputs are clean and HEAD is reachable from upstream `main`.
- [x] It fails closed, naming the directory and git's error, when the package directory is not inside a git checkout, when the checkout around it does not track its `Cargo.toml` (a plain copy inside another repository), when `git status` fails or prints anything but porcelain v2 with `--branch`, when git cannot tell ancestry (no `main`), and when `cargo metadata` lists no or several `rs-matter-controller` packages.
- [x] Every git call runs with `--no-optional-locks` and without inherited `GIT_DIR`-style variables, so the guardrail never writes upstream's index or reads another repository.
- [x] Five permanent `bite_` tests, all on synthetic inputs: a replay of the recorded mid-wave upstream state of 18:24 (whole message), every kind of change to a build input versus changes outside them, HEAD off `main` (the replayed `04793cc` and `cea22f2` states, whole message for one) or not the expected commit, every fail-closed path, and a passing case (clean `main`, the pinned layout, a fast-forwarded branch, and the parser's exact output).
- [x] The guardrail passes in a copy beside the pin, fails on the live upstream when its state is not clean `main` at the brief's commit, and passes on the live upstream when it is clean in the build inputs on `main`.
- [x] `parallel-work.md` rule 10 says to record the upstream branch and HEAD with every result and when a result is unverified; rule 11 says that every pinned run goes through the script and documents it; rule 12 gives the reasons for one target dir and fresh modification times per copy.
- [x] `scripts/run-with-pinned-upstream.sh` creates a missing pin by cloning, refuses a dirty pin or a pin at another commit, copies the working tree or a given commit, runs each command with the copy's own target dir, deletes the copy and (without `--keep-target`) the target dir, and reports a pin that changed during the run as unverified.
- [x] Pins are keyed by commit (`target/pin/<12 hex digits>/`), so pins of different commits coexist; `--repin` re-creates a pin only once no run holds it; `target/pin/matter-rs` is never touched.
- [x] `--commit <commit>` verifies a given matter-rs-server commit, and every file of a copy gets a fresh modification time, so a kept target dir never serves a stale build.
- [x] `dependency_guardrails` passes in full, Clippy is clean on the package's targets, and `rustfmt --edition 2024 --check` is clean on the test file.

## Verification

```sh
CARGO_TARGET_DIR=target/agent-38 cargo test -p rs-matter-ws-client --test dependency_guardrails
CARGO_TARGET_DIR=target/agent-38 cargo clippy -p rs-matter-ws-client --all-targets -- -D warnings
rustfmt --edition 2024 --check crates/rs-matter-ws-client/tests/dependency_guardrails.rs
MATTER_RS_UPSTREAM_COMMIT=d7d3ae3 CARGO_TARGET_DIR=target/agent-38 cargo test -p rs-matter-ws-client --test dependency_guardrails dependency_rs_matter_controller_built_from_clean_upstream_main
scripts/run-with-pinned-upstream.sh --upstream d7d3ae3 --name a38 'test -p rs-matter-ws-client --test dependency_guardrails' 'clippy -p rs-matter-ws-client --all-targets -- -D warnings'
```

## Notes

- **Build inputs.** The directory of every package that `cargo metadata` resolves from inside the upstream checkout (on 2026-11-10 only `crates/rs-matter-controller/`, which has no path dependencies, no build script, and no `include_str!`, `include_bytes!`, or `#[path]` reaching outside it), plus every `Cargo.toml` and `Cargo.lock` in the checkout, which Schedule 6 calls the upstream manifests. Upstream's root `Cargo.toml` is a real input: the package inherits `edition`, `rust-version`, and lints from it. Untracked files count, because Cargo compiles an untracked `build.rs` on its own. Changes elsewhere pass, because no build reads them; upstream sessions edit `.scratch/` all the time, and a guardrail that fails on notes would teach agents to ignore it.
- **Reachable, not equal.** By the brief, HEAD only has to be reachable from upstream `main`, so a clean detached HEAD on an older `main` commit (the pin) passes. Rule 10 adds "at the commit the brief names", which the guardrail checks only when `MATTER_RS_UPSTREAM_COMMIT` names it; the script sets it to the pin.
- **One snapshot.** Branch, HEAD, and file states come from one `git status --porcelain=v2 --branch` call, and the ancestry check uses the HEAD that call reported, so a checkout that switches branches between two git calls cannot pass with mixed inputs.
- **Time of check.** The guardrail checks upstream when it runs, not when Cargo compiled it. A `cargo test --workspace` that compiled a dirty upstream and runs this test after upstream returned to clean `main` passes. The script closes the gap for pinned runs by checking the pin before and after.

## Comments

On 2026-11-10, the guardrail, the parallel-work rules, and the script are in place, verified on top of `794b968` (uncommitted, Wave 5 agent A38). The live upstream moved during the work: `main` at `matter-rs@1d2b70d` with 11 changed paths (18:24), then clean in its build inputs at `matter-rs@da137b7` from 18:46, with 12 changed paths under `.scratch/` from about 18:55. Status set to closed.

Before any edit (18:31, upstream `main` at `1d2b70d` with its 11 changes), `dependency_guardrails` passed 24 of 24. That suite compiles no upstream code: `rs-matter-ws-client` does not depend on `rs-matter-controller`.

Files changed:

- `crates/rs-matter-ws-client/tests/dependency_guardrails.rs`, append only (lines 1-3841 have the same SHA-256 as `HEAD`'s file, `b6792ac8...`). From line 3843:
  - The pure checker `check_upstream_checkout_clean_main` (line 4109) over an `UpstreamCheckout` (the package directory, git's top level or its error, whether git tracks the package manifest, every package directory from `cargo metadata`, the `git status --porcelain=v2 --branch -z --untracked-files=all` text or its error, a `MainAncestry`, and the optional `MATTER_RS_UPSTREAM_COMMIT`). Helpers: `parse_porcelain_v2_status` (line 3958; records `1`, `2`, `u`, `?`, and `!`, paths with spaces, and a rename's original path; unknown records and missing `--branch` headers are errors), `describe_status_code`, `relative_package_dirs` (whole path components, so `/home/gp/Projects/matter-rs-server` is not inside `/home/gp/Projects/matter-rs`), `is_upstream_build_input`, and `upstream_controller_dir`.
  - The probe `probe_upstream_checkout` (line 4325) runs `git rev-parse --show-toplevel`, `git ls-files --error-unmatch -- Cargo.toml`, `git status`, `git rev-parse --verify refs/heads/main^{commit}`, and `git merge-base --is-ancestor` through `run_upstream_git`, which adds `--no-optional-locks` and drops `GIT_DIR`, `GIT_WORK_TREE`, `GIT_INDEX_FILE`, `GIT_COMMON_DIR`, `GIT_OBJECT_DIRECTORY`, and `GIT_ALTERNATE_OBJECT_DIRECTORIES`. Paths are canonicalized so a symlinked layout compares correctly.
  - The live test `dependency_rs_matter_controller_built_from_clean_upstream_main` (line 4381) and five synthetic tests: `bite_upstream_checkout_rejects_recorded_mid_wave_upstream_state` (the exact records of 18:24, whole message), `bite_upstream_checkout_rejects_every_kind_of_change_to_build_inputs`, `bite_upstream_checkout_rejects_head_off_main_or_not_the_expected_commit` (the 18:11 `04793cc` state as a whole message, the `cea22f2` state detached with an edit, no `main`, no commit, `da137b7` against an expected `d7d3ae3`, and four malformed expected values), `bite_upstream_checkout_fails_closed_without_a_readable_git_checkout_of_upstream`, and `bite_upstream_checkout_accepts_clean_main_and_changes_outside_build_inputs`.
- `docs/agents/parallel-work.md`: rules 10 and 11 appended (lines 14 and 15); rules 1-9 unchanged, so every existing citation of a rule number stays valid.
- `scripts/run-with-pinned-upstream.sh` (new, executable, 178 lines; usage in its header and in `--help`).
- This ticket.

Live and pinned runs (the brief's commit is `matter-rs@d7d3ae3`):

- Live, 18:24 state: no test binary existed yet, so the state is replayed byte for byte from the recorded `git status` records in the permanent test `bite_upstream_checkout_rejects_recorded_mid_wave_upstream_state`, which fails it with "9 build inputs of this workspace have uncommitted changes. Branch: `main`. HEAD: `1d2b70df26e746bf07daf3c460e16917f8fd5566`" and the 9 paths.
- Live, 18:55 and 19:03, with `MATTER_RS_UPSTREAM_COMMIT=d7d3ae3`: the live test FAILED as designed: "is not the clean upstream `main` commit this run must build: HEAD is not the upstream commit `d7d3ae3` that `MATTER_RS_UPSTREAM_COMMIT` names. Branch: `main`. HEAD: `da137b7b0f3c862a40c821e631857c658a2290a1`. Dirty build inputs (`crates/rs-matter-controller/`, every `Cargo.toml` and `Cargo.lock`): none; 12 more changed paths lie outside them."
- Live, 19:02, default mode: 30 of 30 passed, correctly: upstream was on `main` at `da137b7` and all 12 changed paths were under `.scratch/`. Under rule 10 that run is still unverified for this wave, because `da137b7` is not the brief's `d7d3ae3`.
- Pinned, 19:02: `scripts/run-with-pinned-upstream.sh --upstream d7d3ae3 --name a38 'test -p rs-matter-ws-client --test dependency_guardrails' 'clippy -p rs-matter-ws-client --all-targets -- -D warnings'` copied the working tree (33 changed paths on `794b968`) to `target/pin/matter-rs-server-a38` beside the pin (clean, detached at `d7d3ae3`, its `main` at `1d2b70d`) and built into `target/pin/target-a38`: 30 of 30 passed, including the live test with `MATTER_RS_UPSTREAM_COMMIT` set to the pin, and Clippy was clean. The copy and its target dir were gone afterwards.

Other checks (with `CARGO_TARGET_DIR=target/agent-38`):

- `cargo test -p rs-matter-ws-client --test dependency_guardrails`: 30 passed (24 existing plus 6 new).
- `cargo clippy -p rs-matter-ws-client --all-targets -- -D warnings`: clean.
- `rustfmt --edition 2024 --check crates/rs-matter-ws-client/tests/dependency_guardrails.rs`: clean; no appended line is longer than 100 columns.
- `bash -n` on the script: clean (`shellcheck` is not installed).
- Script, in an isolated sandbox under `target/agent-38/sandbox/` with its own clones of upstream and of this repository, so the shared pin stayed untouched (deleted afterwards): it created the pin; in working-tree mode the copy showed the sandbox's `D`, `M`, and `??` changes, and with `--commit HEAD` none; it refused a pin at another commit and a dirty pin (exit 2) and re-created both with `--repin`; it refused `--repin` to a sandbox-only commit off `main`, leaving the pin unchanged; it reported a pin changed mid-run as unverified (exit 2); it refused a copy name in use, a bad name, an unknown commit on either side, and no command; and with `--keep-target`, a second run under the same name rebuilt `rs-matter-ws-client` from the new copy (0 matching tests from `HEAD`'s file, not the 5 of the previous copy), and a run without it removed the target dir.
- A29's finding, reproduced under `target/agent-38/probe/` (deleted afterwards): two copies `ws-A` and `ws-B` of a one-crate workspace sharing one `CARGO_TARGET_DIR`; after `cargo test` in `ws-B`, `cargo test` in `ws-A` (created earlier) compiled nothing and ran `ws-B`'s binaries, printing `VALUE=B` and `DIR=.../ws-B/crates/probe`. The artifact names were identical in both copies.

Deviations:

- **`MATTER_RS_UPSTREAM_COMMIT`.** Not in the brief. Upstream turned clean `main` at `da137b7` at 18:46, after which the default check correctly passes on it, so the optional exact-commit check is what shows a live failure against the brief's commit. It turns rule 10's "at the commit the brief names" into a check, and the script sets it to the pin.
- **Tracked-manifest check.** Not in the brief. A plain copy of upstream inside this repository's ignored `target/` would otherwise pass, because git finds this repository, which is clean `main`.
- **Report text.** The live test builds its own report instead of `guardrail_report`, because that helper says the rules are in `CODING_STANDARDS.md` Section 7, which does not hold this rule yet (Proposed doc text).
- **Script.** Shared lock (`flock`) on `target/pin/.pin.lock`: every run holds it shared and creating or re-creating the pin takes it exclusively, so a `--repin` waits for runs in progress. The lock does not cover copies made by hand, such as `target/pin/matter-rs-server-a30` at 19:02. An earlier design shared `target/pin/target` across copies; the second follow-up replaced it.
- **Upstream reads.** One exploratory `git status --porcelain=v1 -b` in upstream at 18:24 ran without `--no-optional-locks` and may have refreshed the stat cache of upstream's `.git/index` (no content change). Every later call used the flag. The sandbox cloned upstream with `git clone --no-local`, which only reads it.

### Proposed doc text

For the Chief of Staff:

- `AGENTS.md` Workflow step 3 (line 31): "3. Verify completion with `cargo test --workspace`, `cargo clippy --workspace --all-targets -- -D warnings`, and `cargo fmt --all -- --check` before resolving a ticket, run against a clean pinned upstream with `scripts/run-with-pinned-upstream.sh --upstream <commit> --name <name> 'test --workspace' 'clippy --workspace --all-targets -- -D warnings' 'fmt --all -- --check'`, where `<commit>` is the upstream commit the brief names (for the Chief of Staff, the clean upstream `main` that the latest Schedule 6 run recorded), and record the upstream commit and matter-rs-server source that the script prints next to the results (rules 10 and 11 of `docs/agents/parallel-work.md`). Also run the MSRV check the same way, as `'+1.92 check --workspace --all-targets --locked'`, whenever a `Cargo.toml` or `Cargo.lock` changes or the change uses newly stabilized language features or std APIs."
- `AGENTS.md` item 6 of the Chief-of-Staff Schedules (line 25), after "flagging changes under `crates/rs-matter-controller/` or to upstream manifests;": "record the upstream branch, HEAD, and dirty paths (`git -C /home/gp/Projects/matter-rs --no-optional-locks status --short --branch`), check that `dependency_rs_matter_controller_built_from_clean_upstream_main` passes, and re-pin `target/pin/matter-rs` with `scripts/run-with-pinned-upstream.sh --repin` when the next gate moves to a new upstream commit;"
- `.scratch/wiki/schedules.md` Schedule 6, a new Scope bullet: "On 2026-11-10, over `matter-rs-server@794b968` plus ticket 38, this watch also records the upstream branch, HEAD, and dirty paths, because on 2026-11-10 upstream held uncommitted edits (about 17:44 to 18:03, and staged changes at 18:24) and checked out `matter-rs@cea22f2` (17:50) and `matter-rs@04793cc` (18:11), neither of them on `main`, while downstream builds compiled it; the guardrail `dependency_rs_matter_controller_built_from_clean_upstream_main` now fails on such states, and gates run through `scripts/run-with-pinned-upstream.sh` against the pin `target/pin/matter-rs`."
- `CODING_STANDARDS.md` Section 5, the dependency guardrail list (line 116): add `dependency_rs_matter_controller_built_from_clean_upstream_main` after `dependency_compat_fixtures_pinned_and_never_changed_with_lockfile`.
- `CODING_STANDARDS.md` Section 7, a new bullet before **Build and Deployment** (line 180): "**Build Upstream Only from a Clean Checkout of Upstream `main` (`dependency_rs_matter_controller_built_from_clean_upstream_main`)**: the upstream checkout that the path dependency resolves to is a git checkout with no uncommitted change under the package directories it provides or in any `Cargo.toml` or `Cargo.lock`, and its HEAD is reachable from its `main` (and is `MATTER_RS_UPSTREAM_COMMIT` when that is set). Verify against a pinned clone with `scripts/run-with-pinned-upstream.sh`, one target dir per copy, as rules 10 and 11 of `docs/agents/parallel-work.md` describe."
- ADR-0005, a dated amendment after the decisions: "Amended on 2026-11-10 (ticket 38): a seventh guardrail, `dependency_rs_matter_controller_built_from_clean_upstream_main`, guards the path dependency of decision 1 itself, because the workspace compiles whatever the upstream working tree holds. It fails while that tree has uncommitted changes in the upstream package or manifests, or while its HEAD is not reachable from upstream `main`, and fails closed when no git checkout tracks the package." Line 38 then reads "The seven `dependency_*` guardrails".

Upstream items: none. Upstream deletes merged branches, so `cea22f2` and `04793cc` survive only in its reflog; that is upstream's practice, not a defect.

Open questions:

- **Default exact-commit check.** Should the gate require `MATTER_RS_UPSTREAM_COMMIT` everywhere, not only in pinned runs? Through the script it is always set.
- **Time-of-check gap.** Closing it for unpinned runs would need the commit recorded at compile time, for example by a build script in `rs-matter-ws-client` that embeds the upstream HEAD and status for the guardrail to compare. That is a new build input and outside this ticket.
- **Hand-made copies.** `target/pin/matter-rs-server-a30` and `target/pin/target-a30` were made by hand and do not take the pin lock, so a `--repin` would move the pin under them. Should every pinned run go through the script?

On 2026-11-10, in the third and fourth follow-ups (19:08 to 19:17), every pinned run goes through the script, pins of different upstream commits coexist, per-commit runs are confirmed, and every copy gets fresh modification times. Verified on top of `794b968` (uncommitted); live upstream moved on to `matter-rs@679ec8b` and then `matter-rs@438b937` (clean `main` at 19:16), while `target/pin/matter-rs` stayed untouched at `matter-rs@d7d3ae3`.

Files changed:

- `docs/agents/parallel-work.md`: rule 11 rewritten and rule 12 added (lines 15 and 16); rules 1-9 are unchanged (the first 13 lines have the same SHA-256 as `HEAD`'s file). Rule 11 states the decision (every pinned run goes through the script; hand-made copies beside `target/pin/matter-rs` are tolerated only for A30 and A39 until they finish Wave 5) and documents the commit-keyed pins, `--commit`, `--repin`, and `--keep-target`. Rule 12 gives the two Cargo behaviors behind one target dir and fresh modification times per copy (A29; A30 and A31).
- `scripts/run-with-pinned-upstream.sh`: pins are keyed by commit, at `target/pin/<first 12 hex digits>/matter-rs`, with the copy, its target dir, and the lock file `.lock` in the same directory, so the script never uses or touches `target/pin/matter-rs`. `--repin` now always re-creates the pin of the requested commit from a fresh clone, under the lock held exclusively, and the script says what it waits for. `--commit` checks that the commit is on a branch or tag of this repository. After the copy is made, `find ... -exec touch -c` gives every file of the copy (outside `.git`) a fresh modification time before any cargo command runs.
- This ticket: the third and fourth follow-ups in What to build, File ownership, and Acceptance criteria.

Design: keyed by commit rather than a pin-directory option. A pin then never moves to another commit, so the hazard that the lock has to cover shrinks to re-creating the same commit, and nobody has to pick or remember a directory: the Schedule 6 gate passes `--upstream main` and agents pass the brief's commit, and both run at once.

Evidence:

- **Two pins side by side** (sandbox `target/agent-38/sandbox2/`, with its own clones of upstream, whose `main` was `679ec8b`, and of this repository): run X (`--upstream d7d3ae3`, `cargo hold 12` and then the live guardrail test) started at 19:13:19; run Y (`--upstream main`) started 2 s later, cloned the second pin, saw `../matter-rs` at `679ec8b`, passed the guardrail test against its own pin, and finished at 19:13:36 while X still held its pin; run Z (`--upstream d7d3ae3 --repin`) started at 19:13:24, printed "waiting for every run that holds the pin ... to finish", and cloned only at 19:13:42.85, when X had exited 0 with its post-check passed and `../matter-rs` still at `d7d3ae3` after its hold. Afterwards both pin directories held only `.lock` and `matter-rs`.
- **Fresh modification times** (same sandbox): run M1 (`--keep-target`) passed `bite_upstream_checkout_accepts_clean_main_and_changes_outside_build_inputs`. Then that test's content was changed to fail, and its modification time set to 2000-01-01. Control: an `rsync -a` copy at the same path with the kept target dir compiled nothing and passed (the stale build, A30 and A31's finding). Run M2 through the script under the same name: 0 of 150 copied files were older than 120 s, Cargo recompiled `rs-matter-ws-client`, and the changed test failed, as it should; the target dir was deleted afterwards.
- **`--commit`, real layout:** `--commit 2a67b44 --keep-target` and then `--commit 794b968` reusing that target dir: each copy was exactly that commit (`git status` empty, `../matter-rs` at `d7d3ae3`), and `dependency_guardrails` passed 24 of 24 both times. This created the pin `target/pin/d7d3ae303dba/matter-rs`, which stays for later runs.
- **Pinned suite, 19:16:** `scripts/run-with-pinned-upstream.sh --upstream d7d3ae3 --name a38 'test -p rs-matter-ws-client --test dependency_guardrails' 'clippy -p rs-matter-ws-client --all-targets -- -D warnings'`: 30 of 30 and Clippy clean on the working tree (36 changed paths).
- **Live, 19:16:** upstream clean on `main` at `438b937`: the default run passed 30 of 30; with `MATTER_RS_UPSTREAM_COMMIT=d7d3ae3` the live test failed as designed (HEAD `438b937...`).
- **Checks** (with `CARGO_TARGET_DIR=target/agent-38`, deleted afterwards): `dependency_guardrails` 30 passed; Clippy on the package's targets clean; `rustfmt --edition 2024 --check` on the test file clean; `bash -n` on the script clean; `repo_guardrails` 25 passed (the dash scan and the link check cover the new rules and this ticket).

Housekeeping: deleted the unused `target/pin/.pin.lock` of the first script version; the sandboxes and `target/agent-38/` are gone.

Deviations: none beyond the design choice above. Caveat: bash reads a script while it runs, so editing `scripts/run-with-pinned-upstream.sh` in place can break a run in progress; change it only when no run is in progress, or replace it by renaming a new file over it.

#### Proposed doc text

This supersedes the `AGENTS.md` proposals of the first comment:

- `AGENTS.md` Workflow step 3 (line 31): "3. Verify completion with `cargo test --workspace`, `cargo clippy --workspace --all-targets -- -D warnings`, and `cargo fmt --all -- --check` before resolving a ticket, run against a clean pinned upstream with `scripts/run-with-pinned-upstream.sh --upstream <commit> --name <name> 'test --workspace' 'clippy --workspace --all-targets -- -D warnings' 'fmt --all -- --check'`, where `<commit>` is the upstream commit your brief names, and record the upstream commit and matter-rs-server source that the script prints next to the results (rules 10 to 12 of `docs/agents/parallel-work.md`). Verify a single commit with `--commit <commit>`. Also run the MSRV check the same way, as `'+1.92 check --workspace --all-targets --locked'`, whenever a `Cargo.toml` or `Cargo.lock` changes or the change uses newly stabilized language features or std APIs."
- `AGENTS.md` item 6 of the Chief-of-Staff Schedules (line 25), after "flagging changes under `crates/rs-matter-controller/` or to upstream manifests;": "record the upstream branch, HEAD, and dirty paths (`git -C /home/gp/Projects/matter-rs --no-optional-locks status --short --branch`), and run the gate against upstream `main` with `scripts/run-with-pinned-upstream.sh --upstream main`, beside the pins that agents still use;"

Open questions:

- **Old pins.** Each pin directory holds a full clone (about 10 MB), and they accumulate under `target/pin/`; kept target dirs stay until a run without `--keep-target`. Should the script get a prune option, or is deleting `target/pin/<commit>/` by hand between waves enough?
- **Retiring `target/pin/matter-rs`.** After A30 and A39 finish Wave 5, the Chief of Staff can delete it together with their copies, target dirs, and logs.
