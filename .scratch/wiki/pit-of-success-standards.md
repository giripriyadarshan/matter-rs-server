# Pit-of-Success Coding Standards

On 2026-11-09, at `matter-rs-server@9af34c6` (building on `/home/gp/Projects/matter-rs` at `matter-rs@5ab1ecc`), the repository adopted [CODING_STANDARDS.md](../../CODING_STANDARDS.md) at the repository root to enforce domain vocabulary, workspace-wide compiler and Clippy lints, constrained `#[serde(try_from = "Raw...")]` + `#[serde(deny_unknown_fields)]` wire and configuration types, point-in-time diagnostic snapshots, and deterministic in-process testing across `rs-matter-ws-client`, `rs-matter-ws-controller`, and `matter-rs-server`. See the [Wiki Index](index.md), [Architecture Baseline](architecture-baseline.md), [Codebase Audit (2026-11-09)](audit-2026-11-09.md), [Chief-of-Staff Schedules](schedules.md), [User Preferences](user-preferences.md), [GLOSSARY.md](../../GLOSSARY.md), and [spec.md](../matter-rs-server/spec.md).

On 2026-11-09, at `matter-rs-server@04dcfb9` (superseding the 15-boundary-struct count at `matter-rs-server@f6071cf` and building on `matter-rs-server@9af34c6` and `matter-rs@5ab1ecc`), Schedule 1-4 guardrail hardening expanded `crates/rs-matter-ws-client/tests/repo_guardrails.rs` to verify all 17 `#[serde(try_from = "Raw...")]` + `#[serde(deny_unknown_fields)]` boundary structs (`ServerInfoMessage`, `CommandMessage`, `SuccessResultMessage`, `ErrorResultMessage`, `MatterNodeData`, `BleHelloMessage`, `OtaUploadTicket`, `ServerConfigRecord`, `NamedCredentialEntry`, `CliOptions`, `WebSocketSessionSnapshot`, `WebSocketControllerSnapshot`, `BleProxyHubSnapshot`, `OtaUploadRegistrySnapshot`, `ClusterCodecRegistrySnapshot`, `ConfigStorageSnapshot`, and `MatterServerSnapshot`) plus `AttributePath` and `BleBtpFrame`, banned all `let _ =` statements and `.lock().unwrap()` / `.read().unwrap()` / `.write().unwrap()` in `crates/*/src/`, enforced UTF-8 decoding across all text files, aligned [CODING_STANDARDS.md](../../CODING_STANDARDS.md) and [AGENTS.md](../../AGENTS.md), and passed 74 workspace tests.

On 2026-11-09, at `matter-rs-server@ca2c5ea` (building on `matter-rs-server@2c668d0`, `matter-rs-server@04dcfb9`, `matter-rs-server@92386f2`, `matter-rs-server@f6071cf`, `matter-rs-server@9af34c6`, and `matter-rs@5ab1ecc`), Schedule 1-4 audit and remediation hardened `crates/rs-matter-ws-client/tests/repo_guardrails.rs` to verify `impl {Struct}`, `impl TryFrom<Raw{Struct}>`, `pub fn validate(`, and `pub fn try_new` across all 19 constrained types defined in [CODING_STANDARDS.md](../../CODING_STANDARDS.md) Section 3.1 (the 17 `#[serde(try_from = "Raw...")]` + `#[serde(deny_unknown_fields)]` boundary structs comprising 10 domain structs plus all 7 snapshot structs, alongside `AttributePath` and `BleBtpFrame`) as well as all 6 canonical `diagnostic_snapshot(&self)` method signatures and SHA-256 payload redaction in `WebSocketSessionSnapshot::in_flight_dedup_keys` across 80 passing workspace tests (`77` integration tests across 9 suites plus `3` unit tests).

