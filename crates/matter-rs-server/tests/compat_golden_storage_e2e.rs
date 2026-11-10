//! Golden storage compatibility contract (`fixtures/compat/golden-storage/`).
//!
//! The committed set holds a Legacy Data Store (`chip.json` with raw, PKCS#8, and SEC1 P-256 keys,
//! plus the matching `<compressed_fabric_id>.json`), a `config.json` with sealed default and named
//! Wi-Fi and Thread credentials, the `seal-master.key` in both accepted encodings, and the expected
//! values under `expected/`. Every expectation is read from those committed bytes and never
//! recomputed by the code under test. Tests run on scratch copies under `target/test-scratch/`
//! and leave `fixtures/` byte-identical. See `fixtures/compat/README.md` for the rules.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};

use matter_rs_server::server::{DEFAULT_SEAL_KEY_FILE, load_or_create_default_aead_seal};
use matter_rs_server::{CliOptions, MatterServerBuilder};
use rs_matter_controller::domain::{Discriminator, Passcode};
use rs_matter_controller::onboarding::OnboardingPayload;
use rs_matter_controller::rs_matter::cert::{
    DecodedMatterCert, MAX_CERT_DER_LEN, convert_matter_tlv_to_x509_der,
    r#gen::{CertBuilder, MatterCertType},
};
use rs_matter_controller::rs_matter::crypto::{derive_compressed_fabric_id, generate_p256_keypair};
use rs_matter_controller::rs_matter::tlv::{TlvValue, encode_tlv};
use rs_matter_controller::seal::SCHEME_CHACHA20_POLY1305_V1;
use rs_matter_controller::virtual_net::{VirtualCommissionableDevice, VirtualFabricNetwork};
use rs_matter_ws_client::{ApiCommand, MatterWsClient};
use rs_matter_ws_controller::config::ConfigStorage;

const SERVER_ID: &str = "server-1-fff1";
const SEAL_KEY_RAW_FILE: &str = "seal-master.key.bin";
const SEAL_KEY_HEX_FILE: &str = "seal-master.key.hex";

static SCRATCH_COUNTER: AtomicU64 = AtomicU64::new(1);

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("workspace root")
        .to_path_buf()
}

fn golden_storage_dir() -> PathBuf {
    workspace_root()
        .join("fixtures")
        .join("compat")
        .join("golden-storage")
}

