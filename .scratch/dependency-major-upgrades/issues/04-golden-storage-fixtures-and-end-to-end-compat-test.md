# Golden Storage Fixtures and End-to-End Compatibility Test

Status: closed
Type: task
Spec: [Shared Dependency Major Upgrades](../spec.md), ID 6 (golden storage and expected values), ID 8, and Testing Decisions (primary seam); US 16-19, 27-31, 41

Follow [Parallel Work in One Shared Working Tree](../../../docs/agents/parallel-work.md).

## What to build

- **Golden storage set** `fixtures/compat/golden-storage/`, generated with the current build (`matter-rs-server@d909e52`, before any dependency changes):
  - a Legacy Data Store `chip.json` with keys in raw, SEC1, and PKCS#8 form, and the matching `<compressed_fabric_id>.json`;
  - a `config.json` with sealed default and named Wi-Fi and Thread credentials;
  - the `seal-master.key` in both accepted encodings (32 raw bytes and 64 hex characters) as two committed files; the test copies one or the other into the scratch storage dir;
  - expected values: credential plaintexts, fabric ID, compressed fabric ID, the Legacy Data Store file name, and selected migrated attribute JSON including octet strings;
  - `SHA256SUMS` and a `README.md` with provenance (generator, commit, date).
- Synthetic keys and dummy credentials only. Certificates use the Matter "no well-defined expiration" validity. The controller database is not committed.
- A generator, if committed, is an `#[ignore]` test in the same test file that writes only to a temp dir, never into `fixtures/`.
- **`fixtures/compat/README.md`** states the rules for all sets (synthetic only; never regenerated in a change that changes a dependency version; pinned by guardrail 6 of ticket 02; provenance as generator, commit, and date) and lists the sets: `golden-storage/` (this ticket) and `ota/` (ticket 06), in backticks.
- **End-to-end test** `crates/matter-rs-server/tests/compat_golden_storage_e2e.rs` through `MatterServer` + `MatterWsClient` + `VirtualFabricNetwork` on a scratch copy (committed files are never mutated):
  - Server Info fabric ID, compressed fabric ID, and credential readiness flags;
  - migrated Commissioned Nodes and attribute values, byte for byte against the committed expected JSON (including octet strings);
  - the Legacy Data Store file keeps its expected name after write-back;
  - in the same file, at module level through the public `rs-matter-ws-controller` API: `ConfigStorage` unseals each committed sealed credential to its exact plaintext, for both key encodings.

## File ownership

- `fixtures/compat/golden-storage/**` (including its `SHA256SUMS` and `README.md`)
- `fixtures/compat/README.md`
- `crates/matter-rs-server/tests/compat_golden_storage_e2e.rs` (new)

## Acceptance criteria

- [ ] Every file in the set is synthetic and listed in its `SHA256SUMS` with a matching digest (`sha256sum -c` passes in the set dir).
- [ ] Expectations come only from committed bytes, never recomputed by code under test.
- [ ] Every end-to-end assertion above passes on a scratch copy, and a run leaves `fixtures/` byte-identical.
- [ ] Both seal-key encodings unseal every committed credential to its exact plaintext.
- [ ] `zero_em_or_en_dashes_across_repository` passes with the fixtures in place.

## Verification

```sh
cargo test -p matter-rs-server --test compat_golden_storage_e2e
(cd fixtures/compat/golden-storage && sha256sum -c SHA256SUMS)
cargo test -p rs-matter-ws-client --test repo_guardrails zero_em_or_en_dashes_across_repository
cargo test -p rs-matter-ws-client --test dependency_guardrails dependency_compat_fixtures_pinned_and_never_changed_with_lockfile
```

The last command needs ticket 02's suite.

## Notes and decisions

