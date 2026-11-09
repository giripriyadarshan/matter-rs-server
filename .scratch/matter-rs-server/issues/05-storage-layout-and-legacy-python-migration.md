# Define Server Config Storage, Trust Store Seeding, and Legacy Data Migration

Type: grilling
Status: closed
Blocked by: 02-survey-ble-proxy-legacy-migration-and-custom-clusters.md, 03-audit-rs-matter-controller-integration-surface.md

## Question

Building on [Survey BLE Proxy Protocol, Legacy Data Migration, and Custom Clusters in matterjs-server](02-survey-ble-proxy-legacy-migration-and-custom-clusters.md) and [Audit rs-matter-controller Public Surface and Server Mapping Gaps](03-audit-rs-matter-controller-integration-surface.md), how should `matter-rs-server` manage persistent server configuration, offline/directory certificate and revocation loading, and migration from Python Matter Server and `matterjs-server` data directories? Specifically:
1. How does `matter-rs-server` map `--storage-path` to `rs-matter-controller`'s `ControllerStore` (`RedbControllerStore`, `SqliteControllerStore`, `DirControllerStore`), `OtaBlobStore`, and server-level `ConfigStorage` (`wifi_credentials`, `thread_dataset`, pinned `fabric_label`, `server_id`, compressed fabric ID)?
2. How should first-start Legacy Data Store migration parse Python Matter Server (`chip.json`, `<fabric_id>.json`, `<server_id>.json`) and `matterjs-server` files, import Fabric Authority CA credentials, Commissioned Nodes, and cached Endpoint Tree attributes into `rs-matter-controller`, and maintain backward-compatible legacy file writes (`LegacyDataWriter`) when configured?
3. How are `--revocation-sets-dir` (`*.json` CHIP revocation sets), `--certificates-dir` (`*.paa.der`, `*.paa.pem`), and `--ota-provider-dir` (`*.ota` startup import and deletion) validated and loaded before accepting WebSocket Sessions?

## Resolution

Locked in [spec.md](../spec.md) (Implementation Decisions Sections 2, 5, and 9):

1. **`--storage-path`, `ServerIdResolver`, `ControllerStore`, and `ConfigStorage`**:
   - `ServerIdResolver` resolves `"server-<hex(fabric_id)>-<hex(vendor_id)>"` (migrating a single-fabric `<storage_path>/server` directory in place when `(fabric_id, vendor_id)` matches).
   - `RedbControllerStore` (`<storage_path>/<server_id>/controller.redb`, paired with `FsOtaBlobStore` at `<storage_path>/<server_id>/ota-blobs/` and `AeadSecretSeal`) persists Fabric metadata, nodes, endpoints, data versions, attributes, DCL caches, and OTA metadata.
   - `ConfigStorage` persists `fabric_label` (default `"HomeAssistant"`), `fabric_label_locked` (set via `--default-fabric-label`), `next_node_id`, `wifi_ssid`, sealed `wifi_credentials`, sealed `thread_dataset`, `additional_wifi_credentials`, `additional_thread_credentials`, and `peer_settings_repaired_for`.
2. **First-Start Legacy Data Store Migration (`LegacyDataLoader`, `LegacyDataInjector`, `LegacyDataWriter`)**:
   - Parses `chip.json` (`sdk-config` base64 entries for `g/*`, `f/<hex_idx>/*`, and `ExampleOpCreds*` / `ExampleCA*`, supporting both ASN.1 DER `0x30` and Matter TLV `0x15` certs, SEC1 DER `0x30` and 97-byte raw `0x04 || pubkey || privkey` keys, and `"temporary ipk 01"` default IPK), selects the first fabric matching `(vendor_id, fabric_id)`, rotates the Controller's ephemeral P-256 NOC under the migrated RCAC/ICAC chain, and imports `<compressed_fabric_id>.json` (with `.backup` fallback), extracting `most_common_fabric_label`, advancing `next_node_id = max(next_node_id, last_node_id + 10)`, and writing `CommissionedNodeRecord`, `EndpointDescriptorRecord`, and tag-decoded `CachedAttributeRecord` entries into `ControllerStore`.
   - `LegacyDataWriter` subscribes to node additions and decommissions, debouncing updates by 30 seconds (with `.backup` rotation when loaded from the main file) and flushing on shutdown.
3. **Startup Directory Ingestion**:
   - `--revocation-sets-dir`: Awaited before `WebServer::start`; loads sorted `*.json` revocation sets into memory while keeping files on disk.
   - `--certificates-dir`: Runs asynchronously after DCL/certificate service initialization; validates all certs in `*.paa.der` / `*.paa.pem` before importing, upgrades `test` to `prod` for `.prod.paa.*`, and unlinks valid files after import.
   - `--ota-provider-dir`: Requires `--enable-test-net-dcl` (logs warning and ignores otherwise); imports non-`.json` regular files into `OtaBlobStore` (`"local"` source) and unlinks each file after successful import.
