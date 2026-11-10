# Dependency Policy ADR, Coding Standards, and Schedule 5

Status: closed
Type: task
Spec: [Shared Dependency Major Upgrades](../spec.md), ID 9; US 34, 39, 43

Follow [Parallel Work in One Shared Working Tree](../../../docs/agents/parallel-work.md). Use a private target dir: `CARGO_TARGET_DIR=target/agent-08`. Load the `domain-modeling` skill (ADR conventions) and the `writing-for-agents` skill (`AGENTS.md`) before writing.

## What to build

- **ADR-0005** at `docs/adr/0005-dependency-policy-upstream-lockstep-tls-and-compat-fixtures.md`, recording:
  - shared-dependency lockstep, upstream first, with ID 2's release-line definition;
  - a single TLS crypto provider (`ring` before Phase 2, `aws-lc-rs` after);
  - bundled Mozilla trust anchors (`webpki-root-certs`) for outbound HTTP, and no system CA store;
  - the HTTP client factory as the only constructor;
  - known-answer fixtures under `fixtures/compat/` as the compatibility contract, pinned by digest and never regenerated in a change that changes a dependency version.

  Its status and dates make clear what is decided now and what lands in Phase 2.
- **ADR-0001**: only a cross-link to ADR-0005 in its 2026-11-09 toolchain amendment.
- **`CODING_STANDARDS.md`**: a new dependency-policy section per ID 9, the six guardrail test names from ticket 02 where the standards list enforced guardrails, and the guardrail design rule (pure checker functions plus permanent synthetic-violation `bite_` tests; no tree mutation for bite testing). Also update Section 6's description of `workspace_toolchain_edition_and_msrv_invariants` to match ticket 01: the upstream path dependency is declared once in `[workspace.dependencies]`, and the guardrail resolves the upstream manifest through `cargo metadata`'s package `manifest_path` (Chief of Staff, 2026-11-10).
- **`AGENTS.md`**: extend Schedule 5 (the dependency review also checks shared-crate lockstep with upstream and records exceptions with their newest blocking dependent), add an ADR-0005 context pointer, and add a pointer to `docs/agents/parallel-work.md`. Keep it lean.
- **Deployment notes** in a new `docs/deployment.md`, unless existing deployment notes are found (then that file instead): TLS provider build requirements (Phase 1 `ring` needs a C compiler; Phase 2 `aws-lc-rs` needs a C and C++ compiler, and no CMake, NASM, clang, bindgen, or Go on Linux) and no runtime CA-bundle requirement for outbound HTTP.

## File ownership

- `docs/adr/0005-dependency-policy-upstream-lockstep-tls-and-compat-fixtures.md` (new)
- `docs/adr/0001-three-crate-workspace-cli-lifecycle-and-multi-listener-http-server.md` (only the cross-link in its 2026-11-09 toolchain amendment)
- `CODING_STANDARDS.md`
- `AGENTS.md`
- `docs/deployment.md` (new), or the existing deployment-notes file if one is found

Wiki pages under `.scratch/wiki/` are out of scope; the Chief of Staff ingests them.

## Acceptance criteria

- [ ] ADR-0005 follows the repository's ADR conventions, records the five decisions above, and separates what is decided on 2026-11-10 from what lands in Phase 2.
- [ ] ADR-0001 changes only by the cross-link in its 2026-11-09 amendment.
- [ ] `CODING_STANDARDS.md` has the dependency-policy section, lists the six guardrail test names, states the guardrail design rule, and Section 6 describes the toolchain guardrail as ticket 01 changes it.
- [ ] `AGENTS.md` Schedule 5 covers the lockstep check and the exceptions record, and `AGENTS.md` points to ADR-0005 and `docs/agents/parallel-work.md`.
- [ ] The deployment notes state the build requirements of each phase and the absence of any runtime CA-bundle requirement.
- [ ] Zero em or en dashes; every relative Markdown link resolves, and paths that do not exist yet (fixtures, new tests) appear in backticks, not links.

## Verification

```sh
CARGO_TARGET_DIR=target/agent-08 cargo test -p rs-matter-ws-client --test repo_guardrails
```

The dash check (`zero_em_or_en_dashes_across_repository`) and the Markdown link checks (`schedule_1_wiki_lint_and_link_check`) are the tests that cover this ticket. Other tests in the suite may fail mid-wave for reasons outside this ticket (for example while ticket 01 edits the toolchain guardrail); report them without fixing them.

