#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};

use rs_matter_controller::authority::SelfManagedAuthority;
use rs_matter_controller::dcl::format_colon_skid;
use rs_matter_controller::rs_matter::attest::X509DaaCert;
use rs_matter_controller::rs_matter::cert::{
    CertRef, MAX_CERT_DER_LEN, convert_matter_tlv_to_x509_der,
    r#gen::{CertBuilder, MatterCertType},
};
use rs_matter_controller::rs_matter::crypto::{
    compute_key_identifier, derive_compressed_fabric_id, generate_p256_keypair,
};
use rs_matter_controller::rs_matter::ota::{OtaDigestType, OtaImageHeader};
use rs_matter_controller::rs_matter::tlv::{TlvValue, encode_tlv};
use rs_matter_controller::seal::{AAD_FABRIC_IPK, AeadSecretSeal, SecretSeal};
use rs_matter_controller::store::{
    AttributeCachePersistencePolicy, ControllerStore, DclNetKind, FsOtaBlobStore,
    MemoryControllerStore, OtaBlobStore, OtaImageSource, compute_ota_digest,
};
use rs_matter_controller::subscription::{AttributeCache, DESCRIPTOR_CLUSTER_ID};

use rs_matter_ws_controller::config::{
    ConfigStorage, ConfigStorageError, ConfigStorageSnapshot, DEFAULT_FABRIC_LABEL,
    NamedCredentialEntry, ServerConfigRecord, ServerIdResolver,
};
use rs_matter_ws_controller::handler::{WebSocketControllerConfig, WebSocketControllerHandler};
use rs_matter_ws_controller::legacy::{
    CHIP_DEFAULT_IPK, ChipConfigData, LegacyDataInjector, LegacyDataLoader, LegacyDataWriter,
    LegacyServerFile, extract_most_common_fabric_label, parse_matter_or_der_cert,
    parse_p256_keypair,
};
use rs_matter_ws_controller::loaders::{
    import_certificates_dir, import_ota_provider_dir, load_revocation_sets_dir,
};
use rs_matter_ws_controller::ota_upload::{OtaUploadConfig, OtaUploadRegistry};

static TEST_DIR_COUNTER: AtomicU64 = AtomicU64::new(1);

struct ScopedProjectTempDir {
    path: PathBuf,
}

impl ScopedProjectTempDir {
    fn new(prefix: &str) -> Self {
        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let workspace_root = manifest_dir
            .parent()
            .and_then(Path::parent)
            .expect("workspace root");
        let id = TEST_DIR_COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let path = workspace_root
            .join("target")
            .join("test-workspaces")
            .join(format!("{prefix}-{pid}-{id}"));
        if path.exists() {
            fs::remove_dir_all(&path).ok();
        }
        fs::create_dir_all(&path).expect("create project-local test workspace");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for ScopedProjectTempDir {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.path).ok();
    }
}

fn encode_sec1_der_keypair(secret_32: &[u8; 32], pub_65: &[u8; 65]) -> Vec<u8> {
    // RFC 5915 ECPrivateKey:
    // SEQUENCE { INTEGER 1, OCTET STRING (32 bytes), [1] BIT STRING (0x00 || 65-byte pubkey) }
    let mut body = Vec::new();
    body.extend_from_slice(&[0x02, 0x01, 0x01]);
    body.extend_from_slice(&[0x04, 0x20]);
    body.extend_from_slice(secret_32);
    body.extend_from_slice(&[0xA1, 0x44, 0x03, 0x42, 0x00]);
    body.extend_from_slice(pub_65);

    let mut der = Vec::with_capacity(2 + body.len());
    der.push(0x30);
    der.push(u8::try_from(body.len()).expect("fits in 1-byte ASN.1 length"));
    der.extend_from_slice(&body);
    der
}

#[test]
fn server_id_resolver_migrates_single_fabric_and_preserves_multi_or_mismatched() {
    // Case 1: Single matching fabric in `<storage_path>/server` directory is migrated in place
    let dir1 = ScopedProjectTempDir::new("resolver-single-dir");
    let legacy_server_dir = dir1.path().join("server");
    fs::create_dir_all(&legacy_server_dir).unwrap();
    fs::write(
        legacy_server_dir.join("fabrics.json"),
        r#"{"fabrics": [{"fabricId": 1, "rootVendorId": 65521}]}"#,
    )
    .unwrap();
    fs::write(legacy_server_dir.join("marker.txt"), "migrated").unwrap();

    let resolved = ServerIdResolver::resolve(dir1.path(), 1, 0xFFF1, None).unwrap();
    assert_eq!(resolved, "server-1-fff1");
    assert!(!legacy_server_dir.exists());
    assert!(
        dir1.path()
            .join("server-1-fff1")
            .join("marker.txt")
            .is_file()
    );

    // Case 2: Mismatched fabric in `<storage_path>/server` directory is NOT renamed
    let dir2 = ScopedProjectTempDir::new("resolver-mismatch-dir");
    let mismatch_dir = dir2.path().join("server");
    fs::create_dir_all(&mismatch_dir).unwrap();
    fs::write(
        mismatch_dir.join("fabrics.json"),
        r#"{"fabrics": [{"fabricId": 2, "rootVendorId": 4939}]}"#,
    )
    .unwrap();

    let resolved2 = ServerIdResolver::resolve(dir2.path(), 1, 0xFFF1, None).unwrap();
    assert_eq!(resolved2, "server-1-fff1");
    assert!(mismatch_dir.is_dir());
    assert!(!dir2.path().join("server-1-fff1").exists());

    // Case 3: Multi-fabric `<storage_path>/server` directory is NOT renamed
    let dir3 = ScopedProjectTempDir::new("resolver-multi-dir");
    let multi_dir = dir3.path().join("server");
    fs::create_dir_all(&multi_dir).unwrap();
    fs::write(
        multi_dir.join("fabrics.json"),
        r#"{"fabrics": [{"fabricId": 1, "rootVendorId": 65521}, {"fabricId": 2, "rootVendorId": 4939}]}"#,
    )
    .unwrap();

    let resolved3 = ServerIdResolver::resolve(dir3.path(), 1, 0xFFF1, None).unwrap();
    assert_eq!(resolved3, "server-1-fff1");
    assert!(multi_dir.is_dir());

    // Case 4: Single matching fabric in `<storage_path>/server.json` file is migrated
    let dir4 = ScopedProjectTempDir::new("resolver-single-file");
    let legacy_file = dir4.path().join("server.json");
    fs::write(
        &legacy_file,
        r#"{"fabrics": [{"fabric_id": 1, "vendor_id": 65521}]}"#,
    )
    .unwrap();

    let resolved4 = ServerIdResolver::resolve(dir4.path(), 1, 0xFFF1, Some("server")).unwrap();
    assert_eq!(resolved4, "server-1-fff1");
    assert!(!legacy_file.exists());
    assert!(dir4.path().join("server-1-fff1.json").is_file());
}