fn read_expected(file_name: &str) -> serde_json::Value {
    let path = golden_storage_dir().join("expected").join(file_name);
    let bytes = fs::read(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    serde_json::from_slice(&bytes).unwrap_or_else(|e| panic!("parse {}: {e}", path.display()))
}

struct ScopedScratchDir {
    path: PathBuf,
}

impl ScopedScratchDir {
    fn new(prefix: &str) -> Self {
        let id = SCRATCH_COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let path = workspace_root()
            .join("target")
            .join("test-scratch")
            .join(format!("{prefix}-{pid}-{id}"));
        if path.exists() {
            drop(fs::remove_dir_all(&path));
        }
        fs::create_dir_all(&path).expect("create scratch dir under target/");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for ScopedScratchDir {
    fn drop(&mut self) {
        drop(fs::remove_dir_all(&self.path));
    }
}

fn copy_dir_recursive(src: &Path, dst: &Path) {
    fs::create_dir_all(dst).expect("create copy destination");
    for entry in fs::read_dir(src).expect("read copy source") {
        let entry = entry.expect("dir entry");
        let target = dst.join(entry.file_name());
        if entry.file_type().expect("file type").is_dir() {
            copy_dir_recursive(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), &target).expect("copy fixture file");
        }
    }
}

fn snapshot_tree(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fn walk(dir: &Path, out: &mut BTreeMap<PathBuf, Vec<u8>>) {
        for entry in fs::read_dir(dir).expect("read fixture dir") {
            let path = entry.expect("dir entry").path();
            if path.is_dir() {
                walk(&path, out);
            } else {
                let bytes = fs::read(&path).expect("read fixture file");
                out.insert(path, bytes);
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, &mut out);
    out
}

/// Copy the committed `storage/` tree plus one encoding of the seal key into `<scratch>/storage`.
fn prepare_scratch_storage(scratch: &Path, seal_key_file: &str) -> PathBuf {
    let set_dir = golden_storage_dir();
    let storage_dir = scratch.join("storage");
    copy_dir_recursive(&set_dir.join("storage"), &storage_dir);
    fs::copy(
        set_dir.join(seal_key_file),
        storage_dir.join(DEFAULT_SEAL_KEY_FILE),
    )
    .expect("copy seal key fixture to seal-master.key");
    storage_dir
}

fn local_options(storage_dir: &Path) -> CliOptions {
    CliOptions::parse_from([
        "matter-server",
        "--storage-path",
        storage_dir.to_str().expect("UTF-8 storage path"),
        "--port",
        "0",
        "--listen-address",
        "127.0.0.1",
    ])
    .expect("parse CLI options")
}

/// Add one Commissionable Node to `vnet` and return its QR Onboarding Payload.
fn add_commissionable_device(vnet: &VirtualFabricNetwork) -> String {
    let passcode = Passcode::try_new(20_202_021).expect("passcode");
    let mut device = VirtualCommissionableDevice::new_with_valid_attestation(
        "GOLDEN-STORAGE-NEW-NODE",
        3840,
        passcode,
        0xFFF1,
        0x8009,
    );
    device.ip_addresses = vec!["192.168.40.10:5540".parse::<SocketAddr>().expect("addr")];
    vnet.add_device(device);
    OnboardingPayload::from_raw(
        passcode,
        Discriminator::try_long(3840).expect("discriminator"),
    )
    .with_vendor_product(0xFFF1, 0x8009)
    .encode_qr()
    .expect("encode QR Onboarding Payload")
}

fn expected_str<'a>(value: &'a serde_json::Value, field: &str) -> &'a str {
    value[field]
        .as_str()
        .unwrap_or_else(|| panic!("expected string field `{field}` in {value}"))
}

// ============================================================================
// 1. End to end: `MatterServer` + `MatterWsClient` + `VirtualFabricNetwork`
// ============================================================================

#[tokio::test]
async fn golden_storage_migration_serves_committed_server_info_nodes_and_legacy_data_store_name() {
    let set_dir = golden_storage_dir();
    let fixture_bytes_before = snapshot_tree(&set_dir);
    let expected_server_info = read_expected("server-info.json");
    let expected_store = read_expected("legacy-data-store.json");
    let expected_certificates = read_expected("fabric-certificates.json");
    let expected_nodes = read_expected("nodes.json");
    let expected_nodes = expected_nodes.as_object().expect("nodes.json object");
    let expected_compressed_fabric_id = expected_server_info["compressed_fabric_id"]
        .as_u64()
        .expect("compressed_fabric_id in server-info.json");

    let scratch = ScopedScratchDir::new("golden-storage-e2e");
    let storage_dir = prepare_scratch_storage(scratch.path(), SEAL_KEY_HEX_FILE);

    let vnet = Arc::new(VirtualFabricNetwork::new());
    let qr_code = add_commissionable_device(&vnet);
    let server = MatterServerBuilder::new(local_options(&storage_dir))
        .with_virtual_network(Arc::clone(&vnet))
        .with_legacy_debounce_delay(Duration::from_millis(40))
        .start()
        .await
        .expect("start MatterServer on a scratch copy of the golden storage");

    let report = server.legacy_migration_report();
    assert!(
        report.migrated,
        "first start must migrate the Legacy Data Store"
    );
    assert!(report.loaded_from_main_file);
    assert_eq!(
        report.compressed_fabric_id,
        Some(expected_compressed_fabric_id)
    );

    // Server Info: Fabric ID, compressed Fabric ID, Controller Node ID, and credential readiness.
    let ws_client = MatterWsClient::connect(&server.ws_url().expect("ws url"))
        .await
        .expect("connect MatterWsClient");
    let server_info = serde_json::to_value(ws_client.server_info()).expect("Server Info JSON");
    for (field, expected) in expected_server_info.as_object().expect("object") {
        assert_eq!(
            server_info.get(field),
            Some(expected),
            "Server Info `{field}` differs from expected/server-info.json"
        );
    }

    // Migrated Commissioned Nodes: node fields and attribute JSON, compared value for value.
    let nodes = ws_client.start_listening().await.expect("start_listening");
    let served_ids: BTreeSet<String> = nodes.iter().map(|n| n.node_id.to_string()).collect();
    let expected_ids: BTreeSet<String> = expected_nodes.keys().cloned().collect();
    assert_eq!(served_ids, expected_ids, "migrated Commissioned Node IDs");
    for node in &nodes {
        let node_key = node.node_id.to_string();
        let expected_node = &expected_nodes[&node_key];
        let served = serde_json::to_value(node).expect("MatterNodeData JSON");
        for (field, expected) in expected_node.as_object().expect("node object") {
            if field == "attributes" {
                continue;
            }
            assert_eq!(
                served.get(field),
                Some(expected),
                "node {node_key} field `{field}` differs from expected/nodes.json"
            );
        }
        for (path, expected) in expected_node["attributes"].as_object().expect("attributes") {
            assert_eq!(
                served["attributes"].get(path),
                Some(expected),
                "node {node_key} attribute `{path}` differs from expected/nodes.json"
            );
        }
    }

    // A newly commissioned device sees the migrated Fabric: compressed Fabric ID, RCAC, and ICAC.
    let commissioned = ws_client
        .send_command(
            ApiCommand::CommissionWithCode,
            Some(serde_json::json!({"code": qr_code, "network_only": true})),
        )
        .await
        .expect("commission_with_code");
    let new_node_id = commissioned["node_id"].as_u64().expect("new node_id");
    let device_fabric = vnet
        .find_operational_device(new_node_id)
        .expect("commissioned virtual device")
        .state_snapshot()
        .committed_fabric
        .expect("committed Fabric on the device");
    assert_eq!(
        device_fabric.compressed_fabric_id,
        expected_compressed_fabric_id
    );
    let device_rcac = DecodedMatterCert::decode_tlv(&device_fabric.rcac_tlv).expect("RCAC TLV");
    assert_eq!(
        hex::encode(device_rcac.pubkey),
        expected_str(&expected_certificates, "root_ca_public_key")
    );
    let device_icac = DecodedMatterCert::decode_tlv(
        device_fabric
            .icac_tlv
            .as_deref()
            .expect("ICAC delivered to the device"),
    )
    .expect("ICAC TLV");
    assert_eq!(
        hex::encode(device_icac.pubkey),
        expected_str(&expected_certificates, "intermediate_ca_public_key")
    );

    // `LegacyDataWriter` writes the new node back after its debounce; the Legacy Data Store keeps
    // its committed file name.
    let writer = server
        .legacy_data_writer()
        .expect("LegacyDataWriter attached after migration")
        .clone();
    let deadline = Instant::now() + Duration::from_secs(10);
    while writer.flush_count() == 0 {
        assert!(Instant::now() < deadline, "debounced write-back timed out");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    server.stop().await.expect("stop MatterServer");
    let file_name = expected_str(&expected_store, "file_name");
    let backup_file_name = expected_str(&expected_store, "backup_file_name");
    let mut legacy_names = BTreeSet::new();
    for entry in fs::read_dir(&storage_dir).expect("read scratch storage") {
        let name = entry
            .expect("dir entry")
            .file_name()
            .into_string()
            .expect("UTF-8 file name");
        if name != "chip.json" && (name.ends_with(".json") || name.ends_with(".json.backup")) {
            legacy_names.insert(name);
        }
    }
    assert_eq!(
        legacy_names,
        BTreeSet::from([file_name.to_string(), backup_file_name.to_string()]),
        "Legacy Data Store file names after write-back"
    );
    assert_eq!(
        fs::read(storage_dir.join(backup_file_name)).expect("read rotated backup"),
        fs::read(set_dir.join("storage").join(file_name)).expect("read committed file"),
        "rotated `.backup` must hold the committed Legacy Data Store bytes"
    );
    let rewritten: serde_json::Value =
        serde_json::from_slice(&fs::read(storage_dir.join(file_name)).expect("read rewritten"))
            .expect("rewritten Legacy Data Store JSON");
    assert_eq!(rewritten["last_node_id"], serde_json::json!(new_node_id));
    for node_key in expected_ids
        .iter()
        .cloned()
        .chain([new_node_id.to_string()])
    {
        assert!(
            rewritten["nodes"].get(&node_key).is_some(),
            "rewritten Legacy Data Store must keep node {node_key}"
        );
    }

    assert!(
        snapshot_tree(&set_dir) == fixture_bytes_before,
        "the golden storage fixture set must stay byte-identical"
    );
}

// ============================================================================
// 2. Module level: `ConfigStorage` unseals every committed credential
// ============================================================================

#[test]
fn golden_storage_config_storage_unseals_committed_credentials_with_raw_and_hex_seal_keys() {
    let set_dir = golden_storage_dir();
    let fixture_bytes_before = snapshot_tree(&set_dir);
    let expected = read_expected("credentials.json");
    let expected_wifi = expected["wifi"].as_array().expect("wifi array");
    let expected_thread = expected["thread"].as_array().expect("thread array");
    let committed_config = fs::read(set_dir.join("storage").join(SERVER_ID).join("config.json"))
        .expect("read committed config.json");
    let committed_config_text = String::from_utf8_lossy(&committed_config);
    for entry in expected_wifi {
        let secret = expected_str(entry, "credentials");
        assert!(
            !committed_config_text.contains(secret),
            "config.json must not hold the Wi-Fi passphrase of `{}` in plaintext",
            expected_str(entry, "id")
        );
    }
    for entry in expected_thread {
        assert!(
            !committed_config_text.contains(expected_str(entry, "dataset")),
            "config.json must not hold the Thread dataset of `{}` in plaintext",
            expected_str(entry, "id")
        );
    }

    for seal_key_file in [SEAL_KEY_RAW_FILE, SEAL_KEY_HEX_FILE] {
        let scratch = ScopedScratchDir::new("golden-storage-unseal");
        let storage_dir = prepare_scratch_storage(scratch.path(), seal_key_file);
        let seal = load_or_create_default_aead_seal(&storage_dir)
            .unwrap_or_else(|e| panic!("load {seal_key_file}: {e}"));
        let config = ConfigStorage::open_with_seal(&storage_dir, SERVER_ID, seal)
            .expect("open committed config.json");

        let record = config.record();
        assert!(record.wifi_credentials.is_none() && record.thread_dataset.is_none());
        for sealed in [
            record.sealed_wifi_credentials.as_ref(),
            record.sealed_thread_dataset.as_ref(),
        ] {
            assert_eq!(
                sealed.expect("sealed default credential").scheme(),
                SCHEME_CHACHA20_POLY1305_V1
            );
        }
        for named in &record.additional_wifi_credentials {
            assert!(named.credentials().is_none());
            let sealed = named.sealed_credentials().expect("sealed named Wi-Fi");
            assert_eq!(sealed.scheme(), SCHEME_CHACHA20_POLY1305_V1);
        }
        for named in &record.additional_thread_credentials {
            assert!(named.dataset().is_none());
            let sealed = named.sealed_dataset().expect("sealed named Thread dataset");
            assert_eq!(sealed.scheme(), SCHEME_CHACHA20_POLY1305_V1);
        }

        let summary = config.get_all_credentials();
        let stored_wifi_ids: Vec<&str> = summary.wifi.iter().map(|w| w.id.as_str()).collect();
        let stored_thread_ids: Vec<&str> = summary.thread.iter().map(|t| t.id.as_str()).collect();
        let expected_wifi_ids: Vec<&str> = expected_wifi
            .iter()
            .map(|e| expected_str(e, "id"))
            .collect();
        let expected_thread_ids: Vec<&str> = expected_thread
            .iter()
            .map(|e| expected_str(e, "id"))
            .collect();
        assert_eq!(stored_wifi_ids, expected_wifi_ids);
        assert_eq!(stored_thread_ids, expected_thread_ids);

        for entry in expected_wifi {
            let id = expected_str(entry, "id");
            let unsealed = config
                .get_wifi_credentials(Some(id))
                .unwrap_or_else(|e| panic!("unseal Wi-Fi `{id}` with {seal_key_file}: {e}"));
            assert_eq!(
                unsealed,
                Some((
                    expected_str(entry, "ssid").to_string(),
                    expected_str(entry, "credentials").to_string()
                )),
                "Wi-Fi `{id}` with {seal_key_file}"
            );
        }
        for entry in expected_thread {
            let id = expected_str(entry, "id");
            let unsealed = config
                .get_thread_dataset(Some(id))
                .unwrap_or_else(|e| panic!("unseal Thread `{id}` with {seal_key_file}: {e}"));
            assert_eq!(
                unsealed.as_deref(),
                Some(expected_str(entry, "dataset")),
                "Thread `{id}` with {seal_key_file}"
            );
        }

        assert_eq!(
            fs::read(storage_dir.join(SERVER_ID).join("config.json")).expect("read scratch"),
            committed_config,
            "unsealing must not rewrite config.json"
        );
    }

    assert!(
        snapshot_tree(&set_dir) == fixture_bytes_before,
        "the golden storage fixture set must stay byte-identical"
    );
}

// ============================================================================
// 3. Generator (ignored): writes a fresh set under `target/`, never into `fixtures/`
// ============================================================================

/// RFC 5915 `ECPrivateKey` with the `prime256v1` parameters, as `openssl ec -outform DER` writes it.
fn encode_sec1_der_with_curve_oid(secret: &[u8; 32], public: &[u8; 65]) -> Vec<u8> {
    let mut body = vec![0x02, 0x01, 0x01, 0x04, 0x20];
    body.extend_from_slice(secret);
    body.extend_from_slice(&[
        0xA0, 0x0A, 0x06, 0x08, 0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x03, 0x01, 0x07,
    ]);
    body.extend_from_slice(&[0xA1, 0x44, 0x03, 0x42, 0x00]);
    body.extend_from_slice(public);
    let mut der = vec![0x30, u8::try_from(body.len()).expect("short form length")];
    der.extend_from_slice(&body);
    der
}

/// RFC 5208 `PrivateKeyInfo` wrapping an `ECPrivateKey` without parameters, as
/// `openssl pkcs8 -topk8 -nocrypt -outform DER` writes it.
fn encode_pkcs8_der(secret: &[u8; 32], public: &[u8; 65]) -> Vec<u8> {
    let mut ec_private_key = vec![0x30, 0x6B, 0x02, 0x01, 0x01, 0x04, 0x20];
    ec_private_key.extend_from_slice(secret);
    ec_private_key.extend_from_slice(&[0xA1, 0x44, 0x03, 0x42, 0x00]);
    ec_private_key.extend_from_slice(public);
    let mut body = vec![0x02, 0x01, 0x00];
    body.extend_from_slice(&[
        0x30, 0x13, 0x06, 0x07, 0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x02, 0x01, 0x06, 0x08, 0x2A, 0x86,
        0x48, 0xCE, 0x3D, 0x03, 0x01, 0x07,
    ]);
    body.push(0x04);
    body.push(u8::try_from(ec_private_key.len()).expect("short form length"));
    body.extend_from_slice(&ec_private_key);
    let mut der = vec![
        0x30,
        0x81,
        u8::try_from(body.len()).expect("one-byte long form"),
    ];
    der.extend_from_slice(&body);
    der
}

fn write_json_file(path: &Path, value: &serde_json::Value) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create output dir");
    }
    let mut bytes = serde_json::to_vec_pretty(value).expect("serialize JSON");
    bytes.push(b'\n');
    fs::write(path, bytes).expect("write JSON file");
}

fn contains_hex_octets(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::String(s) => s.starts_with("hex:"),
        serde_json::Value::Array(items) => items.iter().any(contains_hex_octets),
        serde_json::Value::Object(map) => map.values().any(contains_hex_octets),
        _ => false,
    }
}

