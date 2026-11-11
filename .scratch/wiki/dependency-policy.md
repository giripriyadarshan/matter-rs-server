# Dependency Policy and Upgrades

On 2026-11-10, over base `matter-rs-server@1cd4f82`, this page was created to hold the dependency policy and major-upgrade history of the 3-crate `matter-rs-server` workspace (`rs-matter-ws-client`, `rs-matter-ws-controller`, and `matter-rs-server`), starting with the [Shared Dependency Major Upgrades](../dependency-major-upgrades/spec.md) spec that `matter-rs-server@1cd4f82` committed at `Status: ready-for-agent` for the 10 crates the first Schedule 5 dependency review had found behind latest. The page was written to summarize the spec's decisions with section references and to link it rather than repeat it; see also [Toolchain, Edition, and MSRV](toolchain-and-edition.md) (whose Schedule 5 Drift Log holds the baseline), [Chief-of-Staff Schedules](schedules.md), [Pit-of-Success Coding Standards](pit-of-success-standards.md), [Architecture Baseline](architecture-baseline.md), and the [Wiki Index](index.md).

On 2026-11-10, `matter-rs-server@1cd4f82` also committed the three research notes behind the spec under `.scratch/dependency-major-upgrades/research/`: the [Dependency Usage Survey](../dependency-major-upgrades/research/dep-usage-survey.md) (call sites, the boundary classification, persisted and wire formats, and graph facts, surveyed read-only at `matter-rs-server@10fa697` over upstream `matter-rs@1bcde5e`), the [RustCrypto and rand-family Upgrade Research](../dependency-major-upgrades/research/crypto-stack-research.md) (finality, the MSRV closure, breaking changes, must-move-together groups, byte compatibility, and `generic-array`), and the [base64 0.23 and reqwest 0.13 Upgrade Research](../dependency-major-upgrades/research/base64-reqwest-research.md) (MSRV, feature recipes, TLS defaults, the build environment, and output compatibility). The last two were drawn from primary sources such as crates.io, published crate sources, and upstream changelogs, without compiling anything.

On 2026-11-10, the ingest of the Phase 1 wave, which landed over base `matter-rs-server@d909e52` as `matter-rs-server@f64c24d` through `matter-rs-server@7417a0d`, added the Phase 1 Landed section below, extended the Phase 2 gate with what [Phase 2: Shared Dependency Bump](../dependency-major-upgrades/issues/09-phase-2-shared-dependency-bump.md) (ticket 09) recorded, and pointed to [Upstream Coordination](upstream-coordination.md) for the upstream items found on the way; from `matter-rs-server@8781a50` on, the policy itself lived in [ADR-0005](../../docs/adr/0005-dependency-policy-upstream-lockstep-tls-and-compat-fixtures.md) and Section 7 of [`CODING_STANDARDS.md`](../../CODING_STANDARDS.md), which this page links rather than repeats.

## Baseline (`matter-rs-server@2de8e5d`)

On 2026-11-11, as of `matter-rs-server@ac9937e`, this section moved verbatim to [Dependency Policy and Upgrades (2026-11-09)](dependency-policy-2026-11-09.md).

## Classification of the 10 Crates (Implementation Decision 1)

On 2026-11-11, as of `matter-rs-server@ac9937e`, this section moved verbatim to [Dependency Policy and Upgrades (2026-11-10, Part 1)](dependency-policy-2026-11-10-1.md).

## The `rs-matter-controller` API Boundary

On 2026-11-11, as of `matter-rs-server@ac9937e`, this section moved verbatim to [Dependency Policy and Upgrades (2026-11-10, Part 1)](dependency-policy-2026-11-10-1.md).

## Upstream-First Shared-Dependency Lockstep (Implementation Decisions 2 and 3)

On 2026-11-11, as of `matter-rs-server@ac9937e`, this section moved verbatim to [Dependency Policy and Upgrades (2026-11-10, Part 1)](dependency-policy-2026-11-10-1.md).

## TLS Policy for Outbound HTTP (Implementation Decision 5)

On 2026-11-11, as of `matter-rs-server@ac9937e`, this section moved verbatim to [Dependency Policy and Upgrades (2026-11-10, Part 1)](dependency-policy-2026-11-10-1.md).

## Known-Answer Fixtures as the Compatibility Contract (Implementation Decisions 6 and 8)

On 2026-11-11, as of `matter-rs-server@ac9937e`, this section moved verbatim to [Dependency Policy and Upgrades (2026-11-10, Part 1)](dependency-policy-2026-11-10-1.md).

On 2026-11-11, as of `matter-rs-server@30e6dbe`, this section continued on [Dependency Policy and Upgrades (2026-11-11)](dependency-policy-2026-11-11.md), which records the provisional exception for the python-matter-server 8.1.2 set.

## Two Phases and the Phase 2 Gate (Implementation Decisions 3, 7, and 8)

On 2026-11-11, as of `matter-rs-server@ac9937e`, this section moved verbatim to [Dependency Policy and Upgrades (2026-11-10, Part 2)](dependency-policy-2026-11-10-2.md).

On 2026-11-11, as of `matter-rs-server@30e6dbe`, this section continued on [Dependency Policy and Upgrades (2026-11-11)](dependency-policy-2026-11-11.md).

## Planned Guardrails and ADR (Implementation Decisions 4 and 9)

On 2026-11-11, as of `matter-rs-server@ac9937e`, this section moved verbatim to [Dependency Policy and Upgrades (2026-11-10, Part 2)](dependency-policy-2026-11-10-2.md).

## Phase 1 Landed (`matter-rs-server@f64c24d` to `matter-rs-server@7417a0d`)

On 2026-11-11, as of `matter-rs-server@ac9937e`, this section moved verbatim to [Dependency Policy and Upgrades (2026-11-10, Part 3)](dependency-policy-2026-11-10-3.md).

## Upstream Coordination Risk

On 2026-11-11, as of `matter-rs-server@ac9937e`, this section moved verbatim to [Dependency Policy and Upgrades (2026-11-10, Part 4)](dependency-policy-2026-11-10-4.md).

## Process Note

On 2026-11-11, as of `matter-rs-server@ac9937e`, this section moved verbatim to [Dependency Policy and Upgrades (2026-11-10, Part 4)](dependency-policy-2026-11-10-4.md).
