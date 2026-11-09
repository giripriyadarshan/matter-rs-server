# Survey BLE Proxy Protocol, Legacy Data Migration, and Custom Clusters in matterjs-server

Type: research
Status: closed
Blocked by: none

## Question

How does `matter-js/matterjs-server` implement its auxiliary protocols and compatibility layers across `packages/ble-proxy`, `packages/matter-server/src/converter`, `packages/custom-clusters`, and `packages/ws-controller/src/controller`? Specifically:
1. What is the exact `/ble` WebSocket protocol (`docs/ble-proxy-protocol.md` and `packages/ble-proxy/src/*`) for remote BLE scanning, GATT connection lifecycle, characteristic C1 writes, C2 notifications, C3 reads, MTU negotiation, and single-proxy takeover/handover?
2. What on-disk files (`chip.json`, `<fabric_id>.json`, `<server_id>.json`, certificate/key encodings, and node attribute caches) do `LegacyDataLoader`, `ChipConfigData`, `LegacyDataInjector`, and `LegacyDataWriter` read and write when migrating from Python Matter Server or `matterjs-server`?
3. How are custom vendor clusters (`packages/custom-clusters` for Aqara, Eve, Heiman, IKEA, Inovelli, Neo, TCL, ThirdReality, Wago, Yeelight, draft electrical measurement, and unit testing), `CustomClusterPoller`, `TimeSyncManager`, `ThreadDiagnosticsService` (`_trel._udp` + OTBR REST port 8081), `revocation-sets.ts`, `certificates.ts`, and `ota.ts` structured?

## Resolution

Completed a primary-source survey of `matter-js/matterjs-server` (commit `0bd06f222a3d51415980022c5f207705de57b8aa`) and `@matter/thread-br-client` (`matter-js/matter.js` commit `8035cfb405e421a1bc3d8f5bf9c0d60e9b9e5139`) in [02-ble-proxy-legacy-migration-and-custom-clusters.md](../research/02-ble-proxy-legacy-migration-and-custom-clusters.md):

1. **BLE Proxy Protocol (`/ble`)**: Documented the version 1 handshake (`hello` / `hello_response`, 10s timeout, close codes `4001`-`4003`), 15s ping / 45s liveness checks, multi-client broadcast scanning with per-peripheral ownership, connected-seer handover, and 15-minute expiry (`BleProxyHandler`), all 12 JSON commands (including atomic `write_and_subscribe` for the C1/C2 BTP handshake), 4 events, 3-byte-header binary frames (`0x01` C1 write, `0x02` C2 notification, `0x03` C3 read response), and all 18 `BleProxyErrorCode` values.
2. **Legacy Data Migration & `ConfigStorage`**: Documented `chip.json` (`sdk-config` TLV schemas for `f/<idx>/*` and `g/*`, `ExampleOpCreds*` SEC1 DER / 97-byte raw keypairs, `"temporary ipk 01"` default IPK, ephemeral P-256 NOC rotation), `<compressed_fabric_id>.json` + `.backup` rotation, `ServerIdResolver` (`"server"` -> `"server-<hex(fabricId)>-<hex(vendorId)>"`), `LegacyDataInjector` direct/full attribute injection, `ConfigStorage` keys, and `LegacyDataWriter` (30s debounced node add/remove sync).
3. **Custom Clusters, Pollers, Thread Diagnostics, and Startup Ingestion**: Cataloged all 18 custom cluster schemas across 12 vendor/draft modules plus WAGO's `WindowCovering` extension, `NodeProcessor` (2s serial inter-node delay + concurrent LIT ICD batching), `CustomClusterPoller` (Eve `0x130afc01` energy polling when `0x0090` is absent), `TimeSyncManager` (`SetUtcTime`/`SetTimeZone`/`SetDstOffset` with IANA transition scanning), `ThreadDiagnosticsService` (`_meshcop._udp` + `_trel._udp` mDNS, OTBR REST port 8081 probing and active-dataset credential bootstrap, CoAP/REST hybrid multicast streaming), `NetworkTopologyService`, `OtaUploadRegistry` (`/ota-upload/<32-hex>`), and `--revocation-sets-dir`, `--certificates-dir`, and `--ota-provider-dir` startup loaders.