#[test]
fn config_storage_fabric_label_locking_node_id_and_credentials_lifecycle() {
    let temp = ScopedProjectTempDir::new("config-storage");
    let seal = Arc::new(AeadSecretSeal::try_from_random("config-key-1").unwrap());
    let storage =
        ConfigStorage::open_with_seal(temp.path(), "server-1-fff1", seal.clone()).unwrap();

    // Default state
    assert_eq!(storage.fabric_label(), DEFAULT_FABRIC_LABEL);
    assert!(!storage.fabric_label_locked());
    assert_eq!(storage.next_node_id(), 1);
    assert!(!storage.wifi_credentials_set());
    assert!(!storage.thread_credentials_set());

    // Apply CLI `--default-fabric-label` (locks and truncates to 32 UTF-8 bytes)
    let long_label = "HomeAssistantMatterFabricLabelExceedingThirtyTwoBytes";
    assert!(storage.apply_cli_default_fabric_label(long_label).unwrap());
    assert_eq!(storage.fabric_label().len(), 32);
    assert_eq!(storage.fabric_label(), "HomeAssistantMatterFabricLabelEx");
    assert!(storage.fabric_label_locked());

    // Restarting with a different `--default-fabric-label` is ignored once locked
    let reopened =
        ConfigStorage::open_with_seal(temp.path(), "server-1-fff1", seal.clone()).unwrap();
    assert!(reopened.fabric_label_locked());
    assert!(
        !reopened
            .apply_cli_default_fabric_label("DifferentCliDefault")
            .unwrap()
    );
    assert_eq!(reopened.fabric_label(), "HomeAssistantMatterFabricLabelEx");

    // `set_default_fabric_label` updates the label even when locked
    let updated_label = reopened
        .set_default_fabric_label("LivingRoomFabric")
        .unwrap();
    assert_eq!(updated_label, "LivingRoomFabric");
    assert_eq!(reopened.fabric_label(), "LivingRoomFabric");
    assert!(reopened.fabric_label_locked());

    // 32-character multibyte UTF-8 `fabric_label` is accepted, >32 characters is rejected in
    // `ServerConfigRecord::try_new` and truncated to 32 characters in `set_default_fabric_label`
    let label_32_emoji = "🏠".repeat(32);
    assert_eq!(label_32_emoji.chars().count(), 32);
    assert!(label_32_emoji.len() > 32);
    let rec_32 = ServerConfigRecord::try_new(label_32_emoji.clone(), true, 1).unwrap();
    assert_eq!(rec_32.fabric_label, label_32_emoji);

    let label_33_emoji = "🏠".repeat(33);
    assert!(matches!(
        ServerConfigRecord::try_new(label_33_emoji.clone(), true, 1),
        Err(ConfigStorageError::InvalidFabricLabel(_))
    ));
    let truncated_emoji = reopened.set_default_fabric_label(&label_33_emoji).unwrap();
    assert_eq!(truncated_emoji.chars().count(), 32);
    assert_eq!(truncated_emoji, label_32_emoji);
    reopened
        .set_default_fabric_label("LivingRoomFabric")
        .unwrap();

    // Node ID allocation skips in-use IDs and persists monotonically
    let allocated_1 = reopened.allocate_node_id(|id| id == 1 || id == 2).unwrap();
    assert_eq!(allocated_1, 3);
    assert_eq!(reopened.next_node_id(), 4);

    // Upper-bound `MAX_OPERATIONAL_NODE_ID` allocation and exhaustion handling
    let max_node_temp = ScopedProjectTempDir::new("config-storage-max-node");
    let max_storage = ConfigStorage::open(max_node_temp.path(), "server-max").unwrap();
    max_storage
        .advance_next_node_id(rs_matter_controller::domain::MAX_OPERATIONAL_NODE_ID)
        .unwrap();
    assert_eq!(
        max_storage
            .allocate_node_id(|id| id == rs_matter_controller::domain::MAX_OPERATIONAL_NODE_ID),
        Err(ConfigStorageError::NodeIdExhausted)
    );
    let allocated_max = max_storage.allocate_node_id(|_| false).unwrap();
    assert_eq!(
        allocated_max,
        rs_matter_controller::domain::MAX_OPERATIONAL_NODE_ID
    );
    assert_eq!(
        max_storage.allocate_node_id(|_| false),
        Err(ConfigStorageError::NodeIdExhausted)
    );
    assert!(max_storage.diagnostic_snapshot().is_ok());

    // Default Wi-Fi credentials readiness tracking and same-SSID blank password preservation
    let err_empty_initial = reopened.set_wifi_credentials(None, "MainWiFi", "");
    assert!(matches!(
        err_empty_initial,
        Err(ConfigStorageError::InvalidWifiCredentials(_))
    ));

    let out1 = reopened
        .set_wifi_credentials(Some("default"), "MainWiFi", "SuperSecret123")
        .unwrap();
    assert!(out1.wifi_credentials_set_changed);
    assert!(out1.server_info_changed);
    assert!(reopened.wifi_credentials_set());
    assert_eq!(reopened.wifi_ssid().as_deref(), Some("MainWiFi"));

    // Updating `"default"` Wi-Fi with the same SSID and empty `""` password preserves existing password
    let out2 = reopened
        .set_wifi_credentials(Some("default"), "MainWiFi", "")
        .unwrap();
    assert!(!out2.wifi_credentials_set_changed);
    assert!(!out2.server_info_changed);
    assert_eq!(
        reopened.get_wifi_credentials(None).unwrap(),
        Some(("MainWiFi".to_string(), "SuperSecret123".to_string()))
    );

    // Changing `"default"` SSID with empty `""` password fails
    assert!(
        reopened
            .set_wifi_credentials(Some("default"), "OtherWiFi", "")
            .is_err()
    );

    // Reserved IDs `"default"` and `"delete"` (case-insensitive) are rejected for named profiles
    for bad_id in [
        "default", "DEFAULT", "Default", "delete", "DELETE", "Delete",
    ] {
        assert!(matches!(
            reopened.add_named_wifi_credentials(bad_id, "IoT", "pass1234"),
            Err(ConfigStorageError::ReservedCredentialId(_))
        ));
        assert!(matches!(
            reopened.add_named_thread_dataset(bad_id, "0e080000000000010000"),
            Err(ConfigStorageError::ReservedCredentialId(_))
        ));
        assert!(matches!(
            NamedCredentialEntry::try_new_wifi(bad_id, "IoT", "pass1234"),
            Err(ConfigStorageError::ReservedCredentialId(_))
        ));
    }

    // Named Wi-Fi and Thread profiles + case-insensitive duplicate rejection
    reopened
        .add_named_wifi_credentials("iot-vlan", "IoTNet", "iot-password")
        .unwrap();
    assert!(matches!(
        reopened.add_named_wifi_credentials("IOT-VLAN", "IoTNet2", "iot-password-2"),
        Err(ConfigStorageError::DuplicateCredentialId(_))
    ));

    // MeshCoP TLV Thread dataset with ExtPanId (type 0x02, 8 bytes) and NetworkName (type 0x03, "OpenThread")
    let dataset_hex = "02081122334455667788030a4f70656e546872656164";
    let thread_out = reopened.set_thread_dataset(None, dataset_hex).unwrap();
    assert!(thread_out.thread_credentials_set_changed);
    assert!(thread_out.server_info_changed);
    assert!(reopened.thread_credentials_set());

    reopened
        .add_named_thread_dataset(" upstairs-thread ", dataset_hex)
        .unwrap();
    assert_eq!(
        reopened
            .get_thread_dataset(Some("upstairs-thread"))
            .unwrap()
            .as_deref(),
        Some(dataset_hex)
    );

    let all_creds = reopened.get_all_credentials();
    assert_eq!(all_creds.wifi.len(), 2);
    assert_eq!(all_creds.wifi[0].id, "default");
    assert_eq!(all_creds.wifi[0].ssid, "MainWiFi");
    assert_eq!(all_creds.wifi[1].id, "iot-vlan");
    assert_eq!(all_creds.thread.len(), 2);
    assert_eq!(all_creds.thread[0].id, "default");
    assert_eq!(
        all_creds.thread[0].network_name.as_deref(),
        Some("OpenThread")
    );
    assert_eq!(
        all_creds.thread[0].ext_pan_id.as_deref(),
        Some("1122334455667788")
    );

    // Removing default Wi-Fi and Thread credentials updates readiness flags
    let rem_wifi = reopened.remove_wifi_credentials("default").unwrap();
    assert!(rem_wifi.wifi_credentials_set_changed);
    assert!(rem_wifi.server_info_changed);
    assert!(!reopened.wifi_credentials_set());

    let rem_thread = reopened.remove_thread_dataset("default").unwrap();
    assert!(rem_thread.thread_credentials_set_changed);
    assert!(rem_thread.server_info_changed);
    assert!(!reopened.thread_credentials_set());

    // Diagnostic snapshot redacts secrets and enforces deny_unknown_fields
    let snap = reopened.diagnostic_snapshot().unwrap();
    assert_eq!(snap.server_id, "server-1-fff1");
    assert_eq!(snap.named_wifi_ids, vec!["iot-vlan".to_string()]);
    assert_eq!(snap.named_thread_ids, vec!["upstairs-thread".to_string()]);
    let snap_json = serde_json::to_string(&snap).unwrap();
    assert!(!snap_json.contains("iot-password"));
    assert!(!snap_json.contains(dataset_hex));

    // Reject unknown fields on ServerConfigRecord, NamedCredentialEntry, and ConfigStorageSnapshot
    assert!(
        serde_json::from_str::<ServerConfigRecord>(
            r#"{"fabric_label":"Home","unknown_field":true}"#
        )
        .is_err()
    );
    assert!(
        serde_json::from_str::<NamedCredentialEntry>(
            r#"{"id":"iot","ssid":"Net","credentials":"pw","extra":1}"#
        )
        .is_err()
    );
    assert!(serde_json::from_str::<ConfigStorageSnapshot>(
        r#"{"server_id":"s","config_path":"/a","fabric_label":"Home","fabric_label_locked":false,"next_node_id":1,"wifi_credentials_set":false,"thread_credentials_set":false,"extra":1}"#
    )
    .is_err());
}