On 2026-11-10, across `matter-rs-server@f64c24d` through `matter-rs-server@7417a0d` (Phase 1 of the [Shared Dependency Major Upgrades](../dependency-major-upgrades/spec.md), built over `matter-rs-server@d909e52` and upstream `matter-rs@d7d3ae3`), the dependency policy of [ADR-0005](../../docs/adr/0005-dependency-policy-upstream-lockstep-tls-and-compat-fixtures.md) became Pit-of-Success mechanisms: six pure-checker dependency guardrails proven by 18 permanent `bite_` tests, a rule that format expectations are known answers checked against independent sources, the typed `OutboundHttpClientError`, and an outbound HTTP client factory that became the only way to obtain a client. Section 8 below records them as [CODING_STANDARDS.md](../../CODING_STANDARDS.md) Sections 2, 5, 6, and 7 stated them at `matter-rs-server@8781a50`, with 139 passing workspace tests (135 integration tests across 15 suites plus 4 unit tests), superseding the 81-test count recorded in Section 7 at `matter-rs-server@cf7c915`.

On 2026-11-10, across `matter-rs-server@faa3f94` through `matter-rs-server@0cd4a54` (Waves 3 and 4 over `matter-rs-server@7417a0d` and upstream `matter-rs@d7d3ae3`), the known-answer rule of Section 8 kept finding defects, two typed errors replaced silent fallbacks while `ThreadDiagError` joined the typed-error list, and the never-silent rule of the HTTP client factory spread to credentials, the Controller store, migrated values, and diagnostic snapshots; Section 9 below records them as [CODING_STANDARDS.md](../../CODING_STANDARDS.md) and the ADR amendments stated them at `matter-rs-server@735306b`, with 158 passing workspace tests (154 integration tests across 18 suites plus 4 unit tests), superseding the 139-test count recorded in Section 8.

On 2026-11-10, across `matter-rs-server@21e7589` through `matter-rs-server@7e19d60` (Wave 5 over `matter-rs-server@794b968`, verified against a pinned clone of upstream `matter-rs@d7d3ae3`), four new guardrails, each a pure checker proven by permanent `bite_` tests under the Guardrail Design Rule of Section 8, and three constrained helpers made recurring mistakes fail loudly or impossible to write; Section 10 below records them as [CODING_STANDARDS.md](../../CODING_STANDARDS.md) Sections 3, 5, and 7, [AGENTS.md](../../AGENTS.md), and the ADR amendments stated them at `matter-rs-server@36c6997`, together with the docs identifier guardrail that ticket 45 proposed at `matter-rs-server@d263508`, with 208 passing workspace tests (204 integration tests across 23 suites plus 4 unit tests), superseding the 158-test count recorded in Section 9.

On 2026-11-11, across `matter-rs-server@d9f9df8` through `matter-rs-server@5c7d5a2` (Wave 6 over `matter-rs-server@ac9937e`, each commit verified alone against a pinned clone of upstream `matter-rs@438b937`), the docs citation guardrail of ticket 45 and the wiki page budget and split checks of ticket 46 joined Schedule 1, ticket 44 carried the no-duplication harness guardrail to both crates' suites, every `MatterNodeData` that `/ws` served came to be built through `MatterNodeData::try_new`, Test Nodes included, and the review remediation replaced strings, booleans, and untyped errors with typed enums and errors and removed handler methods that only tests called; Section 11 below, written on [Pit-of-Success Coding Standards (2026-11-11)](pit-of-success-standards-2026-11-11.md), records them as [CODING_STANDARDS.md](../../CODING_STANDARDS.md) Sections 1, 3, 4, 5, and 7, [AGENTS.md](../../AGENTS.md), and the ADR amendments stated them at `matter-rs-server@30e6dbe`, with the gaps that tickets 48, 51, 52, and 53 hold and 272 passing workspace tests (268 integration tests across 30 suites plus 4 unit tests), superseding the 208-test count recorded in Section 10.

## 1. Strict `GLOSSARY.md` Vocabulary Enforcement (`matter-rs-server@9af34c6`)

On 2026-11-11, as of `matter-rs-server@ac9937e`, this section moved verbatim to [Pit-of-Success Coding Standards (2026-11-09, Part 1)](pit-of-success-standards-2026-11-09-1.md).