#[tokio::test]
#[ignore = "fixture generator: writes target/compat-fixture-generator/golden-storage, never fixtures/"]
async fn generate_golden_storage_fixture_set() {
    let out_dir = workspace_root()
        .join("target")
        .join("compat-fixture-generator")
        .join("golden-storage");
    if out_dir.exists() {
        fs::remove_dir_all(&out_dir).expect("clear previous generator output");
    }
    let storage_out = out_dir.join("storage");
    fs::create_dir_all(storage_out.join(SERVER_ID)).expect("create generator output");

    // Synthetic P-256 keys. Certificates use not-after 0 ("no well-defined expiration").
    let (rcac_sk, rcac_pk) = generate_p256_keypair().expect("RCAC keypair");
    let (icac_sk, icac_pk) = generate_p256_keypair().expect("ICAC keypair");
    let (_noc_sk, noc_pk) = generate_p256_keypair().expect("Controller NOC keypair");
    let (ca2_sk, ca2_pk) = generate_p256_keypair().expect("second CA keypair");
    let not_before = 700_000_000;
    let no_well_defined_expiration = 0;
    let rcac_tlv = CertBuilder::build(
        &1u64.to_be_bytes(),
        MatterCertType::Rcac {
            rcac_id: 1,
            fabric_id: Some(1),
        },
        Some(1),
        None,
        not_before,
        no_well_defined_expiration,
        rcac_pk.as_ref(),
        rcac_pk.as_ref(),
        rcac_sk.as_ref(),
    )
    .expect("RCAC");
    let icac_tlv = CertBuilder::build(
        &2u64.to_be_bytes(),
        MatterCertType::Icac {
            icac_id: 2,
            fabric_id: Some(1),
        },
        Some(1),
        None,
        not_before,
        no_well_defined_expiration,
        icac_pk.as_ref(),
        rcac_pk.as_ref(),
        rcac_sk.as_ref(),
    )
    .expect("ICAC");
    let noc_tlv = CertBuilder::build(
        &3u64.to_be_bytes(),
        MatterCertType::Noc {
            node_id: 112_233,
            fabric_id: 1,
            cat_ids: Vec::new(),
        },
        None,
        Some(2),
        not_before,
        no_well_defined_expiration,
        noc_pk.as_ref(),
        icac_pk.as_ref(),
        icac_sk.as_ref(),
    )
    .expect("Controller NOC");
    let ca2_rcac_tlv = CertBuilder::build(
        &4u64.to_be_bytes(),
        MatterCertType::Rcac {
            rcac_id: 4,
            fabric_id: Some(2),
        },
        Some(4),
        None,
        not_before,
        no_well_defined_expiration,
        ca2_pk.as_ref(),
        ca2_pk.as_ref(),
        ca2_sk.as_ref(),
    )
    .expect("second CA RCAC");
    let mut der_buf = [0u8; MAX_CERT_DER_LEN];
    let der_len = convert_matter_tlv_to_x509_der(&rcac_tlv, &mut der_buf).expect("RCAC DER");
    let rcac_der = der_buf[..der_len].to_vec();

    // Key forms: raw 97-byte Root CA key, PKCS#8 ICA key, and SEC1 key for the second CA set.
    let mut raw_root_ca_key = rcac_pk.as_bytes().to_vec();
    raw_root_ca_key.extend_from_slice(rcac_sk.as_bytes());
    let pkcs8_ica_key = encode_pkcs8_der(icac_sk.as_bytes(), icac_pk.as_bytes());
    let sec1_ca2_key = encode_sec1_der_with_curve_oid(ca2_sk.as_bytes(), ca2_pk.as_bytes());

    let fidx_tlv = encode_tlv(&TlvValue::Struct(vec![
        (0, TlvValue::Unsigned(2)),
        (1, TlvValue::List(vec![(None, TlvValue::Unsigned(1))])),
    ]))
    .expect("g/fidx");
    let lkgt_tlv = encode_tlv(&TlvValue::Struct(vec![(
        0,
        TlvValue::Unsigned(780_000_000),
    )]))
    .expect("g/lkgt");
    let meta_tlv = encode_tlv(&TlvValue::Struct(vec![
        (0, TlvValue::Unsigned(0xFFF1)),
        (1, TlvValue::Utf8("Golden Home".to_string())),
    ]))
    .expect("f/1/m");
    let keyset0_tlv = encode_tlv(&TlvValue::Struct(vec![
        (1, TlvValue::Unsigned(0)),
        (2, TlvValue::Unsigned(1)),
        (
            3,
            TlvValue::List(vec![(
                None,
                TlvValue::Struct(vec![
                    (4, TlvValue::Unsigned(0)),
                    (5, TlvValue::Unsigned(1)),
                    (6, TlvValue::Octets((0x10u8..0x20).collect())),
                ]),
            )]),
        ),
        (7, TlvValue::Unsigned(65535)),
    ]))
    .expect("f/1/k/0");

    let chip_json = serde_json::json!({
        "sdk-config": {
            "g/fidx": BASE64.encode(&fidx_tlv),
            "g/lkgt": BASE64.encode(&lkgt_tlv),
            "g/gdc": BASE64.encode(0x0001_0000u32.to_le_bytes()),
            "g/gcc": BASE64.encode(0x0002_0000u32.to_le_bytes()),
            "f/1/n": BASE64.encode(&noc_tlv),
            "f/1/i": BASE64.encode(&icac_tlv),
            "f/1/r": BASE64.encode(&rcac_tlv),
            "f/1/m": BASE64.encode(&meta_tlv),
            "f/1/k/0": BASE64.encode(&keyset0_tlv),
            "ExampleOpCredsCAKey1": BASE64.encode(&raw_root_ca_key),
            "ExampleCARootCert1": BASE64.encode(&rcac_der),
            "ExampleOpCredsICAKey1": BASE64.encode(&pkcs8_ica_key),
            "ExampleCAIntermediateCert1": BASE64.encode(&icac_tlv),
            "ExampleOpCredsCAKey2": BASE64.encode(&sec1_ca2_key),
            "ExampleCARootCert2": BASE64.encode(&ca2_rcac_tlv)
        },
        "repl-config": {
            "caList": {
                "1": [{"fabricId": 1, "vendorId": 65521}],
                "2": [{"fabricId": 2, "vendorId": 65521}]
            }
        }
    });
    write_json_file(&storage_out.join("chip.json"), &chip_json);

    // Octet strings use the accepted `"hex:<hex>"` form; `1/4294048768/1` keeps a base64 string
    // in a cluster the Cluster Codec Registry does not model.
    let root_public_key_hex = format!("hex:{}", hex::encode(rcac_pk.as_bytes()));
    let compressed_fabric_id =
        derive_compressed_fabric_id(rcac_pk.as_ref(), 1).expect("compressed Fabric ID");
    let plug_attributes = serde_json::json!({
        "0/29/0": [{"0": 22, "1": 1}],
        "0/29/1": [29, 31, 40, 48, 49, 51, 60, 62, 63],
        "0/29/2": [],
        "0/29/3": [1],
        "0/40/0": 17,
        "0/40/1": "Golden Vendor",
        "0/40/2": 65521,
        "0/40/3": "Golden Plug",
        "0/40/4": 32769,
        "0/40/5": "Kitchen Plug",
        "0/40/7": 2,
        "0/40/8": "2.0",
        "0/40/9": 10203,
        "0/40/10": "1.2.3",
        "0/40/15": "GOLDEN-0005",
        "0/40/18": "golden-unique-id-0005",
        "0/40/21": 16_973_824,
        "0/49/1": [{"0": format!("hex:{}", hex::encode(b"GoldenWiFi")), "1": true}],
        "0/49/7": null,
        "0/62/1": [{
            "1": root_public_key_hex.clone(),
            "2": 65521,
            "3": 1,
            "4": 5,
            "5": "Golden Home",
            "254": 1
        }],
        "0/62/2": 5,
        "0/62/3": 1,
        "0/62/4": [format!("hex:{}", hex::encode(&rcac_tlv))],
        "0/62/5": 1,
        "1/29/0": [{"0": 266, "1": 3}],
        "1/29/1": [3, 6, 29, 4_294_048_768u64],
        "1/29/2": [],
        "1/29/3": [],
        "1/3/0": 0,
        "1/6/0": true,
        "1/6/16384": true,
        "1/6/65532": 1,
        "1/6/65533": 6,
        "1/4294048768/0": format!("hex:{}", hex::encode(b"Golden")),
        "1/4294048768/1": "R29sZGVu",
        "1/4294048768/2": "hex:",
        "1/4294048768/3": "hex:fbffbf"
    });
    let sensor_attributes = serde_json::json!({
        "0/29/0": [{"0": 22, "1": 1}],
        "0/29/1": [29, 31, 40, 48, 49, 53, 62, 63],
        "0/29/2": [],
        "0/29/3": [1],
        "0/40/1": "Golden Vendor",
        "0/40/2": 65521,
        "0/40/3": "Golden Sensor",
        "0/40/4": 32770,
        "0/40/5": "Upstairs Sensor",
        "0/40/15": "GOLDEN-0006",
        "0/53/0": 15,
        "0/53/1": 3,
        "0/53/2": "GoldenThread",
        "0/53/3": 43981,
        "0/53/4": 0xDEAD_00BE_EF00_CAFEu64,
        "0/53/5": "hex:fddead00beef0000",
        "0/62/1": [{
            "1": root_public_key_hex,
            "2": 65521,
            "3": 1,
            "4": 6,
            "5": "Golden Home",
            "254": 1
        }],
        "0/62/5": 1,
        "1/29/0": [{"0": 770, "1": 2}],
        "1/29/1": [3, 29, 1026],
        "1/29/2": [],
        "1/29/3": [],
        "1/1026/0": 2150,
        "1/1026/1": -4000,
        "1/1026/2": 12500
    });
    let legacy_data_store = serde_json::json!({
        "vendor_info": {
            "65521": {
                "vendor_id": 65521,
                "vendor_name": "Golden Vendor",
                "company_legal_name": "Golden Vendor Synthetic Fixtures",
                "company_preferred_name": "Golden Vendor",
                "vendor_landing_page_url": "https://example.com/golden-vendor",
                "creator": "golden-storage generator"
            }
        },
        "last_node_id": 6,
        "nodes": {
            "5": {
                "node_id": 5,
                "date_commissioned": "2024-03-10T12:00:00.000000",
                "last_interview": "2024-06-15T15:30:00.000000",
                "interview_version": 6,
                "available": true,
                "is_bridge": false,
                "attributes": plug_attributes,
                "attribute_subscriptions": []
            },
            "6": {
                "node_id": 6,
                "date_commissioned": "2024-04-01T08:00:00.000000",
                "last_interview": "2024-06-15T15:31:00.000000",
                "interview_version": 6,
                "available": true,
                "is_bridge": false,
                "attributes": sensor_attributes,
                "attribute_subscriptions": []
            }
        }
    });
    let legacy_file_name = format!("{compressed_fabric_id}.json");
    write_json_file(&storage_out.join(&legacy_file_name), &legacy_data_store);

    // Dummy credentials, set over `/ws` so `config.json` is written by the server itself.
    let wifi_credentials = [
        (
            "default",
            "GoldenWiFi",
            "golden-storage default wifi passphrase",
        ),
        (
            "guest",
            "GoldenGuest",
            "golden-storage guest wifi passphrase",
        ),
    ];
    let thread_datasets = [
        (
            "default",
            concat!(
                "0e080000000000010000",
                "000300000f",
                "35060004001fffe0",
                "0208dead00beef00cafe",
                "0708fddead00beef0000",
                "0510000102030405060708090a0b0c0d0e0f",
                "030c476f6c64656e546872656164",
                "0102abcd",
                "0410101112131415161718191a1b1c1d1e1f",
                "0c0402a0f7f8"
            ),
        ),
        (
            "upstairs",
            concat!(
                "0e080000000000020000",
                "0003000019",
                "35060004001fffe0",
                "02080f0e0d0c0b0a0908",
                "0708fd0f0e0d0c0b0000",
                "0510f0f1f2f3f4f5f6f7f8f9fafbfcfdfeff",
                "030e476f6c64656e5570737461697273",
                "01021234",
                "0410e0e1e2e3e4e5e6e7e8e9eaebecedeeef",
                "0c0402a0f7f8"
            ),
        ),
    ];

    let run_scratch = ScopedScratchDir::new("golden-storage-generator");
    let run_storage = run_scratch.path().join("storage");
    copy_dir_recursive(&storage_out, &run_storage);
    let vnet = Arc::new(VirtualFabricNetwork::new());
    let server = MatterServerBuilder::new(local_options(&run_storage))
        .with_virtual_network(vnet)
        .start()
        .await
        .expect("start MatterServer for fixture generation");
    let report = server.legacy_migration_report().clone();
    assert!(report.migrated);
    assert_eq!(report.compressed_fabric_id, Some(compressed_fabric_id));
    assert_eq!(report.imported_node_ids, vec![5, 6]);

    let ws_client = MatterWsClient::connect(&server.ws_url().expect("ws url"))
        .await
        .expect("connect MatterWsClient");
    for (id, ssid, passphrase) in wifi_credentials {
        let mut args = serde_json::json!({"ssid": ssid, "credentials": passphrase});
        if id != "default" {
            args["id"] = serde_json::json!(id);
        }
        ws_client
            .send_command(ApiCommand::SetWifiCredentials, Some(args))
            .await
            .expect("set_wifi_credentials");
    }
    for (id, dataset) in thread_datasets {
        let mut args = serde_json::json!({"dataset": dataset});
        if id != "default" {
            args["id"] = serde_json::json!(id);
        }
        ws_client
            .send_command(ApiCommand::SetThreadDataset, Some(args))
            .await
            .expect("set_thread_dataset");
    }
    let server_info = serde_json::to_value(
        ws_client
            .fetch_server_info()
            .await
            .expect("fetch Server Info"),
    )
    .expect("Server Info JSON");
    let nodes = ws_client.start_listening().await.expect("start_listening");
    server.stop().await.expect("stop MatterServer");

    fs::copy(
        run_storage.join(SERVER_ID).join("config.json"),
        storage_out.join(SERVER_ID).join("config.json"),
    )
    .expect("copy config.json");
    let seal_key = fs::read(run_storage.join(DEFAULT_SEAL_KEY_FILE)).expect("read seal key");
    assert_eq!(seal_key.len(), 32);
    fs::write(out_dir.join(SEAL_KEY_RAW_FILE), &seal_key).expect("write raw seal key");
    fs::write(
        out_dir.join(SEAL_KEY_HEX_FILE),
        format!("{}\n", hex::encode(&seal_key)),
    )
    .expect("write hex seal key");

    let expected_dir = out_dir.join("expected");
    let mut expected_server_info = serde_json::Map::new();
    for field in [
        "fabric_id",
        "compressed_fabric_id",
        "controller_node_id",
        "wifi_credentials_set",
        "wifi_ssid",
        "thread_credentials_set",
    ] {
        expected_server_info.insert(field.to_string(), server_info[field].clone());
    }
    write_json_file(
        &expected_dir.join("server-info.json"),
        &serde_json::Value::Object(expected_server_info),
    );
    write_json_file(
        &expected_dir.join("legacy-data-store.json"),
        &serde_json::json!({
            "file_name": legacy_file_name,
            "backup_file_name": format!("{legacy_file_name}.backup"),
        }),
    );
    write_json_file(
        &expected_dir.join("fabric-certificates.json"),
        &serde_json::json!({
            "root_ca_public_key": hex::encode(rcac_pk.as_bytes()),
            "intermediate_ca_public_key": hex::encode(icac_pk.as_bytes()),
        }),
    );
    write_json_file(
        &expected_dir.join("credentials.json"),
        &serde_json::json!({
            "wifi": wifi_credentials
                .iter()
                .map(|(id, ssid, passphrase)| {
                    serde_json::json!({"id": id, "ssid": ssid, "credentials": passphrase})
                })
                .collect::<Vec<_>>(),
            "thread": thread_datasets
                .iter()
                .map(|(id, dataset)| serde_json::json!({"id": id, "dataset": dataset}))
                .collect::<Vec<_>>(),
        }),
    );

    let mut expected_nodes = serde_json::Map::new();
    for node in &nodes {
        let node_key = node.node_id.to_string();
        let served = serde_json::to_value(node).expect("MatterNodeData JSON");
        let legacy_attributes = legacy_data_store["nodes"][&node_key]["attributes"]
            .as_object()
            .expect("legacy attributes");
        let mut attributes = serde_json::Map::new();
        for (path, legacy_value) in legacy_attributes {
            let served_value = served["attributes"]
                .get(path)
                .unwrap_or_else(|| panic!("node {node_key} does not serve migrated `{path}`"));
            if !contains_hex_octets(legacy_value) && served_value != legacy_value {
                println!("node {node_key} `{path}`: legacy {legacy_value} served {served_value}");
            }
            attributes.insert(path.clone(), served_value.clone());
        }
        let mut expected_node = serde_json::Map::new();
        for field in [
            "node_id",
            "date_commissioned",
            "last_interview",
            "interview_version",
            "is_bridge",
        ] {
            expected_node.insert(field.to_string(), served[field].clone());
        }
        expected_node.insert(
            "attributes".to_string(),
            serde_json::Value::Object(attributes),
        );
        expected_nodes.insert(node_key, serde_json::Value::Object(expected_node));
    }
    write_json_file(
        &expected_dir.join("nodes.json"),
        &serde_json::Value::Object(expected_nodes),
    );

    println!(
        "golden storage fixture set written to {}",
        out_dir.display()
    );
}
