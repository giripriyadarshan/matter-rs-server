# Shared Dependency Major Upgrades (the 10 Crates Behind Latest)

Status: ready-for-agent

## Problem Statement

On 2026-11-09 the first Schedule 5 (Toolchain, Edition, and MSRV Drift Audit) dependency review found 10 crates in the workspace lockfile behind their latest releases: `base64` 0.22.1 (0.23.1 available), `chacha20poly1305` 0.10.1 (0.11.0), `generic-array` 0.14.7 (0.14.9), `getrandom` 0.2.17 (0.4.3), `hkdf` 0.12.4 (0.13.0), `hmac` 0.12.1 (0.13.0), `p256` 0.13.2 (0.14.0), `rand_core` 0.6.4 (0.10.1), `reqwest` 0.12.28 (0.13.5), and `sha2` 0.10.9 (0.11.1). Resolver 3 cannot pick them up on its own because every one is a semver-incompatible release line (or, for `generic-array`, held back by an exact pin in a dependent).

Staying behind has a growing cost: the Matter Server misses fixes, duplicate release lines are already accumulating (both `base64` 0.22 and 0.23 are compiled into the server today), and the eventual jump only gets bigger. But the upgrade is not a mechanical version bump, for five reasons:

1. **These crates sit under persisted and wire formats that users depend on.** Sealed Wi-Fi and Thread credentials, the compressed fabric ID that appears in Server Info and names the Legacy Data Store files, OTA Upload Ticket checksums, `chip.json` migration input, and every base64 field on `/ws` and `/ble` are produced or consumed through these crates. Today no committed known-answer vector exists for any of them: every test generates its expectations with the same crate versions it is testing, so the suite proves self-consistency only and would not notice a format drift.
2. **The same crates are declared by `rs-matter-controller`.** Nine of the 10 are direct dependencies of the upstream path dependency as well. A downstream-only bump would compile two copies of each crypto, encoding, and HTTP stack, and for `reqwest` it would compile two TLS crypto providers into one binary.
3. **Half of our declarations are dead weight.** `rs-matter-ws-controller` declares `chacha20poly1305`, `hkdf`, `hmac`, `p256`, and `rand_core` but never uses them, and `matter-rs-server` declares `sha2` without using it and `base64` only for tests. Upgrading crates we do not use would add risk for no benefit.
4. **`reqwest` 0.13 changes TLS defaults in a way that can break deployments.** It replaces ring plus the bundled Mozilla root set with aws-lc-rs plus the operating system's CA store. On a host or container image without a CA bundle, building an HTTP client then fails, even for plain-HTTP calls such as the Thread Border Router REST probes, and `Client::new()` panics.
5. **Versions are declared separately in each member manifest.** There is no single place to change a version, nothing stops members from drifting apart, and nothing stops a downstream-only major bump.

## Solution

Upgrade in two phases, coordinated with the upstream `rs-matter-controller` workspace.

**Phase 1 (preparation, no version changes, can land immediately):** remove the unused declarations, move test-only crates to dev-dependencies, declare shared versions once in the workspace manifest, add guardrails that keep the dependency graph honest (no unused dependencies, workspace inheritance, lockstep with upstream for shared crates, a single TLS crypto provider, one HTTP client factory), funnel all outbound HTTP client construction through that factory, and commit known-answer fixtures for every persisted and wire format these crates touch, generated with the current versions before anything changes.

**Phase 2 (the bump, gated on upstream):** once the upstream `rs-matter-controller` manifest has moved its shared crates to the new release lines, move this workspace in lockstep: `base64` 0.23, `sha2` 0.11, `getrandom` 0.4, and `reqwest` 0.13 with the aws-lc-rs provider and the bundled Mozilla root set applied explicitly, so behavior in containers is unchanged. The removed crypto crates (`chacha20poly1305`, `hkdf`, `hmac`, `p256`, `rand_core`) reach their latest lines transitively through upstream, and `generic-array` drops out of the graph entirely.

