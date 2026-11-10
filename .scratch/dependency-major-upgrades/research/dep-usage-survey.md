# Dependency Usage Survey: 10 Crates Behind Latest

On 2026-11-10, this read-only survey was run at `matter-rs-server@10fa697` (downstream workspace) and `matter-rs@1bcde5e` (upstream `rs-matter-controller`). It covers the 10 crates that `cargo update --dry-run --verbose` reported behind latest: base64 0.22.1 (0.23.1), chacha20poly1305 0.10.1 (0.11.0), generic-array 0.14.7 (0.14.9), getrandom 0.2.17 (0.4.3), hkdf 0.12.4 (0.13.0), hmac 0.12.1 (0.13.0), p256 0.13.2 (0.14.0), rand_core 0.6.4 (0.10.1), reqwest 0.12.28 (0.13.5), sha2 0.10.9 (0.11.1).

Method: grep and view over sources and manifests, mechanical signature scans (Python, read-only), `cargo tree --locked --offline` (inverse, duplicates, features), a read-only parse of `Cargo.lock`, local registry sources, and the local sparse-index cache. No file in either repository was modified. `Cargo.lock` md5 was `9f18018bef604f2de82d5a9654d06517` before and after.

Path conventions used below:

- Downstream paths are relative to `/home/gp/Projects/matter-rs-server` (for example `crates/rs-matter-ws-controller/src/codec.rs:1441`). Short forms: `ws-client` = `crates/rs-matter-ws-client`, `ws-controller` = `crates/rs-matter-ws-controller`, `server` = `crates/matter-rs-server`.
- `upstream:` paths are relative to `/home/gp/Projects/matter-rs/crates/rs-matter-controller` (for example `upstream:src/seal.rs:291`).
- `REG:` = `~/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/`; `IDX:` = `~/.cargo/registry/index/index.crates.io-1949cf8c6b5b557f/.cache/`.

## Key Findings

1. Our code calls only 4 of the 10 crates directly: base64 (21 call sites in `src`), sha2 (3 `Sha256::digest` sites), getrandom (2 sites), and reqwest (3 client constructions). All of them live in `ws-client` and `ws-controller`; `server/src` calls none of the 10.
2. `ws-controller` declares chacha20poly1305, hkdf, hmac, p256, and rand_core but never names them (0 references in `src` or `tests`, no `extern crate`, and upstream exports no macros that could expand to those paths). `server` declares sha2 (never used) and base64 (used only by `server/tests/e2e_matter_server.rs`).
3. No type or trait from any of the 10 crates crosses the `rs-matter-controller` public API. A scan of all 1,251 upstream `fn` signatures (public, private, and trait methods) found 0 that mention them; the only type position is the private field `client: reqwest::Client` in `ReqwestDclTransport` (`upstream:src/dcl.rs:309`). Upstream re-exports none of them. Our own crates expose none either (0 of 1,551 `fn` signatures).
4. Upstream declares 9 of the 10 directly (all except generic-array), with the same version requirements and features as `ws-controller`.
5. Our crates depend on upstream crypto behavior only through byte-array facades: `generate_p256_keypair`, `public_key_from_secret`, `CanonPkcPublicKeyRef::try_from_slice`, `derive_compressed_fabric_id`, `compute_key_identifier`, `compute_ota_digest`, and `AeadSecretSeal` / `SecretSeal`.
6. Neither repository has a committed fixture or known-answer vector for any crypto or encoding output. Every key, sealed envelope, digest, certificate, OTA image, and base64 expectation is generated at test time by the same crate versions, so the tests prove self-consistency only, not cross-version or cross-implementation compatibility.
7. generic-array is held at 0.14.7 by an exact `=0.14.7` requirement in crypto-common 0.1.7, the newest 0.1.x release. rand_core 0.6.4 and getrandom 0.2.17 are also pulled in transitively; getrandom 0.2 comes in through ring 0.17.14, the newest ring release, which still requires `getrandom ^0.2.10`.
8. Upstream `.scratch/` has no ticket for these upgrades. The only related item is the Schedule 5 duty to review `cargo update --dry-run`. A concurrent session created the untracked `.scratch/matter-js-parity/` during this survey; its open tickets 03, 05, 13, and 17 (rs-matter adoption, duplicate crypto versions, sealing-key lifecycle, persisted-state migration) could reshape the upgrade (section 5).

## 1. Usage Map

### 1.1 Declarations and Resolved Features

| Crate | ws-client | ws-controller | server | upstream |
|---|---|---|---|---|
| base64 | `"0.22"` (Cargo.toml:13) | `"0.22"` (:15) | `"0.22"` (:28) | `"0.22"` (:20) |
| chacha20poly1305 | - | `"0.10"` (:17) | - | `"0.10"` (:22) |
| generic-array | - | - | - | - |
| getrandom | - | `"0.2"` (:18) | - | `"0.2"` (:23) |
| hkdf | - | `"0.12"` (:20) | - | `"0.12"` (:25) |
| hmac | - | `"0.12"` (:21) | - | `"0.12"` (:26) |
| p256 | - | `"0.13"`, features `ecdsa`, `arithmetic`, `pem` (:22) | - | same (:27) |
| rand_core | - | `"0.6"`, features `getrandom` (:23) | - | same (:28) |
| reqwest | - | `"0.12"`, `default-features = false`, features `json`, `rustls-tls`, `stream` (:24) | - | same (:30) |
| sha2 | `"0.10"` (:18) | `"0.10"` (:27) | `"0.10"` (:33) | `"0.10"` (:34) |

All of these are `[dependencies]` entries; none of our manifests has a `[dev-dependencies]` table.

Resolved features (`cargo tree -e features -i <pkg>`):

- p256 0.13.2: alloc, arithmetic, default, digest, ecdsa, ecdsa-core, pem, pkcs8, sha2, sha256, std.
- rand_core 0.6.4: alloc, default, getrandom, std.
- getrandom 0.2.17: default, std.
- base64 0.22.1: alloc, default, std.
- chacha20poly1305 0.10.1: alloc, default, getrandom, rand_core.
- sha2 0.10.9: default, std.
- hmac 0.12.1: default, reset.
- hkdf 0.12.4: default.
- reqwest 0.12.28: json, stream, rustls-tls, rustls-tls-webpki-roots, rustls-tls-webpki-roots-no-provider, `__rustls`, `__rustls-ring`, `__tls`.

### 1.2 Declared vs Used

Counts are call sites (encode/decode/digest/getrandom/builder calls), excluding `use` lines.

| Crate | ws-client src | ws-controller src | server src | All tests |
|---|---|---|---|---|
| base64 | 2 | 19 | 0 | 42 (4 files) |
| sha2 | 1 | 2 | 0 (declared, unused) | 0 |
| getrandom | not declared | 2 | not declared | 0 |
| reqwest | not declared | 3 builders (plus request and response calls) | not declared | 0 direct |
| chacha20poly1305, hkdf, hmac, p256, rand_core | not declared | 0 (declared, unused) | not declared | 0 |
| generic-array | not declared | not declared | not declared | 0 |

