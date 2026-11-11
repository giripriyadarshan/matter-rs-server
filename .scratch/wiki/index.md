# Matter Controller Server (`matter-rs-server`) Chief-of-Staff Wiki Index

On 2026-11-09, over base `matter-rs-server@cf7c915` (which keeps the pre-compaction index in git), this index was compacted to one single-sentence summary per page, and its dated header lines and ingest history moved verbatim to the [Wiki Ingest Log](ingest-log.md).

## Architecture & Audits

- [Architecture Baseline](architecture-baseline.md) - On 2026-11-09, established at `matter-rs-server@9af34c6` over `matter-rs@5ab1ecc` to record dated architecture baselines for the specification, the ADRs, and each later implementation, hardening, and toolchain wave.
  - [Architecture Baseline (2026-11-09, Part 1)](architecture-baseline-2026-11-09-1.md) - On 2026-11-11, split out over base `matter-rs-server@ac9937e` to hold the spec, ADRs, and design tickets.
  - [Architecture Baseline (2026-11-09, Part 2)](architecture-baseline-2026-11-09-2.md) - On 2026-11-11, split out over base `matter-rs-server@ac9937e` to hold the frontier, Waves 1 to 3, first audit.
  - [Architecture Baseline (2026-11-09, Part 3)](architecture-baseline-2026-11-09-3.md) - On 2026-11-11, split out over base `matter-rs-server@ac9937e` to hold the second audit and the 2024 edition.
  - [Architecture Baseline (2026-11-10, Part 1)](architecture-baseline-2026-11-10-1.md) - On 2026-11-11, split out over base `matter-rs-server@ac9937e` to hold the dependency upgrade Phase 1.
  - [Architecture Baseline (2026-11-10, Part 2)](architecture-baseline-2026-11-10-2.md) - On 2026-11-11, split out over base `matter-rs-server@ac9937e` to hold the Waves 3 and 4 follow-up baseline.
  - [Architecture Baseline (2026-11-10, Part 3)](architecture-baseline-2026-11-10-3.md) - On 2026-11-11, split out over base `matter-rs-server@ac9937e` to hold the Wave 5 baseline.
  - [Architecture Baseline (2026-11-11)](architecture-baseline-2026-11-11.md) - On 2026-11-11, continued over base `matter-rs-server@30e6dbe` to hold the Wave 6 baseline, ticket by ticket.
- [Codebase Audit (2026-11-09)](audit-2026-11-09.md) - On 2026-11-09, established at `matter-rs-server@9af34c6` with the `matter-js/matterjs-server` primary-source survey and the `matter-rs@5ab1ecc` integration surface audit, then extended with a dated verification audit for each later wave.
  - [Codebase Audit (2026-11-09, Part 2)](audit-2026-11-09-2.md) - On 2026-11-11, split out over base `matter-rs-server@ac9937e` to hold sections 3 to 7, from the BLE Proxy survey to the first audit.
  - [Codebase Audit (2026-11-09, Part 3)](audit-2026-11-09-3.md) - On 2026-11-11, split out over base `matter-rs-server@ac9937e` to hold sections 8 and 9, the second audit and the 2024 edition gate.
  - [Codebase Audit (2026-11-10, Part 1)](audit-2026-11-10-1.md) - On 2026-11-11, split out over base `matter-rs-server@ac9937e` to hold section 10, the dependency upgrade Phase 1 gate and defects.
  - [Codebase Audit (2026-11-10, Part 2)](audit-2026-11-10-2.md) - On 2026-11-11, split out over base `matter-rs-server@ac9937e` to hold section 11 on Waves 3 and 4, from fixes to test counts.
  - [Codebase Audit (2026-11-10, Part 3)](audit-2026-11-10-3.md) - On 2026-11-11, split out over base `matter-rs-server@ac9937e` to hold section 11 continued, from triage to epoch parity.
  - [Codebase Audit (2026-11-11)](audit-2026-11-11.md) - On 2026-11-11, started over base `matter-rs-server@30e6dbe` to hold section 12, the Wave 6 gates, review, and rulings.
- [Upstream Coordination](upstream-coordination.md) - On 2026-11-10, established at `matter-rs-server@7417a0d` over `matter-rs@d7d3ae3` to record upstream moves seen downstream, the upstream gates on dependency upgrade Phase 2, and upstream defects for an upstream session to file.
  - [Upstream Coordination (2026-11-10, Part 1)](upstream-coordination-2026-11-10-1.md) - On 2026-11-11, split out over base `matter-rs-server@ac9937e` to hold the upstream moves through Wave 5.
  - [Upstream Coordination (2026-11-10, Part 2)](upstream-coordination-2026-11-10-2.md) - On 2026-11-11, split out over base `matter-rs-server@ac9937e` to hold the branch request and Phase 2 gates.
  - [Upstream Coordination (2026-11-10, Part 3)](upstream-coordination-2026-11-10-3.md) - On 2026-11-11, split out over base `matter-rs-server@ac9937e` to hold the first upstream defects.
  - [Upstream Coordination (2026-11-10, Part 4)](upstream-coordination-2026-11-10-4.md) - On 2026-11-11, split out over base `matter-rs-server@ac9937e` to hold the later defects and open items.
  - [Upstream Coordination (2026-11-11)](upstream-coordination-2026-11-11.md) - On 2026-11-11, started over base `matter-rs-server@30e6dbe` to hold Wave 6's upstream items and upstream filing ours.