#[tokio::test]
async fn legacy_migration_chip_json_der_and_tlv_certs_raw_and_sec1_keys_and_writer_rotation() {
    assert_eq!(CHIP_DEFAULT_IPK, b"temporary ipk 01");

    let temp = ScopedProjectTempDir::new("legacy-migration");
    let storage_dir = temp.path();

    // Generate P-256 Root CA, Intermediate CA, and initial Controller NOC
    let (rcac_sk, rcac_pk) = generate_p256_keypair().unwrap();
    let (icac_sk, icac_pk) = generate_p256_keypair().unwrap();
    let (_old_noc_sk, old_noc_pk) = generate_p256_keypair().unwrap();

    let rcac_tlv = CertBuilder::build(
        &1u64.to_be_bytes(),
        MatterCertType::Rcac {
            rcac_id: 1,
            fabric_id: Some(1),
        },
        Some(1),
        None,
        700_000_000,
        1_331_152_000,
        rcac_pk.as_ref(),
        rcac_pk.as_ref(),
        rcac_sk.as_ref(),
    )
    .unwrap();

    let icac_tlv = CertBuilder::build(
        &2u64.to_be_bytes(),
        MatterCertType::Icac {
            icac_id: 2,
            fabric_id: Some(1),
        },
        Some(1),
        None,
        700_000_000,
        1_331_152_000,
        icac_pk.as_ref(),
        rcac_pk.as_ref(),
        rcac_sk.as_ref(),
    )
    .unwrap();

    let old_noc_tlv = CertBuilder::build(
        &3u64.to_be_bytes(),
        MatterCertType::Noc {
            node_id: 112_233,
            fabric_id: 1,
            cat_ids: Vec::new(),
        },
        None,
        Some(2),
        700_000_000,
        1_331_152_000,
        old_noc_pk.as_ref(),
        icac_pk.as_ref(),
        icac_sk.as_ref(),
    )
    .unwrap();

    // Convert RCAC to ASN.1 DER (`0x30`) to test ASN.1 DER (`0x30`) vs Matter TLV (`0x15`) detection
    let mut rcac_der_buf = [0u8; MAX_CERT_DER_LEN];
    let rcac_der_len = convert_matter_tlv_to_x509_der(&rcac_tlv, &mut rcac_der_buf).unwrap();
    let rcac_der = &rcac_der_buf[..rcac_der_len];
    assert_eq!(rcac_der[0], 0x30);
    assert_eq!(icac_tlv[0], 0x15);

    // Encode Root CA key as 97-byte raw (`0x04 || pubkey(65) || privkey(32)`)
    let mut raw_97_root_key = Vec::with_capacity(97);
    raw_97_root_key.extend_from_slice(rcac_pk.as_bytes());
    raw_97_root_key.extend_from_slice(rcac_sk.as_bytes());
    assert_eq!(raw_97_root_key.len(), 97);
    assert_eq!(raw_97_root_key[0], 0x04);

    // Encode ICA key as SEC1 DER (`0x30 ...`)
    let sec1_ica_key = encode_sec1_der_keypair(icac_sk.as_bytes(), icac_pk.as_bytes());
    assert_eq!(sec1_ica_key[0], 0x30);

    // Verify direct keypair and cert parsers
    assert_eq!(
        parse_p256_keypair(&raw_97_root_key)
            .unwrap()
            .public_key
            .as_bytes(),
        rcac_pk.as_bytes()
    );
    assert_eq!(
        parse_p256_keypair(&sec1_ica_key)
            .unwrap()
            .public_key
            .as_bytes(),
        icac_pk.as_bytes()
    );
    assert_eq!(parse_matter_or_der_cert(rcac_der).unwrap(), rcac_tlv);
    assert_eq!(parse_matter_or_der_cert(&icac_tlv).unwrap(), icac_tlv);

    // Build TLV entries for `chip.json`
    let fidx_tlv = encode_tlv(&TlvValue::Struct(vec![
        (0, TlvValue::Unsigned(2)),
        (1, TlvValue::List(vec![(None, TlvValue::Unsigned(1))])),
    ]))
    .unwrap();
    let lkgt_tlv = encode_tlv(&TlvValue::Struct(vec![(
        0,
        TlvValue::Unsigned(780_000_000),
    )]))
    .unwrap();
    let sri_tlv = encode_tlv(&TlvValue::List(vec![(
        None,
        TlvValue::Struct(vec![(1, TlvValue::Unsigned(1)), (2, TlvValue::Unsigned(5))]),
    )]))
    .unwrap();
    let meta_tlv = encode_tlv(&TlvValue::Struct(vec![
        (0, TlvValue::Unsigned(0xFFF1)),
        (1, TlvValue::Utf8("HomeAssistant".to_string())),
    ]))
    .unwrap();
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
                    (6, TlvValue::Octets(vec![0xAA; 16])),
                ]),
            )]),
        ),
        (7, TlvValue::Unsigned(65535)),
    ]))
    .unwrap();

    let mut sdk_config = serde_json::Map::new();
    sdk_config.insert(
        "g/fidx".to_string(),
        serde_json::Value::String(BASE64.encode(&fidx_tlv)),
    );
    sdk_config.insert(
        "g/lkgt".to_string(),
        serde_json::Value::String(BASE64.encode(&lkgt_tlv)),
    );
    sdk_config.insert(
        "g/sri".to_string(),
        serde_json::Value::String(BASE64.encode(&sri_tlv)),
    );
    sdk_config.insert(
        "g/fs/c".to_string(),
        serde_json::Value::String(BASE64.encode([0x01, 0x02])),
    );
    sdk_config.insert(
        "f/1/n".to_string(),
        serde_json::Value::String(BASE64.encode(&old_noc_tlv)),
    );
    sdk_config.insert(
        "f/1/i".to_string(),
        serde_json::Value::String(BASE64.encode(&icac_tlv)),
    );
    sdk_config.insert(
        "f/1/r".to_string(),
        serde_json::Value::String(BASE64.encode(&rcac_tlv)),
    );
    sdk_config.insert(
        "f/1/m".to_string(),
        serde_json::Value::String(BASE64.encode(&meta_tlv)),
    );
    sdk_config.insert(
        "f/1/k/0".to_string(),
        serde_json::Value::String(BASE64.encode(&keyset0_tlv)),
    );
    sdk_config.insert(
        "ExampleOpCredsCAKey1".to_string(),
        serde_json::Value::String(BASE64.encode(&raw_97_root_key)),
    );
    sdk_config.insert(
        "ExampleCARootCert1".to_string(),
        serde_json::Value::String(BASE64.encode(rcac_der)),
    );
    sdk_config.insert(
        "ExampleOpCredsICAKey1".to_string(),
        serde_json::Value::String(BASE64.encode(&sec1_ica_key)),
    );
    sdk_config.insert(
        "ExampleCAIntermediateCert1".to_string(),
        serde_json::Value::String(BASE64.encode(&icac_tlv)),
    );

    let chip_json = serde_json::json!({
        "sdk-config": sdk_config,
        "repl-config": {
            "caList": {
                "1": [{"fabricId": 1, "vendorId": 65521}]
            }
        }
    });
    fs::write(
        storage_dir.join("chip.json"),
        serde_json::to_vec_pretty(&chip_json).unwrap(),
    )
    .unwrap();

    // Compute 64-bit `compressed_fabric_id` and write `<compressed_fabric_id>.json`
    let compressed_fabric_id = derive_compressed_fabric_id(rcac_pk.as_ref(), 1).unwrap();
    let legacy_server_json = serde_json::json!({
        "vendor_info": {},
        "last_node_id": 15,
        "nodes": {
            "5": {
                "node_id": 5,
                "date_commissioned": "2024-03-10T12:00:00.000000",
                "last_interview": "2024-06-15T15:30:00.000000",
                "interview_version": 6,
                "available": true,
                "is_bridge": false,
                "attributes": {
                    "0/29/0": [{"0": 22, "1": 2}],
                    "0/29/1": [29, 40, 62],
                    "0/29/2": [],
                    "0/29/3": [1],
                    "0/40/1": "AcmeCorp",
                    "0/40/2": 4874,
                    "0/40/3": "SmartPlug",
                    "0/40/4": 100,
                    "0/40/5": "Kitchen Plug",
                    "0/40/7": 1,
                    "0/40/9": 2,
                    "0/40/10": "2.0.1",
                    "0/40/15": "SN-0005",
                    "0/62/1": [
                        {"1": 1, "4": 1, "5": "CustomHomeFabric", "254": 2}
                    ],
                    "0/62/5": 2,
                    "1/29/0": [{"0": 266, "1": 2}],
                    "1/29/1": [6, 29],
                    "1/29/2": [],
                    "1/29/3": [],
                    "1/6/0": true
                },
                "attribute_subscriptions": []
            }
        }
    });
    let main_server_file_path = storage_dir.join(format!("{compressed_fabric_id}.json"));
    fs::write(
        &main_server_file_path,
        serde_json::to_vec_pretty(&legacy_server_json).unwrap(),
    )
    .unwrap();

    // Run `LegacyDataLoader::migrate_if_needed`
    let store = Arc::new(MemoryControllerStore::new());
    let seal = Arc::new(AeadSecretSeal::try_from_random("legacy-seal-1").unwrap());
    let config_storage =
        ConfigStorage::open_with_seal(storage_dir, "server-1-fff1", seal.clone()).unwrap();
    let attr_cache = AttributeCache::new(
        store.clone(),
        AttributeCachePersistencePolicy::AllSubscribedAttributes,
    );

    let loader = LegacyDataLoader::new(storage_dir, 0xFFF1, 1);
    let report = loader
        .migrate_if_needed(&*store, &*seal, &config_storage, Some(&attr_cache))
        .await
        .unwrap();

    assert!(report.migrated);
    assert_eq!(report.compressed_fabric_id, Some(compressed_fabric_id));
    assert_eq!(report.controller_node_id, Some(112_233));
    assert!(report.loaded_from_main_file);
    assert!(!report.loaded_from_backup_file);
    assert_eq!(
        report.most_common_fabric_label.as_deref(),
        Some("CustomHomeFabric")
    );
    assert_eq!(config_storage.fabric_label(), "CustomHomeFabric");
    assert_eq!(report.next_node_id, 25); // last_node_id (15) + 10
    assert_eq!(config_storage.next_node_id(), 25);
    assert_eq!(report.imported_node_ids, vec![5]);
    assert_eq!(report.imported_endpoint_count, 2);

    // Verify `FabricMetadataRecord` in `ControllerStore` has rotated Controller NOC and CHIP_DEFAULT_IPK
    let saved_meta = store.load_fabric_metadata().await.unwrap().unwrap();
    assert_eq!(saved_meta.identity.fabric_id().get(), 1);
    assert_eq!(
        saved_meta.identity.compressed_fabric_id(),
        compressed_fabric_id
    );
    assert_eq!(saved_meta.identity.controller_node_id().get(), 112_233);
    assert_eq!(saved_meta.next_node_id, 25);
    let unsealed_ipk = seal
        .open(AAD_FABRIC_IPK, &saved_meta.sealed_ipk_epoch_key)
        .unwrap();
    assert_eq!(unsealed_ipk.as_slice(), CHIP_DEFAULT_IPK);

    // Verify rotated NOC has a fresh public key distinct from `old_noc_pk` and is signed by ICAC
    let (_authority, _meta, rotated_noc) =
        SelfManagedAuthority::from_metadata(saved_meta, &*seal).unwrap();
    assert_ne!(rotated_noc.public_key().as_bytes(), old_noc_pk.as_bytes());
    let rotated_noc_ref = CertRef::new(rotated_noc.noc_tlv()).unwrap();
    let icac_ref = CertRef::new(&icac_tlv).unwrap();
    rotated_noc_ref.verify_signed_by(&icac_ref).unwrap();

    // Verify imported node, endpoints, and cached attributes in `ControllerStore` & `AttributeCache`
    let node5 = store.get_node(5).await.unwrap().unwrap();
    assert_eq!(node5.basic_info.vendor_name, "AcmeCorp");
    assert_eq!(node5.basic_info.vendor_id, 4874);
    assert_eq!(node5.basic_info.product_name, "SmartPlug");
    assert_eq!(node5.basic_info.product_id, 100);
    assert_eq!(node5.user_label.as_deref(), Some("Kitchen Plug"));

    let eps = store.list_endpoints(5).await.unwrap();
    assert_eq!(eps.len(), 2);
    assert_eq!(eps[0].endpoint_id, 0);
    assert_eq!(eps[0].parts_list, vec![1]);
    assert_eq!(eps[1].endpoint_id, 1);
    assert_eq!(eps[1].server_clusters, vec![6, DESCRIPTOR_CLUSTER_ID]);

    let on_off_tlv = attr_cache.get_cached_tlv(5, 1, 6, 0).unwrap();
    assert!(on_off_tlv.as_bool().unwrap());

    // Verify `LegacyDataWriter` debounced node add/remove and `.backup` rotation
    let writer = LegacyDataWriter::new(storage_dir, compressed_fabric_id, true)
        .with_debounce_delay(Duration::from_millis(50));
    writer.queue_addition(25, "2024-08-01T10:00:00.000000");
    writer.queue_removal(5);
    writer.flush().await.unwrap();

    assert!(writer.backup_file_path().is_file());
    let updated_raw = fs::read_to_string(writer.main_file_path()).unwrap();
    let updated_file: LegacyServerFile = serde_json::from_str(&updated_raw).unwrap();
    assert_eq!(updated_file.last_node_id, 25);
    assert!(!updated_file.nodes.contains_key("5"));
    assert!(updated_file.nodes.contains_key("25"));

    // Verify `.backup` fallback when main `<compressed_fabric_id>.json` is corrupt
    fs::write(&main_server_file_path, b"{corrupt json").unwrap();
    let (fallback_file, from_main) = loader
        .load_server_file_by_compressed_fabric_id(compressed_fabric_id)
        .unwrap()
        .unwrap();
    assert!(!from_main);
    assert!(fallback_file.nodes.contains_key("5"));
    assert_eq!(
        extract_most_common_fabric_label(&fallback_file).as_deref(),
        Some("CustomHomeFabric")
    );

    let parsed_chip = ChipConfigData::load(storage_dir).unwrap();
    assert_eq!(parsed_chip.fabric_indices(), vec![1]);
}

