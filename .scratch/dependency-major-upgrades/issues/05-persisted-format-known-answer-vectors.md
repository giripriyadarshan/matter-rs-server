# Persisted-Format Known-Answer Vectors

Status: closed
Type: task
Spec: [Shared Dependency Major Upgrades](../spec.md), ID 6 (compressed fabric ID, SHA-256, strict base64 in `chip.json`); US 17, 19, 20, 26, 40

Follow [Parallel Work in One Shared Working Tree](../../../docs/agents/parallel-work.md).

## What to build

A module-level suite with literal vectors inline (temp dirs for any file inputs):

- the compressed fabric ID from the Matter Core Specification's published example, through the upstream facade;
- the certificate key identifier for a literal certificate, plus PEM certificate-directory loading;
- `chip.json` key parsing in raw, SEC1, and PKCS#8 form: assert the derived public keys, and verify ECDSA signatures (never pin signature bytes);
- strict padded standard base64 in `chip.json`: padded input accepted, unpadded input rejected;
- the redacted InvokeDedupKey digest for a fixed `device_command` payload, through whatever public surface reaches it (reuse the harness pattern of `ws_session_and_controller_handler.rs` if needed, without editing that file).

## File ownership

- `crates/rs-matter-ws-controller/tests/compat_persisted_formats.rs` (new)

## Acceptance criteria

- [x] Each vector above has a passing test.
- [x] Every expected literal is derived independently of the code under test (the specification example, or an independent tool such as `sha256sum`, `openssl`, or Python `hashlib`), with a comment saying how.
- [x] No test pins ECDSA signature bytes.
- [x] File inputs live in temp dirs; the suite writes nothing into the repository.

## Verification

```sh
cargo test -p rs-matter-ws-controller --test compat_persisted_formats
cargo clippy -p rs-matter-ws-controller --all-targets -- -D warnings
```

## Notes and decisions

- Formats and existing tests: [survey](../research/dep-usage-survey.md) section 3 (F3 to F6, F8, F14). Byte compatibility and the RFC 6979 delta: [crypto-stack research](../research/crypto-stack-research.md) section 4 and ID 8.
- InvokeDedupKey is reachable through public session-level items (as `in_flight_dedup_keys_redact_payload_with_sha256_digest` shows), so this suite needs no `WebSocketControllerHandler`.
- Temp dirs: the repo convention is a scoped dir under `target/test-scratch/`.
- Not here: golden storage end to end (ticket 04); wire base64, RFC 6455, and OTA (ticket 06).

## Comments

On 2026-11-10, the suite landed as `crates/rs-matter-ws-controller/tests/compat_persisted_formats.rs` (new, 7 tests). No other file changed.

