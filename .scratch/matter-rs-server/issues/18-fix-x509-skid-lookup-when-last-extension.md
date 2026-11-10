# Fix the X.509 SubjectKeyIdentifier Lookup When It Is the Last Extension

Status: closed
Type: task
Blocked by: none

Follow [Parallel Work in One Shared Working Tree](../../../docs/agents/parallel-work.md).

## What to build

Found on 2026-11-10 at d909e52 by [upgrade ticket 05](../../dependency-major-upgrades/issues/05-persisted-format-known-answer-vectors.md): `find_x509_skid_extension` (`crates/rs-matter-ws-controller/src/loaders.rs:771-788`) never finds a SubjectKeyIdentifier extension that is the last element of `tbsCertificate`. Counted from its OID, such an extension spans exactly 29 bytes (`06 03 55 1D 0E`, `04 16`, `04 14`, then the 20-byte key identifier), but the outer loop (line 774) stops at index `tbs.len() - 30`, and the inner loop (line 777) would stop at offset 1, one short of the `04 14` at offset 2. `parse_standard_x509_paa_der` then falls back to the derived key identifier, the truncated SHA-256 of the public key (lines 689-692), and `import_certificates_dir` stores the `PaaCertCacheRecord` under it (lines 425-461). A SubjectKeyIdentifier followed by any other extension, as in the connectedhomeip test PAAs (SubjectKeyIdentifier, then AuthorityKeyIdentifier), is found correctly.

