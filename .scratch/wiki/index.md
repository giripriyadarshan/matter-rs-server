# Matter Controller Server (`matter-rs-server`) Chief-of-Staff Wiki Index

On 2026-11-09, over base `matter-rs-server@cf7c915` (which keeps the pre-compaction index in git), this index was compacted to one single-sentence summary per page, and its dated header lines and ingest history moved verbatim to the [Wiki Ingest Log](ingest-log.md).

## Architecture & Audits

- [Architecture Baseline](architecture-baseline.md) - On 2026-11-09, established at `matter-rs-server@9af34c6` over `matter-rs@5ab1ecc` to record dated architecture baselines for the specification, the ADRs, and each later implementation, hardening, and toolchain wave.
- [Codebase Audit (2026-11-09)](audit-2026-11-09.md) - On 2026-11-09, established at `matter-rs-server@9af34c6` with the `matter-js/matterjs-server` primary-source survey and the `matter-rs@5ab1ecc` integration surface audit, then extended with a dated verification audit for each later wave.
- [Upstream Coordination](upstream-coordination.md) - On 2026-11-10, established at `matter-rs-server@7417a0d` over `matter-rs@d7d3ae3` to record upstream moves seen downstream, the upstream gates on dependency upgrade Phase 2, and upstream defects for an upstream session to file.

## Standards & Environment

- [Dependency Policy and Upgrades](dependency-policy.md) - On 2026-11-10, established from the dependency upgrades spec at `matter-rs-server@1cd4f82` to record the upstream-first lockstep, TLS policy, known-answer fixtures, and two-phase plan for the 10 crates behind latest.
- [Pinned Upstream Verification](pinned-upstream-verification.md) - On 2026-11-10, established over base `matter-rs-server@d263508` to record why builds against the moving shared upstream tree proved no upstream commit, and the pinned-clone verification of `matter-rs-server@fd24512`.
- [Pit-of-Success Coding Standards](pit-of-success-standards.md) - On 2026-11-09, established with the adoption of `CODING_STANDARDS.md` at `matter-rs-server@9af34c6` to track dated enforcement of constrained types, serde boundaries, workspace lints, and diagnostic snapshots.
- [Toolchain, Edition, and MSRV](toolchain-and-edition.md) - On 2026-11-09, established for the edition 2024, resolver 3, and MSRV 1.92 upgrade at `matter-rs-server@734c889` and `matter-rs-server@cf7c915` to record toolchain decisions, their rationale, and the Schedule 5 drift log.

## Operations & Preferences

- [Chief-of-Staff Schedules](schedules.md) - On 2026-11-09, established at `matter-rs-server@9af34c6` over `matter-rs@5ab1ecc` to define the recurring Chief-of-Staff maintenance schedules and record their dated verification results.
- [Fleet Lessons](fleet-lessons.md) - On 2026-11-10, established over base `matter-rs-server@7417a0d` to record dated operational lessons for running parallel subagent fleets in one shared working tree, starting with the dependency upgrade Phase 1 wave.
- [User Preferences](user-preferences.md) - On 2026-11-09, established at `matter-rs-server@9af34c6` over `matter-rs@5ab1ecc` to record the user's dated authoring, typography, engineering, and subagent-fleet orchestration preferences.
- [Wiki Ingest Log](ingest-log.md) - On 2026-11-09, split out of this index over base `matter-rs-server@cf7c915` to hold the dated, chronological log of implementation waves and wiki ingests since `matter-rs-server@9af34c6`.