From the user's point of view the result is invisible, which is the point: sealed credentials still unseal, the fabric looks the same to Home Assistant, Legacy Data Store files keep their names, OTA images validate the same way, every base64 value on the wire is byte-identical, the server still starts in images without a CA bundle, and the Schedule 5 review shows none of the 10 crates behind latest (or each remaining exception recorded with the dependent crate that blocks it).

## User Stories

1. As a maintainer, I want every one of the 10 lagging crates brought to its latest release or removed from the dependency graph, so that the workspace stops accumulating an upgrade cliff and picks up upstream fixes.
2. As a maintainer, I want declared-but-unused dependencies removed instead of upgraded, so that the upgrade only touches crates our code actually calls.
3. As a maintainer, I want crates that only tests use declared as dev-dependencies, so that production builds of the Matter Server do not compile them.
4. As a maintainer, I want every external crate used by more than one member declared once in the workspace manifest, so that a version change is a single edit that cannot leave members on different release lines.
5. As an AFK agent, I want a guardrail that fails when a member declares a dependency its sources never reference, so that dead declarations cannot creep back in.
6. As an AFK agent, I want a guardrail that fails when a member declares its own version for a crate the workspace already declares, so that the workspace manifest stays the single source of truth for versions.
7. As a maintainer, I want every crate declared by both this workspace and `rs-matter-controller` to stay on the same semver-compatible release line as upstream, so that the server binary never compiles two copies of the crypto, encoding, or HTTP stacks.
8. As an AFK agent, I want the shared-dependency lockstep enforced by a guardrail whose failure message names the crate, both release lines, and the policy, so that a downstream-only bump or an unfollowed upstream bump is caught at test time instead of in a lockfile review.
9. As an upstream maintainer, I want the downstream workspace to follow my dependency bumps rather than lead them, so that I can upgrade the `rs-matter-controller` crypto stack without fighting duplicate versions downstream.
10. As a security reviewer, I want exactly one rustls crypto provider compiled into the Matter Server, so that TLS behavior is predictable and process-wide provider selection can never fail at runtime.
11. As a Matter Server operator running a minimal container image, I want the server to build its outbound HTTP client without a system CA bundle, so that the image keeps working after the upgrade exactly as it does today.
12. As a Matter Server operator, I want outbound HTTPS to keep trusting the same Mozilla root set as before the upgrade, so that HTTPS lookups neither start failing nor begin trusting different authorities.
13. As a Matter Server operator with a Thread Border Router, I want the REST probes on port 8081 to keep working over plain HTTP after the `reqwest` upgrade, so that Thread diagnostics and network topology Event Notifications continue.
14. As a maintainer, I want every outbound HTTP client created through one factory that returns a typed error, so that client construction can never panic and the TLS policy lives in exactly one place.
15. As a Matter Server operator, I want the Thread diagnostics service to build its HTTP client once and reuse it across probes, so that probes do not repeatedly load trust anchors or rebuild connection pools.
16. As a Home Assistant user, I want Wi-Fi and Thread credentials sealed before the upgrade to unseal after it, so that I never have to re-enter network credentials because of a dependency change.
17. As a Home Assistant user, I want the fabric ID and compressed fabric ID in Server Info to stay identical across the upgrade, so that the integration keeps recognizing the same Fabric.
18. As a Matter Server operator, I want Legacy Data Store files to keep the names derived from the compressed fabric ID, so that write-back keeps updating the same files.
19. As an operator migrating from the Python Matter Server, I want `chip.json` keys in raw, SEC1, and PKCS#8 form to keep parsing, so that first-start migration succeeds on the same inputs as before.
20. As a Matter Server operator, I want PEM certificates in the certificates directory to keep loading, so that offline PAA trust keeps working.
21. As a dashboard user, I want octet-string attribute values encoded byte-for-byte the same on `/ws`, so that clients and stored automations see identical values.
22. As a WebSocket client developer, I want the Cluster Codec Registry to keep accepting the same byte encodings (hex-prefixed, padded and unpadded standard base64, URL-safe base64, JSON byte arrays) and rejecting the same malformed inputs, so that attribute writes behave exactly as before.
23. As a BLE Proxy developer, I want every base64 field on `/ble` to keep its strict, padded standard encoding, so that existing BLE Proxy implementations keep interoperating.
24. As a firmware publisher, I want OTA Upload Ticket checksum validation to produce the same digests, so that images that validated before the upgrade still validate.
25. As a WebSocket client developer, I want the `/ws` and `/ble` HTTP upgrade to keep returning RFC 6455-correct accept headers, so that standard WebSocket clients still connect.
26. As an operator reading diagnostic dumps, I want the hashed InvokeDedupKey redaction in WebSocket Session snapshots to stay stable, so that dumps can be compared across versions.
27. As a maintainer, I want committed known-answer fixtures for every persisted and wire format these crates touch, generated before any version changes, so that the upgrade is checked against independent bytes rather than against itself.
28. As a maintainer, I want fixtures never regenerated in a change that bumps a dependency, so that a format drift cannot be hidden by refreshing expectations.
29. As a maintainer, I want fixture certificates that never expire, so that the golden-storage test cannot turn into a time bomb.
30. As a security reviewer, I want fixtures to contain only synthetic keys and dummy credentials, so that no real secret ever enters the repository.
31. As an AFK agent, I want an end-to-end golden-storage test through the existing `MatterServer` + `MatterWsClient` + `VirtualFabricNetwork` seam, so that persisted compatibility is proven the way an operator experiences it.
32. As an AFK agent, I want one process-level smoke test that runs the server binary with an empty CA environment, so that container behavior is proven without unsafe environment mutation inside the test process.
33. As a maintainer, I want the upgraded dependency closure to stay within `rust-version` 1.92, verified by the MSRV check, so that the declared MSRV remains honest.
34. As a container image packager, I want the build requirements of the new TLS provider documented (a C and C++ compiler, which ring already needed; no CMake, NASM, clang, or Go on Linux), so that image builds do not break unexpectedly.
35. As the Chief of Staff, I want the Schedule 5 dependency review to end with none of the 10 crates behind latest, or with each exception recorded next to the newest dependent crate that blocks it, so that remaining drift is visible and justified.
36. As the Chief of Staff, I want `generic-array`, `rand_core` 0.6, and `getrandom` 0.2 to disappear from the graph once the RustCrypto stack and TLS provider have migrated on both sides, so that obsolete release lines stop showing up in drift reports.
37. As a maintainer, I want the work split into a preparation phase that is safe to land now and a bump phase gated on upstream, so that the hardening is not blocked by cross-repository scheduling.
38. As an upstream maintainer, I want this spec to list what the upstream side has to decide and change, so that the sibling upstream spec starts from verified research.
39. As a contributor, I want the dependency policy written into the coding standards and an ADR, so that future dependency changes follow the same rules without rediscovering them.
40. As a maintainer, I want tests that involve ECDSA to verify signatures instead of pinning signature bytes, so that the RFC 6979 change in the new `p256` cannot cause false failures.
41. As a Matter Server operator, I want this upgrade to change no storage schema or format version and to add no data migration, so that the same storage directory works with the build before and after the upgrade.
42. As a security reviewer, I want the dependency changes to keep secret-handling hygiene at least as strong as today (for example zeroize-on-drop for AEAD key material, which the new `chacha20poly1305` makes opt-in), so that the upgrade does not quietly weaken key handling.
43. As a maintainer, I want the TLS crypto provider and trust-anchor decisions recorded as one cross-repository decision, so that `rs-matter-controller` and this workspace never pull the graph in two directions.
44. As an AFK agent, I want each new guardrail proven to fail under a deliberate violation before it is trusted, so that no check is vacuous.