Impact on `--certificates-dir` trust: [ADR-0003](../../../docs/adr/0003-config-storage-legacy-python-migration-and-startup-artifact-ingestion.md) (line 31) keys imported PAAs by `subjectKeyIdentifier`. A standard X.509 PAA whose SubjectKeyIdentifier is its last extension (for example a self-signed PAA that omits the AuthorityKeyIdentifier, as RFC 5280 Section 4.2.1.1 allows, or lists it first) is reported as imported and its file is unlinked, but it is cached under the wrong key, so every lookup by its declared SubjectKeyIdentifier misses it. Device attestation uses exactly that key (the PAI's AuthorityKeyIdentifier) both to find the PAA and to set `is_testnet_paa`, so the operator's trust anchor and its `test` or `prod` classification never take effect for devices under that PAA, although the import looks successful. The `.prod.paa.*` upgrade and never-downgrade rules act on the wrong key as well.

Reproduce at d909e52 (commands run with OpenSSL 3.6.5):

```sh
cat > skid-last.cnf <<'EOF'
[req]
distinguished_name = dn
prompt = no
[dn]
CN = SKID-last PAA
[paa]
basicConstraints = critical, CA:TRUE, pathlen:1
keyUsage = critical, keyCertSign, cRLSign
subjectKeyIdentifier = hash
authorityKeyIdentifier = none
EOF
openssl genpkey -algorithm EC -pkeyopt ec_paramgen_curve:P-256 -out paa.key
openssl req -x509 -new -config skid-last.cnf -extensions paa -key paa.key -sha256 \
  -set_serial 0x5C1D -not_after 99991231235959Z -out skid-last.paa.pem
# Declared SubjectKeyIdentifier (the key attestation looks up):
openssl x509 -in skid-last.paa.pem -noout -ext subjectKeyIdentifier
# Derived identifier (the key the loader stores the PAA under instead):
openssl x509 -in skid-last.paa.pem -noout -pubkey | openssl pkey -pubin -outform DER | tail -c 65 | sha256sum | cut -c1-40
```

Put `skid-last.paa.pem` alone in a directory and call `import_certificates_dir(<dir>, &store)` with a `MemoryControllerStore`. The report lists the file as imported and the file is unlinked, yet `store.get_dcl_paa_cert(<declared SKID>)` returns `None` while `store.get_dcl_paa_cert(<derived identifier>)` returns the record. A temporary probe against the real loader saw exactly that on 2026-11-10 (declared `a4cc5382bf1bf4ce44477d033dd9eaf06f3ac53b`, cached under `56aa61c9940c7793ce7361001aa15427bea0ba58`).

Fix it:

- Find the SubjectKeyIdentifier extension wherever it sits among the extensions, including last.
- Change nothing else: certificates without the extension keep the derived key identifier, only a 20-byte key identifier counts, the all-zero rejection stays (lines 700-705), and malformed input still falls back or is rejected without panicking.

## File ownership

- `crates/rs-matter-ws-controller/src/loaders.rs`: only `find_x509_skid_extension` and the key identifier selection in `parse_standard_x509_paa_der` (lines 688-705)
- `crates/rs-matter-ws-controller/tests/config_legacy_and_loaders.rs`: one new test

## Acceptance criteria

- [x] A new test in `config_legacy_and_loaders.rs` writes a literal OpenSSL PEM PAA whose SubjectKeyIdentifier is its last extension (generated as in the reproducer, notAfter `99991231235959Z`) into a scoped directory under `target/test-scratch/`, imports it with `import_certificates_dir` into a `MemoryControllerStore`, and asserts that the record is cached under the declared SubjectKeyIdentifier with the certificate's DER bytes and that nothing is cached under the derived identifier.
- [x] The declared SubjectKeyIdentifier, the derived identifier, and the DER bytes are literals copied from `openssl` and `sha256sum` output, each with a comment saying how, never values computed by the code under test.
- [x] Importing the same certificate again as `<name>.prod.paa.pem` reports `upgraded_to_prod_count == 1` and leaves a `MainNet` record under the declared SubjectKeyIdentifier (the ADR-0003 upgrade rule).
- [x] The test is written first and fails before the fix (paste the failure into Comments).
- [x] `compat_persisted_formats` and `startup_loaders_revocations_paa_certs_and_ota_provider_dir` pass with no change to their files.

## Verification

```sh
cargo test -p rs-matter-ws-controller --test config_legacy_and_loaders --test compat_persisted_formats
cargo clippy -p rs-matter-ws-controller --all-targets -- -D warnings
rustfmt --edition 2024 --check crates/rs-matter-ws-controller/src/loaders.rs crates/rs-matter-ws-controller/tests/config_legacy_and_loaders.rs
```

## Notes

- Why nothing caught this: the existing PAA import test (`config_legacy_and_loaders.rs:786-847`, inside `startup_loaders_revocations_paa_certs_and_ota_provider_dir` at line 741) builds its certificates with upstream `X509DaaCert::encode_der`, a synthetic container with the magic `30 82 44 41` that `parse_and_validate_single_paa_der` hands to `X509DaaCert::parse_der` (`loaders.rs:603-604`), so `parse_standard_x509_paa_der` never sees a real X.509 certificate there. Its first real X.509 inputs are the two PAAs in `crates/rs-matter-ws-controller/tests/compat_persisted_formats.rs` (upgrade ticket 05): one without a SubjectKeyIdentifier and one whose SubjectKeyIdentifier is followed by an AuthorityKeyIdentifier. Both pass at d909e52 and must pass unchanged after the fix.
- Suggested direction, not mandated: walk the `[3]` extensions with the existing `read_der_tlv` (`loaders.rs:718`) and match the SubjectKeyIdentifier by its OID element instead of scanning raw bytes, which also stops matches on the OID bytes inside other fields. Correcting both loop bounds is the minimal alternative.
- Upstream facts (read-only, `matter-rs@d7d3ae3`, `crates/rs-matter-controller`): attestation takes the PAA key identifier from the PAI's AuthorityKeyIdentifier (`src/attestation.rs:196-197`), looks it up at line 220 (`PaaNotFound` at line 227 when no source has it), and sets `is_testnet_paa` from the cached record under the same key (lines 301-303, through `check_dcl_paa_provenance` at 453-467). `CompositePaaTrustStore::lookup_paa` reads the cached PAAs by that key (`src/dcl.rs:1918-1925`). The commissioning flow checks that cache by the same key and bundles the device's own PAA on a miss (`src/commissioning.rs:1087-1097`).
- Startup step 7 runs the import in the background (`crates/matter-rs-server/src/server.rs:782-791`), so a Matter Server start shows no error either.
- Out of scope: SubjectKeyIdentifiers that are not 20 bytes (they keep the derived identifier) and the `X509DaaCert` path.

## Comments

On 2026-11-10, `find_x509_skid_extension` was replaced by a DER walk and one regression test was added. Files changed: `crates/rs-matter-ws-controller/src/loaders.rs` (only `find_x509_skid_extension` and its call in `parse_standard_x509_paa_der`) and `crates/rs-matter-ws-controller/tests/config_legacy_and_loaders.rs` (one new test). No other file changed.

- **Root cause**: the byte scan for `06 03 55 1D 0E` stopped its outer loop at `tbs.len() - 30` and its inner loop one offset short of `04 14`, so a SubjectKeyIdentifier that ends `tbsCertificate` (29 bytes from its OID) was never seen, and `parse_standard_x509_paa_der` fell back to the derived key identifier. The scan also matched those bytes anywhere, for example inside another extension's value.
- **Fix**: `find_x509_skid_extension(tbs, file_str)` now returns `Result<Option<[u8; 20]>, StartupLoaderError>` and walks `tbsCertificate` with the existing `read_der_tlv`: it skips each field by its length to the `[3]` extensions, reads the single Extensions SEQUENCE, matches each Extension by its `extnID` element (exactly `55 1D 0E`), skips an optional `critical` BOOLEAN, and unwraps the `extnValue` OCTET STRING and the key identifier OCTET STRING inside it. Extension position, length form (short, long, or non-minimal long), and optional `tbsCertificate` fields no longer matter. Unchanged: no extension, or a key identifier that is not 20 bytes, returns `None` (derived identifier), and the all-zero rejection stays.
- **Test**: `certificates_dir_caches_paa_under_subject_key_identifier_when_it_is_the_last_extension` writes a literal OpenSSL 3.6.5 PEM PAA made with the reproducer above (SubjectKeyIdentifier last, notAfter `99991231235959Z`) as `skid-last.paa.pem` into a scoped `target/test-scratch/` directory and imports it into a `MemoryControllerStore`. The record is cached as `TestNet` under the declared SubjectKeyIdentifier `fe0a4ba301a7102be223da502155a63454ca32b3` with the OpenSSL DER bytes, and nothing is cached under the derived `21b9746e910e1dddffb63b442627b451ba5ff8a9`. Importing it again as `skid-last.prod.paa.pem` reports `upgraded_to_prod_count == 1` and leaves a `MainNet` record under the declared key. Each literal's comment names the `openssl`, `xxd`, or `sha256sum` command it was copied from (`sha1sum` over the public key agrees with the declared value).
- **Red before the fix**: `cargo test -p rs-matter-ws-controller --test config_legacy_and_loaders certificates_dir_caches_paa_under_subject_key_identifier` failed after the report assertions (one imported file, file unlinked) had passed, which is the ticket's symptom:

  ```text
  test certificates_dir_caches_paa_under_subject_key_identifier_when_it_is_the_last_extension ... FAILED

  thread 'certificates_dir_caches_paa_under_subject_key_identifier_when_it_is_the_last_extension' (956400) panicked at crates/rs-matter-ws-controller/tests/config_legacy_and_loaders.rs:1026:10:
  PAA must be cached under its declared SubjectKeyIdentifier

  test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 6 filtered out; finished in 0.00s
  ```

- **Verification** (after the fix):
  - `cargo test -p rs-matter-ws-controller --test config_legacy_and_loaders --test compat_persisted_formats`: 7 and 7 passed, including the unchanged `startup_loaders_revocations_paa_certs_and_ota_provider_dir` and `certificates_dir_imports_pem_paa_certificates_under_their_key_identifiers` (`compat_persisted_formats.rs` untouched).
  - `cargo clippy -p rs-matter-ws-controller --all-targets -- -D warnings`: clean.
  - `rustfmt --edition 2024 --check` on both files: clean.
  - `cargo test -p rs-matter-ws-client --test repo_guardrails` filtered to `zero_em_or_en_dashes_across_repository`, `zero_panic_macros_unwrap_expect_or_unsafe_in_production_sources`, and `zero_forbidden_glossary_synonyms_in_production_identifiers`: 3 passed.
  - `cargo +1.92 check -p rs-matter-ws-controller --all-targets --locked`: clean.
  - A temporary probe test (removed again, with its scratch files and throwaway keys) imported 13 more certificates. 9 came from OpenSSL: SubjectKeyIdentifier first, middle, last and critical, last behind a 200-byte `nsComment` that forces long-form lengths, as the only extension, followed by an AuthorityKeyIdentifier, last behind a decoy extension whose value holds `06 03 55 1D 0E 04 16 04 14 AB..AB`, that decoy without a SubjectKeyIdentifier, and an 8-byte one. 4 were hand-crafted DER: issuer and subject unique IDs before a last SubjectKeyIdentifier, non-minimal long-form lengths around one, an `extnValue` holding a BIT STRING, and a length that overruns its extension. Each was cached under the key OpenSSL reports, under the derived identifier where expected (no or 8-byte SubjectKeyIdentifier), or rejected and left in place (the two malformed ones). A Python port of the old scan got 7 of the 11 well-formed ones wrong (every SubjectKeyIdentifier-last variant, and both decoys, which it keyed under `abab...`). 21,275 truncated or single-byte-mutated inputs imported without a panic.
- **Deviations**:
  - `ScopedProjectTempDir::new` in this test file writes under `target/test-workspaces/`, so the new test builds a `ScopedProjectTempDir` with a path under `target/test-scratch/` directly (same cleanup on drop) instead of changing the helper that the other tests share.
  - A structure the walk cannot follow (a length that overruns its parent, an extension that is not a SEQUENCE starting with an OID, a SubjectKeyIdentifier `extnValue` that is not one OCTET STRING holding one OCTET STRING) is now rejected and its file left in place, where the old scan could import it under the derived or a decoy key. The ticket allows "falls back or is rejected"; rejecting keeps a mis-keyed import from looking successful.
- **Open questions**:
  - `read_der_tlv` (outside this ticket's ownership) adds `*pos + len` unchecked. On a 32-bit target with overflow checks on (debug builds), a crafted 4-octet length could panic. The outer SEQUENCE could already reach it before this change; `checked_add` would close it.
  - Two lenient edges remain: an invalid certificate that repeats the SubjectKeyIdentifier (RFC 5280 Section 4.2 forbids repeats) uses the first one, and unknown `tbsCertificate` fields are skipped by length instead of rejected. Should either be rejected?

On 2026-11-10, following the Chief of Staff's standards review, the new test now gets its scratch directory from `ScopedProjectTempDir::new("x509-skid-last-extension")`, the suite's helper with its process ID and uniqueness counter, instead of building a `ScopedProjectTempDir` by hand with `remove_dir_all` and `create_dir_all`. This supersedes the first deviation above: the directory now lives under the suite's `target/test-workspaces/`, not the `target/test-scratch/` named in the first acceptance criterion, so the test shares the suite's isolation. Only `config_legacy_and_loaders.rs` changed. `rustfmt --edition 2024 --check` on the file is clean, `cargo test -p rs-matter-ws-controller --test config_legacy_and_loaders --test compat_persisted_formats` passed 7 and 7, `cargo clippy -p rs-matter-ws-controller --all-targets -- -D warnings` is clean, and no scratch directory was left behind.
