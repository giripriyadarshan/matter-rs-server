//! Shared harness for the end-to-end suites that start a Matter Server on scratch storage, most of
//! them on a copy of the golden storage set (`fixtures/compat/golden-storage/`, see its
//! `README.md`), through the primary testing seam (`MatterServer` + `MatterWsClient` +
//! `VirtualFabricNetwork`, `CODING_STANDARDS.md` Section 5).
//!
//! A suite includes it with `mod support;`. Scratch directories live under `target/test-scratch/`
//! (or another directory under `target/`, see [`ScopedScratchDir::new_in`]), and every helper here
//! that writes, or starts a Matter Server, refuses a path outside `target/`, so `fixtures/` stays
//! byte-identical (`fixtures/compat/README.md`). The one exception, [`ShortSocketDir`], keeps Unix
//! domain sockets in a private directory under the system temporary directory, because a socket
//! path under `target/` grows with the workspace path and can exceed `SUN_LEN`. A golden-storage
//! test looks like this:
//!
//! ```ignore
//! let fixture_bytes_before = snapshot_tree(&golden_storage_dir());
//! let scratch = ScopedScratchDir::new("my-suite");
//! let storage_dir = prepare_scratch_storage(scratch.path(), SealKey::CommittedRaw);
//! edit_node_file(&storage_dir, |node_file| {
//!     node_file["nodes"]["5"]["attributes"]["1/6/0"] = json!(false);
//! });
//! let running = LocalMatterServer::start(&storage_dir, Arc::new(VirtualFabricNetwork::new())).await;
//! let mismatches = served_value_mismatches(&running.client, &[(5, "1/6/0", json!(false))]).await;
//! running.server.stop().await.expect("stop MatterServer");
//! assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
//! assert!(snapshot_tree(&golden_storage_dir()) == fixture_bytes_before);
//! ```
//!
//! Each file under `tests/` is its own crate and uses only part of this module, so the module
//! allows `dead_code` for itself. That keeps a suite down to the one `mod support;` line and
//! needs no support crate, which would be a manifest change (rule 8 of
//! `docs/agents/parallel-work.md`).
#![allow(
    dead_code,
    reason = "each suite under tests/ is its own crate and uses only part of this module"
)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::net::SocketAddr;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use matter_rs_server::server::DEFAULT_SEAL_KEY_FILE;
use matter_rs_server::{CliOptions, MatterServer, MatterServerBuilder, MatterTracingLayer};
use rs_matter_controller::domain::{Discriminator, Passcode};
use rs_matter_controller::onboarding::OnboardingPayload;
use rs_matter_controller::rs_matter::cert::{DecodedMatterCert, MatterCertSubject};
use rs_matter_controller::virtual_net::{VirtualCommissionableDevice, VirtualFabricNetwork};
use rs_matter_ws_client::{ApiCommand, MatterWsClient};
use serde_json::json;
use tracing::field::{Field, Visit};
use tracing::{Event, Level, Subscriber};
use tracing_subscriber::Layer;
use tracing_subscriber::layer::{Context, SubscriberExt as _};

/// Server ID of the golden set's Fabric (Fabric ID `1`, vendor `0xFFF1`): the directory under
/// `storage/` that holds `config.json` and, once migrated, `controller.redb`.
pub const SERVER_ID: &str = "server-1-fff1";

/// The golden set's Legacy Data Store node file in `storage/`, named after the compressed Fabric
/// ID of its `chip.json`.
pub const NODE_FILE_NAME: &str = "4558762474457838398.json";

/// The committed seal key as its 32 raw bytes.
pub const SEAL_KEY_RAW_FILE: &str = "seal-master.key.bin";

/// The committed seal key as 64 lowercase hex characters and a newline.
pub const SEAL_KEY_HEX_FILE: &str = "seal-master.key.hex";

/// A well-formed seal key that did not seal the committed `config.json`.
pub const WRONG_SEAL_KEY: [u8; 32] = [0x42; 32];

/// The `tracing` target of the events that first-start Legacy Data Store migration logs.
pub const LEGACY_MIGRATION_LOG_TARGET: &str = "rs_matter_ws_controller::legacy";