## Standards & Environment

- [Dependency Policy and Upgrades](dependency-policy.md) - On 2026-11-10, established from the dependency upgrades spec at `matter-rs-server@1cd4f82` to record the upstream-first lockstep, TLS policy, known-answer fixtures, and two-phase plan for the 10 crates behind latest.
  - [Dependency Policy and Upgrades (2026-11-09)](dependency-policy-2026-11-09.md) - On 2026-11-11, split out over base `matter-rs-server@ac9937e` to hold the first Schedule 5 dependency review.
  - [Dependency Policy and Upgrades (2026-11-10, Part 1)](dependency-policy-2026-11-10-1.md) - On 2026-11-11, split out over base `matter-rs-server@ac9937e` to hold the policy, crates to fixtures.
  - [Dependency Policy and Upgrades (2026-11-10, Part 2)](dependency-policy-2026-11-10-2.md) - On 2026-11-11, split out over base `matter-rs-server@ac9937e` to hold the two phases and guardrails.
  - [Dependency Policy and Upgrades (2026-11-10, Part 3)](dependency-policy-2026-11-10-3.md) - On 2026-11-11, split out over base `matter-rs-server@ac9937e` to hold the landed Phase 1.
  - [Dependency Policy and Upgrades (2026-11-10, Part 4)](dependency-policy-2026-11-10-4.md) - On 2026-11-11, split out over base `matter-rs-server@ac9937e` to hold the coordination risk and a note.
  - [Dependency Policy and Upgrades (2026-11-11)](dependency-policy-2026-11-11.md) - On 2026-11-11, started over base `matter-rs-server@30e6dbe` to hold Wave 6's provisional fixture exception.
- [Pinned Upstream Verification](pinned-upstream-verification.md) - On 2026-11-10, established over base `matter-rs-server@d263508` to record why builds against the moving shared upstream tree proved no upstream commit, and the pinned-clone verification of `matter-rs-server@fd24512`.
  - [Pinned Upstream Verification (2026-11-11)](pinned-upstream-verification-2026-11-11.md) - On 2026-11-11, started over base `matter-rs-server@30e6dbe` to hold section 7, how Wave 6 was verified.
- [Pit-of-Success Coding Standards](pit-of-success-standards.md) - On 2026-11-09, established with the adoption of `CODING_STANDARDS.md` at `matter-rs-server@9af34c6` to track dated enforcement of constrained types, serde boundaries, workspace lints, and diagnostic snapshots.
  - [Pit-of-Success Coding Standards (2026-11-09, Part 1)](pit-of-success-standards-2026-11-09-1.md) - On 2026-11-11, split out over base `matter-rs-server@ac9937e` to hold sections 1 to 5.
  - [Pit-of-Success Coding Standards (2026-11-09, Part 2)](pit-of-success-standards-2026-11-09-2.md) - On 2026-11-11, split out over base `matter-rs-server@ac9937e` to hold sections 6 and 7.
  - [Pit-of-Success Coding Standards (2026-11-10, Part 1)](pit-of-success-standards-2026-11-10-1.md) - On 2026-11-11, split out over base `matter-rs-server@ac9937e` to hold section 8.
  - [Pit-of-Success Coding Standards (2026-11-10, Part 2)](pit-of-success-standards-2026-11-10-2.md) - On 2026-11-11, split out over base `matter-rs-server@ac9937e` to hold section 9.
  - [Pit-of-Success Coding Standards (2026-11-10, Part 3)](pit-of-success-standards-2026-11-10-3.md) - On 2026-11-11, split out over base `matter-rs-server@ac9937e` to hold section 10, Wave 5.
  - [Pit-of-Success Coding Standards (2026-11-11)](pit-of-success-standards-2026-11-11.md) - On 2026-11-11, started over base `matter-rs-server@30e6dbe` to hold section 11, Wave 6.
- [Toolchain, Edition, and MSRV](toolchain-and-edition.md) - On 2026-11-09, established for the edition 2024, resolver 3, and MSRV 1.92 upgrade at `matter-rs-server@734c889` and `matter-rs-server@cf7c915` to record toolchain decisions, their rationale, and the Schedule 5 drift log.
  - [Toolchain, Edition, and MSRV (2026-11-09, Part 1)](toolchain-and-edition-2026-11-09-1.md) - On 2026-11-11, split out over base `matter-rs-server@ac9937e` to hold the decisions and migration.
  - [Toolchain, Edition, and MSRV (2026-11-09, Part 2)](toolchain-and-edition-2026-11-09-2.md) - On 2026-11-11, split out over base `matter-rs-server@ac9937e` to hold the guardrails and final gate.
  - [Toolchain, Edition, and MSRV (2026-11-09, Part 3)](toolchain-and-edition-2026-11-09-3.md) - On 2026-11-11, split out over base `matter-rs-server@ac9937e` to hold the Schedule 5 Drift Log.