#[tokio::test]
async fn startup_loaders_revocations_paa_certs_and_ota_provider_dir() {
    let temp = ScopedProjectTempDir::new("startup-loaders");
    let rev_dir = temp.path().join("revocations");
    let cert_dir = temp.path().join("certs");
    let ota_dir = temp.path().join("ota");
    let blob_dir = temp.path().join("ota-blobs");
    fs::create_dir_all(&rev_dir).unwrap();
    fs::create_dir_all(&cert_dir).unwrap();
    fs::create_dir_all(&ota_dir).unwrap();

    let store = Arc::new(MemoryControllerStore::new());
    let blob_store = Arc::new(FsOtaBlobStore::open(&blob_dir).unwrap());

    // 1. Test `load_revocation_sets_dir`
    let issuer_ski = [0x42u8; 20];
    let issuer_ski_colon = format_colon_skid(&issuer_ski);
    let valid_rev_path = rev_dir.join("01-valid.json");
    let invalid_rev_path = rev_dir.join("02-invalid.json");
    fs::write(
        &valid_rev_path,
        serde_json::to_vec_pretty(&serde_json::json!({
            "type": "revocation-set",
            "issuerSubjectKeyId": issuer_ski_colon,
            "revokedSerialNumbers": ["10A0", "20B0"]
        }))
        .unwrap(),
    )
    .unwrap();
    fs::write(&invalid_rev_path, b"{not valid json").unwrap();

    let rev_report = load_revocation_sets_dir(&rev_dir, &*store).await.unwrap();
    assert_eq!(rev_report.loaded_files, vec![valid_rev_path.clone()]);
    assert_eq!(
        rev_report.skipped_invalid_files,
        vec![invalid_rev_path.clone()]
    );
    assert_eq!(rev_report.imported_revocation_records, 1);
    // Revocation JSON files must remain on disk
    assert!(valid_rev_path.is_file());
    assert!(invalid_rev_path.is_file());

    let stored_revs = store.list_dcl_revocations(&issuer_ski).await.unwrap();
    assert_eq!(stored_revs.len(), 1);
    assert_eq!(stored_revs[0].serial_number, "10A0,20B0");

    // 2. Test `import_certificates_dir`
    let (paa_sk, paa_pk) = generate_p256_keypair().unwrap();
    let paa_cert = X509DaaCert::build_signed(
        "CN=Matter Test PAA",
        "CN=Matter Test PAA",
        "01020304",
        None,
        None,
        true,
        700_000_000,
        1_331_152_000,
        paa_pk.as_ref(),
        paa_pk.as_ref(),
        paa_sk.as_ref(),
    )
    .unwrap();
    let paa_der = paa_cert.encode_der().unwrap();
    let paa_pem = paa_cert.encode_pem().unwrap();
    let paa_ski = compute_key_identifier(paa_pk.as_bytes());

    let test_der_file = cert_dir.join("01-anchor.paa.der");
    let prod_pem_file = cert_dir.join("02-anchor.prod.paa.pem");
    let invalid_der_file = cert_dir.join("03-corrupt.paa.der");
    let bad_pem_block_file = cert_dir.join("04-private.paa.pem");

    fs::write(&test_der_file, &paa_der).unwrap();
    fs::write(&invalid_der_file, b"not-a-der-cert").unwrap();
    fs::write(
        &bad_pem_block_file,
        format!("{paa_pem}\n-----BEGIN PRIVATE KEY-----\nAAAA\n-----END PRIVATE KEY-----\n"),
    )
    .unwrap();

    // First import: imports `01-anchor.paa.der` as `TestNet`, unlinks it, and leaves invalid files
    let cert_report_1 = import_certificates_dir(&cert_dir, &*store).await.unwrap();
    assert_eq!(cert_report_1.imported_files, vec![test_der_file.clone()]);
    assert_eq!(cert_report_1.imported_cert_count, 1);
    assert_eq!(cert_report_1.upgraded_to_prod_count, 0);
    assert!(!test_der_file.exists());
    assert!(invalid_der_file.is_file());
    assert!(bad_pem_block_file.is_file());

    let cached_paa = store.get_dcl_paa_cert(&paa_ski).await.unwrap().unwrap();
    assert_eq!(cached_paa.dcl_net, DclNetKind::TestNet);

    // Second import: `.prod.paa.pem` upgrades `TestNet` -> `MainNet` and is unlinked
    fs::write(&prod_pem_file, &paa_pem).unwrap();
    let cert_report_2 = import_certificates_dir(&cert_dir, &*store).await.unwrap();
    assert_eq!(cert_report_2.imported_files, vec![prod_pem_file.clone()]);
    assert_eq!(cert_report_2.upgraded_to_prod_count, 1);
    assert!(!prod_pem_file.exists());

    let upgraded_paa = store.get_dcl_paa_cert(&paa_ski).await.unwrap().unwrap();
    assert_eq!(upgraded_paa.dcl_net, DclNetKind::MainNet);

    // Third import: `.paa.der` (test) must NEVER downgrade `MainNet` (`prod`) back to `TestNet`
    fs::write(&test_der_file, &paa_der).unwrap();
    let cert_report_3 = import_certificates_dir(&cert_dir, &*store).await.unwrap();
    assert_eq!(cert_report_3.preserved_prod_count, 1);
    assert!(!test_der_file.exists());
    let still_prod_paa = store.get_dcl_paa_cert(&paa_ski).await.unwrap().unwrap();
    assert_eq!(still_prod_paa.dcl_net, DclNetKind::MainNet);

    // 3. Test `import_ota_provider_dir`
    let payload = b"matter-ota-firmware-payload-v2";
    let payload_digest = compute_ota_digest(OtaDigestType::Sha256, payload).unwrap();
    let valid_ota_bytes = OtaImageHeader::build_image(
        0xFFF1,
        0x8001,
        2,
        "2.0.0",
        Some(1),
        Some(1),
        None,
        OtaDigestType::Sha256,
        &payload_digest,
        payload,
    )
    .unwrap();

    let valid_ota_file = ota_dir.join("device-v2.ota");
    let invalid_ota_file = ota_dir.join("corrupt.ota");
    let non_ota_file = ota_dir.join("readme.txt");
    let metadata_json_file = ota_dir.join("index.json");
    fs::write(&valid_ota_file, &valid_ota_bytes).unwrap();
    fs::write(&invalid_ota_file, b"corrupt-ota-bytes").unwrap();
    fs::write(&non_ota_file, &valid_ota_bytes).unwrap();
    fs::write(&metadata_json_file, b"{}").unwrap();

    // When `enable_test_net_dcl == false`, directory is ignored and files stay on disk
    let disabled_report = import_ota_provider_dir(&ota_dir, (&*blob_store, &*store), false)
        .await
        .unwrap();
    assert!(!disabled_report.enabled);
    assert!(disabled_report.imported_files.is_empty());
    assert!(valid_ota_file.is_file());

    // When `enable_test_net_dcl == true`, valid `.ota` is imported and unlinked; invalid `.ota`,
    // non-`.ota` files (`readme.txt`), and `.json` sidecars stay on disk
    let enabled_report = import_ota_provider_dir(&ota_dir, (&*blob_store, &*store), true)
        .await
        .unwrap();
    assert!(enabled_report.enabled);
    assert_eq!(enabled_report.imported_files, vec![valid_ota_file.clone()]);
    assert_eq!(
        enabled_report.skipped_invalid_files,
        vec![invalid_ota_file.clone(), non_ota_file.clone()]
    );
    assert_eq!(enabled_report.imported_records.len(), 1);
    assert_eq!(
        enabled_report.imported_records[0].source,
        OtaImageSource::LocalFile
    );
    assert!(!valid_ota_file.exists());
    assert!(invalid_ota_file.is_file());
    assert!(non_ota_file.is_file());
    assert!(metadata_json_file.is_file());

    let stored_ota = store
        .get_ota_image(0xFFF1, 0x8001, 2)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored_ota.blob_designator, "fff1-8001-v2");
    let blob_snap = blob_store.diagnostic_snapshot().await.unwrap();
    assert_eq!(blob_snap.blob_designators, vec!["fff1-8001-v2".to_string()]);

    // Also verify calling `import_ota_provider_dir` directly with `&*blob_store`
    let valid_ota_v3 = OtaImageHeader::build_image(
        0xFFF1,
        0x8001,
        3,
        "3.0.0",
        Some(1),
        Some(2),
        None,
        OtaDigestType::Sha256,
        &payload_digest,
        payload,
    )
    .unwrap();
    let ota_v3_file = ota_dir.join("device-v3.ota");
    fs::write(&ota_v3_file, &valid_ota_v3).unwrap();
    let direct_blob_report = import_ota_provider_dir(&ota_dir, &*blob_store, true)
        .await
        .unwrap();
    assert_eq!(direct_blob_report.imported_files, vec![ota_v3_file.clone()]);
    assert!(!ota_v3_file.exists());
}

