//! Server Info credential readiness on the golden storage set (`fixtures/compat/golden-storage/`).
//!
//! `wifi_credentials_set` and `thread_credentials_set` report stored default credentials that the
//! server's `seal-master.key` unseals (ADR-0002, amendment of 2026-11-10). Each test starts a
//! Matter Server on a scratch copy of the committed storage twice: with the committed seal key, and
//! with a wrong one, as after restoring `config.json` without the `seal-master.key` that sealed it.
//! Expectations come from the committed `expected/` files, and the fixture set stays byte-identical.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use tokio::sync::broadcast;

use matter_rs_server::server::DEFAULT_SEAL_KEY_FILE;
use matter_rs_server::{CliOptions, MatterServer, MatterServerBuilder};
use rs_matter_controller::domain::{Discriminator, Passcode};
use rs_matter_controller::onboarding::OnboardingPayload;
use rs_matter_controller::rs_matter::pairing::DiscoveryCapabilities;
use rs_matter_controller::rs_matter::transport::network::BtAddr;
use rs_matter_controller::virtual_net::{VirtualCommissionableDevice, VirtualFabricNetwork};
use rs_matter_ws_client::{
    ApiCommand, ErrorResultMessage, EventMessage, EventName, MatterWsClient, ServerErrorCode,
    ServerInfoMessage, WsClientError,
};

/// The committed seal key, as 64 hex characters and a newline.
const COMMITTED_SEAL_KEY_FILE: &str = "seal-master.key.hex";

/// A well-formed seal key that did not seal the committed `config.json`.
const WRONG_SEAL_KEY: [u8; 32] = [0x42; 32];

static SCRATCH_COUNTER: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Copy)]
enum SealKey {
    Committed,
    Wrong,
}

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

fn expected_str<'a>(value: &'a serde_json::Value, field: &str) -> &'a str {
    value[field]
        .as_str()
        .unwrap_or_else(|| panic!("expected string field `{field}` in {value}"))
}

/// The `expected/credentials.json` entry for Wi-Fi or Thread credential profile `id`.
fn expected_credential(kind: &str, id: &str) -> serde_json::Value {
    read_expected("credentials.json")[kind]
        .as_array()
        .expect("credential array")
        .iter()
        .find(|entry| entry["id"] == id)
        .unwrap_or_else(|| panic!("no {kind} credential `{id}` in expected/credentials.json"))
        .clone()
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
                out.insert(path.clone(), fs::read(&path).expect("read fixture file"));
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, &mut out);
    out
}

/// Copy the committed `storage/` tree into `<scratch>/storage` and give it `seal_key`.
fn prepare_scratch_storage(scratch: &Path, seal_key: SealKey) -> PathBuf {
    let set_dir = golden_storage_dir();
    let storage_dir = scratch.join("storage");
    copy_dir_recursive(&set_dir.join("storage"), &storage_dir);
    let key_path = storage_dir.join(DEFAULT_SEAL_KEY_FILE);
    match seal_key {
        SealKey::Committed => {
            fs::copy(set_dir.join(COMMITTED_SEAL_KEY_FILE), &key_path)
                .expect("copy the committed seal key");
        }
        SealKey::Wrong => fs::write(&key_path, WRONG_SEAL_KEY).expect("write a wrong seal key"),
    }
    storage_dir
}

/// A Commissionable Node that still needs network credentials: it advertises over BLE only and
/// gets its IP address once commissioning has provisioned it.
fn add_device_off_the_network(
    vnet: &VirtualFabricNetwork,
) -> (VirtualCommissionableDevice, String) {
    let passcode = Passcode::try_new(20_202_021).expect("passcode");
    let discriminator = 0x0A22;
    let mut device = VirtualCommissionableDevice::new_with_valid_attestation(
        "GOLDEN-STORAGE-OFF-NETWORK",
        discriminator,
        passcode,
        0xFFF1,
        0x800A,
    )
    .with_ble_address(BtAddr([0xAA, 0xBB, 0xCC, 0x22, 0x0A, 0x22]), Some(-50), 247)
    .with_post_connect_ip_address("192.168.41.10:5540".parse().expect("socket addr"));
    device.ip_addresses = Vec::new();
    vnet.add_device(device.clone());
    let qr_code = OnboardingPayload::from_raw(
        passcode,
        Discriminator::try_long(discriminator).expect("discriminator"),
    )
    .with_vendor_product(0xFFF1, 0x800A)
    .with_discovery_capabilities(DiscoveryCapabilities::new(DiscoveryCapabilities::BLE))
    .encode_qr()
    .expect("encode QR Onboarding Payload");
    (device, qr_code)
}

