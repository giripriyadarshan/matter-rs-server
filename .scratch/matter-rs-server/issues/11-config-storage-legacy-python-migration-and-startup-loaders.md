# Implement ConfigStorage, Legacy Python Migration, and Startup Directory Loaders (`rs-matter-ws-controller`)

Type: task
Status: ready-for-agent
Blocked by: 09-workspace-lints-wire-models-and-async-ws-client.md, 10-cluster-codec-registry-and-custom-vendor-clusters.md

## Summary

Implement `ServerIdResolver`, `ConfigStorage`, **Legacy Data Store** migration (`ChipConfigData`, `LegacyDataLoader`, `LegacyDataInjector`, `LegacyDataWriter` for `chip.json`, `<compressed_fabric_id>.json`, and `<server_id>.json`), and the startup directory loaders (`--revocation-sets-dir`, `--certificates-dir`, and `--ota-provider-dir`) in `crates/rs-matter-ws-controller/src/{config.rs,legacy.rs,loaders.rs}` as specified in [spec.md](../spec.md) Sections 5 and 9.

## Deliverables & Acceptance Criteria

- [ ] **`ServerIdResolver` and `ConfigStorage` (`crates/rs-matter-ws-controller/src/config.rs`)**:
  - Implement `ServerIdResolver::resolve(storage_path, fabric_id, vendor_id, explicit_server_id)` computing `"server-<hex(fabric_id)>-<hex(vendor_id)>"` (for example `"server-1-fff1"`) and automatically renaming a legacy single-fabric `<storage_path>/server` directory in place when its stored fabric matches `(fabric_id, vendor_id)`.
  - Implement `ConfigStorage` persisting server-level configuration in `<storage_path>/<server_id>/config.json` (and/or `ControllerStore` with secrets sealed via `SecretSeal`):
    - `fabric_label` (default `"HomeAssistant"`, truncated to 32 UTF-8 characters) and `fabric_label_locked` (`lock_fabric_label` when `--default-fabric-label` is set).
    - `next_node_id: u64` (default `1`) with mutex-protected `allocate_node_id(is_in_use)` skipping any in-use or controller node IDs.
    - Default and named Wi-Fi credentials (`wifi_ssid`, sealed `wifi_credentials`, `additional_wifi_credentials`) and Thread operational datasets (sealed `thread_dataset`, `additional_thread_credentials`), enforcing reserved ID rejection (`"default"`, `"delete"`, and case-insensitive duplicate IDs), preserving the existing `"default"` Wi-Fi password when updating with an unchanged `ssid` and blank `credentials`, validating even-length hex Thread datasets, and redacting secrets in logs and snapshots.
    - `peer_settings_repaired_for: Vec<String>` and optional `cert-context.json` group key set loader when `--disable-auto-subscription` is enabled.