- Formats and prior art: [survey](../research/dep-usage-survey.md) sections 1.5 and 3 (F1 to F5), and the storage layout in ADR-0003. Existing tests build `chip.json` inputs and run first-start migration (`config_legacy_and_loaders.rs`, `e2e_matter_server.rs`); copy patterns, do not edit them.
- If the loader at d909e52 cannot parse one of the key forms (the PKCS#8 path has no test today), stop and report that finding; do not change production code.
- Decided 2026-11-10 (Chief of Staff): name the raw seal key fixture with an extension the zero-dash guardrail skips (for example `.bin`; the test copies it to `seal-master.key`), or guarantee its bytes contain no `E2 80 93` or `E2 80 94` sequence. The guardrail skips only by extension (`ota`, `bin`, `der`, and some image and archive types) and also fails on any other file that is not valid UTF-8. Do not edit the guardrail.
- Temp dirs: the repo convention is a scoped dir under `target/test-scratch/` (see `ScopedScratchDir` in `cli_dashboard_and_logging.rs`).
- Not here: OTA, RFC 6455, and base64 attribute writes (ticket 06); the specification example and key-form vectors (ticket 05).

## Comments

On 2026-11-10, ticket 04 was implemented in the shared working tree at `matter-rs-server@d909e52`, touching only the owned files: `fixtures/compat/golden-storage/**` (10 pinned files plus `SHA256SUMS` and `README.md`), `fixtures/compat/README.md`, and `crates/matter-rs-server/tests/compat_golden_storage_e2e.rs` (all new). No production code, manifest, upstream file, or git state was changed.

- **Fixture provenance:** the ignored generator test `generate_golden_storage_fixture_set` in `compat_golden_storage_e2e.rs` produced the set. To pin provenance exactly to `d909e52` (the shared tree was also mid-edit by ticket 03 and did not build at that moment), it ran in a clean `git archive d909e52` export under `target/agent-04/` (removed afterwards) with only this test file added, via `cargo test --locked --offline` against the `d909e52` `Cargo.lock` (`base64` 0.22.1, `chacha20poly1305` 0.10.1, `hkdf` 0.12.4, `hmac` 0.12.1, `p256` 0.13.2, `sha2` 0.10.9, `serde_json` 1.0.154), upstream `matter-rs@d7d3ae3` (crates unchanged since `matter-rs@1bcde5e`), and rustc 1.99.1. It wrote only to `target/compat-fixture-generator/golden-storage/`; the output was copied into `fixtures/` by hand and `SHA256SUMS` was written with `sha256sum`. The committed generator is token-identical (after rustfmt) to the code that ran. The set's `README.md` records generator, commit, and date.
- **The set:** `storage/chip.json` (Fabric ID 1, vendor `0xFFF1`, Controller Node ID 112233; Root CA key in raw 97-byte form, ICA key in PKCS#8, and a second CA credential set whose SEC1 key with curve OID migration parses but no fabric uses; five certificates with not-after 0), `storage/4558762474457838398.json` (Commissioned Nodes 5 and 6, 62 attributes), `storage/server-1-fff1/config.json` (written by the server itself after `set_wifi_credentials` and `set_thread_dataset` over `/ws`: default and `guest` Wi-Fi, default and `upstairs` Thread, all `chacha20poly1305-v1`), `seal-master.key.bin` (32 raw bytes; `.bin` so the dash guardrail skips it, and no `E2 80 93`/`E2 80 94` bytes), `seal-master.key.hex` (64 hex characters plus a newline), and `expected/{server-info,legacy-data-store,fabric-certificates,credentials,nodes}.json`. The controller database is not committed.
- **Independent checks** (Python 3 `cryptography` 50.0.2 on OpenSSL 3.6.5, `hashlib`, `hmac`, `base64`, and the `openssl` CLI): the compressed Fabric ID `4558762474457838398` (`3F43FA513170B33E`) recomputed with HKDF-SHA256 two ways; the PKCS#8 and SEC1 bytes equal `cryptography`'s canonical encodings and parse with `openssl pkey` and `openssl ec`; the derived public keys equal `expected/fabric-certificates.json` and the certificate keys; not-after 0 in all five certificates; all 4 envelopes decrypt with ChaCha20-Poly1305 to `expected/credentials.json`; all 62 expected attribute values equal the node file with `hex:` octets re-encoded by Python base64.
- **Tests** (2 plus the ignored generator):
  - End to end, `golden_storage_migration_serves_committed_server_info_nodes_and_legacy_data_store_name` (scratch copy, hex seal key): the migration report's compressed Fabric ID; Server Info `fabric_id`, `compressed_fabric_id`, `controller_node_id`, `wifi_credentials_set`, `wifi_ssid`, and `thread_credentials_set`; the migrated node IDs, node fields, and every migrated attribute compared as exact JSON values (strings byte for byte: padded base64 octet strings with no, one, and two `=`, `+` and `/`, an empty octet string, a u64 above 2^53, a negative integer, `null`); a newly commissioned virtual device whose committed Fabric has the expected compressed Fabric ID and RCAC and ICAC public keys; after the debounced write-back and stop, exactly `<cfid>.json` and `<cfid>.json.backup`, with the backup byte-identical to the committed node file and the rewritten file keeping nodes 5, 6, and the new node; and the fixture set byte-identical afterwards.
  - Module level, `golden_storage_config_storage_unseals_committed_credentials_with_raw_and_hex_seal_keys`: for both seal key files, loaded through `load_or_create_default_aead_seal`, `ConfigStorage` opens all 4 credentials to their exact plaintext. It also checks that each credential is a `chacha20poly1305-v1` envelope with no plaintext field, that the credential IDs equal the expected list, that `config.json` is not rewritten, and that no plaintext appears in the committed `config.json`.
- **Tests run:** `cargo test -p matter-rs-server --test compat_golden_storage_e2e` (2 passed, 1 ignored; 3 consecutive runs, and also on the clean export); a generator smoke run in the shared tree (output deleted); `(cd fixtures/compat/golden-storage && sha256sum -c SHA256SUMS)` (10 OK, no unlisted file); `cargo test -p rs-matter-ws-client --test repo_guardrails` (9 passed, including `zero_em_or_en_dashes_across_repository`); `cargo test -p rs-matter-ws-client --test dependency_guardrails dependency_compat_fixtures_pinned_and_never_changed_with_lockfile` (passed); `cargo clippy -p matter-rs-server --test compat_golden_storage_e2e -- -D warnings` (clean); `rustfmt --edition 2024 --check` on the test file (clean); `cargo +1.92 check --locked --offline -p matter-rs-server --test compat_golden_storage_e2e` on the export (clean).
- **Bite checks** (mutations of a fixture copy inside the export, never of the committed set): an unpadded octet string, the compressed Fabric ID plus 1, a wrong ICAC key, a wrong file name, a wrong `wifi_ssid`, and a u64 off by one each fail the end-to-end test; a different hex key, a different raw key, and a wrong Thread plaintext each fail the module test; the restored copy passes.
- **Findings** (production code not changed; neither input is in the set, so no expectation pins the current behavior):
  1. **Startup fails on a migrated `0/51/0`:** any value of General Diagnostics `NetworkInterfaces` in the node file (even `null`) makes `MatterServer` startup fail with `Controller(Storage(Codec("expected value at line 1 column 1")))`. Upstream `store_node_diagnostics` and `load_node_diagnostics` (`matter-rs` `crates/rs-matter-controller/src/topology.rs:568` and `:711`) keep JSON in the cached attribute slot `(0, 0x0033, 0x0000)`, while `LegacyDataInjector::inject_node_data` stores TLV there. Every real node has this mandatory attribute, so migrating a real Python Matter Server storage directory fails at startup.
  2. **Python base64 octet strings are double-encoded:** `convert_tag_based_json_to_owned_tlv` (`legacy.rs:2369`) ignores the Cluster Codec Registry, although ADR-0003 (guardrail 3, step 6) and the spec say it uses it. Python's base64 octet strings become UTF-8 TLV, so modeled `OctetString` attributes are served as the base64 of the base64 text (`R29sZGVuV2lGaQ==` becomes `UjI5c1pHVnVWMmxHYVE9PQ==`). The set therefore writes octet strings in the accepted `"hex:<hex>"` form (served correctly) and keeps one Python-style base64 string in an unmodeled vendor attribute (passed through unchanged).
  3. **Readiness flags do not prove unsealing:** `wifi_credentials_set` and `thread_credentials_set` only check that an envelope is present (`ServerConfigRecord::wifi_credentials_set`, `config.rs:801`), contrary to the spec's "(which require unsealing)"; a wrong seal key still passes the end-to-end test. The module-level test is the unsealing proof.
  4. The PKCS#8 path parses at `d909e52`, so the ticket's stop condition did not trigger; SEC1 with the curve OID also parses.
- **Deviations:**
  - Octet strings use the `"hex:<hex>"` form and `0/51/0` is absent (findings 1 and 2).
  - Generated in a clean export instead of the shared tree (see provenance).
  - Added `expected/fabric-certificates.json` and the device-side RCAC and ICAC checks so the raw and PKCS#8 keys are value-checked end to end; the SEC1 key is proven only by migration succeeding (its public-key vector is ticket 05's). Server Info expectations also cover `controller_node_id` and `wifi_ssid`.
  - `SHA256SUMS` lists every file except `README.md` and itself, as guardrail 6 and ticket 06 do, although the acceptance criterion says every file.
  - "Byte for byte" is exact JSON value equality per node field and attribute, independent of whitespace and key order.
  - The end-to-end test waits for the debounced write-back (`flush_count`) before stopping instead of relying on the shutdown flush.
- **Open questions:**
  - Should findings 1 and 2 become tickets? They break or corrupt real migrations. Once fixed, a separate commit with no dependency change can add `0/51/0` and Python-style octet strings to the set.
  - The certificates use the upstream facade TLV layout and DER wrapper, like the existing migration tests. Real Python files hold Matter-specification TLV and X.509 DER certificates, which `legacy.rs` parses through fallback paths this set does not exercise. Add a real-format variant later?