## 2. Workspace Lints, Panic-Free Production Code, and Typography Invariant (`matter-rs-server@9af34c6`)

On 2026-11-11, as of `matter-rs-server@ac9937e`, this section moved verbatim to [Pit-of-Success Coding Standards (2026-11-09, Part 1)](pit-of-success-standards-2026-11-09-1.md).

## 3. Constrained APIs and `#[serde(try_from = "Raw...")]` Boundary Types (`ADR-0001` through `ADR-0004`, `matter-rs-server@9af34c6`)

On 2026-11-11, as of `matter-rs-server@ac9937e`, this section moved verbatim to [Pit-of-Success Coding Standards (2026-11-09, Part 1)](pit-of-success-standards-2026-11-09-1.md).

## 4. Point-in-Time Diagnostic Snapshots and Primary Testing Seam (`matter-rs-server@9af34c6`)

On 2026-11-11, as of `matter-rs-server@ac9937e`, this section moved verbatim to [Pit-of-Success Coding Standards (2026-11-09, Part 1)](pit-of-success-standards-2026-11-09-1.md).

## 5. Completed Implementation Audit and Dual-Axis Review Remediation (`matter-rs-server@f6071cf` over `matter-rs@5ab1ecc`)

On 2026-11-11, as of `matter-rs-server@ac9937e`, this section moved verbatim to [Pit-of-Success Coding Standards (2026-11-09, Part 1)](pit-of-success-standards-2026-11-09-1.md).

## 6. Schedule 1-4 Guardrail Hardening and Pit-of-Success Remediation (matter-rs-server@04dcfb9 over matter-rs@5ab1ecc)

On 2026-11-11, as of `matter-rs-server@ac9937e`, this section moved verbatim to [Pit-of-Success Coding Standards (2026-11-09, Part 2)](pit-of-success-standards-2026-11-09-2.md).

## 7. Rust 2024 Edition, MSRV, and Toolchain Guardrails (`matter-rs-server@cf7c915` over `matter-rs@8c40f5e`)

On 2026-11-11, as of `matter-rs-server@ac9937e`, this section moved verbatim to [Pit-of-Success Coding Standards (2026-11-09, Part 2)](pit-of-success-standards-2026-11-09-2.md).

## 8. Dependency Guardrails, Known Answers, and the HTTP Client Factory (`matter-rs-server@f64c24d` to `matter-rs-server@7417a0d` over `matter-rs@d7d3ae3`)

On 2026-11-11, as of `matter-rs-server@ac9937e`, this section moved verbatim to [Pit-of-Success Coding Standards (2026-11-10, Part 1)](pit-of-success-standards-2026-11-10-1.md).

## 9. Known Answers at Work, New Typed Errors, and Never-Silent Rules (`matter-rs-server@faa3f94` to `matter-rs-server@0cd4a54` over `matter-rs@d7d3ae3`)

On 2026-11-11, as of `matter-rs-server@ac9937e`, this section moved verbatim to [Pit-of-Success Coding Standards (2026-11-10, Part 2)](pit-of-success-standards-2026-11-10-2.md).

## 10. Wave 5 Guardrails, Constrained Helpers, and a Proposed Docs Guardrail (`matter-rs-server@21e7589` to `matter-rs-server@d263508` over `matter-rs@d7d3ae3`)

On 2026-11-11, as of `matter-rs-server@ac9937e`, this section moved verbatim to [Pit-of-Success Coding Standards (2026-11-10, Part 3)](pit-of-success-standards-2026-11-10-3.md).

## 11. Wave 6 Guardrails, Validated Node Data, Typed Enums and Errors, and Open Gaps (`matter-rs-server@d9f9df8` to `matter-rs-server@5c7d5a2` over `matter-rs@438b937`)

On 2026-11-11, over base `matter-rs-server@30e6dbe`, this section was written directly to [Pit-of-Success Coding Standards (2026-11-11)](pit-of-success-standards-2026-11-11.md) instead of this hub, following the page budget that ticket 46 set at `matter-rs-server@b5a4779`.