/// A Matter Server on a scratch copy of the golden storage, with one Commissionable Node off the
/// network and a connected `MatterWsClient`.
struct GoldenStorageServer {
    server: Arc<MatterServer>,
    client: MatterWsClient,
    device: VirtualCommissionableDevice,
    qr_code: String,
    log_path: Option<PathBuf>,
    _scratch: ScopedScratchDir,
}

impl GoldenStorageServer {
    async fn start(seal_key: SealKey) -> Self {
        Self::start_with_log_file(seal_key, false).await
    }

    async fn start_with_log_file(seal_key: SealKey, with_log_file: bool) -> Self {
        let scratch = ScopedScratchDir::new("golden-storage-credential-readiness");
        let storage_dir = prepare_scratch_storage(scratch.path(), seal_key);
        let log_path = with_log_file.then(|| scratch.path().join("matter-server.log"));
        let mut args = vec![
            "matter-server".to_string(),
            "--storage-path".to_string(),
            storage_dir
                .to_str()
                .expect("UTF-8 storage path")
                .to_string(),
            "--port".to_string(),
            "0".to_string(),
            "--listen-address".to_string(),
            "127.0.0.1".to_string(),
        ];
        if let Some(ref path) = log_path {
            args.push("--log-file".to_string());
            args.push(path.to_str().expect("UTF-8 log path").to_string());
        }
        let options = CliOptions::parse_from(args).expect("parse CLI options");
        let vnet = Arc::new(VirtualFabricNetwork::new());
        let (device, qr_code) = add_device_off_the_network(&vnet);
        let server = MatterServerBuilder::new(options)
            .with_virtual_network(vnet)
            .start()
            .await
            .unwrap_or_else(|e| panic!("start MatterServer with the {seal_key:?} seal key: {e}"));
        let client = MatterWsClient::connect(&server.ws_url().expect("ws url"))
            .await
            .expect("connect MatterWsClient");
        Self {
            server,
            client,
            device,
            qr_code,
            log_path,
            _scratch: scratch,
        }
    }

    fn config_path(&self) -> String {
        self.server
            .config_storage()
            .config_path()
            .display()
            .to_string()
    }

    async fn commission(
        &self,
        args: serde_json::Value,
    ) -> Result<serde_json::Value, WsClientError> {
        let mut args = args;
        args["code"] = serde_json::json!(self.qr_code);
        self.client
            .send_command(ApiCommand::CommissionWithCode, Some(args))
            .await
    }

    async fn get_all_credentials(&self) -> serde_json::Value {
        self.client
            .send_command(ApiCommand::GetAllCredentials, None)
            .await
            .expect("get_all_credentials")
    }

    /// Stop the server and return its `--log-file` contents (empty without a log file).
    async fn stop(self) -> String {
        self.server.stop().await.expect("stop MatterServer");
        self.log_path
            .as_ref()
            .map(|path| fs::read_to_string(path).expect("read --log-file"))
            .unwrap_or_default()
    }
}

/// `[wifi_credentials_set, wifi_ssid, thread_credentials_set]` of a Server Info payload.
fn readiness(info: &ServerInfoMessage) -> serde_json::Value {
    serde_json::json!([
        info.wifi_credentials_set,
        info.wifi_ssid,
        info.thread_credentials_set
    ])
}

async fn next_server_info_updated(
    events: &mut broadcast::Receiver<EventMessage>,
) -> ServerInfoMessage {
    loop {
        let event = tokio::time::timeout(Duration::from_secs(10), events.recv())
            .await
            .expect("server_info_updated within 10 s")
            .expect("event stream open");
        if event.event == EventName::ServerInfoUpdated {
            return serde_json::from_value(event.data).expect("server_info_updated payload");
        }
    }
}