### 1.3 Direct Call Sites in `src`, by Module

| Module | Lines | API | Domain purpose | Count |
|---|---|---|---|---|
| ws-client `src/lib.rs` | 11, 15 | `use base64::Engine as _`; `use sha2::{Digest, Sha256}` | imports | - |
| ws-client `src/lib.rs` | 3998-3999 | `Sha256::digest`; `general_purpose::STANDARD.encode(&key_seed[..16])` | `MatterWsClient::from_stream` derives a deterministic `Sec-WebSocket-Key` from `"{host}:{ws_path}:matter-ws-client"` | sha2 1, base64 1 |
| ws-client `src/lib.rs` | 4206 | `STANDARD.encode(digest)` | `rfc6455_sec_websocket_accept`; the SHA-1 is hand-rolled at 4209, not from sha2. Callers: lib.rs:4000 (client check), lib.rs:4151 (`accept_server_stream`), `server/src/server.rs:1961` (Matter Server upgrade for `/ws` and `/ble`) | base64 1 |
| ws-controller `src/ble_proxy.rs` | 11; 1381, 1681, 2378 (decode); 2318, 2406, 2423 (encode) | `STANDARD as BASE64` encode/decode | BLE Proxy JSON on `/ble`: `characteristic_notification.value`, `device_discovered.service_data` (expects 8-byte Matter service data), `read_characteristic` result `value`, BTP handshake and atomic subscribe `write_and_subscribe.write_value`, `write_characteristic.value` | 6 |
| ws-controller `src/camera.rs` | 9; 4232 | `STANDARD.encode(&frame.data)` | Camera Stream Session `camera_snapshot` result `CameraSnapshotResult.data` | 1 |
| ws-controller `src/codec.rs` | 6; 1436, 1441, 1442, 1564 (encode); 1920, 1923, 1926, 1929 (decode) | `STANDARD` encode; decode chain `STANDARD`, `STANDARD_NO_PAD`, `URL_SAFE`, `URL_SAFE_NO_PAD` | Cluster Codec Registry: OctetString (and non-UTF-8 Utf8String) TLV to JSON, unmodeled Octets, and `decode_wire_octet_string` (accepts a `"hex:"` prefix, base64 variants, or JSON byte arrays) | 8 |
| ws-controller `src/legacy.rs` | 11; 275 | `STANDARD.decode` | `LegacyDataLoader`: every `chip.json` `sdk-config` value (Legacy Data Store) | 1 |
| ws-controller `src/loaders.rs` | 8; 569 | `STANDARD.decode` | `--certificates-dir` PAA PEM body (trimmed lines concatenated) | 1 |
| ws-controller `src/services.rs` | 359-360 | fn-local import; `STANDARD.encode` | `tlv_bytes_to_tag_json` for Custom Cluster Poller attributes (Eve energy) emitted as `attribute_updated` Event Notifications | 1 |
| ws-controller `src/services.rs` | 925 | `getrandom::getrandom(&mut [u8; 4])` | Custom Cluster Poller initial delay jitter (30 to 60 s; falls back to 15 s on error) | 1 |
| ws-controller `src/ota_upload.rs` | 1133 | `getrandom::getrandom(&mut [u8; 16])` | `OtaUploadRegistry::reserve_ticket`: OTA Upload Ticket `upload_id` (32 lowercase hex chars, counter fallback on error) | 1 |
| ws-controller `src/session.rs` | 10; 210 | `Sha256::digest` + `hex::encode` | `InvokeDedupKey::payload_sha256_hex`: per WebSocket Session `device_command` dedup key, redacted in `WebSocketSessionSnapshot.in_flight_dedup_keys` | 1 |
| ws-controller `src/thread_diag.rs` | 11; 2459 | `Sha256::digest` + `hex::encode` | `hash_topology`: NetworkTopologyService change detection for `network_topology_updated` | 1 |
| ws-controller `src/thread_diag.rs` | 2539-2540 | fn-local import; `STANDARD.decode` | `decode_base64_or_hex_bytes` for Thread Network Diagnostics `0/53/4` ExtendedPanId (caller at 3072) | 1 |
| ws-controller `src/thread_diag.rs` | 890, 955, 1529 | `reqwest::Client::builder().timeout(..).build()`, `.get(url).header("Accept", ..).send().await`, `Response::status().is_success()` / `.as_u16()`, `Response::json::<serde_json::Value>()` (901, 1556; needs feature `json`), `Response::text()` (977) | ThreadDiagnosticsService OTBR REST: `probe_otbr_rest` (`/node`, `/api/diagnostics`, `/diagnostics`), `fetch_otbr_active_dataset` (`/node/dataset/active`), and `DefaultThreadDiagnosticFetcher::fetch_otbr_rest`. Plain `http://` only (`format_base_url`, 861-868; default port 8081). No streams, no TLS, and errors are only used through `.ok()` or `to_string()` | 3 |

Items from these crates that our three crates never reference, in `src` or `tests`: `ChaCha20Poly1305`, `KeyInit`, `Aead`, `Nonce`, `Payload`, `Hkdf::<Sha256>`, `Hmac`, `Mac`, `p256::SecretKey`, `p256::PublicKey`, `p256::ecdsa`, `p256::pkcs8`, `p256::pem`, `rand_core::OsRng`, `rand_core::RngCore`, `GenericArray`, and reqwest streaming (`bytes_stream`, `Body::wrap_stream`, `chunk`). The only textual mentions are two comments naming the `chacha20poly1305-v1` scheme (`server/tests/e2e_matter_server.rs:1242`, `:1801`).

For contrast, here is where upstream uses those items:

- chacha20poly1305: `use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce, aead::{Aead, KeyInit, Payload}}` (`upstream:src/seal.rs:4-7`); `ChaCha20Poly1305::new(Key::from_slice(..))` with `encrypt` / `decrypt` and `Payload { msg, aad }` (seal.rs:291-299, 342-350).
- hkdf: `hkdf::Hkdf::<Sha256>::new(Some(salt), ikm)` and `expand` (`upstream:src/rs_matter.rs:350-355`).
- hmac: `use hmac::{Hmac, Mac}` (rs_matter.rs:103); `Hmac::<Sha256>::new_from_slice`, `update`, `finalize().into_bytes()` (361-370).
- p256: `use p256::ecdsa::{Signature, SigningKey, VerifyingKey, signature::{Signer, Verifier}}` (rs_matter.rs:104-107); `VerifyingKey::from_sec1_bytes` (229, 312), `SigningKey::from_slice` (265, 280, 295), `to_encoded_point(false)` (268, 282), `sign` (297), `Signature::from_slice` + `verify` (314-316). No `SecretKey`, `PublicKey`, `pkcs8`, or `pem` API is used; PEM is hand-rolled with base64 at rs_matter.rs:2979 and 3085.
- sha2: `use sha2::{Digest as _, Sha256}` (rs_matter.rs:108); `Sha256::new` / `update` / `finalize` (326-333).
- getrandom: 11 `getrandom::getrandom` sites at authority.rs:433, commissioning.rs:1052, controller.rs:709, 716, 855, domain.rs:396, ota.rs:1653, rs_matter.rs:263, seal.rs:231, 240, 288.
- base64: ota.rs:11 (import), 686 (`OtaCandidate.ota_checksum_base64` encode), 965 (DCL `otaChecksum` decode); rs_matter.rs:2881 (import), 2979 (`X509DaaCert::encode_pem`), 3085 (PEM decode).
- reqwest: `ReqwestDclTransport` (dcl.rs:306-350): builder with a 5 s timeout (314-319), `get`, `header`, `send`, `status`, `text` (334-347). It is the default transport of `DclClient::new` (dcl.rs:1099-1104).
- rand_core: 0 references upstream.