/// The workspace root, two levels above this crate's manifest directory.
pub fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("workspace root above crates/matter-rs-server")
        .to_path_buf()
}

/// The committed golden storage set, `fixtures/compat/golden-storage/`. Tests only read it.
pub fn golden_storage_dir() -> PathBuf {
    workspace_root()
        .join("fixtures")
        .join("compat")
        .join("golden-storage")
}

/// `expected/<file_name>` of the golden storage set, parsed as JSON.
pub fn read_expected(file_name: &str) -> serde_json::Value {
    let path = golden_storage_dir().join("expected").join(file_name);
    let bytes = fs::read(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    serde_json::from_slice(&bytes).unwrap_or_else(|e| panic!("parse {}: {e}", path.display()))
}

/// The string field `field` of an expected value.
pub fn expected_str<'a>(value: &'a serde_json::Value, field: &str) -> &'a str {
    value[field]
        .as_str()
        .unwrap_or_else(|| panic!("expected string field `{field}` in {value}"))
}

/// Every file under `dir` with its bytes. Compare a snapshot taken before a test with one taken
/// after it to check that a fixture set stays byte-identical.
pub fn snapshot_tree(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fn walk(dir: &Path, out: &mut BTreeMap<PathBuf, Vec<u8>>) {
        let entries = fs::read_dir(dir).unwrap_or_else(|e| panic!("read {}: {e}", dir.display()));
        for entry in entries {
            let path = entry.expect("dir entry").path();
            if path.is_dir() {
                walk(&path, out);
            } else {
                let bytes =
                    fs::read(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
                out.insert(path, bytes);
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, &mut out);
    out
}

/// Copy the tree at `src` into `dst`, which must lie under `target/`.
pub fn copy_dir_recursive(src: &Path, dst: &Path) {
    fn copy_tree(src: &Path, dst: &Path) {
        fs::create_dir_all(dst).unwrap_or_else(|e| panic!("create {}: {e}", dst.display()));
        let entries = fs::read_dir(src).unwrap_or_else(|e| panic!("read {}: {e}", src.display()));
        for entry in entries {
            let entry = entry.expect("dir entry");
            let target = dst.join(entry.file_name());
            if entry.file_type().expect("file type").is_dir() {
                copy_tree(&entry.path(), &target);
            } else {
                fs::copy(entry.path(), &target)
                    .unwrap_or_else(|e| panic!("copy to {}: {e}", target.display()));
            }
        }
    }
    assert_under_target(dst);
    copy_tree(src, dst);
}

static SCRATCH_SEQ: AtomicU64 = AtomicU64::new(1);

/// A fresh directory `target/test-scratch/<prefix>-<pid>-<seq>`, removed with its contents on
/// drop.
pub struct ScopedScratchDir {
    path: PathBuf,
}

impl ScopedScratchDir {
    /// Create the directory, first removing one that an earlier process with the same ID left.
    pub fn new(prefix: &str) -> Self {
        Self::new_in("test-scratch", prefix)
    }

    /// [`ScopedScratchDir::new`] in `target/<dir_name>/` instead of `target/test-scratch/`. Its
    /// paths still grow with the workspace path, so put Unix domain sockets in a
    /// [`ShortSocketDir`] instead.
    pub fn new_in(dir_name: &str, prefix: &str) -> Self {
        let seq = SCRATCH_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = workspace_root()
            .join("target")
            .join(dir_name)
            .join(format!("{prefix}-{}-{seq}", std::process::id()));
        assert_under_target(&path);
        if path.exists() {
            fs::remove_dir_all(&path)
                .unwrap_or_else(|e| panic!("remove stale {}: {e}", path.display()));
        }
        fs::create_dir_all(&path).unwrap_or_else(|e| panic!("create {}: {e}", path.display()));
        Self { path }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for ScopedScratchDir {
    fn drop(&mut self) {
        drop(fs::remove_dir_all(&self.path));
    }
}

#[cfg(unix)]
static SOCKET_DIR_SEQ: AtomicU64 = AtomicU64::new(1);

/// A fresh directory for Unix domain sockets, `<temp>/mrs-<prefix>-<pid>-<seq>` (`mrs` for
/// matter-rs-server), where `<temp>` is [`std::env::temp_dir`]: `$TMPDIR`, or else `/tmp`.
///
/// A Unix domain socket path must fit in `sockaddr_un.sun_path` (`SUN_LEN`: 108 bytes on Linux
/// with the terminating NUL, 104 on macOS). A path under `target/` grows with the workspace path,
/// so a long home directory or a copy under `target/pin/` pushes it over the limit; this
/// directory's path does not depend on where the workspace sits. Take every path that a test
/// binds, connects to, or passes to `--listen-address` from [`ShortSocketDir::socket_path`].
///
/// Other processes and users share the temporary directory, so this never deletes what it did not
/// create: [`ShortSocketDir::new`] creates its directory exclusively, with mode `0o700`, and takes
/// the next name when one exists, and the drop removes the directory with its contents only while
/// it is still the one that `new` created.
#[cfg(unix)]
pub struct ShortSocketDir {
    path: PathBuf,
    dev: u64,
    ino: u64,
}

#[cfg(unix)]
impl ShortSocketDir {
    /// Create the directory. `prefix` names the test: 1 to 16 ASCII letters, digits, or `-`.
    /// Panics unless the temporary directory is an absolute UTF-8 path without a comma, as
    /// `--listen-address` needs for a Unix domain socket path.
    pub fn new(prefix: &str) -> Self {
        use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _};

        assert!(
            (1..=16).contains(&prefix.len())
                && prefix
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-'),
            "socket dir prefix `{prefix}` must be 1 to 16 ASCII letters, digits, or `-`"
        );
        let temp_dir = std::env::temp_dir();
        assert!(
            temp_dir.is_absolute() && temp_dir.to_str().is_some_and(|dir| !dir.contains(',')),
            "temporary directory `{}` must be an absolute UTF-8 path without a comma: set TMPDIR \
             to a short directory such as /tmp",
            temp_dir.display()
        );
        let pid = std::process::id();
        for _ in 0..1000 {
            let seq = SOCKET_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
            let path = temp_dir.join(format!("mrs-{prefix}-{pid}-{seq}"));
            match fs::DirBuilder::new().mode(0o700).create(&path) {
                Ok(()) => {
                    let meta = fs::symlink_metadata(&path)
                        .unwrap_or_else(|e| panic!("stat {}: {e}", path.display()));
                    return Self {
                        path,
                        dev: meta.dev(),
                        ino: meta.ino(),
                    };
                }
                // Not ours, maybe left by an earlier process with the same pid: leave it alone.
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => panic!("create {}: {e}", path.display()),
            }
        }
        panic!(
            "no free name mrs-{prefix}-{pid}-<seq> in {}",
            temp_dir.display()
        );
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// `<dir>/<file_name>` for a Unix domain socket. Panics unless `file_name` is a plain file
    /// name without a comma and the path fits in `sun_path`, checked as `bind` checks it.
    pub fn socket_path(&self, file_name: &str) -> PathBuf {
        assert!(
            !file_name.is_empty()
                && file_name != "."
                && file_name != ".."
                && !file_name.contains('/')
                && !file_name.contains(','),
            "socket file name `{file_name}` must be a plain file name without a comma"
        );
        let path = self.path.join(file_name);
        if let Err(e) = std::os::unix::net::SocketAddr::from_pathname(&path) {
            panic!(
                "Unix domain socket path {} ({} bytes) cannot be bound: {e}; set TMPDIR to a \
                 shorter directory such as /tmp",
                path.display(),
                path.as_os_str().len()
            );
        }
        path
    }
}

#[cfg(unix)]
impl Drop for ShortSocketDir {
    fn drop(&mut self) {
        use std::os::unix::fs::MetadataExt as _;

        let still_ours = fs::symlink_metadata(&self.path)
            .is_ok_and(|meta| meta.is_dir() && meta.dev() == self.dev && meta.ino() == self.ino);
        if still_ours {
            drop(fs::remove_dir_all(&self.path));
        }
    }
}

/// The `seal-master.key` that [`prepare_scratch_storage`] gives a scratch copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SealKey {
    /// The committed key, copied from [`SEAL_KEY_RAW_FILE`].
    CommittedRaw,
    /// The committed key, copied from [`SEAL_KEY_HEX_FILE`]. The Matter Server reads both
    /// encodings.
    CommittedHex,
    /// [`WRONG_SEAL_KEY`], as after restoring `config.json` without the `seal-master.key` that
    /// sealed it: no stored credential can be unsealed.
    Wrong,
}

/// Copy the golden set's `storage/` into `<scratch>/storage`, give that copy `seal_key` as
/// `seal-master.key`, and return its path. `scratch` must lie under `target/`.
pub fn prepare_scratch_storage(scratch: &Path, seal_key: SealKey) -> PathBuf {
    assert_under_target(scratch);
    let set_dir = golden_storage_dir();
    let storage_dir = scratch.join("storage");
    copy_dir_recursive(&set_dir.join("storage"), &storage_dir);
    let key_path = storage_dir.join(DEFAULT_SEAL_KEY_FILE);
    let committed_file = match seal_key {
        SealKey::CommittedRaw => SEAL_KEY_RAW_FILE,
        SealKey::CommittedHex => SEAL_KEY_HEX_FILE,
        SealKey::Wrong => {
            fs::write(&key_path, WRONG_SEAL_KEY)
                .unwrap_or_else(|e| panic!("write {}: {e}", key_path.display()));
            return storage_dir;
        }
    };
    fs::copy(set_dir.join(committed_file), &key_path)
        .unwrap_or_else(|e| panic!("copy {committed_file} to {}: {e}", key_path.display()));
    storage_dir
}

/// Parse the node file [`NODE_FILE_NAME`] in `storage_dir` as JSON, let `edit` change it, and
/// write it back, before a Matter Server migrates it. `storage_dir` must lie under `target/`.
pub fn edit_node_file(storage_dir: &Path, edit: impl FnOnce(&mut serde_json::Value)) {
    assert_under_target(storage_dir);
    let path = storage_dir.join(NODE_FILE_NAME);
    let bytes = fs::read(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    let mut node_file: serde_json::Value =
        serde_json::from_slice(&bytes).unwrap_or_else(|e| panic!("parse {}: {e}", path.display()));
    edit(&mut node_file);
    let bytes = serde_json::to_vec_pretty(&node_file).expect("serialize the node file");
    fs::write(&path, bytes).unwrap_or_else(|e| panic!("write {}: {e}", path.display()));
}

/// The usual local options: `--storage-path <storage_dir> --port 0 --listen-address 127.0.0.1`.
/// `storage_dir` must lie under `target/`.
pub fn local_options(storage_dir: &Path) -> CliOptions {
    local_options_with(storage_dir, &[])
}

/// [`local_options`] followed by `extra_args`, such as `&["--disable-auto-subscription"]`.
pub fn local_options_with(storage_dir: &Path, extra_args: &[&str]) -> CliOptions {
    assert_under_target(storage_dir);
    let mut args = vec![
        "matter-server",
        "--storage-path",
        storage_dir.to_str().expect("UTF-8 storage path"),
        "--port",
        "0",
        "--listen-address",
        "127.0.0.1",
    ];
    args.extend_from_slice(extra_args);
    CliOptions::parse_from(&args).unwrap_or_else(|e| panic!("parse CLI options {args:?}: {e}"))
}

/// A started Matter Server, the Virtual Fabric Network it runs on, and a `MatterWsClient`
/// connected to its `/ws`.
pub struct LocalMatterServer {
    pub server: Arc<MatterServer>,
    pub client: MatterWsClient,
    pub vnet: Arc<VirtualFabricNetwork>,
}

impl LocalMatterServer {
    /// Start a Matter Server with [`local_options`] for `storage_dir` on `vnet`, and connect a
    /// `MatterWsClient`.
    pub async fn start(storage_dir: &Path, vnet: Arc<VirtualFabricNetwork>) -> Self {
        Self::start_with(MatterServerBuilder::new(local_options(storage_dir)), vnet).await
    }

    /// Start `builder` on `vnet`, and connect a `MatterWsClient`. Build `builder` from
    /// [`local_options_with`] for extra flags, and add settings such as
    /// `with_legacy_debounce_delay`; this function sets its Virtual Fabric Network.
    pub async fn start_with(builder: MatterServerBuilder, vnet: Arc<VirtualFabricNetwork>) -> Self {
        let server = builder
            .with_virtual_network(Arc::clone(&vnet))
            .start()
            .await
            .unwrap_or_else(|e| panic!("start MatterServer: {e}"));
        let client = MatterWsClient::connect(&server.ws_url().expect("ws url"))
            .await
            .expect("connect MatterWsClient");
        Self {
            server,
            client,
            vnet,
        }
    }
}

/// Add a Commissionable Node with valid attestation, passcode `20202021`, vendor `0xFFF1`, and
/// `ip_address` to `vnet`, and return its QR Onboarding Payload.
pub fn add_commissionable_device(
    vnet: &VirtualFabricNetwork,
    instance_name: &str,
    discriminator: u16,
    product_id: u16,
    ip_address: &str,
) -> String {
    let (_, qr_code) = CommissionableDeviceBuilder::new(instance_name, discriminator, product_id)
        .ip_address(ip_address)
        .add_to(vnet);
    qr_code
}

/// A Commissionable Node for one test before it joins a Virtual Fabric Network: a
/// `VirtualCommissionableDevice` with valid attestation, passcode `20202021`, and vendor `0xFFF1`,
/// and its Onboarding Payload. Change the device and the payload as the test needs, then add the
/// device with [`CommissionableDeviceBuilder::add_to`]; [`add_commissionable_device`] is the plain
/// case of a device on the network.
pub struct CommissionableDeviceBuilder {
    device: VirtualCommissionableDevice,
    payload: OnboardingPayload,
}

impl CommissionableDeviceBuilder {
    /// The device `instance_name` with `discriminator` and `product_id`, without an IP address, so
    /// it is off the network until [`CommissionableDeviceBuilder::ip_address`] gives it one.
    pub fn new(instance_name: &str, discriminator: u16, product_id: u16) -> Self {
        let passcode = Passcode::try_new(20_202_021).expect("passcode");
        let device = VirtualCommissionableDevice::new_with_valid_attestation(
            instance_name,
            discriminator,
            passcode,
            0xFFF1,
            product_id,
        );
        let payload = OnboardingPayload::from_raw(
            passcode,
            Discriminator::try_long(discriminator).expect("discriminator"),
        )
        .with_vendor_product(0xFFF1, product_id);
        Self { device, payload }
    }

    /// Make the device reachable at `ip_address` from the start, and at no other address.
    pub fn ip_address(mut self, ip_address: &str) -> Self {
        self.device.ip_addresses = vec![
            ip_address
                .parse::<SocketAddr>()
                .unwrap_or_else(|e| panic!("socket address {ip_address}: {e}")),
        ];
        self
    }

    /// Change the device with `customize`, through its own builder methods (`with_ble_address`,
    /// `with_icd_support`), its fields (`endpoints`), or `pre_commission_for_fabric`.
    pub fn customize_device(
        mut self,
        customize: impl FnOnce(VirtualCommissionableDevice) -> VirtualCommissionableDevice,
    ) -> Self {
        self.device = customize(self.device);
        self
    }

    /// Change the Onboarding Payload with `customize`, for example its discovery capabilities.
    pub fn customize_payload(
        mut self,
        customize: impl FnOnce(OnboardingPayload) -> OnboardingPayload,
    ) -> Self {
        self.payload = customize(self.payload);
        self
    }

    /// Add the device to `vnet`, and return it, sharing its state with the added one, and its QR
    /// Onboarding Payload.
    pub fn add_to(self, vnet: &VirtualFabricNetwork) -> (VirtualCommissionableDevice, String) {
        let qr_code = self
            .payload
            .encode_qr()
            .expect("encode QR Onboarding Payload");
        vnet.add_device(self.device.clone());
        (self.device, qr_code)
    }
}

/// What `read_attribute` serves for the one Attribute Path `path` of node `node_id`, or `None`
/// when it serves no value for that path.
pub async fn read_attribute_value(
    client: &MatterWsClient,
    node_id: u64,
    path: &str,
) -> Option<serde_json::Value> {
    let read = client
        .send_command(
            ApiCommand::ReadAttribute,
            Some(json!({"node_id": node_id, "attribute_path": path})),
        )
        .await
        .expect("read_attribute");
    read.get(path).cloned()
}

/// Compare what `start_listening` and `read_attribute` serve with each
/// `(node_id, Attribute Path, value)` in `expected`, returning one line per difference.
pub async fn served_value_mismatches(
    ws_client: &MatterWsClient,
    expected: &[(u64, &str, serde_json::Value)],
) -> Vec<String> {
    let mut mismatches = Vec::new();

    let nodes = ws_client.start_listening().await.expect("start_listening");
    let served_nodes: BTreeMap<u64, serde_json::Value> = nodes
        .iter()
        .map(|node| {
            let served = serde_json::to_value(node).expect("MatterNodeData JSON");
            (node.node_id, served)
        })
        .collect();
    for (node_id, path, value) in expected {
        let served = served_nodes
            .get(node_id)
            .and_then(|node| node["attributes"].get(*path));
        if served != Some(value) {
            mismatches.push(format!(
                "start_listening node {node_id} `{path}`: served {served:?}, expected {value}"
            ));
        }
    }

    let node_ids: BTreeSet<u64> = expected.iter().map(|(node_id, _, _)| *node_id).collect();
    for node_id in node_ids {
        let node_expected: Vec<&(u64, &str, serde_json::Value)> = expected
            .iter()
            .filter(|(id, _, _)| *id == node_id)
            .collect();
        let paths: Vec<&str> = node_expected.iter().map(|(_, path, _)| *path).collect();
        let read = ws_client
            .send_command(
                ApiCommand::ReadAttribute,
                Some(json!({"node_id": node_id, "attribute_path": paths})),
            )
            .await
            .expect("read_attribute");
        for (_, path, value) in node_expected {
            let served = read.get(*path);
            if served != Some(value) {
                mismatches.push(format!(
                    "read_attribute node {node_id} `{path}`: served {served:?}, expected {value}"
                ));
            }
        }
    }
    mismatches
}

/// One event that an [`EventCapture`] recorded: its level, its target, and its fields as text.
#[derive(Debug, Clone)]
pub struct CapturedEvent {
    pub level: Level,
    pub target: String,
    pub fields: BTreeMap<String, String>,
}

impl CapturedEvent {
    /// The text of the field `name`, or `""` when the event has none.
    pub fn field(&self, name: &str) -> &str {
        self.fields.get(name).map_or("", String::as_str)
    }
}

/// A `tracing` layer that records every info, warning, and error event; its clones share the
/// record. Installed as the default subscriber of the test's thread, it records only what that
/// thread logs; `#[tokio::test]` runs the server, and so its first-start migration, on that thread.
#[derive(Clone, Default)]
pub struct EventCapture {
    events: Arc<Mutex<Vec<CapturedEvent>>>,
}

impl EventCapture {
    /// Make this layer, after the server's `MatterTracingLayer`, the default subscriber of the
    /// test's thread until the returned guard drops.
    pub fn install(&self) -> tracing::subscriber::DefaultGuard {
        tracing::subscriber::set_default(
            tracing_subscriber::registry()
                .with(MatterTracingLayer)
                .with(self.clone()),
        )
    }

    /// Remove and return every event recorded so far.
    pub fn take(&self) -> Vec<CapturedEvent> {
        std::mem::take(&mut *self.events.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// The recorded events of `level` from first-start migration
    /// ([`LEGACY_MIGRATION_LOG_TARGET`]), which stay recorded.
    pub fn migration_events(&self, level: Level) -> Vec<CapturedEvent> {
        self.events
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .filter(|event| event.level == level && event.target == LEGACY_MIGRATION_LOG_TARGET)
            .cloned()
            .collect()
    }
}

impl<S: Subscriber> Layer<S> for EventCapture {
    fn on_event(&self, event: &Event<'_>, _ctx: Context<'_, S>) {
        let level = *event.metadata().level();
        if level != Level::ERROR && level != Level::WARN && level != Level::INFO {
            return;
        }
        let mut fields = FieldText::default();
        event.record(&mut fields);
        self.events
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(CapturedEvent {
                level,
                target: event.metadata().target().to_string(),
                fields: fields.0,
            });
    }
}

/// Event fields as text: strings as they are, other values through `Debug`, which prints a value
/// recorded with `%` as its `Display` text.
#[derive(Default)]
struct FieldText(BTreeMap<String, String>);

impl Visit for FieldText {
    fn record_str(&mut self, field: &Field, value: &str) {
        self.0.insert(field.name().to_string(), value.to_string());
    }

    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        self.0
            .insert(field.name().to_string(), format!("{value:?}"));
    }
}

/// Panic unless `path` lies under `<workspace>/target/`, where scratch copies belong, with no `..`
/// component that could lead out of it.
fn assert_under_target(path: &Path) {
    let target_dir = workspace_root().join("target");
    assert!(
        path.starts_with(&target_dir) && !path.components().any(|c| c == Component::ParentDir),
        "{} is outside {}: tests write only to scratch copies under target/",
        path.display(),
        target_dir.display()
    );
}

// ============================================================================
// The python-matter-server 8.1.2 fixture set (ticket 32)
// ============================================================================

/// The python-matter-server 8.1.2 set, `fixtures/compat/python-matter-server-8.1.2/` (ticket 32):
/// Legacy Data Stores that python-matter-server 8.1.2 and the CHIP SDK it pins wrote, with their
/// expectations. Tests only read it.
pub fn python_matter_server_set_dir() -> PathBuf {
    workspace_root()
        .join("fixtures")
        .join("compat")
        .join("python-matter-server-8.1.2")
}

/// `expected/<file_name>` of the python-matter-server set, parsed as JSON. [`read_expected`] reads
/// those of the golden storage set.
pub fn read_python_matter_server_expected(file_name: &str) -> serde_json::Value {
    let path = python_matter_server_set_dir()
        .join("expected")
        .join(file_name);
    let bytes = fs::read(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    serde_json::from_slice(&bytes).unwrap_or_else(|e| panic!("parse {}: {e}", path.display()))
}

/// Copy the python-matter-server set's `storage` directory (`storage-ha` or `storage-multi-fabric`)
/// into `<scratch>/storage` and return that path. `scratch` must lie under `target/`.
pub fn prepare_python_matter_server_storage(scratch: &Path, storage: &str) -> PathBuf {
    let storage_dir = scratch.join("storage");
    copy_dir_recursive(&python_matter_server_set_dir().join(storage), &storage_dir);
    storage_dir
}

/// Commission a new virtual device on the Fabric of `running` and return the RCAC and ICAC that
/// it received, and the compressed Fabric ID that it joined.
pub async fn commission_new_device(
    running: &LocalMatterServer,
) -> (DecodedMatterCert, DecodedMatterCert, u64) {
    let qr_code = add_commissionable_device(
        &running.vnet,
        "PMS-8-1-2-NEW-NODE",
        3841,
        0x8010,
        "192.168.41.10:5540",
    );
    let commissioned = running
        .client
        .send_command(
            ApiCommand::CommissionWithCode,
            Some(json!({"code": qr_code, "network_only": true})),
        )
        .await
        .expect("commission_with_code");
    let node_id = commissioned["node_id"].as_u64().expect("new node_id");
    let fabric = running
        .vnet
        .find_operational_device(node_id)
        .expect("commissioned virtual device")
        .state_snapshot()
        .committed_fabric
        .expect("committed Fabric on the device");
    let rcac = DecodedMatterCert::decode_tlv(&fabric.rcac_tlv).expect("RCAC TLV");
    let icac = DecodedMatterCert::decode_tlv(
        fabric
            .icac_tlv
            .as_deref()
            .expect("ICAC delivered to the device"),
    )
    .expect("ICAC TLV");
    (rcac, icac, fabric.compressed_fabric_id)
}

/// A Matter distinguished name as sorted `[attribute, hex digits]` pairs, the form of the
/// python-matter-server set's `expected/fabric-certificates.json`.
pub fn sorted_dn(pairs: Vec<(&str, String)>) -> serde_json::Value {
    let mut dn: Vec<(String, String)> = pairs
        .into_iter()
        .map(|(name, value)| (name.to_string(), value))
        .collect();
    dn.sort();
    json!(dn)
}

/// A distinguished name of `expected/fabric-certificates.json`, sorted as [`sorted_dn`] sorts.
pub fn sorted_expected_dn(dn: &serde_json::Value) -> serde_json::Value {
    let mut pairs: Vec<(String, String)> = dn
        .as_array()
        .expect("DN array")
        .iter()
        .map(|pair| {
            (
                pair[0].as_str().expect("attribute").to_string(),
                pair[1].as_str().expect("value").to_string(),
            )
        })
        .collect();
    pairs.sort();
    json!(pairs)
}

/// The fields of a decoded certificate that `expected/fabric-certificates.json` also holds, named
/// as there. An ID reads as 16 uppercase hex digits and a CASE Authenticated Tag as 8, as the CHIP
/// SDK writes them in X.509 (`src/credentials/CHIPCert.h:49-50` at `v1.4.2.0`).
pub fn certificate_fields(
    certificate: &DecodedMatterCert,
) -> BTreeMap<&'static str, serde_json::Value> {
    let id = |value: u64| format!("{value:016X}");
    let subject = match &certificate.subject {
        MatterCertSubject::Rcac { rcac_id, fabric_id } => {
            let mut dn = vec![("matter-rcac-id", id(*rcac_id))];
            dn.extend(fabric_id.map(|fabric| ("matter-fabric-id", id(fabric))));
            dn
        }
        MatterCertSubject::Icac { icac_id, fabric_id } => {
            let mut dn = vec![("matter-icac-id", id(*icac_id))];
            dn.extend(fabric_id.map(|fabric| ("matter-fabric-id", id(fabric))));
            dn
        }
        MatterCertSubject::Noc {
            node_id,
            fabric_id,
            cat_ids,
        } => {
            let mut dn = vec![
                ("matter-node-id", id(*node_id)),
                ("matter-fabric-id", id(*fabric_id)),
            ];
            dn.extend(
                cat_ids
                    .iter()
                    .map(|cat| ("matter-noc-cat", format!("{cat:08X}"))),
            );
            dn
        }
    };
    let mut issuer = Vec::new();
    issuer.extend(
        certificate
            .issuer_rcac_id
            .map(|rcac| ("matter-rcac-id", id(rcac))),
    );
    issuer.extend(
        certificate
            .issuer_icac_id
            .map(|icac| ("matter-icac-id", id(icac))),
    );
    BTreeMap::from([
        ("public_key", json!(hex::encode(certificate.pubkey))),
        ("subject", sorted_dn(subject)),
        ("issuer", sorted_dn(issuer)),
        ("serial", json!(hex::encode(&certificate.serial_num))),
        ("not_before_matter_epoch_s", json!(certificate.not_before)),
        ("not_after_matter_epoch_s", json!(certificate.not_after)),
        (
            "subject_key_identifier",
            json!(hex::encode(certificate.subject_key_id)),
        ),
        (
            "authority_key_identifier",
            json!(hex::encode(certificate.authority_key_id)),
        ),
    ])
}

/// The expected value of `field` in one form of one certificate of
/// `expected/fabric-certificates.json`, with a distinguished name sorted as [`sorted_dn`] sorts.
pub fn expected_certificate_field(expected: &serde_json::Value, field: &str) -> serde_json::Value {
    match field {
        "subject" | "issuer" => sorted_expected_dn(&expected[field]),
        _ => expected[field].clone(),
    }
}