#[tokio::test]
async fn certificates_dir_caches_paa_under_subject_key_identifier_when_it_is_the_last_extension() {
    // Self-signed P-256 PAA whose SubjectKeyIdentifier is its last extension, and so the last
    // element of `tbsCertificate`: it has no AuthorityKeyIdentifier, which RFC 5280 Section
    // 4.2.1.1 allows for a self-signed CA. Generated once with OpenSSL 3.6.5 by the reproducer
    // of `.scratch/matter-rs-server/issues/18-fix-x509-skid-lookup-when-last-extension.md`:
    // `openssl genpkey -algorithm EC -pkeyopt ec_paramgen_curve:P-256 -out paa.key`, then
    // `openssl req -x509 -new -config skid-last.cnf -extensions paa -key paa.key -sha256
    // -set_serial 0x5C1D -not_after 99991231235959Z -out skid-last.paa.pem`, with `CN = SKID-last
    // PAA` and an extension section of `basicConstraints = critical, CA:TRUE, pathlen:1`,
    // `keyUsage = critical, keyCertSign, cRLSign`, `subjectKeyIdentifier = hash`, and
    // `authorityKeyIdentifier = none` (`openssl asn1parse` shows the SubjectKeyIdentifier last).
    const SKID_LAST_PAA_PEM: &str = concat!(
        "-----BEGIN CERTIFICATE-----\n",
        "MIIBaDCCAQ2gAwIBAgICXB0wCgYIKoZIzj0EAwIwGDEWMBQGA1UEAwwNU0tJRC1s\n",
        "YXN0IFBBQTAgFw0yNjExMTAwMjU0MDVaGA85OTk5MTIzMTIzNTk1OVowGDEWMBQG\n",
        "A1UEAwwNU0tJRC1sYXN0IFBBQTBZMBMGByqGSM49AgEGCCqGSM49AwEHA0IABMPq\n",
        "0kNHKfvHkMA+Y+lADrB36A3peE8sUlw9oKxCHIrFfau4Lh4aYUeuR/E1iXpWcIdo\n",
        "5LdpOWAvmrsEQ29KHgKjRTBDMBIGA1UdEwEB/wQIMAYBAf8CAQEwDgYDVR0PAQH/\n",
        "BAQDAgEGMB0GA1UdDgQWBBT+CkujAacQK+Ij2lAhVaY0VMoyszAKBggqhkjOPQQD\n",
        "AgNJADBGAiEA+0AFHZmAEkNOHKm9lsBGBI52ilVAtJLJWgvbOI3Neq4CIQCC3LKG\n",
        "pTLlVWclDlxOUDYVFZ5z07lgF6PHERIrZTza2A==\n",
        "-----END CERTIFICATE-----\n",
    );
    // DER of `SKID_LAST_PAA_PEM` (`openssl x509 -in skid-last.paa.pem -outform DER | xxd -p`).
    const SKID_LAST_PAA_DER_HEX: &str = concat!(
        "308201683082010da00302010202025c1d300a06082a8648ce3d04030230",
        "183116301406035504030c0d534b49442d6c617374205041413020170d32",
        "36313131303032353430355a180f39393939313233313233353935395a30",
        "183116301406035504030c0d534b49442d6c617374205041413059301306",
        "072a8648ce3d020106082a8648ce3d03010703420004c3ead2434729fbc7",
        "90c03e63e9400eb077e80de9784f2c525c3da0ac421c8ac57dabb82e1e1a",
        "6147ae47f135897a56708768e4b76939602f9abb04436f4a1e02a3453043",
        "30120603551d130101ff040830060101ff020101300e0603551d0f0101ff",
        "040403020106301d0603551d0e04160414fe0a4ba301a7102be223da5021",
        "55a63454ca32b3300a06082a8648ce3d0403020349003046022100fb4005",
        "1d998012434e1ca9bd96c046048e768a5540b492c95a0bdb388dcd7aae02",
        "210082dcb286a532e55567250e5c4e503615159e73d3b96017a3c711122b",
        "653cdad8",
    );
    // Declared SubjectKeyIdentifier, the key device attestation looks the PAA up by: `openssl
    // x509 -in skid-last.paa.pem -noout -ext subjectKeyIdentifier` printed
    // `FE:0A:4B:A3:01:A7:10:2B:E2:23:DA:50:21:55:A6:34:54:CA:32:B3`, lowercased without colons
    // (`sha1sum` over the 65-byte public key agrees: RFC 5280 Section 4.2.1.2 method 1).
    const DECLARED_SUBJECT_KEY_ID_HEX: &str = "fe0a4ba301a7102be223da502155a63454ca32b3";
    // Derived key identifier, which the loader must not use when the certificate declares its
    // own: `openssl x509 -in skid-last.paa.pem -noout -pubkey | openssl pkey -pubin -outform DER
    // | tail -c 65 | sha256sum | cut -c1-40`.
    const DERIVED_KEY_ID_HEX: &str = "21b9746e910e1dddffb63b442627b451ba5ff8a9";

    let declared_ski: [u8; 20] = hex::decode(DECLARED_SUBJECT_KEY_ID_HEX)
        .unwrap()
        .try_into()
        .unwrap();
    let derived_ski: [u8; 20] = hex::decode(DERIVED_KEY_ID_HEX).unwrap().try_into().unwrap();
    let paa_der = hex::decode(SKID_LAST_PAA_DER_HEX).unwrap();

    let scratch = ScopedProjectTempDir::new("x509-skid-last-extension");
    let store = MemoryControllerStore::new();

    // `test` import: cached under the declared SubjectKeyIdentifier, never the derived one
    let test_pem_file = scratch.path().join("skid-last.paa.pem");
    fs::write(&test_pem_file, SKID_LAST_PAA_PEM).unwrap();
    let test_report = import_certificates_dir(scratch.path(), &store)
        .await
        .unwrap();
    assert_eq!(test_report.imported_files, vec![test_pem_file.clone()]);
    assert!(test_report.skipped_invalid_files.is_empty());
    assert_eq!(test_report.imported_cert_count, 1);
    assert!(!test_pem_file.exists());

    let cached_paa = store
        .get_dcl_paa_cert(&declared_ski)
        .await
        .unwrap()
        .expect("PAA must be cached under its declared SubjectKeyIdentifier");
    assert_eq!(cached_paa.subject_key_id, declared_ski);
    assert_eq!(cached_paa.der_bytes, paa_der);
    assert_eq!(cached_paa.dcl_net, DclNetKind::TestNet);
    assert!(
        store
            .get_dcl_paa_cert(&derived_ski)
            .await
            .unwrap()
            .is_none(),
        "a declared SubjectKeyIdentifier must win over the derived key identifier"
    );

    // `.prod.paa.pem` re-import upgrades the record under the declared SubjectKeyIdentifier
    let prod_pem_file = scratch.path().join("skid-last.prod.paa.pem");
    fs::write(&prod_pem_file, SKID_LAST_PAA_PEM).unwrap();
    let prod_report = import_certificates_dir(scratch.path(), &store)
        .await
        .unwrap();
    assert_eq!(prod_report.imported_files, vec![prod_pem_file.clone()]);
    assert_eq!(prod_report.upgraded_to_prod_count, 1);
    assert!(!prod_pem_file.exists());

    let upgraded_paa = store
        .get_dcl_paa_cert(&declared_ski)
        .await
        .unwrap()
        .expect("upgraded PAA must stay under its declared SubjectKeyIdentifier");
    assert_eq!(upgraded_paa.dcl_net, DclNetKind::MainNet);
    assert_eq!(upgraded_paa.der_bytes, paa_der);
    assert!(
        store
            .get_dcl_paa_cert(&derived_ski)
            .await
            .unwrap()
            .is_none(),
        "the `prod` upgrade must not cache the PAA under the derived key identifier"
    );
}