### 1.4 Indirect Use Through the Upstream Facade

| Our call site | Upstream item (definition) | Crates used inside | Purpose |
|---|---|---|---|
| `server/src/server.rs:134` | `rs_matter::crypto::generate_p256_keypair` (rs_matter.rs:261) | getrandom, p256 (`SigningKey::from_slice` validity check) | 32-byte master key for `seal-master.key`; the P-256 secret scalar is reused as the ChaCha20-Poly1305 key |
| `server/src/server.rs:130`, `:137` | `seal::AeadSecretSeal::try_new` (seal.rs:201) | chacha20poly1305, getrandom | default `SecretSeal` of the Matter Server |
| `ws-controller/src/config.rs:491, 502, 514, 525, 1543, 1679, 1743, 1863` | `SecretSeal::seal` / `open` (seal.rs:166, 169) | chacha20poly1305, getrandom | ConfigStorage sealed default and named Wi-Fi and Thread credentials |
| `ws-controller/src/handler.rs:5957-5958` | `SecretSeal::seal` with `aad_node_icd_key` (seal.rs:22) | chacha20poly1305, getrandom | sealed ICD key (`IcdClientRecord`) |
| `ws-controller/src/legacy.rs:1903, 1916, 1917, 1947, 1991` | `SecretSeal::seal` with `AAD_FABRIC_*` (seal.rs:12-18) | chacha20poly1305, getrandom | `LegacyDataInjector` seals migrated CA, ICAC, NOC, and IPK |
| `ws-controller/src/legacy.rs:1956` | `generate_p256_keypair` | getrandom, p256 | ephemeral Controller NOC rotation |
| `ws-controller/src/legacy.rs:1173, 1577`; `loaders.rs:794` | `CanonPkcPublicKeyRef::try_from_slice` (rs_matter.rs:216) | p256 (`VerifyingKey::from_sec1_bytes`) | validate 65-byte SEC1 public keys |
| `ws-controller/src/legacy.rs:1176, 1192` | `public_key_from_secret` (rs_matter.rs:277) | p256 | derive and cross-check the public key from a `chip.json` scalar |
| `ws-controller/src/legacy.rs:596` | `derive_compressed_fabric_id` (rs_matter.rs:346) | hkdf, hmac, sha2 | Legacy Data Store `<compressed_fabric_id>.json` naming |
| `ws-controller/src/legacy.rs:1475, 1557`; `loaders.rs:692`; `handler.rs:3619` | `compute_key_identifier` (rs_matter.rs:337) | sha2 | 20-byte SKID fallback for certificates and PAA cache records |
| `ws-controller/src/ota_upload.rs:1395`; `loaders.rs:855` | `store::compute_ota_digest` (store.rs:4068) | sha2 | outer SHA-256 passed to `OtaBlobStore::verify_and_commit` (dual-checksum gate) |
| `server/src/server.rs:734` | `dcl::DclClient::new` (dcl.rs:1101), which uses `ReqwestDclTransport` | reqwest, rustls, ring, webpki-roots | DCL HTTPS lookups at runtime |

### 1.5 Tests (Checked Separately)

Direct use in tests is base64 only:

| Test file | Import | Calls | Purpose |
|---|---|---|---|
| `server/tests/e2e_matter_server.rs` | :10 | 13 (12 encode, 1 decode) | raw WebSocket key (283), BLE Proxy service data (1033), GATT write decode (1135), `chip.json` `sdk-config` fixture values (1618-1627) |
| `ws-controller/tests/ble_proxy_and_ota_upload.rs` | :9 | 3 (312 and 439 encode, 554 decode) | BLE Proxy service data and GATT writes |
| `ws-controller/tests/codec_and_custom_clusters.rs` | :6 | 6 encode (238, 261, 344, 345, 479, 533) | expected Cluster Codec Registry octet strings |
| `ws-controller/tests/config_legacy_and_loaders.rs` | :9 | 20 encode (525-573, 1161-1185) | `chip.json` `sdk-config` fixture values |
| `ws-client/tests/*` | none | 0 | - |

No test names sha2, getrandom, reqwest, chacha20poly1305, hkdf, hmac, p256, rand_core, or generic-array directly.

Indirect use (through the upstream facade) in tests:

- `generate_p256_keypair`: e2e 4 calls, config_legacy 7.
- `derive_compressed_fabric_id`: e2e:1641, config_legacy:591, :1198.
- `compute_key_identifier`: config_legacy 2.
- `compute_ota_digest`: e2e 1, ble_proxy_and_ota_upload 2, config_legacy 2, ws_session_and_controller_handler 1.
- `AeadSecretSeal::try_from_random`: config_legacy:169, :640, :1005, :1261.
- `SCHEME_CHACHA20_POLY1305_V1` assertions: cli_dashboard_and_logging 2, e2e 8.
- `X509DaaCert::encode_pem`: e2e:1710, config_legacy:803.
- `rfc6455_sec_websocket_accept`: e2e:284.

reqwest runs in tests only through `thread_diagnostics_service_probes_mock_otbr_8081_bootstraps_dataset_and_serializes_batch` (`ws-controller/tests/services_thread_testnodes_and_camera.rs:652`), which serves a local plain-HTTP stub on 127.0.0.1. No test in either repository injects or asserts on `ReqwestDclTransport`; upstream DCL tests use `InMemoryDclTransport` (`upstream:tests/dcl_attestation_and_commissioning.rs:22`, `upstream:tests/ota_and_admin.rs:127`).

## 2. API Boundary with Upstream

### 2.1 Upstream Declarations and Re-exports

- Upstream declares 9 of the 10 directly in `/home/gp/Projects/matter-rs/crates/rs-matter-controller/Cargo.toml`: base64 (:20), chacha20poly1305 (:22), getrandom (:23), hkdf (:25), hmac (:26), p256 (:27), rand_core (:28), reqwest (:30), sha2 (:34). generic-array is not declared.
- Re-exports: `upstream:src/lib.rs:24-71` re-exports only crate-internal items, and `rs_matter.rs:14` and `:1797` re-export only `core::net` types. There is no `pub use` of any external crate and no `pub type` alias that mentions these crates or their types.