- **Vectors and sources** (each literal's doc comment records how it was derived):
  - `compressed_fabric_id_matches_matter_core_spec_example`: the Matter Core Specification Compressed Fabric Identifier example (fabric ID `0x2906C908D115D362`, expected `0x87E1B004E235A130`) through upstream `derive_compressed_fabric_id`. The bytes match connectedhomeip `TestCompressedFabricIdentifier`, and Python `hmac`/`hashlib` HKDF reproduces the value.
  - `certificate_key_identifier_is_truncated_sha256_of_public_key`: upstream `compute_key_identifier` over the key of a literal OpenSSL certificate; expected value from `sha256sum`.
  - `certificates_dir_imports_pem_paa_certificates_under_their_key_identifiers`: one `.paa.pem` bundle with two OpenSSL PAAs through `import_certificates_dir`. The PAA without SKID is cached under its SHA-256 key identifier. The PAA with SKID then AKID (the connectedhomeip test PAA order) is cached under its declared SKID (OpenSSL output, `sha1sum` agrees) and not under the derived one. DER bytes, subject, and serial are compared with OpenSSL output. Both use notAfter `99991231235959Z`, so nothing expires.
  - `legacy_chip_json_p256_keys_parse_in_raw_sec1_and_pkcs8_form`: four OpenSSL keys through `LegacyDataLoader::load_chip_config`: raw 97-byte, SEC1 with curve OID (`p256` 0.14 layout), SEC1 without curve OID (`p256` 0.13 layout, assembled with Python per RFC 5915), and PKCS#8. Scalars and derived public keys are asserted against OpenSSL and Python `cryptography`. A `sign_p256` signature verifies under OpenSSL's public key (a wrong message fails), and OpenSSL's own signatures (one low-S, three high-S) verify under the parsed keys. No signature bytes are compared.
  - `legacy_chip_json_accepts_padded_standard_base64` and `legacy_chip_json_rejects_unpadded_and_url_safe_base64`: RFC 4648 Section 10 vectors plus `+/+/` decode to exact bytes; the unpadded RFC vectors and URL-safe `-_-_` fail with `LegacyMigrationError::Codec` naming the key. Python `b64decode(validate=True)` agrees.
  - `invoke_dedup_key_redacts_device_command_payload_to_known_sha256_digest`: a fixed `KeySetWrite` payload. The canonical JSON comes from Python `json.dumps(sort_keys=True, separators=(",", ":"))` and the digest from `sha256sum`. Both are asserted on `build_device_command_dedup_key` and in `WebSocketSession::diagnostic_snapshot()` while the invoke is in flight (harness pattern copied; `ws_session_and_controller_handler.rs` untouched).
- **Verification**:
  - `cargo test -p rs-matter-ws-controller --test compat_persisted_formats`: 7 passed, 0 failed.
  - `cargo clippy -p rs-matter-ws-controller --all-targets -- -D warnings`: clean.
  - `rustfmt --edition 2024 --check` on the file: clean. The file is pure ASCII.
  - `cargo +1.92 check -p rs-matter-ws-controller --test compat_persisted_formats --locked`: clean (the file uses `usize::is_multiple_of`, stable since 1.87).
  - A throwaway Python script re-derived every literal straight from the committed file (HKDF, SHA-1 and SHA-256, DER against PEM, key encodings, signature verification, base64, canonical JSON). All matched.
  - Temporary mutations (compressed fabric ID off by one, one digest nibble flipped, a padded value in the rejection list, a corrupted OpenSSL signature) each failed with a clear message. The file was restored byte-identical, and the generation scratch directory under `target/test-scratch/` was deleted.
- **Finding (pre-existing; production code unchanged)**: `find_x509_skid_extension` in `crates/rs-matter-ws-controller/src/loaders.rs` misses a SubjectKeyIdentifier extension that ends `tbsCertificate`. Its outer loop never visits an OID that starts 29 bytes before the end, and its inner loop would stop one offset short of the `04 14` there. Such a certificate (for example a self-signed PAA with SKID but no AuthorityKeyIdentifier) still imports, but is cached under the derived truncated SHA-256 key identifier instead of its declared SKID, so a lookup by the declared SKID misses it. A temporary probe against the real loader confirmed it: cached under `56aa61c9...`, not under the declared `a4cc5382...`. The committed vector uses the SKID-then-AKID order, which loads correctly.
- **Deviations**:
  - Added vectors beyond the bullet list: SEC1 without curve OID (spec ID 8 requires both SEC1 forms), a second PAA with a declared SKID in the same PEM bundle, the URL-safe rejection, and OpenSSL-produced signatures (verified, never compared), including high-S ones that `verify_p256` must keep accepting.
  - Scratch directories use the workspace `target/test-scratch/`, like `ScopedScratchDir` in `cli_dashboard_and_logging.rs`. The helper in `ws_session_and_controller_handler.rs` uses the crate-local `crates/rs-matter-ws-controller/target/`, which the root `/target` ignore rule does not cover.
  - The specification section number (4.3.2.2) is cited as upstream cites it. The vector bytes were checked against connectedhomeip, not against the specification PDF.
- **Open questions**:
  - Who owns the `find_x509_skid_extension` fix? It needs a follow-up ticket that adds a SKID-last vector next to the fix.