fn server_error(
    result: Result<serde_json::Value, WsClientError>,
    what: &str,
) -> ErrorResultMessage {
    match result {
        Err(WsClientError::ServerError(err)) => err,
        Err(other) => panic!("{what}: expected an ErrorResultMessage, got {other:?}"),
        Ok(value) => {
            panic!("{what}: expected an ErrorResultMessage, but it succeeded with {value}")
        }
    }
}

/// `InvalidArguments` whose details name `seal-master.key` and `credential` (the profile ID, or the
/// kind of default credentials).
fn assert_names_seal_key(err: &ErrorResultMessage, credential: &str) {
    assert_eq!(
        err.error_code,
        ServerErrorCode::InvalidArguments,
        "{credential}: {err:?}"
    );
    let details = err.details.as_deref().unwrap_or_default();
    assert!(
        details.contains(DEFAULT_SEAL_KEY_FILE) && details.contains(credential),
        "the error must name `{DEFAULT_SEAL_KEY_FILE}` and {credential:?}, got {details:?}"
    );
}

fn assert_fabric_matches_expected(info: &ServerInfoMessage) {
    let expected = read_expected("server-info.json");
    let served = serde_json::to_value(info).expect("Server Info JSON");
    for field in ["fabric_id", "compressed_fabric_id", "controller_node_id"] {
        assert_eq!(
            served.get(field),
            expected.get(field),
            "Server Info `{field}` differs from expected/server-info.json"
        );
    }
}

/// Count the `WARNING` and `ERROR` lines that concern `config_path` and name `seal-master.key`.
/// Every Matter Server in the process logs through one tracing bridge into every open
/// `--log-file`, so lines from servers that other tests run at the same time are skipped.
fn seal_key_log_lines(log: &str, config_path: &str) -> (usize, usize) {
    let lines: Vec<&str> = log
        .lines()
        .filter(|line| line.contains(config_path) && line.contains(DEFAULT_SEAL_KEY_FILE))
        .collect();
    let warnings = lines.iter().filter(|l| l.starts_with("WARNING ")).count();
    let errors = lines.iter().filter(|l| l.starts_with("ERROR ")).count();
    (warnings, errors)
}

// ============================================================================
// 1. Server Info credential readiness flags and `get_all_credentials`
// ============================================================================

#[tokio::test]
async fn golden_storage_server_info_credentials_ready_only_when_seal_master_key_unseals_them() {
    let fixture_bytes_before = snapshot_tree(&golden_storage_dir());
    let expected = read_expected("server-info.json");
    let expected_credentials = read_expected("credentials.json");

    let committed = GoldenStorageServer::start(SealKey::Committed).await;
    let info = committed.client.server_info();
    assert_fabric_matches_expected(&info);
    assert_eq!(
        readiness(&info),
        serde_json::json!([
            expected["wifi_credentials_set"],
            expected["wifi_ssid"],
            expected["thread_credentials_set"]
        ]),
        "committed seal key: credential readiness as in expected/server-info.json"
    );
    let summaries = committed.get_all_credentials().await;
    let expected_wifi: Vec<serde_json::Value> = expected_credentials["wifi"]
        .as_array()
        .expect("wifi array")
        .iter()
        .map(|e| serde_json::json!({"id": e["id"], "ssid": e["ssid"]}))
        .collect();
    let expected_thread_ids: Vec<&serde_json::Value> = expected_credentials["thread"]
        .as_array()
        .expect("thread array")
        .iter()
        .map(|e| &e["id"])
        .collect();
    assert_eq!(summaries["wifi"], serde_json::json!(expected_wifi));
    let thread_ids: Vec<&serde_json::Value> = summaries["thread"]
        .as_array()
        .expect("thread summaries")
        .iter()
        .map(|t| &t["id"])
        .collect();
    assert_eq!(thread_ids, expected_thread_ids);
    committed.stop().await;

    let wrong = GoldenStorageServer::start(SealKey::Wrong).await;
    let info = wrong.client.server_info();
    assert_fabric_matches_expected(&info);
    assert_eq!(
        readiness(&info),
        serde_json::json!([false, null, false]),
        "wrong seal key: the stored default credentials cannot be unsealed, so Server Info must \
         not report them ready"
    );
    assert_eq!(
        wrong.get_all_credentials().await,
        summaries,
        "summaries need no unsealing, so every stored profile stays listed for replacing or removing"
    );

    // Setting the default Wi-Fi credentials again makes them usable and broadcasts the change,
    // while the default Thread dataset stays unusable.
    let mut events = wrong.client.subscribe_events();
    wrong
        .client
        .send_command(
            ApiCommand::SetWifiCredentials,
            Some(serde_json::json!({
                "ssid": "RecoveredWiFi",
                "credentials": "recovered dummy passphrase"
            })),
        )
        .await
        .expect("set_wifi_credentials");
    let recovered = serde_json::json!([true, "RecoveredWiFi", false]);
    assert_eq!(
        readiness(&next_server_info_updated(&mut events).await),
        recovered,
        "server_info_updated after the default Wi-Fi credentials became usable"
    );
    assert_eq!(
        readiness(&wrong.client.fetch_server_info().await.expect("server_info")),
        recovered
    );
    wrong.stop().await;

    assert!(
        snapshot_tree(&golden_storage_dir()) == fixture_bytes_before,
        "the golden storage fixture set must stay byte-identical"
    );
}