### 2.2 Signature Inspection

Mechanical scan:

- All 1,251 `fn` signatures in `upstream:src/*.rs` were scanned, including private functions and trait methods. None mentions base64, chacha20poly1305, getrandom, hkdf, hmac, p256, rand_core, reqwest, sha2, generic_array, the RustCrypto sub-crates (aead, digest, crypto_common, elliptic_curve, ecdsa), or their types (`GenericArray`, `SigningKey`, `VerifyingKey`, `OsRng`, `RngCore`, `Hmac`, `Hkdf`, `Sha256`, `ChaCha20Poly1305`, `KeyInit`, `DecodeError`).
- The only type position is the private field `client: reqwest::Client` (dcl.rs:309).
- There is no `impl From<external error>`. Public errors carry `String`s, for example `DclError::Transport(String)` and the `SealError` variants.
- The same scan over our crates found 0 of 1,551 signatures and no field or `#[from]` that mentions these crates.

Crypto-adjacent items that our crates import (checked by hand):

| Imported item | Upstream signature (file:line) | Boundary types |
|---|---|---|
| `rs_matter::crypto::generate_p256_keypair` | `fn generate_p256_keypair() -> Result<(CanonPkcSecretKey, CanonPkcPublicKey), Error>` (rs_matter.rs:261) | byte-array newtypes |
| `public_key_from_secret` | `fn public_key_from_secret(secret: CanonPkcSecretKeyRef<'_>) -> Result<CanonPkcPublicKey, Error>` (277) | byte arrays |
| `CanonPkcSecretKey`, `CanonPkcPublicKey`, `CanonPkcPublicKeyRef` | `struct CanonPkcSecretKey(pub [u8; 32])` (168); `CanonPkcPublicKey(pub [u8; 65])` (193); `CanonPkcPublicKeyRef<'a>(pub &'a [u8; 65])` (208); `fn try_from_slice(slice: &'a [u8]) -> Result<Self, Error>` (216) | byte arrays |
| `PKC_PRIVKEY_LEN`, `PKC_PUBKEY_LEN`, `PKC_SIGNATURE_LEN` | `usize` consts (113-115) | none |
| `compute_key_identifier` | `fn compute_key_identifier(pubkey: &[u8]) -> [u8; 20]` (337) | byte arrays |
| `derive_compressed_fabric_id` | `fn derive_compressed_fabric_id(rcac_pubkey: CanonPkcPublicKeyRef<'_>, fabric_id: u64) -> Result<u64, Error>` (346) | u64 |
| `seal::SecretSeal` | `fn seal(&self, aad_context: &str, plaintext: &[u8]) -> Result<SealedSecret, SealError>`; `fn open(&self, aad_context: &str, secret: &SealedSecret) -> Result<Vec<u8>, SealError>` (seal.rs:164-169) | str, bytes |
| `seal::AeadSecretSeal` | `fn try_new(key_id: impl Into<String>, key_bytes: [u8; 32]) -> Result<Self, ControllerError>` (201); `try_from_random` (229); private `master_key: [u8; 32]` | bytes |
| `seal::SealedSecret` | private fields `scheme`, `key_id`, `nonce: Vec<u8>`, `ciphertext: Vec<u8>`, `aad_context` (seal.rs:40); serde via `RawSealedSecret` | bytes, String |
| `PlaintextSeal`, `AAD_FABRIC_*`, `aad_node_icd_key`, `SCHEME_*` | seal.rs:363; 12-18; 22; 27, 29 | str, String |
| `store::compute_ota_digest` | `fn compute_ota_digest(digest_type: OtaDigestType, bytes: &[u8]) -> Result<Vec<u8>, OtaError>` (store.rs:4068) | bytes |
| `store::OtaBlobStore` | `put_stream`, `verify_and_commit` (store.rs:4188-4215) | byte slices, `OtaDigestType` |
| `dcl::DclClient`, `DclSourceConfig` | `fn new(source_config: DclSourceConfig) -> Self` (dcl.rs:1101); `DclHttpTransport::get_json(&str, &str) -> BoxFuture<Result<String, DclError>>` (297) | String |
| `rs_matter::attest::X509DaaCert` | struct with `pubkey: [u8; 65]`, `subject_key_id: [u8; 20]`, `signature: [u8; 64]` (rs_matter.rs:2888); `encode_pem() -> Result<String, Error>` (2977) | bytes, String |

The mechanical scan also covers every other imported item: `admin`, `attestation`, `authority`, `btp`, `clusters`, `commissioning`, `controller`, `discovery`, `domain`, `error`, `onboarding`, `ota`, `rs_matter::{cert, tlv, ota, onboard, pairing, transport}`, the `store` records, `subscription`, `topology`, and `virtual_net`. None of them mentions these crates.

### 2.3 Classification

| Crate | Upstream declares / uses | We declare / use | Type crosses boundary | Category |
|---|---|---|---|---|
| base64 | yes / yes (ota.rs, rs_matter.rs) | ws-client, ws-controller, server / yes | no | shared-but-internal |
| sha2 | yes / yes (crypto facade) | ws-client, ws-controller, server / yes (ws-client, ws-controller) | no | shared-but-internal |
| getrandom | yes / yes (11 sites) | ws-controller / yes (2 sites) | no | shared-but-internal |
| reqwest | yes / yes (DCL) | ws-controller / yes (OTBR REST) | no | shared-but-internal |
| chacha20poly1305 | yes / yes (seal.rs) | ws-controller / no | no | shared by declaration only; used in code only upstream, which we reach through `AeadSecretSeal` |
| hkdf | yes / yes | ws-controller / no | no | same; reached through `derive_compressed_fabric_id` |
| hmac | yes / yes | ws-controller / no | no | same; reached through hkdf and through rfc6979 in p256 |
| p256 | yes / yes | ws-controller / no | no | same; reached through `generate_p256_keypair`, `public_key_from_secret`, and `try_from_slice` |
| rand_core | yes / no | ws-controller / no | no | shared by declaration only; used by neither side; needed only transitively |
| generic-array | no / no | no / no | no | transitive only |

No crate is crosses-boundary, and no crate is downstream-only.

## 3. Persisted and Wire Formats

### 3.1 F1: Sealed-Secret Format (`chacha20poly1305-v1`)

