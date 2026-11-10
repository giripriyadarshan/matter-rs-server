# Wire-Format Known-Answer Vectors and OTA Fixture

Status: closed
Type: task
Spec: [Shared Dependency Major Upgrades](../spec.md), ID 6 (base64, WebSocket handshake, OTA image) and Testing Decisions; US 21-25

Follow [Parallel Work in One Shared Working Tree](../../../docs/agents/parallel-work.md).

## What to build

- **OTA set** `fixtures/compat/ota/`: a small synthetic `.ota` image generated with the current build, its expected digest, `SHA256SUMS`, and a `README.md` with provenance (generator, commit, date), under the rules in `fixtures/compat/README.md` (ticket 04).
- **Module vectors** in `crates/rs-matter-ws-controller/tests/compat_wire_formats.rs`:
  - every Cluster Codec Registry base64 encode path, and the full decode fallback chain (`hex:` prefix, padded and unpadded standard, padded and unpadded URL-safe, JSON byte arrays), including rejected inputs;
  - strict padded standard base64 for every base64 field of the BLE Proxy JSON codec, with unpadded input rejected;
  - the RFC 6455 example key `dGhlIHNhbXBsZSBub25jZQ==` yielding `s3pPLMBiTxaQ9kYGzzhZRbK+xOo=` through the shared upgrade handshake (or only end to end if that is not public);
  - Camera Stream Session snapshot base64;
  - the OTA digest of the committed image.
- **End to end** in `crates/matter-rs-server/tests/compat_wire_e2e.rs` through `MatterServer` + `MatterWsClient` + `VirtualFabricNetwork`:
  - a raw HTTP upgrade to `/ws` (and `/ble` when enabled) with the RFC 6455 example key returns the expected accept header;
  - an OTA Upload Ticket upload of the committed `.ota` validates with the expected digest;
  - an attribute write sending each base64 variant decodes to the expected bytes or is rejected exactly as committed;
  - `/ble` base64 vectors through the BLE Proxy harness pattern of `ble_proxy_and_ota_upload.rs` (do not edit that file).

## File ownership

- `fixtures/compat/ota/**` (synthetic `.ota` image, expected digest, `SHA256SUMS`, `README.md`)
- `crates/rs-matter-ws-controller/tests/compat_wire_formats.rs` (new)
- `crates/matter-rs-server/tests/compat_wire_e2e.rs` (new)

## Acceptance criteria

- [x] Every module vector and end-to-end assertion above passes.
- [x] Expected values are literals or committed bytes derived independently of the code under test (the RFC 6455 example, `sha256sum`, `base64`, Python), each with a comment saying how.
- [x] `fixtures/compat/ota/SHA256SUMS` lists every file in the set except `SHA256SUMS` and `README.md`, and `sha256sum -c` passes.
- [x] Tests work on scratch copies and leave `fixtures/` byte-identical.

## Verification

```sh
cargo test -p rs-matter-ws-controller --test compat_wire_formats
cargo test -p matter-rs-server --test compat_wire_e2e
(cd fixtures/compat/ota && sha256sum -c SHA256SUMS)
cargo clippy -p rs-matter-ws-controller -p matter-rs-server --all-targets -- -D warnings
```

## Notes and decisions