#[tokio::test]
async fn matterjs_server_json_migration_cert_context_and_writer_backup_preservation() {
    let temp = ScopedProjectTempDir::new("matterjs-server-migration");
    let storage_dir = temp.path();

    // Write `<storage_path>/server-1-fff1.json` (matterjs-server export without chip.json)
    let server_json = serde_json::json!({
        "vendor_info": {},
        "last_node_id": 40,
        "nodes": {
            "12": {
                "node_id": 12,
                "date_commissioned": "2024-05-01T08:00:00.000000",
                "last_interview": "2024-05-02T09:00:00.000000",
                "interview_version": 6,
                "available": true,
                "is_bridge": true,
                "attributes": {
                    "0/29/0": [{"0": 14, "1": 1}],
                    "0/29/1": [29, 40, 62],
                    "0/29/2": [],
                    "0/29/3": [1, 2],
                    "0/40/1": "BridgeVendor",
                    "0/40/2": 65521,
                    "0/40/3": "MatterBridge",
                    "0/40/4": 200,
                    "0/62/1": [
                        {"1": 1, "4": 1, "5": "SharedLabel", "254": 1}
                    ],
                    "0/62/5": 1,
                    "0/40/999": {"TLVValue": "deadbeef", "Reason": "unmodeled"}
                },
                "attribute_subscriptions": []
            }
        }
    });
    fs::write(
        storage_dir.join("server-1-fff1.json"),
        serde_json::to_vec_pretty(&server_json).unwrap(),
    )
    .unwrap();

    // Write `cert-context.json` for `--disable-auto-subscription`
    fs::write(
        storage_dir.join("cert-context.json"),
        serde_json::to_vec_pretty(&serde_json::json!({
            "groupKeySets": [
                {
                    "groupKeySetId": 42,
                    "groupKeySecurityPolicy": 0,
                    "epochKey0": "00112233445566778899aabbccddeeff",
                    "epochStartTime0": 1000
                }
            ]
        }))
        .unwrap(),
    )
    .unwrap();

    assert!(
        ConfigStorage::load_cert_context_group_key_sets(storage_dir, false)
            .unwrap()
            .is_empty()
    );
    let group_sets = ConfigStorage::load_cert_context_group_key_sets(storage_dir, true).unwrap();
    assert_eq!(group_sets.len(), 1);
    assert_eq!(group_sets[0].group_key_set_id, 42);

    let store = Arc::new(MemoryControllerStore::new());
    let seal = Arc::new(AeadSecretSeal::try_from_random("mjs-seal").unwrap());
    let config_storage =
        ConfigStorage::open_with_seal(storage_dir, "server-1-fff1", seal.clone()).unwrap();
    assert!(
        config_storage
            .mark_peer_settings_repaired("server-1-fff1")
            .unwrap()
    );
    assert!(
        !config_storage
            .mark_peer_settings_repaired("server-1-fff1")
            .unwrap()
    );

    let loader = LegacyDataLoader::new(storage_dir, 0xFFF1, 1);
    assert!(loader.has_legacy_files());
    let report = loader
        .migrate_if_needed(&*store, &*seal, &config_storage, None)
        .await
        .unwrap();
    assert!(report.migrated);
    assert_eq!(report.imported_node_ids, vec![12]);
    assert_eq!(report.next_node_id, 50);
    assert_eq!(config_storage.fabric_label(), "SharedLabel");

    // Verify `LegacyDataWriter` preserves `pending_tasks` when a flush fails (e.g. target path
    // obstructed by a directory) and succeeds on a subsequent flush once cleared
    let retry_compressed_id = 1_234_567_890u64;
    let retry_writer = LegacyDataWriter::new(storage_dir, retry_compressed_id, false)
        .with_debounce_delay(Duration::from_secs(60));
    fs::create_dir_all(retry_writer.main_file_path()).unwrap();
    retry_writer.queue_addition(88, "2024-09-01T00:00:00.000000");
    assert_eq!(retry_writer.pending_task_count(), 1);
    assert!(retry_writer.flush().await.is_err());
    assert_eq!(retry_writer.pending_task_count(), 1);
    assert_eq!(retry_writer.flush_count(), 0);

    fs::remove_dir_all(retry_writer.main_file_path()).unwrap();
    retry_writer.flush().await.unwrap();
    assert_eq!(retry_writer.pending_task_count(), 0);
    assert_eq!(retry_writer.flush_count(), 1);
    let retried_file: LegacyServerFile =
        serde_json::from_slice(&fs::read(retry_writer.main_file_path()).unwrap()).unwrap();
    assert!(retried_file.nodes.contains_key("88"));

    // Verify `LegacyDataWriter` when `loaded_from_main_file == false` preserves `.json.backup`
    // and auto-flushes via the background debounce timer
    let compressed_id = 9_876_543_210u64;
    let backup_path = storage_dir.join(format!("{compressed_id}.json.backup"));
    fs::write(
        &backup_path,
        serde_json::to_vec_pretty(&LegacyServerFile {
            vendor_info: Default::default(),
            last_node_id: 1,
            nodes: Default::default(),
        })
        .unwrap(),
    )
    .unwrap();
    let backup_original_bytes = fs::read(&backup_path).unwrap();

    let writer = LegacyDataWriter::new(storage_dir, compressed_id, false)
        .with_debounce_delay(Duration::from_millis(30));
    writer.queue_addition(77, "2024-09-01T00:00:00.000000");
    tokio::time::sleep(Duration::from_millis(100)).await;

    assert_eq!(writer.flush_count(), 1);
    assert_eq!(fs::read(&backup_path).unwrap(), backup_original_bytes);
    let main_after: LegacyServerFile =
        serde_json::from_slice(&fs::read(writer.main_file_path()).unwrap()).unwrap();
    assert_eq!(main_after.last_node_id, 77);
    assert!(main_after.nodes.contains_key("77"));
}