- **Producer**: upstream `AeadSecretSeal` (`upstream:src/seal.rs:175-356`) behind the `SecretSeal` trait.
- **Algorithm**: ChaCha20-Poly1305, IETF construction (96-bit nonce, 128-bit tag), from chacha20poly1305 0.10.1.
- **Key derivation**: none. No HKDF, no salt, and no info string. The 32-byte master key is used directly as the cipher key (`ChaCha20Poly1305::new(Key::from_slice(&self.master_key))`, seal.rs:291 and 342). Domain separation comes only from the AAD.
- **Master key source**: `<storage_path>/seal-master.key` (`server/src/server.rs:83-176`):
  - 32 raw bytes, mode 0o600, written atomically through `seal-master.key.new` and a rename. A 64-character hex file is also accepted on read.
  - Generated from the secret scalar of `generate_p256_keypair()`: 32 bytes from getrandom, then the p256 `SigningKey::from_slice` validity check. An out-of-range scalar returns an error rather than a retry.
  - `key_id` is `matter-rs-server-master-v1` (server.rs:87).
- **Nonce**: 12 fresh bytes from `getrandom::getrandom` per seal (seal.rs:287-289), stored in a separate `nonce` field rather than prefixed to the ciphertext.
- **AAD**: the UTF-8 bytes of `aad_context`. Upstream contexts: `matter-rs:fabric:cac:v1`, `matter-rs:fabric:icac:v1`, `matter-rs:fabric:noc:v1`, `matter-rs:fabric:ipk:v1` (seal.rs:12-18), and `matter-rs:node:icd-key:v1:{node_id}` (seal.rs:22). Downstream contexts: `matter-rs:config:wifi-credentials:v1` and `matter-rs:config:thread-dataset:v1` (`ws-controller/src/config.rs:41-44`).
- **Ciphertext layout**: the `Aead::encrypt` output, that is, ciphertext followed by the 16-byte Poly1305 tag. `SealedSecret::validate` (seal.rs:79) requires a 12-byte nonce (seal.rs:95) and `len >= 16` (seal.rs:101).
- **Envelope serialization**: serde struct `{scheme, key_id, nonce, ciphertext, aad_context}` with `deny_unknown_fields` (seal.rs:40-56). The `Vec<u8>` fields serialize as JSON arrays of integers (serde default); the upstream test at `upstream:tests/domain_onboarding_and_seal.rs:417-424` relies on that shape.
- **Where persisted**:
  - `FabricMetadataRecord.{sealed_cac_tlv, sealed_icac_key, sealed_controller_noc_tlv, sealed_ipk_epoch_key}` (`upstream:src/store.rs:65-75`) and `IcdClientRecord.sealed_icd_key` (store.rs:281-282), stored in `<storage>/<server_id>/controller.redb` (`RedbControllerStore`, falling back to `DirControllerStore`; server.rs:682-685).
  - `ServerConfigRecord.{sealed_wifi_credentials, sealed_thread_dataset}` (config.rs:600-602) and `NamedCredentialEntry.{sealed_credentials, sealed_dataset}` (config.rs:276-278), stored in `<storage>/<server_id>/config.json`.
  - All of these are opened again after every restart.
- **Tests that pin it**:
  - Upstream: `aead_secret_seal_encrypts_with_unique_nonces_and_rejects_aad_swap_or_tampering` (`upstream:tests/domain_onboarding_and_seal.rs:332`), `plaintext_seal_binds_aad_context_and_rejects_cross_field_swaps` (:438), `sealed_secret_try_new_and_serde_reject_invalid_envelope_invariants` (:449), and the envelope serde check in `upstream:tests/repo_guardrails.rs:935-946`.
  - Downstream: `default_aead_secret_seal_master_key_creation_reload_and_hex_support` (`server/tests/cli_dashboard_and_logging.rs:1032`: 32-byte file, 0o600, scheme and key_id, reload then open, 64-hex key).
  - Downstream: `e2e_ble_proxy_websocket_handshake_and_btp_device_commissioning` (`server/tests/e2e_matter_server.rs:919`; assertions at 1241-1293 cover the master key file, the scheme and key_id in `FabricMetadataRecord` and `config.json`, and no plaintext on disk).
  - Downstream: `e2e_legacy_python_migration_writer_sync_and_startup_directory_ingestion` (e2e:1513; assertions at 1801-1824 cover the migrated CA, ICAC, NOC, and IPK).
  - Downstream: `config_storage_fabric_label_locking_node_id_and_credentials_lifecycle` (`ws-controller/tests/config_legacy_and_loaders.rs:167`), plus the legacy migration tests at :387, :937, and :1080.
- **Prior art (KAT or fixture)**: none.
  - Every seal and open pair runs in one process with one crate version.
  - The only fixed key (the 64-hex case at cli_dashboard_and_logging.rs:1066-1073) still uses a random nonce and only checks a round trip.
  - No committed envelope sealed by chacha20poly1305 0.10.1 exists, and no RFC 8439 AEAD vector is checked.

### 3.2 Other Formats