## Implementation Decisions

### 1. Classification of the 10 Crates

- **Called directly by our code (bumped in Phase 2):** `base64` (about 21 call sites: wire models, the Cluster Codec Registry, BLE Proxy JSON, Camera Stream Session snapshots, Legacy Data Store and certificate-directory loading, the WebSocket upgrade handshake), `sha2` (3 `Sha256::digest` sites: the deterministic WebSocket key in `MatterWsClient`, InvokeDedupKey redaction, topology change hashing), `getrandom` (2 sites: Custom Cluster Poller start-up jitter and OTA Upload Ticket ids), and `reqwest` (the Thread diagnostics service's Thread Border Router REST client, plain HTTP on port 8081).
- **Declared but never used (removed in Phase 1):** `chacha20poly1305`, `hkdf`, `hmac`, `p256`, and `rand_core` in `rs-matter-ws-controller`, plus `sha2` in `matter-rs-server`. Our crates reach the sealing, key-derivation, and P-256 behavior only through `rs-matter-controller`'s byte-array facades (`AeadSecretSeal`, `generate_p256_keypair`, `public_key_from_secret`, `derive_compressed_fabric_id`, `compute_key_identifier`, `compute_ota_digest`).
- **Test-only (moved to dev-dependencies in Phase 1):** `base64` in `matter-rs-server`.
- **Transitive only:** `generic-array` (held at 0.14.7 by an exact `=0.14.7` requirement in `crypto-common` 0.1.7, the newest 0.1 release). The new RustCrypto lines use `hybrid-array` instead, so `generic-array` leaves the graph once both workspaces have migrated. After Phase 1, the five removed crypto crates are also transitive only and reach their latest lines when upstream bumps them.
- No type or trait from any of the 10 crates crosses the `rs-matter-controller` public API (none of its function signatures mention them and it re-exports none), and none of our crates exposes them either. The upgrade therefore needs no API change on either side of the boundary.

### 2. Upstream-First Lockstep for Shared Crates

- A crate is *shared* when both this workspace and the `rs-matter-controller` package declare it directly. Shared crates stay on the same semver-compatible release line on both sides (same major version from 1.0 on, same minor version below 1.0). This extends the edition and MSRV lockstep recorded in the 2026-11-09 amendment to ADR-0001 and the 2026-11-09 Schedule 5 decision that major upgrades of the shared stack are upstream-first.
- Rationale: there is no type-level coupling, so a mixed graph would compile, but it would build two copies of each shared stack, and for `reqwest` two TLS crypto providers whose rustls features unify into one crate. Upstream-first also respects the strict downstream-consumer rule: this repository never modifies `rs-matter-controller`.
- Sequencing: Phase 2 starts only after the upstream manifest declares the new release lines. The upstream change is tracked in the upstream repository's own tracker, not here. When upstream moves first, this workspace's lockstep guardrail fails until Phase 2 lands. That is the intended forcing function, so the two changes should be scheduled back to back.
- Groups that must move together (a mixed set resolves but fails to compile at use sites): `sha2` 0.11 with `hmac` 0.13 and `hkdf` 0.13 (all on `digest` 0.11); `p256` 0.14 with `rand_core` 0.10 and `sha2` 0.11; `getrandom` 0.4 with `rand_core` 0.10; `chacha20poly1305` 0.11 is self-contained.
- Crates that only this workspace declares (for example the new trust-anchor crate in Decision 5) are not constrained by lockstep.

### 3. Phase 1: Manifest Hygiene and Single Source of Truth

- Every external crate used by more than one workspace member is declared once in the root `[workspace.dependencies]` table. Members reference it with `workspace = true` and may add features but never a version. This mirrors how the edition and `rust-version` are already declared only once.
- Remove the unused declarations listed in Decision 1. Introduce `[dev-dependencies]` where a crate is only used by tests.
- `Cargo.lock` may lose packages in this phase but must gain none, and the resolved versions of everything that remains are unchanged.

### 4. Phase 1: Guardrails

New checks in the repository guardrail suite. Each discovers members through `cargo metadata`, like the existing toolchain guardrail, and each is proven with deliberate-violation bite tests before it is trusted:

- **No unused direct dependencies:** every `[dependencies]` entry of a member is referenced from that member's non-test sources, every `[dev-dependencies]` entry is referenced from its tests, and a crate referenced only from tests must not sit in `[dependencies]`. Hyphenated package names are matched by their underscore crate names, and renamed dependencies by the name in use.
- **Workspace inheritance:** a member never declares its own version for a crate that `[workspace.dependencies]` declares, and every crate used by more than one member is declared there.
- **Shared-dependency lockstep:** for every crate that this workspace and the `rs-matter-controller` package both declare directly, both requirements select the same semver-compatible release line. The failure message names the crate, both lines, this spec, and the ADR that records the policy. It fails loudly if the upstream manifest cannot be resolved.
- **Single TLS crypto provider:** the resolved dependency graph of the workspace contains at most one of `ring` and `aws-lc-rs`. Before Phase 2 that one is `ring`; after Phase 2 it is `aws-lc-rs`.
- **One HTTP client factory:** outside the factory module, production sources never construct a `reqwest` client directly (no `Client::new`, `Client::builder`, or `ClientBuilder`).

### 5. Phase 1 and Phase 2: Outbound HTTP Client Factory and TLS Policy

- Phase 1 introduces one HTTP client factory in `rs-matter-ws-controller`. It is the only place a `reqwest` client is built and returns a typed error instead of panicking. The Thread diagnostics service holds one client per service instance, sets timeouts per request, and reuses the client across Thread Border Router probes instead of building one per probe.
- Phase 2 configures the factory with `reqwest` 0.13, `default-features = false`, and only the features our code needs (`json` plus `rustls`; add `stream` only if a call site uses response streaming).
- **Crypto provider:** aws-lc-rs, the provider `reqwest` 0.13 selects with its `rustls` feature. It needs no process-wide provider installation, which removes the panic path of the `rustls-no-provider` alternative. On Linux the build needs a C and C++ compiler (ring already did) and no CMake, NASM, clang, bindgen, or Go.
- **Trust anchors:** the bundled Mozilla root set from `webpki-root-certs`, applied with `tls_certs_only`. That keeps the exact trust set the `rustls-tls` feature provided before the upgrade and never consults the platform verifier or the system CA store. As a result, client construction cannot fail on hosts or images without a CA bundle, even for plain HTTP. Adding a merge with system roots would be a deliberate future change, not part of this spec.
- The crypto provider is a graph-wide decision, because Cargo unifies features across every crate in the binary. The upstream `rs-matter-controller` HTTP clients (the DCL transport and OTA downloads) must therefore select the same provider. The trust-anchor policy is configured per client at runtime, and upstream is recommended to adopt the same Mozilla root set for the same container-compatibility reasons.

### 6. Phase 1: Known-Answer Fixtures

Before any version changes, commit fixture files generated by the current build and the expected outputs derived from them. Fixtures are read-only inputs: tests copy them into a scratch storage directory before starting a Matter Server, so the committed files are never mutated. They contain only synthetic keys and dummy credentials. Certificates in them use the Matter "no well-defined expiration" validity, so fixtures never expire. Fixtures must not be regenerated in any change that also changes a dependency version.

The fixture set covers:

- **Golden storage directory:**
  - a Legacy Data Store `chip.json` whose keys appear in raw, SEC1, and PKCS#8 form (the PKCS#8 path has no test today);
  - the matching `<compressed_fabric_id>.json` node file;
  - a `config.json` holding sealed default and named Wi-Fi and Thread credentials;
  - the `seal-master.key` used to seal them, in both accepted encodings (32 raw bytes and 64 hex characters).
  - The controller database is not committed (the repository ignores redb files); first-start migration produces it at test time.
- **Expected values:**
  - the plaintext of each sealed credential;
  - the fabric ID and compressed fabric ID;
  - the Legacy Data Store file name;
  - the JSON of selected migrated attribute values, including octet strings.
- **Compressed fabric ID:** the Matter Core Specification's published compressed fabric identifier example.
- **SHA-256:**
  - a small synthetic `.ota` image with its expected OTA digest;
  - a certificate with its expected key identifier;
  - a fixed `device_command` payload with its expected redacted InvokeDedupKey digest.
- **base64:**
  - literal vectors for every Cluster Codec Registry encode path, and for the full decode fallback chain (`hex:` prefix, padded and unpadded standard alphabet, padded and unpadded URL-safe alphabet, JSON byte arrays), including the inputs it must reject;
  - literal vectors for strict standard decoding on `/ble` and in `chip.json`, including rejection of unpadded input.
- **WebSocket handshake:** the RFC 6455 example key and its expected accept value.

### 7. Phase 2: The Bump

- Move the shared crates in lockstep with upstream: `base64` 0.23, `sha2` 0.11, `getrandom` 0.4, `reqwest` 0.13, all declared once in `[workspace.dependencies]`. The removed crypto crates follow transitively through upstream.
- Expected call-site changes:
  - `getrandom::getrandom` becomes `getrandom::fill`;
  - digests become `hybrid-array` arrays (hex-encode through the byte-slice view and never rely on `{:x}` formatting);
  - match on the `base64` 0.23 decode error shape only if a call site inspects it (encoded output and decode acceptance are unchanged for every alphabet we use);
  - `reqwest` 0.13 renames its TLS builder methods (`tls_certs_only` and related).
- MSRV: every target release and its transitive closure declares `rust-version` 1.88 or lower, so `rust-version` stays 1.92. The MSRV check is required because the manifests change.
- `base64` 0.23's default `simd-unsafe` feature cannot be disabled while `reqwest` 0.13 and `hyper-util` are in the graph. That is acceptable, because `unsafe_code = "forbid"` governs our crates, not our dependencies.

### 8. Compatibility Contract and Definition of Done

- Byte-identical across the upgrade:
  - the sealed-credential envelope (`chacha20poly1305-v1`, keyed directly by `seal-master.key`, random 12-byte nonce stored in its own field, context string as associated data), readable in both directions with no migration;
  - the compressed fabric ID (HKDF-SHA256) and therefore Legacy Data Store file names and Server Info;
  - OTA digests and certificate key identifiers;
  - every base64 alphabet and padding choice on `/ws`, on `/ble`, and in `chip.json`;
  - the RFC 6455 accept computation;
  - InvokeDedupKey redaction digests.
- Known, acceptable deltas in the new RustCrypto lines:
  - SEC1 private-key DER produced by the new `p256` embeds the curve OID. Old DER still parses, and the hand-rolled `chip.json` key reader must accept both forms.
  - RFC 6979 changes roughly 1 in 2^32 deterministic ECDSA signatures (still valid), so tests verify signatures and never pin signature bytes.
- No storage schema or format version changes. Any drift a fixture detects blocks the upgrade; it is never resolved by migrating data or refreshing a fixture.
- Done means all of the following:
  - `cargo update --dry-run --verbose` lists none of the 10 crates as behind latest, except entries in an exceptions table recorded in the Schedule 5 drift log, each naming the newest dependent crate whose latest release still requires the older line (for example `ring` 0.17.14 still requires `getrandom` 0.2, so if `ring` stays in the graph, `getrandom` 0.2 stays with it);
  - no shared crate appears in two semver-incompatible lines because of this workspace;
  - `cargo test --workspace`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo fmt --all -- --check`, and `cargo +1.92 check --workspace --all-targets --locked` all pass;
  - every Phase 1 fixture passes unchanged.

### 9. Documentation and Decision Records

- Record the dependency policy in a new ADR (shared-dependency lockstep with upstream, the single TLS crypto provider, the Mozilla trust-anchor policy for outbound HTTP, and fixtures as the compatibility contract). Follow the repository's ADR conventions, and cross-link it from ADR-0001's toolchain amendment.
- Add a dependency-policy section to `CODING_STANDARDS.md`: workspace dependencies as the single source of truth, no unused or misplaced dependencies, lockstep for shared crates, the HTTP client factory as the only constructor, and no fixture regeneration alongside a dependency bump. List the new guardrails among those Section 5 enforces.
- Extend the Schedule 5 entry in `AGENTS.md` and the wiki schedules page: the dependency review also checks the shared-crate lockstep with upstream and records exceptions with their blocking dependents.
- Document the build requirement of the TLS provider (C and C++ compiler) and the absence of any runtime CA-bundle requirement in the deployment notes of the Matter Server.

## Testing Decisions

### What Makes a Good Test

- Tests exercise external behavior through public interfaces: what a WebSocket Session, a BLE Proxy, an HTTP client, or a restarted Matter Server observes. They never test which crate or function produced the bytes.
- Compatibility is proven against committed bytes produced before the change, never against values computed by the code under test. A fixture is never regenerated in a change that also bumps a dependency.
- ECDSA results are verified, never pinned. Time is never a hidden input: fixtures do not expire.
- Tests never mutate process environment variables, because `std::env::set_var` is `unsafe` in edition 2024 and `unsafe_code` is forbidden. Environment-dependent behavior is tested by running a child process with an explicit environment.
- Every new guardrail ships with at least one deliberate-violation bite test showing that it fails with a clear message, following the toolchain guardrail's precedent.

### Seams

- **Primary seam (existing): `MatterServer` + `MatterWsClient` + `VirtualFabricNetwork`.** One golden-storage end-to-end test starts a Matter Server on a scratch copy of the committed golden storage directory and asserts, through WebSocket Sessions and HTTP:
  - Server Info carries the expected fabric ID, compressed fabric ID, and credential readiness flags (which require unsealing);
  - the migrated Commissioned Nodes and their attribute values match the committed expected JSON byte for byte, including octet strings;
  - the Legacy Data Store file keeps its expected name after write-back;
  - an OTA Upload Ticket upload of the committed `.ota` image validates with the expected digest;
  - a raw HTTP upgrade to `/ws` with the RFC 6455 example key returns the expected accept value;
  - an attribute write that sends each base64 variant decodes to the expected bytes or is rejected exactly as committed.
  
  `/ble` base64 vectors run through the existing BLE Proxy harness at the same seam.
- **Existing module-level suites, only where the primary seam cannot observe the property:**
  - `ConfigStorage` unsealing the committed sealed credentials to their exact plaintext, which is deliberately redacted on the wire;
  - the Cluster Codec Registry vector table, where the case count makes the module suite the clearer home;
  - the compressed fabric ID and key identifier examples through the public upstream facades.
- **One new process-level smoke test:** run the built `matter-server` binary as a child process. Point `SSL_CERT_FILE` at an empty file and `SSL_CERT_DIR` at an empty directory (set with the child's environment, never the test process's), and point the server at a mock Thread Border Router REST endpoint. The test asserts that the server starts and a Thread diagnostics refresh succeeds over plain HTTP. This is the only way to prove there is no system CA dependency without unsafe code, and it is the only new seam.
- **Repository guardrail suite (existing):** the five guardrails in Decision 4, each with bite tests.

### Modules to Be Tested

- `ConfigStorage` and the sealed-credential path through `AeadSecretSeal`;
- `LegacyDataLoader`, `LegacyDataInjector`, and `LegacyDataWriter`;
- the certificate-directory loader;
- `OtaUploadRegistry` and the OTA upload handler;
- the Cluster Codec Registry;
- the BLE Proxy JSON codec;
- the WebSocket upgrade handshake shared by `/ws` and `/ble`;
- WebSocket Session InvokeDedupKey redaction;
- the Thread diagnostics service with the new HTTP client factory;
- the Camera Stream Session snapshot encoding;
- the repository guardrail suite.

### Prior Art

- The end-to-end suite for the Matter Server, which already drives `MatterServer` + `MatterWsClient` + `VirtualFabricNetwork` in process.
- The config, legacy, and loaders suite, which already builds `chip.json` inputs and exercises first-start migration.
- The BLE Proxy and OTA upload suite, which already speaks `/ble` and uploads through OTA Upload Tickets.
- The codec and custom clusters suite, for vector-style Cluster Codec Registry cases.
- The Thread, Test Node, and camera services suite, which already serves a mock Thread Border Router REST API on port 8081.
- The repository guardrail suite, whose toolchain guardrail already resolves members and the upstream manifest through `cargo metadata` and was hardened with deliberate-violation bite tests.
- No committed fixtures existed before this spec. The golden storage directory is the first.

## Out of Scope

- Any change to `rs-matter-controller` or anything else in the upstream repository. The upstream half of the lockstep (bumping its shared crates, migrating its 11 `getrandom` call sites, the RustCrypto API changes behind its facades, its HTTP clients' provider and trust anchors) is specified and tracked in the upstream tracker.
- Dependencies other than these 10, and routine semver-compatible updates, which Schedule 5 keeps handling.
- Changing any persisted or wire format, adding a storage migration, or bumping a format version.
- Switching to native-tls or OpenSSL, FIPS mode, HTTP/3, or merging the system CA store into the trust anchors.
- Adopting `project-chip/rs-matter` as a dependency. That is being explored upstream and may constrain these release lines; see Further Notes.
- Disabling `base64`'s `simd-unsafe` feature, which the graph forces on.
- Pinning or comparing exact ECDSA signature bytes.

## Further Notes

- **Evidence base.** This spec was written on 2026-11-10 against `matter-rs-server@10fa697` and `matter-rs@1bcde5e`. The research notes are:
  - [dependency usage and boundary survey](research/dep-usage-survey.md): call sites, the boundary classification, persisted and wire formats, and graph facts;
  - [RustCrypto and rand-family research](research/crypto-stack-research.md): finality, MSRV closure, breaking changes, must-move-together groups, byte compatibility, and `generic-array`;
  - [base64 and reqwest research](research/base64-reqwest-research.md): MSRV, feature recipes, TLS defaults, build environment, and output compatibility.
- **The baseline** is recorded in the Schedule 5 drift log of the wiki page [Toolchain, Edition, and MSRV](../wiki/toolchain-and-edition.md).
- **Inputs for the sibling upstream spec**, verified in the research above:
  - `rs-matter-controller` also declares `rand_core` without using it;
  - `chacha20poly1305` 0.11 makes zeroize-on-drop opt-in, so the upstream seal should enable it to keep key hygiene;
  - its 11 `getrandom` call sites become `fill`;
  - `p256` 0.14 renames `EncodedPoint` to `Sec1Point` and removes `VerifyingKey::to_encoded_point`;
  - `hmac` 0.13 needs `KeyInit` in scope for `new_from_slice`;
  - `Key::from_slice` and similar GenericArray conversions are deprecated and panic on length mismatch, so length-checked conversions are needed;
  - its DCL transport must select the same crypto provider as Decision 5 and should adopt the same Mozilla trust anchors.
- **Upstream coordination risk:** on 2026-11-10 another upstream effort (`matter-js-parity`) opened tickets to inventory duplicated primitives, to spike a real `rs-matter` git dependency (including its duplicate crypto crate versions and MSRV), to decide the sealing-key lifecycle, and to define the persisted-state migration contract. If upstream adopts `rs-matter`, its RustCrypto versions may hold some release lines back; this spec's exceptions table is where that would be recorded. The sealing-key and persisted-state decisions must keep the compatibility contract in Decision 8, or explicitly supersede it.
- **Suggested ticket slices**, each independently verifiable:
  1. manifest hygiene and `[workspace.dependencies]`;
  2. the five guardrails with bite tests;
  3. the HTTP client factory and Thread diagnostics client reuse;
  4. golden fixtures and the end-to-end golden-storage test;
  5. the process-level empty-CA smoke test;
  6. the ADR, coding standards, and Schedule 5 documentation;
  7. the Phase 2 bump, blocked by the upstream manifest change and by slices 1 through 5.