- Formats and existing tests: [survey](../research/dep-usage-survey.md) section 3 (F7, F9 to F12). base64 output compatibility: [base64 and reqwest research](../research/base64-reqwest-research.md) section 2.
- Helpers that build valid OTA images and speak `/ble` live in `ble_proxy_and_ota_upload.rs` and `e2e_matter_server.rs`; copy patterns, do not edit those files.
- Decided 2026-11-10 (Chief of Staff): name the `.ota` image with an extension the zero-dash guardrail skips (`.ota` is one), or guarantee its bytes contain no `E2 80 93` or `E2 80 94` sequence; under any other name the file must also be valid UTF-8 (see ticket 04's notes). Do not edit the guardrail.
- Not here: golden storage (ticket 04); `chip.json` base64 and key forms (ticket 05).

## Comments

On 2026-11-10, ticket 06 was implemented in the shared working tree at `matter-rs-server@d909e52`, touching only the owned files: `fixtures/compat/ota/{synthetic-fff1-8000-v2.ota,expected-digests.json,SHA256SUMS,README.md}`, `crates/rs-matter-ws-controller/tests/compat_wire_formats.rs`, and `crates/matter-rs-server/tests/compat_wire_e2e.rs` (all new). No production code, manifest, or other file was changed.

- **OTA fixture provenance:** the ignored generator test `generate_synthetic_ota_fixture_image_into_scratch_dir` in `compat_wire_formats.rs` built the image with the upstream `OtaImageHeader::build_image` and `compute_ota_digest` (`matter-rs@d7d3ae3`, `base64` 0.22.1, `sha2` 0.10.9, rustc 1.99.1) into `target/test-scratch/compat-ota-generator/`, and the file was copied into `fixtures/compat/ota/` by hand. The image is 262 bytes: vendor `0xFFF1`, product `0x8000`, version 2 (`"2.0.0"`), min/max applicable 1, a release notes URL, and an 81-byte ASCII payload. Its whole-file SHA-256 is `5ecf8190a8642f7d153081eb31e5989a85924fe9bf510a47de6ca18e0df3b5b5` (from `sha256sum`). `expected-digests.json` (payload digest `a4a74d15...9aa5`, header digest `1ff2f49c...58de`, sizes, and offsets) was written by an independent Python 3.14 parser of the Matter OTA file format using `hashlib`. That parser also confirmed that the image digest in the header equals the SHA-256 of the payload. The bytes contain no `E2 80 93` or `E2 80 94` sequence. Provenance is in the set's `README.md`.
- **Module vectors** (`compat_wire_formats.rs`, 9 tests plus the ignored generator):
  - Every Cluster Codec Registry base64 encode path: `OctetString` from `Octets` (RFC 4648 section 10 vectors, `+/` rows, and all 256 byte values), `OctetString` from `Utf8`, the non-UTF-8 `Utf8String` fallback, a struct field, list items, name-based DoorLock `PINCode`, the unmodeled fallback and `decode_tlv_unmodeled`, and the Custom Cluster Poller's `tlv_bytes_to_tag_json`.
  - The decode chain through `decode_wire_octet_string` and the registry's `write_attribute` path: 18 accepted inputs (`hex:`/`HEX:`, padded and unpadded standard, padded and unpadded URL-safe, trimmed whitespace, empty, byte arrays) and 18 rejected ones (odd or non-hex `hex:`, `Hex:`, non-zero pad bits, partial or inner padding, impossible length, mixed alphabets, inner whitespace, out-of-range array items, non-string types, `null`), each pinned to `InvalidByteEncoding` or `TypeMismatch`.
  - Every `/ble` JSON base64 field: `device_discovered.service_data`, the `read_characteristic` value, and `characteristic_notification.value` reject both unpadded and URL-safe input. `write_characteristic.value` and both `write_and_subscribe.write_value` sites emit exact padded literals.
  - RFC 6455: the section 1.3 example key (also with surrounding whitespace) and a Python-derived second key through the shared `rfc6455_sec_websocket_accept`.
  - Camera Stream Session `camera_snapshot` data.
  - The OTA digest of the committed image through `compute_ota_digest`, `OtaImageHeader::load`, and an `OtaUploadRegistry` upload whose `OtaImageMetadataRecord` digests, sizes, and offset match `expected-digests.json`. The test also checks that `SHA256SUMS` agrees with `expected-digests.json`.
- **End to end** (`compat_wire_e2e.rs`, 5 tests): the RFC 6455 example key on raw `/ws` (then a valid Server Info) and `/ble` (then hello); `initiate_ota_upload` plus `POST /ota-upload/:ticket_id` of a scratch copy of the image, checking the response and the stored record digests, with the committed bytes unchanged afterwards; `write_attribute`/`read_attribute` on a commissioned virtual node's UnitTesting `octetString` for 7 accepted variants (each read back as its canonical padded value) and 6 rejected ones (error code 8 with the details prefix, stored value unchanged); and BTP commissioning over `/ble` through a simulated BLE Proxy. That proxy speaks only JSON base64, using its own RFC 4648 codec (tested against the RFC 4648 section 10 vectors), and sends unpadded and URL-safe decoy `service_data` (absent from the hub snapshot), the padded C3 value, and an unpadded notification ahead of the handshake response (dropped, otherwise the handshake fails). It also strictly decodes every `write_value`.
- **Tests run:** `cargo test -p rs-matter-ws-controller --test compat_wire_formats` (9 passed, 1 ignored); `cargo test -p matter-rs-server --test compat_wire_e2e` (5 passed); `(cd fixtures/compat/ota && sha256sum -c SHA256SUMS)` (OK, and the set holds no unlisted file); `cargo clippy -p rs-matter-ws-controller -p matter-rs-server --all-targets -- -D warnings` (clean); `rustfmt --edition 2024 --check` on the two test files (clean); `cargo +1.92 check --locked` on both test targets (clean); `cargo test -p rs-matter-ws-client --test repo_guardrails zero_em_or_en_dashes_across_repository` (passes with the fixtures in place).
- **Bite checks** (temporary edits of `compat_wire_e2e.rs` only, then reverted): sending a validly padded garbage notification makes commissioning fail with "BTP handshake failed: invalid 6-byte BTP handshake response header"; padding the decoy `service_data` yields 2 owned peripherals instead of 1.
- **Findings:** no production behavior contradicts the spec. Observations, pinned as current behavior and not changed:
  - The upstream `decode_tlv` accepts only its canonical TLV subset (8-byte integers, 2-byte string lengths), so `tlv_bytes_to_tag_json` returns `null` for spec-valid compact TLV such as a 1-byte-length octet string. The poller vector uses the canonical form. This is outside this spec.
  - Beyond the spec's list, the decode chain accepts `HEX:`, trims surrounding whitespace, and maps `""` to empty bytes, and it rejects `Hex:`.
  - `rfc6455_sec_websocket_accept` trims the key.
- **Deviations:**
  - The expected OTA values live in the committed `expected-digests.json`, which is pinned by `SHA256SUMS` and guardrail 6, rather than as literals duplicated in both test files. Test comments point to the README for how they were derived.
  - `/ble` values that a peer cannot know in advance (BTP segments) are proven end to end by interoperation with the independent codec. The literal vectors for every `/ble` field are at module level.
  - `write_characteristic` and `write_and_subscribe_handshake` are covered only at module level, because commissioning uses the atomic `write_and_subscribe` path.
- **Open questions:**
  - `fixtures/compat/README.md` (ticket 04) did not exist yet when this ticket finished. The `ota/README.md` links to it.
  - Ticket 02's `dependency_compat_fixtures_pinned_and_never_changed_with_lockfile` was not yet compiled into `dependency_guardrails.rs`. Its listing rule was checked by hand for `ota/`.
  - Should the upstream TLV-subset limitation be raised in the upstream tracker?

On 2026-11-10, after the Chief of Staff's standards review, step 3 of the OTA module test was removed from `crates/rs-matter-ws-controller/tests/compat_wire_formats.rs`. ADR-0005 decision 5 (line 36) keeps module suites to properties that the `MatterServer` seam cannot observe. Step 3 uploaded the image through an `OtaUploadRegistry` into a `MemoryOtaBlobStore` and a `MemoryControllerStore` and asserted nine `OtaImageMetadataRecord` fields, which `e2e_ota_upload_ticket_validates_committed_ota_image_with_expected_digests` in `compat_wire_e2e.rs` already proves through the seam. Steps 1 (`compute_ota_digest`) and 2 (`OtaImageHeader::load`) stay, together with the `SHA256SUMS` and file-size cross-check. The test is now synchronous and named `ota_digest_and_header_of_committed_image_match_expected_values`, and its unused imports were removed.

- **What step 3 alone covered:** only the in-memory backends, and nothing in the compatibility contract depends on them.
  - The Matter Server stores through `RedbControllerStore` (falling back to `DirControllerStore`) and `FsOtaBlobStore` (`crates/matter-rs-server/src/server.rs:683-685` and line 727).
  - Both blob stores compute the digests in the same upstream `verify_dual_ota_checksums` (`matter-rs@d7d3ae3`, `crates/rs-matter-controller/src/store.rs:4359` and line 4495).
  - The record's `header_sha256` is now asserted only end to end.
- **Tests run:**
  - `cargo test -p rs-matter-ws-controller --test compat_wire_formats`: 9 passed, 1 ignored generator.
  - `cargo clippy -p rs-matter-ws-controller --all-targets -- -D warnings`: clean.
  - `rustfmt --edition 2024 --check` on the file: clean.
  - `sha256sum -c` in `fixtures/compat/ota/`: OK.
- **Open item:** line 28 of `fixtures/compat/ota/README.md` still names the old test and describes the removed `OtaUploadRegistry` upload. This follow-up was scoped to the test file, so the README is unchanged and still needs that one-line update. The README is not listed in `SHA256SUMS`, so the update leaves the checksums unchanged.