## Notes and decisions

- Sources: ID 2, 4, 5, 6, 8, and 9; TLS defaults and build environment in [base64 and reqwest research](../research/base64-reqwest-research.md) sections 3 and 4; the wiki summary [Dependency Policy and Upgrades](../../wiki/dependency-policy.md) (read only).
- Name the factory only by its module path (`crates/rs-matter-ws-controller/src/http_client.rs`); ticket 03 chooses item names in parallel.

## Comments

On 2026-11-10, ticket 08 was implemented over `matter-rs-server@d909e52` in the shared working tree, with no git state touched and nothing written to `/home/gp/Projects/matter-rs`.

- **Files created**: `docs/adr/0005-dependency-policy-upstream-lockstep-tls-and-compat-fixtures.md` (a Status line and a "Phase 1 and Phase 2" section separating what holds from 2026-11-10 from what Phase 2 changes; the five decisions as Architectural Guardrails, each naming the guardrail that enforces it; Considered Options; Consequences) and `docs/deployment.md` (no deployment notes existed: the repository has no README, Dockerfile, or deployment file).
- **Files changed**: ADR-0001 (one sentence with the ADR-0005 cross-link at the end of the **Rationale** bullet of its 2026-11-09 amendment, nothing else); `CODING_STANDARDS.md` (Section 5: the six guardrail names from ticket 02 and the guardrail design rule; Section 6: the toolchain guardrail as ticket 01 changes it, checked against ticket 01's in-progress `repo_guardrails.rs`, plus Schedule 5's dependency review; new Section 7, Dependency Policy and Compatibility Fixtures); `AGENTS.md` (Parallel Work pointer, ADR-0005 pointer, Schedule 5 extension with `cargo update --dry-run --verbose`).
- **Checks**: `CARGO_TARGET_DIR=target/agent-08 cargo test -p rs-matter-ws-client --test repo_guardrails` passed 9 of 9 (including `zero_em_or_en_dashes_across_repository`, `schedule_1_wiki_lint_and_link_check`, and ticket 01's toolchain guardrail with its bite tests), before and after this comment was appended. A script resolved every relative Markdown link in the five documents; paths that did not exist on 2026-11-10 (the `fixtures/compat/` sets, `dependency_guardrails.rs`, the `compat_*` suites) appear only in backticks.
- **Deviations**:
  1. `AGENTS.md` Workflow step 2 and Schedule 4 now say `0001..0005` instead of `0001..0004`, so the ADR range matches the new pointer.
  2. `CODING_STANDARDS.md` Section 5 said every test runs in-process; it now names ticket 07's empty-CA smoke test as the one process-level exception (the only new seam in the spec's Testing Decisions), so the standard does not contradict ticket 07.
  3. Build requirements follow this ticket and research section 4 (`ring` needs only a C compiler), not spec ID 5 ("ring already did") and US 34 ("which ring already needed"), which overstate `ring`'s requirement by a C++ compiler.
  4. ADR-0005 and the deployment notes promise no runtime CA bundle in Phase 2 only for this workspace's clients. At `matter-rs-server@d909e52` the Matter Server builds upstream's `DclClient` at startup (`crates/matter-rs-server/src/server.rs`, step 5), and at `matter-rs@282dcca` its `ReqwestDclTransport::default()` falls back to `reqwest::Client::new()`, which under `reqwest` 0.13 with the system CA store panics on a host without a CA bundle.
- **Open questions for the Chief of Staff**:
  1. Guardrail 6 fails on any commit that touches both `Cargo.lock` and `fixtures/compat/`, so this wave must commit ticket 01's `Cargo.lock` change and the fixtures of tickets 04 and 06 separately.
  2. Should upstream adopting the bundled Mozilla roots (or a DCL transport that cannot panic) become an explicit Phase 2 gate in ticket 09 and the upstream spec? Ticket 07's smoke test catches the panic, but only once Phase 2 is attempted.
  3. ADR-0005 says Phase 2 is recorded as a dated amendment to it when it lands, but ticket 09's file ownership does not list ADR-0005.
  4. `.scratch/wiki/schedules.md` (Schedules 4 and 5) and `.scratch/wiki/dependency-policy.md` need the matching ingest.
