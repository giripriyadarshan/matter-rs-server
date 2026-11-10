# Compatibility Fixtures (`fixtures/compat/`)

Committed known-answer fixtures for the persisted and wire formats that the shared crypto, encoding, and HTTP dependencies produce or consume. Together with the literal vectors in the compatibility test suites they form the compatibility contract of [ADR-0005](../../docs/adr/0005-dependency-policy-upstream-lockstep-tls-and-compat-fixtures.md) and Implementation Decisions 6 and 8 of [Shared Dependency Major Upgrades](../../.scratch/dependency-major-upgrades/spec.md): every dependency change must pass every set unchanged.

## Rules for Every Set

1. **Synthetic only.** Keys, certificates, seal keys, credentials, and firmware images are generated for the fixture or are dummy values. Never commit a real secret, a real credential, or data taken from a real device or deployment.
2. **Never regenerated in a change that changes a dependency version.** A change that edits `Cargo.lock` or any dependency version must not touch `fixtures/compat/`, so fixture changes and `Cargo.lock` changes always land in separate commits. A set that fails after a dependency change has caught a format drift: the drift blocks the change, and it is never resolved by refreshing the fixture or by migrating data. If a set must change for another reason, change it in a commit of its own with no dependency change, and update its `SHA256SUMS` and provenance.
3. **Pinned by digest.** Each set directory `fixtures/compat/<set>/` has a `SHA256SUMS` file in `sha256sum` format, with paths relative to the set directory, listing every file in the set except `SHA256SUMS` and `README.md`. Guardrail 6 of [ticket 02](../../.scratch/dependency-major-upgrades/issues/02-dependency-guardrails-with-bite-tests.md), `dependency_compat_fixtures_pinned_and_never_changed_with_lockfile` in `crates/rs-matter-ws-client/tests/dependency_guardrails.rs`, checks every digest, rejects unlisted, missing, or extra entries, and fails on any commit that changes both `Cargo.lock` and a path under `fixtures/compat/`.
4. **Provenance recorded.** Each set's `README.md` records its provenance: the generator (the ignored test that produced the files), the commit it ran at, and the date, plus how the expected values were derived or checked independently of the code under test.
5. **Never expire.** Certificates use the Matter "no well-defined expiration" validity (not-after `0`), so no set turns into a time bomb.
6. **Read-only for tests.** Tests copy fixture files into a scratch directory under `target/` and leave `fixtures/` byte-identical. Generators write only under `target/`; a person reviews their output and copies it here.
7. **Expectations are committed bytes.** Expected values live in the set (or as literals in the consuming test) and are never recomputed by the code under test.

## Sets

| Set | Content | Ticket |
|---|---|---|
| `golden-storage/` | A Legacy Data Store (`chip.json` with raw, PKCS#8, and SEC1 keys, and the `<compressed_fabric_id>.json` node file), a `config.json` with sealed default and named Wi-Fi and Thread credentials, the `seal-master.key` in both accepted encodings, and the expected Server Info, Legacy Data Store file name, Fabric certificate keys, credential plaintexts, and migrated attribute JSON. See [`golden-storage/README.md`](golden-storage/README.md). | [04](../../.scratch/dependency-major-upgrades/issues/04-golden-storage-fixtures-and-end-to-end-compat-test.md) |
| `ota/` | A small synthetic `.ota` image and its expected digests, for OTA Upload Ticket checksum validation. See [`ota/README.md`](ota/README.md). | [06](../../.scratch/dependency-major-upgrades/issues/06-wire-format-known-answer-vectors-and-ota-fixture.md) |

## Verification

```sh
(cd fixtures/compat/golden-storage && sha256sum -c SHA256SUMS)
(cd fixtures/compat/ota && sha256sum -c SHA256SUMS)
cargo test -p rs-matter-ws-client --test dependency_guardrails dependency_compat_fixtures_pinned_and_never_changed_with_lockfile
```