| ID | Format | Where | Depends on | Kind | Tests that pin it | Prior art |
|---|---|---|---|---|---|---|
| F2 | `seal-master.key` | server.rs:83-176 | getrandom, p256 (scalar validity only) | persisted; read at every start | cli_dashboard_and_logging.rs:1032; e2e:1243-1251 | generated at test time; one fixed 64-hex key, no ciphertext vector |
| F3 | compressed fabric ID = HKDF-SHA256(salt = fabric_id as 8 big-endian bytes, ikm = RCAC public key bytes 1..65, info `"CompressedFabric"`, output 8 bytes) | upstream rs_matter.rs:346-358 and domain.rs:277-296; ours legacy.rs:595-597 | hkdf, hmac, sha2 | persisted in `FabricIdentity` inside `FabricMetadataRecord` (read back, not re-derived); names the Legacy Data Store files `<storage>/<compressed_fabric_id>.json` and `.json.backup` in decimal (legacy.rs:2580-2590, 2896-2908; server.rs:847-860; handler.rs:1884); sent on `/ws` as `ServerInfoMessage.compressed_fabric_id` (handler.rs:2301; ws-client lib.rs:1138) | e2e:1513 (expected name derived at e2e:1641); config_legacy_and_loaders.rs:387 (:591) and :1080 (:1198) | derived at test time by the same function; no Matter specification vector |
| F4 | `chip.json` `sdk-config` values: base64 `STANDARD`, canonical padding required, no whitespace tolerance beyond `trim()` | legacy.rs:270-280 | base64 | persisted input (Legacy Data Store, read once) | config_legacy_and_loaders.rs:387 and :1080; e2e:1513 | fixtures encoded at test time with base64 0.22.1; no committed `chip.json` |
| F5 | `chip.json` P-256 keys: 97-byte raw (`0x04`, X, Y, then d), SEC1 `ECPrivateKey` DER, or SEC1 wrapped in PKCS#8 (hand-rolled ASN.1 walker, not the p256, sec1, or pkcs8 crates) | legacy.rs:1153-1233; validated through upstream `try_from_slice` and `public_key_from_secret` (p256) | p256 (validation and derivation only) | persisted input | raw: config_legacy:387 (:455-459, :467), :1080 (:1126), e2e:1580-1586; SEC1: config_legacy:387 through the helper `encode_sec1_der_keypair` (:82, :462, :474); PKCS#8: no test | keys from `generate_p256_keypair` at test time; SEC1 DER built by a test helper; no committed key; the PKCS#8 path is untested |
| F6 | PEM certificates from `--certificates-dir`: base64 `STANDARD` (strict) over concatenated trimmed lines | loaders.rs:560-590; upstream encode at rs_matter.rs:2977-2985 | base64 | persisted input | `startup_loaders_revocations_paa_certs_and_ota_provider_dir` (config_legacy:741; PEM at :803-809); e2e:1513 (:1709-1710) | PEM produced at test time by upstream `encode_pem` with base64 0.22.1 |
| F7 | OTA SHA-256 digests: the outer digest from `compute_ota_digest`; the inner `image_digest` is compared with the digest the vendor wrote into the OTA header; `OtaImageMetadataRecord.{header_sha256, full_file_digest, payload_digest}` | ours ota_upload.rs:1395-1428 and loaders.rs:855-865; upstream store.rs:4068-4171 and 786-800 | sha2 | persisted in the controller store; compared only at ingest (store.rs:862-875 later checks only that they are non-zero); the inner check compares against an externally computed value | `build_valid_ota_image` helpers (ble_proxy_and_ota_upload.rs:79, e2e:200); `ota_upload_registry_orphan_cleanup_symlink_rejection_and_all_http_status_codes` (ble_proxy_and_ota_upload.rs:790); `e2e_two_step_ota_upload_http_statuses_and_node_firmware_update` (e2e:1306); `startup_loaders_revocations_paa_certs_and_ota_provider_dir` (config_legacy:741); `all_44_api_commands_over_virtual_fabric_network_and_test_nodes` (ws_session_and_controller_handler.rs:573) | images and digests generated at test time with `compute_ota_digest`; no committed `.ota` image and no SHA-256 vector |
| F8 | SKID fallback = SHA-256(public key) truncated to 20 bytes | upstream rs_matter.rs:337-342; ours legacy.rs:1475, 1557, loaders.rs:692, handler.rs:3619 | sha2 | persisted (PAA cache records, authority certificates) | config_legacy:741; legacy tests | self-consistent only |
| F9 | Cluster Codec Registry octet strings on `/ws`: encode with `STANDARD` (padded); decode tries a `hex:` prefix, then `STANDARD`, `STANDARD_NO_PAD`, `URL_SAFE`, `URL_SAFE_NO_PAD`, then JSON byte arrays | codec.rs:1436-1442, 1564, 1912-1945; services.rs:360 | base64 | wire (`/ws` attribute values, Command Message args and results, Event Notifications) | `tag_based_attribute_struct_and_list_round_trip` (codec_and_custom_clusters.rs:220), `name_based_command_and_event_conversion_with_field_name_overrides` (:278), `bitmap32_packing_and_unpacking_and_octet_string_encodings` (:426), `u64_and_128_bit_integers_and_unmodeled_fallback` (:494) | expectations computed with `BASE64.encode` from the same crate; no literal vectors; the `NO_PAD` and `URL_SAFE` fallbacks are untested |
| F10 | BLE Proxy JSON on `/ble`: base64 `STANDARD` (strict) for `write_value`, `value`, the `read_characteristic` result, `characteristic_notification.value`, and `device_discovered.service_data` | ble_proxy.rs:1381-2423 | base64 | wire (`/ble`) | `ble_proxy_pre_scan_30s_wait_and_multi_client_broadcast_ownership_failover` (ble_proxy_and_ota_upload.rs:232), `ble_proxy_full_btp_commissioning_and_gatt_simulation_over_websocket_ble_proxy` (:405), `e2e_ble_proxy_websocket_handshake_and_btp_device_commissioning` (e2e:919) | encoded and decoded at test time with the same crate; the literal `"AAj/D1ABAIA="` (ws_client_wire_models.rs:897) is only a String serde round trip, not a decode vector |
| F11 | `camera_snapshot` `CameraSnapshotResult.data`: base64 `STANDARD` | camera.rs:4232 | base64 | wire (`/ws`) | `camera_start_stream_5_rung_ladder_eviction_and_talkback_sdp_rewriting` (services_thread_testnodes_and_camera.rs:1661; checks only `!snap.data.is_empty()` at :1867) | not pinned |
| F12 | WebSocket upgrade headers: client key = base64(SHA-256(seed) first 16 bytes); accept = base64(SHA-1(key + GUID)) with a hand-rolled SHA-1 | ws-client lib.rs:3998-4000, 4198-4207; server.rs:1961 | sha2 (client key only), base64 | wire (HTTP upgrade for `/ws` and `/ble`) | every client connect in the e2e and controller tests; raw helper `connect_raw_websocket_tcp` (e2e:280) | the expected accept value is computed by the same function. The RFC 6455 sample key appears at e2e:450 only on the unclaimed-upgrade path, and its known accept value is never asserted |
| F13 | OTA Upload Ticket `upload_id`: 16 bytes from getrandom, as 32 lowercase hex chars | ota_upload.rs:1131-1142 | getrandom | wire (`initiate_ota_upload` result, `POST /ota-upload/:ticket_id`); kept in memory only | ws_session_and_controller_handler.rs:573 (:1127 length 32); e2e:1306 (:1369, :1385-1395); ble_proxy_and_ota_upload.rs:790 (:874) | format pinned (length and hex charset through route checks); values are random |
| F14 | `InvokeDedupKey` text `...:sha256:<64 hex>` | session.rs:207-231 | sha2 | diagnostics (`WebSocketSessionSnapshot`, SIGUSR2 dump); not persisted | `in_flight_dedup_keys_redact_payload_with_sha256_digest` (ws_session_and_controller_handler.rs:1762) | prefix and 64-hex length pinned; the digest value is not |
| F15 | `hash_topology` SHA-256 hex | thread_diag.rs:2440-2461 | sha2 | in-memory dedup of `network_topology_updated`; not persisted | `thread_details_poller_and_network_topology_service_sha256_deduplication_and_refresh` (services_thread_testnodes_and_camera.rs:806; :907) | self-consistency only |
| F16 | OTBR REST over plain HTTP (port 8081) | thread_diag.rs:861-1000, 1505-1575 | reqwest (feature `json`) | wire (external HTTP) | `thread_diagnostics_service_probes_mock_otbr_8081_bootstraps_dataset_and_serializes_batch` (services_thread_testnodes_and_camera.rs:652) | local stub at test time |
| F17 | DCL HTTPS (upstream `ReqwestDclTransport` over rustls with ring and webpki-roots) and DCL `otaChecksum` base64 | upstream dcl.rs:306-350, ota.rs:963-975; reached from server.rs:734 | reqwest, base64 | wire (external HTTPS) | none for the reqwest transport | not pinned |