// ============================================================================
// 2. Commissioning a device that still needs network credentials
// ============================================================================

#[tokio::test]
async fn golden_storage_commissioning_provisions_stored_wifi_or_fails_naming_seal_master_key() {
    let fixture_bytes_before = snapshot_tree(&golden_storage_dir());
    let default_wifi = expected_credential("wifi", "default");

    let committed = GoldenStorageServer::start(SealKey::Committed).await;
    committed
        .commission(serde_json::json!({"network_only": false}))
        .await
        .expect("commission with the default credentials and the committed seal key");
    assert_eq!(
        committed.device.state_snapshot().staged_wifi_credentials,
        Some((
            expected_str(&default_wifi, "ssid").as_bytes().to_vec(),
            expected_str(&default_wifi, "credentials")
                .as_bytes()
                .to_vec()
        )),
        "the device must receive the default Wi-Fi credentials from expected/credentials.json"
    );
    committed.stop().await;

    let wrong = GoldenStorageServer::start(SealKey::Wrong).await;
    for (args, credential) in [
        (serde_json::json!({"network_only": false}), "default Wi-Fi"),
        (
            serde_json::json!({"network_only": false, "wifi_credentials_id": "guest"}),
            "`guest`",
        ),
        (
            serde_json::json!({"network_only": false, "thread_dataset_id": "upstairs"}),
            "`upstairs`",
        ),
    ] {
        let err = server_error(
            wrong.commission(args).await,
            &format!("commissioning with {credential} credentials that cannot be unsealed"),
        );
        assert_names_seal_key(&err, credential);
    }
    let device_state = wrong.device.state_snapshot();
    assert!(
        device_state.staged_wifi_credentials.is_none()
            && device_state.staged_thread_dataset.is_none()
            && device_state.committed_fabric.is_none()
            && device_state.fail_safe_arm_count == 0,
        "the device must be left untouched: {device_state:?}"
    );

    // With the unusable default credentials removed, none are stored: commissioning proceeds
    // without provisioning any (`AlreadyOnNetwork`), which this virtual device accepts.
    for command in [
        ApiCommand::RemoveWifiCredentials,
        ApiCommand::RemoveThreadDataset,
    ] {
        wrong
            .client
            .send_command(command, Some(serde_json::json!({"id": "default"})))
            .await
            .expect("remove the unusable default credentials");
    }
    wrong
        .commission(serde_json::json!({"network_only": false}))
        .await
        .expect("commission with no default credentials stored");
    let device_state = wrong.device.state_snapshot();
    assert!(
        device_state.committed_fabric.is_some()
            && device_state.staged_wifi_credentials.is_none()
            && device_state.staged_thread_dataset.is_none(),
        "commissioned without network credentials: {device_state:?}"
    );
    wrong.stop().await;

    assert!(
        snapshot_tree(&golden_storage_dir()) == fixture_bytes_before,
        "the golden storage fixture set must stay byte-identical"
    );
}