- [ ] **`ChipConfigData`, `LegacyDataLoader`, and `LegacyDataInjector` (`crates/rs-matter-ws-controller/src/legacy.rs`)**:
  - Implement `ChipConfigData` parsing Python Matter Server `chip.json` (`sdk-config` base64 entries and preserved `repl-config`):
    - Decode global keys `g/fidx` (`TlvFabricIndexList`), `g/lkgt` (`TlvLastKnownGoodTime`), `g/sri` (`TlvSessionResumptionIndex`), `g/s/<resumption_id>`, and ignore failsafe/counter keys (`g/fs/c`, `g/fs/n`, `g/gdc`, `g/gcc`, `g/gfl`, `g/icdfl`).
    - Decode fabric keys `f/<hex_idx>/n` (NOC), `f/<hex_idx>/i` (optional ICAC), `f/<hex_idx>/r` (RCAC), `f/<hex_idx>/m` (`TlvFabricMetadata`), `f/<hex_idx>/k/<idx>` (`TlvGroupKeySet`, verifying key set `0` exists and returning `CHIP_DEFAULT_IPK = b"temporary ipk 01"`), and `f/<hex_idx>/s/<node_id>` (`TlvSessionResumptionDetails`).
    - Decode CA credentials `ExampleOpCredsCAKey<N>`, `ExampleCARootCert<N>`, `ExampleOpCredsICAKey<N>`, and `ExampleCAIntermediateCert<N>`, automatically detecting both ASN.1 DER (`0x30`) and Matter TLV (`0x15`) certificates, and both SEC1 DER (`0x30`) and 97-byte raw (`0x04 || pubkey(65) || privkey(32)`) P-256 keypairs, advancing `next_certificate_id`.
  - Select the first fabric in `chip.json` matching `(vendor_id, fabric_id)`, generate a fresh P-256 operational keypair for the Controller, sign a replacement Controller **Operational Certificate (NOC)** for the existing `controller_node_id` (such as `112233`) and `fabric_id` using the migrated RCAC/ICAC chain (`SelfManagedAuthority`), seal all private keys and IPK via `SecretSeal`, and persist `FabricMetadataRecord` to `ControllerStore`.
  - Compute the 64-bit `compressed_fabric_id` and load `<storage_path>/<compressed_fabric_id>.json` (falling back to `<storage_path>/<compressed_fabric_id>.json.backup` with BigInt-aware JSON parsing, and also supporting `<storage_path>/<server_id>.json` / `matterjs-server` layouts).
  - Extract `most_common_fabric_label` from nodes' `"0/62/5"` (`CurrentFabricIndex`) and `"0/62/1"` (`OperationalCredentials.Fabrics` tag `"254"` -> tag `"5"`), advance `ConfigStorage::next_node_id` to `max(next_node_id, last_node_id + 10)`, and import each node's `CommissionedNodeRecord` (preserving `date_commissioned`), `EndpointDescriptorRecord`s (from Descriptor cluster `29`), and `CachedAttributeRecord`s (converted from tag-based JSON to `OwnedTlv` via `ClusterCodecRegistry`).
- [ ] **`LegacyDataWriter` (30-Second Debounced Write-Back & Backup Rotation)**:
  - Subscribe to controller node additions and decommissions when legacy Python files were migrated.
  - Debounce updates by `30 seconds` (`DEFAULT_DEBOUNCE_DELAY = Duration::from_secs(30)`) without resetting an active timer, and expose `flush().await` for shutdown.
  - Update `nodes[node_id]` and `last_node_id` in `<compressed_fabric_id>.json`; when `loaded_from_main_file` is `true`, rotate `<compressed_fabric_id>.json` to `<compressed_fabric_id>.json.backup` before writing the updated file with BigInt-aware JSON formatting.
- [ ] **Startup Directory Loaders (`crates/rs-matter-ws-controller/src/loaders.rs`)**:
  - `load_revocation_sets(controller, dir)` (`--revocation-sets-dir`): awaited before `WebServer` starts; reads sorted `*.json` files (following symlinks via `fs::metadata`), parses CHIP revocation sets, installs them into memory on the controller's attestation verifier, and leaves files on disk.
  - `import_certificates(controller, dir)` (`--certificates-dir`): runs asynchronously in the background; matches `*.paa.der` and `*.paa.pem` (including `.prod.paa.{der,pem}`), pre-validates all X.509 PAA certificates in each file before importing into the persistent trust store, upgrades existing `test` certificates to `prod` when a `.prod.paa.*` file shares the same `SubjectKeyIdentifier` (never downgrading `prod` to `test`), and unlinks each valid file after import (leaving invalid files untouched).
  - `load_ota_files(controller, dir, enable_test_net_dcl)` (`--ota-provider-dir`): requires `enable_test_net_dcl == true` (logging a warning and returning early otherwise); imports regular non-`.json` files into `OtaBlobStore` with `update_source: "local"` via dual-checksum validation and unlinks each file upon successful import.
- [ ] **Verification**:
  - Integration tests verifying `ServerIdResolver` directory migration, `ConfigStorage` credential rules and fabric label locking, first-start `chip.json` + `<compressed_fabric_id>.json` (and `.backup` fallback) migration with ASN.1 DER vs Matter TLV certs and SEC1 DER vs 97-byte raw P-256 keys, Controller NOC rotation, `most_common_fabric_label` and `next_node_id` advancement, `LegacyDataWriter` debounced node add/remove and shutdown flush, and `--revocation-sets-dir`, `--certificates-dir`, and `--ota-provider-dir` ingestion.