## Operations & Preferences

- [Chief-of-Staff Schedules](schedules.md) - On 2026-11-09, established at `matter-rs-server@9af34c6` over `matter-rs@5ab1ecc` to define the recurring Chief-of-Staff maintenance schedules and record their dated verification results.
  - [Schedule 1: Wiki Lint & Link Check](schedule-1-wiki-lint.md) - On 2026-11-11, split out over base `matter-rs-server@ac9937e` to hold its cadence, scope, and run log.
  - [Schedule 2: Wire Contract Audit](schedule-2-wire-contract.md) - On 2026-11-11, split out over base `matter-rs-server@ac9937e` to hold its cadence, scope, and run log.
  - [Schedule 3: Migration Integrity Audit](schedule-3-migration-integrity.md) - On 2026-11-11, split out over base `matter-rs-server@ac9937e` to hold its cadence, scope, and run log.
  - [Schedule 4: Boundary Verification (Part 1)](schedule-4-boundary-verification-1.md) - On 2026-11-11, split out over base `matter-rs-server@ac9937e` to hold its cadence, scope, and first runs.
  - [Schedule 4: Boundary Verification (Part 2)](schedule-4-boundary-verification-2.md) - On 2026-11-11, split out over base `matter-rs-server@ac9937e` to hold its runs from the ADR amendments on.
  - [Schedule 5: Toolchain, Edition, and MSRV Drift Audit](schedule-5-toolchain-drift.md) - On 2026-11-11, split out over base `matter-rs-server@ac9937e` to hold its cadence, scope, and run log.
  - [Schedule 6: Upstream Drift and Coordination Watch](schedule-6-upstream-drift.md) - On 2026-11-11, split out over base `matter-rs-server@ac9937e` to hold its cadence, scope, and run log.
  - [Schedule 6: Upstream Drift and Coordination Watch (Part 2)](schedule-6-upstream-drift-2.md) - On 2026-11-11, started over base `matter-rs-server@30e6dbe` to hold its runs from Wave 6 on.
- [Fleet Lessons](fleet-lessons.md) - On 2026-11-10, established over base `matter-rs-server@7417a0d` to record dated operational lessons for running parallel subagent fleets in one shared working tree, starting with the dependency upgrade Phase 1 wave.
  - [Fleet Lessons (2026-11-10, Part 1)](fleet-lessons-2026-11-10-1.md) - On 2026-11-11, split out over base `matter-rs-server@ac9937e` to hold section 1, what worked.
  - [Fleet Lessons (2026-11-10, Part 2)](fleet-lessons-2026-11-10-2.md) - On 2026-11-11, split out over base `matter-rs-server@ac9937e` to hold sections 2 and 3, steering and what to change.
  - [Fleet Lessons (2026-11-11)](fleet-lessons-2026-11-11.md) - On 2026-11-11, started over base `matter-rs-server@30e6dbe` to hold the Wave 6 lessons of sections 1 to 3.
- [User Preferences](user-preferences.md) - On 2026-11-09, established at `matter-rs-server@9af34c6` over `matter-rs@5ab1ecc` to record the user's dated authoring, typography, engineering, and subagent-fleet orchestration preferences.
  - [User Preferences (2026-11-09, Part 1)](user-preferences-2026-11-09-1.md) - On 2026-11-11, split out over base `matter-rs-server@ac9937e` to hold sections 1 to 3, typography to wiki hygiene.
  - [User Preferences (2026-11-09, Part 2)](user-preferences-2026-11-09-2.md) - On 2026-11-11, split out over base `matter-rs-server@ac9937e` to hold section 4, subagent-fleet orchestration.
  - [User Preferences (2026-11-11)](user-preferences-2026-11-11.md) - On 2026-11-11, started over base `matter-rs-server@30e6dbe` to hold sections 1, 3, and 4 for Wave 6.
- [Wiki Ingest Log](ingest-log.md) - On 2026-11-09, split out of this index over base `matter-rs-server@cf7c915` to hold the dated, chronological log of implementation waves and wiki ingests since `matter-rs-server@9af34c6`.
  - [Wiki Ingest Log (2026-11, Part 1)](ingest-log-2026-11-1.md) - On 2026-11-11, split out over base `matter-rs-server@ac9937e` to hold the entries from the 2026-11-09 setup to the upgrade spec.
  - [Wiki Ingest Log (2026-11, Part 2)](ingest-log-2026-11-2.md) - On 2026-11-11, split out over base `matter-rs-server@ac9937e` to hold the Phase 1, Waves 3 and 4, and epoch parity entries.
  - [Wiki Ingest Log (2026-11, Part 3)](ingest-log-2026-11-3.md) - On 2026-11-11, split out over base `matter-rs-server@ac9937e` to hold the Wave 5 entry, the newest.
  - [Wiki Ingest Log (2026-11, Part 4)](ingest-log-2026-11-4.md) - On 2026-11-11, continued over base `matter-rs-server@30e6dbe` to hold the Wave 6 entry and its ingest, the newest.