Note: upstream also persists P-256 ECDSA signatures inside the RCAC and ICAC TLV (`FabricMetadataRecord.rcac_tlv` and `icac_tlv`) and inside issued certificates. They are produced by p256 with RFC 6979 deterministic nonces (rfc6979 over hmac) and verified by p256. Verification does not depend on the crate version, and no test pins the signature bytes.

### 3.3 Prior-Art Summary

- No committed fixtures exist in either repository. Neither repository uses `include_bytes!` or `include_str!`. Neither crate tree contains `.json`, `.der`, `.pem`, `.bin`, `.ota`, or `.key` files outside `target/`; the upstream crate directory has no non-Rust files except `Cargo.toml`.
- No test contains a 64-hex digest literal. The only base64-looking literals in tests (`"AAj/D1ABAIA="` and `"AA=="` in a Test Node import dump at services_thread_testnodes_and_camera.rs:1047) are never decoded as vectors.
- Everything else is generated at test time with the same crate versions, so an upgrade that changed an output consistently on both sides would still pass the current tests.

### 3.4 Unpinned Behavior an Upgrade Could Change Unnoticed

1. Decrypting a `chacha20poly1305-v1` envelope sealed by an older build (no committed envelope, no RFC 8439 vector).
2. HKDF-SHA256 compressed fabric ID values (no Matter specification vector), which affect Legacy Data Store file names and Server Info.
3. SHA-256 outputs (`compute_ota_digest`, `compute_key_identifier`, `InvokeDedupKey`, `hash_topology`, the client `Sec-WebSocket-Key`).
4. base64 alphabet, padding, and leniency: strict `STANDARD` decode on `/ble`, `chip.json`, and PEM, and the four-engine fallback chain in `decode_wire_octet_string`.
5. RFC 6455 `Sec-WebSocket-Accept` (hand-rolled SHA-1 plus base64) against an independent peer.
6. PKCS#8-wrapped `chip.json` keys.

## 4. Dependency Graph Facts

### 4.1 generic-array 0.14.7 (`cargo tree --locked --offline -i generic-array@0.14.7 -e normal,build`)

- Direct dependents: aead 0.5.2, block-buffer 0.10.4, crypto-bigint 0.5.5, crypto-common 0.1.7, elliptic-curve 0.13.8, inout 0.1.4, sec1 0.7.3.
- These are reached from three directions:
  - chacha20poly1305: through aead, through cipher and inout, and through poly1305 and universal-hash.
  - digest 0.10.7: through sha2, hmac, hkdf, ecdsa, signature, and rfc6979.
  - elliptic-curve: through p256, ecdsa, primeorder, sec1, and crypto-bigint.
- Exact pin: `REG:crypto-common-0.1.7/Cargo.toml:53-55` declares `[dependencies.generic-array] version = "=0.14.7" features = ["more_lengths"]`.
- crypto-common 0.1.7 is the newest 0.1.x release. The index cache lists 0.1.4 through 0.1.7, then 0.2.1 and 0.2.2.
- Its CHANGELOG entry (0.1.7, 2025-11-12) says only "Pin generic-array to v0.14.7" (RustCrypto/traits PR 2088). This confirms the cause that `.scratch/wiki/toolchain-and-edition.md:81` left unverified.
- Other dependents ask for compatible ranges: aead, block-buffer, crypto-bigint, and inout `"0.14"`, elliptic-curve `"0.14.6"`, and sec1 `"0.14.7"`.
- generic-array 0.14.9 has the same dependency set as 0.14.7 (typenum, version_check, optional serde and zeroize) and declares no `rust_version`.
- crypto-common 0.2.2 depends on `hybrid-array ^0.4.7` instead of generic-array.

### 4.2 Duplicates Today (`cargo tree --locked --offline -d -e normal,build`)

- base64 0.22.1 (ours, upstream, and reqwest 0.12.28) vs base64 0.23.1 (hyper-util 0.1.21, under reqwest and hyper-rustls).
- syn 2.0.119 (tracing-attributes) vs syn 3.0.10 (other proc macros).
- There are no other duplicates.

### 4.3 Transitive Users of rand_core 0.6 and getrandom 0.2

- rand_core 0.6.4: crypto-bigint 0.5.5, crypto-common 0.1.7, elliptic-curve 0.13.8, ff 0.13.1, group 0.13.0, and signature 2.2.0, plus the unused direct declarations in upstream and `ws-controller`.
- getrandom 0.2.17: rand_core 0.6.4 (feature `getrandom`) and ring 0.17.14 (the rustls crypto provider behind reqwest `rustls-tls`; requires `getrandom ^0.2.10`, and 0.17.14 is the newest ring in the index cache), plus the direct use upstream and in `ws-controller`.

### 4.4 Lock-Only Entries

- `Cargo.lock` also lists getrandom 0.4.3, rand 0.10.3, rand_core 0.10.1, chacha20 0.10.2, rand_pcg 0.10.2, and cpufeatures 0.3.1.
- All of them sit under quinn-proto 0.11.19, which comes from quinn 0.11.12 under reqwest 0.12.28.
- quinn is recorded because reqwest's `__rustls-ring` feature contains the weak feature `quinn?/ring` (`REG:reqwest-0.12.28/Cargo.toml`, features block around lines 74-78). Feature `http3` is off, so none of them is compiled in the host normal, build, or dev graph (0 matches in `cargo tree`).

### 4.5 Target-Version Metadata

These facts come from the local index cache (`IDX:`) and local registry sources (`REG:`), not from a dependency resolution.

| Target | rust_version | Notable facts |
|---|---|---|
| base64 0.23.1 | 1.71 | no dependencies. The `general_purpose::STANDARD`, `STANDARD_NO_PAD`, `URL_SAFE`, and `URL_SAFE_NO_PAD` consts and `Engine::encode` / `decode` remain. The `PAD` config still has `RequireCanonical` decode padding and no trailing bits (`REG:base64-0.23.1/src/engine/general_purpose/mod.rs:337-343, 436-501`). New default-on feature `simd-unsafe` (RELEASE-NOTES 0.23.0) |
| chacha20poly1305 0.11.0 | 1.85 | aead ^0.6, chacha20 ^0.10, cipher ^0.5, poly1305 ^0.9; default features alloc and getrandom. Source not cached, so the API delta was not verified |
| getrandom 0.4.3 | 1.85 | `getrandom::getrandom` is gone; `fill`, `fill_uninit`, `u32`, and `u64` replace it (`REG:getrandom-0.4.3/src/lib.rs:87-157`). Features: std, sys_rng, wasm_js |
| hkdf 0.13.0 | 1.85 | hmac ^0.13. Source not cached |
| hmac 0.13.0 | 1.85 | digest ^0.11.2. Source not cached |
| p256 0.14.0 | 1.85 | elliptic-curve ^0.14.1, ecdsa-core ^0.17, primeorder ^0.14, sha2 ^0.11 (optional). The features `ecdsa`, `arithmetic`, and `pem` still exist. Source not cached |
| rand_core 0.10.1 | 1.85 | no features at all, so `features = ["getrandom"]` will not resolve against it |
| reqwest 0.13.5 | 1.85.0 | depends on base64 ^0.23. The `rustls-tls` feature no longer exists. `rustls` now means aws-lc-rs plus rustls-platform-verifier, and `rustls-no-provider` exists. There is no `__rustls-ring` feature and no webpki-roots dependency. `json` and `stream` remain, and `Client::builder`, `timeout`, `get`, `status`, `text`, and `json` exist (`REG:reqwest-0.13.5/src/async_impl/client.rs:1450, 2530, 2539`; `response.rs:56, 163, 267`) |
| sha2 0.11.1 | 1.88 | digest ^0.11, cpufeatures ^0.3. `Digest::digest(impl AsRef<[u8]>) -> Output<Self>` (`REG:digest-0.11.3/src/digest.rs:56`). Output is a `hybrid_array::Array`, which implements `AsRef<[T]>` and `Deref` (`REG:hybrid-array-0.4.15/src/lib.rs:588, 718`), so `hex::encode(digest)` and `&key_seed[..16]` should still compile (inferred, not compiled) |
| generic-array 0.14.9 | none | semver-compatible but blocked by the crypto-common 0.1.7 pin |

