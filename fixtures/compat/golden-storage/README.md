# Golden Storage Fixture Set (`fixtures/compat/golden-storage/`)

A synthetic Matter Server storage directory, as an operator migrating from the Python Matter Server would have it, plus the values a Matter Server must serve from it: the known-answer fixture for persisted compatibility (Implementation Decisions 6 and 8, Testing Decisions, and US 16 to 19, 27 to 31, and 41 of [`.scratch/dependency-major-upgrades/spec.md`](../../../.scratch/dependency-major-upgrades/spec.md), [ticket 04](../../../.scratch/dependency-major-upgrades/issues/04-golden-storage-fixtures-and-end-to-end-compat-test.md)). Every key, certificate, seal key, and credential in it is synthetic or a dummy value. The rules shared by every set (synthetic only, never regenerated in a change that changes a dependency version, pinned by `SHA256SUMS` and the dependency guardrail) are in [`fixtures/compat/README.md`](../README.md).

## Files

`storage/` is copied as is into a scratch `--storage-path`, and a test copies one of the two seal key files into that directory as `seal-master.key`. The controller database (`controller.redb`) is not committed: first-start Legacy Data Store migration creates it.

| File | Content |
|---|---|
| `storage/chip.json` | Legacy Data Store `chip.json`: `sdk-config` values in padded standard base64, plus `repl-config.caList`. Fabric index 1 (Fabric ID `1`, vendor `0xFFF1`, Controller Node ID `112233`) with its NOC (`f/1/n`), ICAC (`f/1/i`), RCAC (`f/1/r`), fabric metadata (`f/1/m`), and group key set 0 (`f/1/k/0`); global keys `g/fidx`, `g/lkgt`, `g/gdc`, and `g/gcc`. CA credential set 1: the Root CA key in raw 97-byte form (`ExampleOpCredsCAKey1`, public key then private scalar), the RCAC in the `convert_matter_tlv_to_x509_der` wrapper (`ExampleCARootCert1`, starting `30 82 4D 54`), the ICA key in PKCS#8 (`ExampleOpCredsICAKey1`, a 138-byte RFC 5208 `PrivateKeyInfo`), and the ICAC (`ExampleCAIntermediateCert1`). CA credential set 2: a key in SEC1 (`ExampleOpCredsCAKey2`, a 121-byte RFC 5915 `ECPrivateKey` with the `prime256v1` parameters) and its RCAC (`ExampleCARootCert2`); no fabric uses it, but migration parses it. The five certificates are `CertBuilder` TLV certificates in the layout of the upstream `rs-matter-controller` facade (as in the existing migration tests, not the Matter specification's certificate TLV or full X.509 DER), with not-before `700000000` and not-after `0` (the Matter "no well-defined expiration" value). |
| `storage/4558762474457838398.json` | Legacy Data Store node file, named after the compressed Fabric ID: vendor info, `last_node_id` `6`, and two Commissioned Nodes with tag-based attribute JSON: node `5` (Wi-Fi On/Off plug) and node `6` (Thread temperature sensor). Octet strings use the accepted `"hex:<hex>"` form; the unmodeled vendor attribute `1/4294048768/1` holds a base64 string as the Python Matter Server writes it. Also present: a 64-bit integer above 2^53 (`0/53/4`), a negative integer (`1/1026/1`), `null`, an empty octet string, and octet strings whose base64 form needs no padding, one `=`, and two `=`, and uses `+` and `/`. |
| `storage/server-1-fff1/config.json` | `ConfigStorage` record written by the server: fabric label `Golden Home` (migrated from `0/62/1`), `next_node_id` `16`, the default Wi-Fi credentials (SSID `GoldenWiFi`), the named Wi-Fi credentials `guest`, the default Thread dataset, and the named Thread dataset `upstairs`. Each secret is a `chacha20poly1305-v1` envelope with key ID `matter-rs-server-master-v1`. |
| `seal-master.key.bin` | The 32 raw bytes of `seal-master.key`. The `.bin` extension makes the zero-dash guardrail skip it as binary; its bytes also contain no `E2 80 93` or `E2 80 94` sequence. |
| `seal-master.key.hex` | The same key as 64 lowercase hex characters followed by a newline (65 bytes). |
| `expected/server-info.json` | Server Info fields the storage determines: `fabric_id`, `compressed_fabric_id`, `controller_node_id`, `wifi_credentials_set`, `wifi_ssid`, and `thread_credentials_set`. |
| `expected/legacy-data-store.json` | The Legacy Data Store `file_name` and the `backup_file_name` that write-back rotates it to. |
| `expected/fabric-certificates.json` | The uncompressed public keys (hex) of the Root CA (from the raw key) and the ICA (from the PKCS#8 key), as a newly commissioned device must receive them in its RCAC and ICAC. |
| `expected/credentials.json` | The plaintext of every sealed credential: Wi-Fi `id`, `ssid`, and `credentials` (passphrase), and Thread `id` and `dataset` (hex). All are dummy values. |
| `expected/nodes.json` | For each migrated Commissioned Node: `node_id`, `date_commissioned`, `last_interview`, `interview_version`, `is_bridge`, and every migrated attribute exactly as `/ws` serves it (tag-based JSON, octet strings as padded standard base64). |
| `SHA256SUMS` | `sha256sum` output for every file above (this `README.md` and `SHA256SUMS` itself are not listed). |

## Provenance

- **Generator:** the ignored test `generate_golden_storage_fixture_set` in `crates/matter-rs-server/tests/compat_golden_storage_e2e.rs`, run with `cargo test -p matter-rs-server --test compat_golden_storage_e2e generate_golden_storage_fixture_set -- --ignored`. It creates the keys and certificates with the upstream facades (`generate_p256_keypair`, `CertBuilder`, `convert_matter_tlv_to_x509_der`, and `derive_compressed_fabric_id`), writes `chip.json` and the node file, starts an in-process `MatterServer` with a `VirtualFabricNetwork` on a scratch copy so first-start migration runs, sets the four dummy credentials with `set_wifi_credentials` and `set_thread_dataset` over `/ws` (so the server generates `seal-master.key` and writes `config.json` itself), records Server Info and the `start_listening` result, and writes everything only to `target/compat-fixture-generator/golden-storage/`. The files were then copied here by hand, and `SHA256SUMS` was written with `sha256sum`.
- **Commit:** `matter-rs-server@d909e52`. The generator ran in a clean `git archive d909e52` export with only the test file added, built with `cargo test --locked --offline` against the `d909e52` `Cargo.lock` (`base64` 0.22.1, `chacha20poly1305` 0.10.1, `hkdf` 0.12.4, `hmac` 0.12.1, `p256` 0.13.2, `sha2` 0.10.9, `serde_json` 1.0.154), upstream `matter-rs@d7d3ae3` (its crates unchanged since `matter-rs@1bcde5e`), and rustc 1.99.1.
- **Date:** 2026-11-10.

## How the Expected Values Were Checked

The generator recorded what the build at `d909e52` produced. Each value was then checked independently of the Rust code under test, with Python 3 (`cryptography` 50.0.2 on OpenSSL 3.6.5, `hashlib`, `hmac`, and `base64`) and the `openssl` command line tool:

- **Compressed Fabric ID:** HKDF-SHA256 as the Matter Core Specification defines it (salt: the Fabric ID as 8 big-endian bytes; input key material: the Root CA public key without its `0x04` prefix; info: `CompressedFabric`; 8 bytes of output), computed both with the `cryptography` HKDF and with a hand-written RFC 5869 HKDF over `hmac` and `hashlib`. Both give `3F43FA513170B33E`, that is `4558762474457838398`, the number in `expected/server-info.json` and in both file names.
- **Key forms:** the raw key's scalar derives the public key stored next to it; the PKCS#8 and SEC1 bytes equal the canonical PKCS#8 and traditional OpenSSL DER encodings that `cryptography` produces for the same keys, and `openssl pkey` and `openssl ec` parse them. The derived public keys equal `expected/fabric-certificates.json` and the public keys inside the certificates.
- **Certificates:** a small Matter TLV reader confirmed not-before `700000000` and not-after `0` in all five certificates, and that `ExampleCARootCert1` wraps the same RCAC bytes as `f/1/r`.
- **Credentials:** each of the four envelopes decrypts with the `cryptography` ChaCha20-Poly1305 (RFC 8439; the 32-byte `seal-master.key` used directly as the key, the envelope's 12-byte nonce, and the `aad_context` string as associated data) to the plaintext in `expected/credentials.json`. `seal-master.key.hex` is the hex form of `seal-master.key.bin` plus a newline.
- **Attributes:** all 62 attribute values in `expected/nodes.json` equal the node file's values, with each `"hex:<hex>"` octet string re-encoded by Python `base64.b64encode` (standard alphabet, padded); the node fields equal the node file.

## Inputs Left Out at `d909e52`

Two realistic inputs are deliberately absent, so that no expectation pins behavior that is wrong today (both are reported in ticket 04):

- **`0/51/0` (General Diagnostics `NetworkInterfaces`):** a migrated value for it makes `MatterServer` startup fail with `Controller(Storage(Codec("expected value at line 1 column 1")))`, because upstream `topology::load_node_diagnostics` parses that cached attribute slot as JSON while `LegacyDataInjector` stores TLV there. Every real node has this attribute.
- **Python-style base64 octet strings in modeled attributes:** migration stores them as UTF-8 strings, so `/ws` serves the base64 encoding of the base64 text (for example `R29sZGVuV2lGaQ==` becomes `UjI5c1pHVnVWMmxHYVE9PQ==`). The fixture therefore writes octet strings in the `"hex:<hex>"` form, which migrates correctly, and keeps a base64 string only in an unmodeled vendor attribute, where it passes through unchanged.

## Consumers

The tests that use this set, listed on 2026-11-10 from a search of the test sources for `golden-storage`. Each one copies the files it needs into a scratch directory and works on the copy. They make that copy with the shared harness `crates/matter-rs-server/tests/support/mod.rs` (`prepare_scratch_storage`, `edit_node_file`).

- `crates/matter-rs-server/tests/compat_golden_storage_e2e.rs`, the compatibility contract of [upgrade ticket 04](../../../.scratch/dependency-major-upgrades/issues/04-golden-storage-fixtures-and-end-to-end-compat-test.md):
  - `golden_storage_migration_serves_committed_server_info_nodes_and_legacy_data_store_name` (end to end through `MatterServer` + `MatterWsClient` + `VirtualFabricNetwork`, with `seal-master.key.hex`: Server Info, migrated Commissioned Nodes and attributes, the Fabric a newly commissioned device receives, and the Legacy Data Store file names after write-back, against `expected/server-info.json`, `nodes.json`, `fabric-certificates.json`, and `legacy-data-store.json`).
  - `golden_storage_config_storage_unseals_committed_credentials_with_raw_and_hex_seal_keys` (module level: `ConfigStorage` opens every sealed credential to its exact plaintext in `expected/credentials.json` with each seal key encoding, loaded through `load_or_create_default_aead_seal`).
- `crates/matter-rs-server/tests/compat_golden_storage_credential_readiness_e2e.rs`, Server Info credential readiness ([ticket 22](../../../.scratch/matter-rs-server/issues/22-server-info-credential-readiness-flags-do-not-unseal.md)). Each test starts a Matter Server with `seal-master.key.hex` and with a wrong seal key that the test writes itself (32 bytes of `0x42`); the expectations come from `expected/server-info.json` and `expected/credentials.json`:
  - `golden_storage_server_info_credentials_ready_only_when_seal_master_key_unseals_them`
  - `golden_storage_commissioning_provisions_stored_wifi_or_fails_naming_seal_master_key`
  - `golden_storage_startup_logs_unusable_credentials_naming_seal_master_key`
  - `golden_storage_keeping_an_unreadable_wifi_password_fails_naming_seal_master_key`
- `crates/matter-rs-server/tests/e2e_matter_server.rs`: each test copies `storage/` and `seal-master.key.bin` and adds a General Diagnostics `NetworkInterfaces` value (`0/51/0`) to node `5` of the scratch node file:
  - `e2e_legacy_migration_with_network_interfaces_attribute_starts_and_restarts` ([ticket 20](../../../.scratch/matter-rs-server/issues/20-migrated-general-diagnostics-attribute-blocks-server-start.md)): starts twice on one shared controller store.
  - `e2e_diagnostic_snapshot_and_stop_stay_current_with_migrated_network_interfaces` ([ticket 25](../../../.scratch/matter-rs-server/issues/25-runtime-snapshot-and-stop-with-cached-network-interfaces.md)): commissions two virtual devices and checks that the diagnostic snapshots (`MatterServer::diagnostic_snapshot()`, `log_diagnostic_dump()`, and the snapshot after `stop()`) stay current and that `stop()` flushes both new nodes to the scratch node file.
- `crates/matter-rs-server/tests/legacy_float_migration_e2e.rs` ([ticket 29](../../../.scratch/matter-rs-server/issues/29-unmodeled-float-attributes-served-as-bit-patterns.md)): each test copies `storage/` and `seal-master.key.bin` and migrates the copy:
  - `legacy_data_store_migration_serves_float_attributes_as_stored`: adds float values, among others, to nodes `5` and `6` of the scratch node file.
  - `modeled_float32_values_are_served_with_python_matter_server_digits_when_migrated_and_live`: adds Eve `wattAccumulated` (a `single`) to node `5` of the scratch node file.
  - `fractional_number_written_to_an_unmodeled_attribute_reads_back_as_written`: writes `0.1` to an unmodeled vendor attribute of node `5` after migrating the unedited copy.
- `crates/matter-rs-server/tests/legacy_migration_fidelity_e2e.rs` ([ticket 31](../../../.scratch/matter-rs-server/issues/31-legacy-migration-fidelity-gaps.md)): each test copies `storage/` and `seal-master.key.bin` and migrates the copy; all but the last first edit the scratch node file:
  - `legacy_data_store_migration_serves_attribute_error_markers_as_null`
  - `legacy_data_store_migration_keeps_timestamp_milliseconds`
  - `legacy_data_store_migration_logs_dropped_attribute_subscriptions`
  - `legacy_data_store_migration_skips_orphan_null_nodes`
  - `legacy_data_store_migration_reinterviews_like_python_matter_server`: starts twice, emptying node `5`'s entry in between.
  - `legacy_data_store_restart_does_not_reinterview_locally_commissioned_nodes`: commissions a virtual device and starts again.
- `crates/matter-rs-server/tests/legacy_octet_string_migration_e2e.rs`: each test copies `storage/` and `seal-master.key.bin` and replaces the scratch node file with one written the way the Python Matter Server writes it (octet strings in base64):
  - `legacy_data_store_migration_serves_base64_octet_strings_without_double_encoding` ([ticket 21](../../../.scratch/matter-rs-server/issues/21-legacy-migration-bypasses-cluster-codec-registry.md))
  - `legacy_data_store_migration_falls_back_per_list_element_for_other_fabrics_entries` ([ticket 27](../../../.scratch/matter-rs-server/issues/27-migration-codec-fallback-per-element.md)): its node file's `0/62/0` and `0/31/1` lists also hold other Fabrics' entries with only their FabricIndex.
- `crates/matter-rs-server/tests/migrated_node_attributes_e2e.rs` ([ticket 34](../../../.scratch/matter-rs-server/issues/34-migrated-nodes-served-synthesized-attributes.md)): each test copies `storage/` and `seal-master.key.bin` and migrates the copy:
  - `migrated_nodes_are_served_exactly_the_attributes_their_node_file_held`: adds a node `7` without attributes to the scratch node file.
  - `node_commissioned_by_this_controller_keeps_attributes_rebuilt_from_its_records`: commissions a virtual device after the migration.
- `crates/matter-rs-server/tests/node_availability_e2e.rs` ([ticket 30](../../../.scratch/matter-rs-server/issues/30-migrated-nodes-reported-available-at-startup.md)): each of these tests starts on an unedited copy of `storage/` and `seal-master.key.bin`, so the migrated nodes `5` and `6` exist; the suite's other tests do not use this set:
  - `migrated_node_turns_unavailable_from_the_third_failed_reconnect_and_ota_refuses_it`
  - `migrated_node_is_available_again_only_once_resubscribed_also_after_a_partition`
  - `sleeping_lit_icd_stays_available_and_is_reported_not_awake`
  - `resync_icd_on_an_available_node_sends_no_node_updated`
  - `a_debounced_node_updated_never_delivers_an_older_available_after_a_newer_one`
  - `removing_a_watched_node_announces_nothing_more_for_it`
- `crates/matter-rs-server/tests/second_instance_store_lock_e2e.rs` ([ticket 24](../../../.scratch/matter-rs-server/issues/24-second-instance-silently-falls-back-to-empty-store.md)): each test copies `storage/` and `seal-master.key.bin`:
  - `second_matter_server_on_a_running_servers_storage_path_fails_and_changes_nothing`
  - `unreadable_controller_store_fails_startup_and_changes_nothing`
  - `controller_store_locked_by_another_process_fails_startup_naming_its_pid`
  - `matter_server_restarted_in_the_same_process_reopens_the_same_store`

The scratch copies live under `target/test-scratch/`, except for `e2e_matter_server.rs`, which uses `target/e2e/`. The tests in `compat_golden_storage_e2e.rs`, `compat_golden_storage_credential_readiness_e2e.rs`, and `legacy_octet_string_migration_e2e.rs` also check that this directory stays byte-identical. Separately, the dependency guardrail `dependency_compat_fixtures_pinned_and_never_changed_with_lockfile` (`crates/rs-matter-ws-client/tests/dependency_guardrails.rs`) checks every file here except `SHA256SUMS` and this `README.md` against `SHA256SUMS`, as it does for every set under `fixtures/compat/`.

## Verification

```sh
(cd fixtures/compat/golden-storage && sha256sum -c SHA256SUMS)
cargo test -p matter-rs-server --test compat_golden_storage_e2e
```