// ============================================================================
// 3. Startup log: unusable stored credentials and the skipped Thread bootstrap
// ============================================================================

#[tokio::test]
async fn golden_storage_startup_logs_unusable_credentials_naming_seal_master_key() {
    let fixture_bytes_before = snapshot_tree(&golden_storage_dir());
    let expected_credentials = read_expected("credentials.json");
    let stored_credentials = expected_credentials["wifi"].as_array().expect("wifi").len()
        + expected_credentials["thread"]
            .as_array()
            .expect("thread")
            .len();

    let committed = GoldenStorageServer::start_with_log_file(SealKey::Committed, true).await;
    let config_path = committed.config_path();
    let log = committed.stop().await;
    assert!(
        log.contains("matter-server starting"),
        "--log-file written: {log}"
    );
    assert_eq!(seal_key_log_lines(&log, &config_path), (0, 0), "{log}");

    // One warning for each stored credential, then one error for the skipped startup Thread
    // credential bootstrap, and startup still succeeds.
    let wrong = GoldenStorageServer::start_with_log_file(SealKey::Wrong, true).await;
    let config_path = wrong.config_path();
    let log = wrong.stop().await;
    assert_eq!(
        seal_key_log_lines(&log, &config_path),
        (stored_credentials, 1),
        "{log}"
    );

    assert!(
        snapshot_tree(&golden_storage_dir()) == fixture_bytes_before,
        "the golden storage fixture set must stay byte-identical"
    );
}

// ============================================================================
// 4. Keeping a stored Wi-Fi password that cannot be unsealed
// ============================================================================

#[tokio::test]
async fn golden_storage_keeping_an_unreadable_wifi_password_fails_naming_seal_master_key() {
    let fixture_bytes_before = snapshot_tree(&golden_storage_dir());
    let expected = read_expected("server-info.json");
    let default_wifi = expected_credential("wifi", "default");
    // The same SSID with a blank password asks the server to keep the stored password.
    let keep_stored_password = serde_json::json!({
        "ssid": expected_str(&default_wifi, "ssid"),
        "credentials": ""
    });

    let committed = GoldenStorageServer::start(SealKey::Committed).await;
    committed
        .client
        .send_command(
            ApiCommand::SetWifiCredentials,
            Some(keep_stored_password.clone()),
        )
        .await
        .expect("keep the stored password with the committed seal key");
    assert_eq!(
        readiness(
            &committed
                .client
                .fetch_server_info()
                .await
                .expect("server_info")
        ),
        serde_json::json!([
            expected["wifi_credentials_set"],
            expected["wifi_ssid"],
            expected["thread_credentials_set"]
        ])
    );
    committed.stop().await;

    let wrong = GoldenStorageServer::start(SealKey::Wrong).await;
    let config_path = PathBuf::from(wrong.config_path());
    let config_before = fs::read(&config_path).expect("read config.json");
    let modified_before = fs::metadata(&config_path)
        .and_then(|m| m.modified())
        .expect("config.json modification time");
    let err = server_error(
        wrong
            .client
            .send_command(ApiCommand::SetWifiCredentials, Some(keep_stored_password))
            .await,
        "keeping a stored Wi-Fi password that cannot be unsealed",
    );
    assert_names_seal_key(&err, "default Wi-Fi");
    assert!(
        fs::read(&config_path).expect("read config.json") == config_before
            && fs::metadata(&config_path)
                .and_then(|m| m.modified())
                .expect("config.json modification time")
                == modified_before,
        "a refused request must store nothing"
    );
    assert_eq!(
        readiness(&wrong.client.fetch_server_info().await.expect("server_info")),
        serde_json::json!([false, null, false])
    );
    wrong.stop().await;

    assert!(
        snapshot_tree(&golden_storage_dir()) == fixture_bytes_before,
        "the golden storage fixture set must stay byte-identical"
    );
}