#[tokio::test]
async fn legacy_migration_interview_version_reinterview_scheduling_and_corrupt_file_preservation() {
    use rs_matter_controller::authority::{
        AuthorityTopology, CertValidity, SelfManagedAuthorityConfig,
    };
    use rs_matter_controller::controller::MatterControllerBuilder;

    let temp = ScopedProjectTempDir::new("legacy-reinterview-and-corrupt");
    let storage_dir = temp.path();

    // 1. Test `interview_version < 6` vs `interview_version == 6` migration and re-interview scheduling
    let (rcac_sk, rcac_pk) = generate_p256_keypair().unwrap();
    let (_old_noc_sk, old_noc_pk) = generate_p256_keypair().unwrap();

    let rcac_tlv = CertBuilder::build(
        &1u64.to_be_bytes(),
        MatterCertType::Rcac {
            rcac_id: 1,
            fabric_id: Some(1),
        },
        Some(1),
        None,
        700_000_000,
        1_331_152_000,
        rcac_pk.as_ref(),
        rcac_pk.as_ref(),
        rcac_sk.as_ref(),
    )
    .unwrap();

    let old_noc_tlv = CertBuilder::build(
        &2u64.to_be_bytes(),
        MatterCertType::Noc {
            node_id: 112_233,
            fabric_id: 1,
            cat_ids: Vec::new(),
        },
        Some(1),
        None,
        700_000_000,
        1_331_152_000,
        old_noc_pk.as_ref(),
        rcac_pk.as_ref(),
        rcac_sk.as_ref(),
    )
    .unwrap();

    let mut raw_97_root_key = Vec::with_capacity(97);
    raw_97_root_key.extend_from_slice(rcac_pk.as_bytes());
    raw_97_root_key.extend_from_slice(rcac_sk.as_bytes());

    let fidx_tlv = encode_tlv(&TlvValue::Struct(vec![
        (0, TlvValue::Unsigned(2)),
        (1, TlvValue::List(vec![(None, TlvValue::Unsigned(1))])),
    ]))
    .unwrap();
    let meta_tlv = encode_tlv(&TlvValue::Struct(vec![
        (0, TlvValue::Unsigned(0xFFF1)),
        (1, TlvValue::Utf8("HomeAssistant".to_string())),
    ]))
    .unwrap();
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
                    (6, TlvValue::Octets(vec![0xBB; 16])),
                ]),
            )]),
        ),
        (7, TlvValue::Unsigned(65535)),
    ]))
    .unwrap();

    let mut sdk_config = serde_json::Map::new();
    sdk_config.insert(
        "g/fidx".to_string(),
        serde_json::Value::String(BASE64.encode(&fidx_tlv)),
    );
    sdk_config.insert(
        "f/1/n".to_string(),
        serde_json::Value::String(BASE64.encode(&old_noc_tlv)),
    );
    sdk_config.insert(
        "f/1/r".to_string(),
        serde_json::Value::String(BASE64.encode(&rcac_tlv)),
    );
    sdk_config.insert(
        "f/1/m".to_string(),
        serde_json::Value::String(BASE64.encode(&meta_tlv)),
    );
    sdk_config.insert(
        "f/1/k/0".to_string(),
        serde_json::Value::String(BASE64.encode(&keyset0_tlv)),
    );
    sdk_config.insert(
        "ExampleOpCredsCAKey1".to_string(),
        serde_json::Value::String(BASE64.encode(&raw_97_root_key)),
    );
    sdk_config.insert(
        "ExampleCARootCert1".to_string(),
        serde_json::Value::String(BASE64.encode(&rcac_tlv)),
    );

    let chip_json = serde_json::json!({
        "sdk-config": sdk_config,
        "repl-config": {}
    });
    fs::write(
        storage_dir.join("chip.json"),
        serde_json::to_vec_pretty(&chip_json).unwrap(),
    )
    .unwrap();

    let compressed_fabric_id = derive_compressed_fabric_id(rcac_pk.as_ref(), 1).unwrap();
    let legacy_server_json = serde_json::json!({
        "vendor_info": {},
        "last_node_id": 10,
        "nodes": {
            "4": {
                "node_id": 4,
                "date_commissioned": "2024-03-10T12:00:00.000000",
                "last_interview": "2024-06-15T15:30:00.000000",
                "interview_version": 5,
                "available": true,
                "is_bridge": false,
                "attributes": {
                    "0/29/0": [{"0": 22, "1": 2}],
                    "0/29/1": [29, 40, 62],
                    "0/29/2": [],
                    "0/29/3": [1],
                    "0/40/1": "LegacyVendorV5",
                    "0/40/2": 4874,
                    "0/40/3": "PlugV5",
                    "0/40/4": 100,
                    "1/29/0": [{"0": 266, "1": 2}],
                    "1/29/1": [6, 29],
                    "1/29/2": [],
                    "1/29/3": [],
                    "1/6/0": true
                },
                "attribute_subscriptions": []
            },
            "7": {
                "node_id": 7,
                "date_commissioned": "2024-03-11T12:00:00.000000",
                "last_interview": "2024-06-16T15:30:00.000000",
                "interview_version": 6,
                "available": true,
                "is_bridge": false,
                "attributes": {
                    "0/29/0": [{"0": 22, "1": 2}],
                    "0/29/1": [29, 40, 62],
                    "0/29/2": [],
                    "0/29/3": [1],
                    "0/40/1": "CurrentVendorV6",
                    "0/40/2": 4874,
                    "0/40/3": "PlugV6",
                    "0/40/4": 101,
                    "1/29/0": [{"0": 266, "1": 2}],
                    "1/29/1": [6, 29],
                    "1/29/2": [],
                    "1/29/3": [],
                    "1/6/0": false
                },
                "attribute_subscriptions": []
            }
        }
    });
    let main_server_file_path = storage_dir.join(format!("{compressed_fabric_id}.json"));
    fs::write(
        &main_server_file_path,
        serde_json::to_vec_pretty(&legacy_server_json).unwrap(),
    )
    .unwrap();

    let store = Arc::new(MemoryControllerStore::new());
    let seal = Arc::new(AeadSecretSeal::try_from_random("legacy-reinterview-seal").unwrap());
    let config_storage =
        ConfigStorage::open_with_seal(storage_dir, "server-1-fff1", seal.clone()).unwrap();
    let attr_cache = AttributeCache::new(
        store.clone(),
        AttributeCachePersistencePolicy::AllSubscribedAttributes,
    );

    let loader = LegacyDataLoader::new(storage_dir, 0xFFF1, 1);
    let (parsed_server_file, _) = loader
        .load_server_file_by_compressed_fabric_id(compressed_fabric_id)
        .unwrap()
        .unwrap();
    assert_eq!(
        LegacyDataInjector::nodes_requiring_reinterview(&parsed_server_file),
        vec![4]
    );

    let report = loader
        .migrate_if_needed(&*store, &*seal, &config_storage, Some(&attr_cache))
        .await
        .unwrap();
    assert!(report.migrated);
    assert_eq!(report.imported_node_ids, vec![4, 7]);
    assert_eq!(report.nodes_requiring_reinterview, vec![4]);
    assert_eq!(report.node_interview_versions.get(&4), Some(&5));
    assert_eq!(report.node_interview_versions.get(&7), Some(&6));

    // Build MatterController and WebSocketControllerHandler and verify node 4 (`interview_version == 5`)
    // is queued for re-interview while preserving its original `interview_version` until re-interviewed
    let auth_cfg = SelfManagedAuthorityConfig::try_new(
        1,
        112_233,
        1,
        0xFFF1,
        Vec::new(),
        AuthorityTopology::DirectRoot,
        CertValidity::default(),
    )
    .unwrap();
    let controller = MatterControllerBuilder::new(store.clone(), seal.clone())
        .with_self_managed_authority(auth_cfg)
        .build()
        .await
        .unwrap();
    let ota_uploads = OtaUploadRegistry::new(storage_dir, OtaUploadConfig::default());
    let ws_controller = WebSocketControllerHandler::new(
        controller,
        config_storage,
        ota_uploads,
        None,
        WebSocketControllerConfig::default(),
    );

    assert_eq!(ws_controller.nodes_requiring_reinterview(), vec![4]);
    assert_eq!(ws_controller.node_interview_version(4), 5);
    assert_eq!(ws_controller.node_interview_version(7), 6);
    assert_eq!(
        ws_controller
            .reinterview_processor_snapshot()
            .registered_node_count,
        1
    );

    let node4_before = ws_controller.build_commissioned_node_data(4).await.unwrap();
    let node7_before = ws_controller.build_commissioned_node_data(7).await.unwrap();
    assert_eq!(node4_before.interview_version, 5);
    assert_eq!(node7_before.interview_version, 6);

    // Run the pending re-interview cycle and verify node 4 advances to `interview_version == 6`
    let processed = ws_controller.run_pending_reinterviews().await;
    assert_eq!(processed, 1);
    assert!(ws_controller.nodes_requiring_reinterview().is_empty());
    assert_eq!(ws_controller.node_interview_version(4), 6);
    assert_eq!(
        ws_controller
            .reinterview_processor_snapshot()
            .registered_node_count,
        0
    );
    let node4_after = ws_controller.build_commissioned_node_data(4).await.unwrap();
    assert_eq!(node4_after.interview_version, 6);

    // 2. Test `LegacyDataWriter::flush_now` refuses to overwrite a corrupt `<compressed_fabric_id>.json`
    //    when no valid `.backup` exists, preserving the original corrupt bytes on disk
    let corrupt_fabric_id = 7_777_888_999u64;
    let corrupt_writer = LegacyDataWriter::new(storage_dir, corrupt_fabric_id, true)
        .with_debounce_delay(Duration::from_secs(3600));
    let corrupt_main_path = corrupt_writer.main_file_path();
    let corrupt_bytes = b"{corrupt legacy server json - do not overwrite!";
    fs::write(&corrupt_main_path, corrupt_bytes).unwrap();
    assert!(!corrupt_writer.backup_file_path().exists());

    corrupt_writer.queue_addition(99, "2024-10-01T00:00:00.000000");
    assert_eq!(corrupt_writer.pending_task_count(), 1);

    let flush_err = corrupt_writer.flush_now();
    assert!(flush_err.is_err());
    assert_eq!(
        fs::read(&corrupt_main_path).unwrap(),
        corrupt_bytes.as_slice()
    );
    assert_eq!(corrupt_writer.pending_task_count(), 1);
    assert_eq!(corrupt_writer.flush_count(), 0);
}