All target `rust_version` values are at or below the workspace MSRV of 1.92.

## 5. Upstream Plans

- `/home/gp/Projects/matter-rs/.scratch/` holds 31 files: `rs-matter-controller/issues/01..16`, `map.md`, `spec.md`, `research/01..02`, `rust-2024-edition/research/*` (3 files), and `wiki/*` (8 files).
- A case-insensitive grep for `cargo update`, `outdated`, `upgrad`, `bump`, `dependency upgrade`, `dependency baseline`, `semver`, `RustCrypto`, `generic-array`, `crypto-common`, and the 10 crate names with versions finds no ticket, issue, or plan to upgrade any of these dependencies.

Related upstream notes:

- `.scratch/wiki/schedules.md:94`: Schedule 5 (Toolchain, Edition, and MSRV Drift Audit) "reviews MSRV-compatible dependency updates with `cargo update --dry-run` under resolver `3`".
- `.scratch/wiki/toolchain-and-edition.md`, "Schedule 5 Log": only the 2026-11-09 baseline at `matter-rs@8c40f5e` (toolchain and MSRV). No dependency review is recorded.
- `.scratch/rust-2024-edition/research/msrv-probe.md:47`: lists packages without a declared `rust_version`, including chacha20poly1305 0.10.1, crypto-common 0.1.7, generic-array 0.14.7, getrandom 0.2.17, hkdf 0.12.4, hmac 0.12.1, rand_core 0.6.4, and sha2 0.10.9. The maximum declared dependency `rust_version` was 1.88.
- `.scratch/wiki/pit-of-success-standards.md:110`: resolver 3 prefers MSRV-compatible versions on `cargo update`.

Downstream counterparts, for context:

- `/home/gp/Projects/matter-rs-server/.scratch/wiki/toolchain-and-edition.md:79-81` and `.scratch/wiki/schedules.md:69`: the 10-crate baseline at `matter-rs-server@2de8e5d`, with the position that "their major upgrades belong in a coordinated upstream-first change rather than a downstream-only bump".
- `.scratch/rust-2024-edition/research/edition-2024-followups.md:20-24`: the same baseline. It records the generic-array cause as unverified; section 4.1 above verifies it.

Added upstream during this survey: between 01:50 and 02:00 on 2026-11-10, another session created the untracked directory `/home/gp/Projects/matter-rs/.scratch/matter-js-parity/` (`map.md`, 17 issues, 1 research note). It is not part of `matter-rs@1bcde5e`, and this survey did not write it. It names none of the 10 crates as an upgrade target, but four tickets could change the upstream crypto stack or the persisted formats in section 3:

- `issues/03-inventory-facade-and-duplicated-primitives.md` (Status: claimed) classifies each facade primitive, including the crypto primitives, as replace with rs-matter, replace with a crate, keep local, or upstream candidate.
- `issues/05-spike-rs-matter-git-dependency-under-workspace-toolchain.md` (Status: open, blocked by 02) asks for "duplicate crypto crate versions" and MSRV results for a real `rs-matter` git dependency. If adopted, `rs-matter`'s RustCrypto versions would constrain these upgrades.
- `issues/13-decide-secret-redaction-and-sealing-key-lifecycle.md` (Status: open, blocked by 01) asks where the `AeadSecretSeal` key lives across restarts (the F1 and F2 formats).
- `issues/17-decide-persisted-state-ownership-and-schema-migration-contract.md` (Status: open) covers the persisted-state migration contract.

The research note `research/matter-js-v0.18-parity-baseline.md:36` also records that the ICD Check-In path at `src/rs_matter.rs:2477-2552` is an HMAC-derived XOR stream, not AES-CCM.

## 6. Observations for the Spec (Derived)

1. The downstream bump shrinks to 4 crates (base64, sha2, getrandom, reqwest) if the 5 unused `ws-controller` declarations and the unused `server` sha2 are removed instead of upgraded, and if `server` base64 moves to `[dev-dependencies]`.
2. No type crosses the boundary, so downstream could technically upgrade on its own. Doing that before upstream would compile two copies of each shared crate (base64, sha2, getrandom, reqwest, plus the RustCrypto stack underneath). That is consistent with the recorded upstream-first stance and with the strict layering and zero-upstream-modification rule in `CODING_STANDARDS.md` Section 3.
3. Known source changes for our call sites:
   - `getrandom::getrandom` becomes `getrandom::fill` (2 sites downstream, 11 upstream).
   - reqwest needs a new TLS feature selection: `rustls-tls` is gone, and `rustls` brings aws-lc-rs and the platform verifier. This affects only upstream DCL HTTPS; downstream OTBR REST is plain HTTP.
   - rand_core 0.10 has no `getrandom` feature.
   - base64 0.23 adds the default-on `simd-unsafe` feature. `unsafe_code = "forbid"` applies only to our crates, not to dependencies.
4. To catch silent format drift, these known-answer tests could be added downstream (through public upstream APIs, without modifying upstream) before any bump:
   - a committed `chacha20poly1305-v1` envelope sealed with a fixed key, plus the RFC 8439 Section 2.8.2 vector;
   - a Matter compressed fabric ID vector;
   - SHA-256 vectors for `compute_ota_digest` and `compute_key_identifier`;
   - literal base64 vectors, including the `NO_PAD` and `URL_SAFE` fallbacks and strict-padding rejection on `/ble` and `chip.json`;
   - the RFC 6455 `Sec-WebSocket-Accept` sample;
   - a PKCS#8-wrapped `chip.json` key.
5. Vocabulary drift: `GLOSSARY.md` describes the Legacy Data Store file as `<fabric_id>.json`, while code and ADR-0003 use `<compressed_fabric_id>.json`. That name is an HKDF-SHA256 output (F3).
