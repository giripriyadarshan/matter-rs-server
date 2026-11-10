# OTA Fixture Set (`fixtures/compat/ota/`)

A small synthetic Matter `.ota` image and its expected digests: the known-answer fixture for OTA Upload Ticket checksum validation (spec ID 6 and US 24 of [`.scratch/dependency-major-upgrades/spec.md`](../../../.scratch/dependency-major-upgrades/spec.md), ticket 06). The image is not firmware; its payload is a line of ASCII text. The rules shared by every set (synthetic only, never regenerated in a change that changes a dependency version, pinned by `SHA256SUMS` and the dependency guardrail) are in [`fixtures/compat/README.md`](../README.md).

## Files

| File | Content |
|---|---|
| `synthetic-fff1-8000-v2.ota` | 262-byte Matter OTA image: vendor `0xFFF1`, product `0x8000`, software version `2` (`"2.0.0"`), min and max applicable version `1`, release notes URL `https://example.com/compat/ota/release-notes`, image digest type `1` (SHA-256), 81-byte payload `Synthetic Matter OTA payload for matter-rs-server compat fixtures. Not firmware.\n`. |
| `expected-digests.json` | Header fields, sizes, the payload offset, and three SHA-256 digests: the whole file (`full_file_sha256`, the OTA digest that `compute_ota_digest` and the OTA Upload Ticket gate must reproduce), the payload (`payload_sha256`, equal to the image digest the header carries), and the header TLV (`header_sha256`, bytes `16..payload_offset`). |
| `SHA256SUMS` | `sha256sum` output for every file above (this `README.md` and `SHA256SUMS` itself are not listed). |

## Provenance

- **Generator:** the ignored test `generate_synthetic_ota_fixture_image_into_scratch_dir` in `crates/rs-matter-ws-controller/tests/compat_wire_formats.rs`, run with `cargo test -p rs-matter-ws-controller --test compat_wire_formats generate_synthetic_ota_fixture_image_into_scratch_dir -- --ignored`. It builds the image with the upstream `OtaImageHeader::build_image` and `compute_ota_digest` and writes it only to `target/test-scratch/compat-ota-generator/`; the file was then copied here by hand.
- **Commit:** `matter-rs-server@d909e52` (Phase 1 working tree, before any dependency version change: `base64` 0.22.1, `sha2` 0.10.9) with upstream `matter-rs@d7d3ae3`, built by rustc 1.99.1.
- **Date:** 2026-11-10.

## How the Expected Values Were Derived

None of the expected values comes from the code under test:

- `full_file_sha256` is the `sha256sum` of the image.
- The other fields come from an independent Python 3.14 parser of the Matter OTA file format (Matter Core Specification 11.21.2): the 16-byte prefix (file identifier `0x1BEEF11E`, total size as a little-endian `u64`, header size as a little-endian `u32`), the TLV header (an anonymous structure with context tags 0 to 9, Matter Core Specification Appendix A), and the payload that follows it. `payload_sha256` and `header_sha256` are Python `hashlib.sha256` over those byte ranges. The parser also checked that the header's image digest (tag 9) equals `payload_sha256` and that its payload size (tag 4) equals `payload_size`.

## Consumers

- `ota_digest_and_header_of_committed_image_match_expected_values` in `crates/rs-matter-ws-controller/tests/compat_wire_formats.rs` (module level: `compute_ota_digest` and `OtaImageHeader::load`, plus a cross-check of `SHA256SUMS` against `expected-digests.json`).
- `e2e_ota_upload_ticket_validates_committed_ota_image_with_expected_digests` in `crates/matter-rs-server/tests/compat_wire_e2e.rs` (`initiate_ota_upload` over a WebSocket Session, then `POST /ota-upload/:ticket_id` to an in-process `MatterServer`).

Both read the image through a scratch copy under `target/` and never write to this directory.

## Verification

```sh
(cd fixtures/compat/ota && sha256sum -c SHA256SUMS)
```

The repository's zero-dash guardrail skips `.ota` files as binary. The image bytes also contain no `E2 80 93` or `E2 80 94` sequence.
