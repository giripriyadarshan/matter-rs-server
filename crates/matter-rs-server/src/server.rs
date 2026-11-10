//! Multi-listener HTTP/WebSocket daemon and lifecycle orchestrator (`MatterServer`).

#![allow(clippy::result_large_err)]

use std::fmt;
use std::fs;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV4, SocketAddrV6};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use rs_matter_controller::authority::{
    AuthorityTopology, CertValidity, SelfManagedAuthorityConfig,
};
use rs_matter_controller::btp::BleCentral;
use rs_matter_controller::controller::{
    MatterController, MatterControllerBuilder, MatterControllerSnapshot, NodeEvent,
};
use rs_matter_controller::dcl::{DclClient, DclSourceConfig};
use rs_matter_controller::error::{
    AuthorityError, ControllerError, DclError, OtaError, StorageError,
};
use rs_matter_controller::rs_matter::crypto::generate_p256_keypair;
use rs_matter_controller::seal::{AeadSecretSeal, SecretSeal};
use rs_matter_controller::store::{ControllerStore, FsOtaBlobStore, OtaBlobStore};
use rs_matter_controller::virtual_net::VirtualFabricNetwork;
use rs_matter_ws_client::{
    ApiCommand, CommandMessage, ErrorResultMessage, RawCommandMessage, ServerErrorCode,
    SuccessResultMessage, WsResultMessage, rfc6455_sec_websocket_accept,
};
use rs_matter_ws_controller::ble_proxy::{
    BleProxyConfig, BleProxyConnection, BleProxyError, BleProxyHandler, BleProxyHubSnapshot,
    BleWsOutboundFrame,
};
use rs_matter_ws_controller::codec::get_date_as_string;
use rs_matter_ws_controller::config::{ConfigStorage, ConfigStorageError, ServerIdResolver};
use rs_matter_ws_controller::handler::{
    DEFAULT_CASE_CONNECTION_TIMEOUT_MS, DEFAULT_DISCOVERY_SCAN_TIMEOUT_MS, LogLevelController,
    ServerCommandError, WebSocketControllerConfig, WebSocketControllerHandler,
    WebSocketControllerSnapshot,
};
use rs_matter_ws_controller::legacy::{
    LegacyDataLoader, LegacyDataWriter, LegacyMigrationError, LegacyMigrationReport,
};
use rs_matter_ws_controller::loaders::{
    CertificateImportReport, OtaImportReport, RevocationLoadReport, StartupLoaderError,
    import_certificates_dir, import_ota_provider_dir, load_revocation_sets_dir,
};
use rs_matter_ws_controller::ota_upload::{
    DEFAULT_OTA_UPLOAD_TTL_SECS, OtaHttpUploadResponse, OtaUploadConfig, OtaUploadError,
    OtaUploadRegistry, OtaUploadRegistrySnapshot,
};
use rs_matter_ws_controller::session::{CLOSE_CODE_GOING_AWAY, WebSocketSession, WsOutboundFrame};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
#[cfg(unix)]
use tokio::net::UnixListener;
use tokio::sync::{Mutex as AsyncMutex, watch};
use tokio::task::JoinHandle;

use crate::cli::{CliError, CliOptions, ResolvedBindTarget, prepare_unix_socket_path};
use crate::dashboard::{StaticFileHandler, UNCLAIMED_WEBSOCKET_UPGRADE_HTTP_RESPONSE};
use crate::logging::{
    DynamicLogController, LOG_ROTATION_INTERVAL, LogLevelValue, LoggingError, RotatingFileLogger,
};

/// Hard timeout (`30 seconds`) allowed for cleanup when `MatterServer::start` fails partway through.
pub const SHUTDOWN_AFTER_START_FAILURE_TIMEOUT: Duration = Duration::from_secs(30);

/// Security warning logged when `--listen-address` is omitted and the server binds all interfaces.
pub const ALL_INTERFACES_SECURITY_WARNING: &str = "WebSocket server is listening on all network interfaces. Use --listen-address to restrict access. Ensure your environment (firewall, network) prevents unauthorized access.";

/// Maximum HTTP request header size (`64 KiB`).
pub const MAX_HTTP_HEADER_BYTES: usize = 64 * 1024;

/// Default controller node ID (`112233`) matching Python Matter Server and `matterjs-server`.
pub const DEFAULT_CONTROLLER_NODE_ID: u64 = 112_233;

/// Default master key file persisted under `<storage_path>/seal-master.key`.
pub const DEFAULT_SEAL_KEY_FILE: &str = "seal-master.key";

/// Default key identifier used for the server's master [`AeadSecretSeal`].
pub const DEFAULT_SEAL_KEY_ID: &str = "matter-rs-server-master-v1";

/// Load an existing 32-byte master key (or 64-character hex string) from
/// `<storage_path>/seal-master.key`, or generate and atomically persist a fresh random
/// non-zero 32-byte key (`0o600` on Unix) and return an [`AeadSecretSeal`].
pub fn load_or_create_default_aead_seal(
    storage_path: &Path,
) -> Result<Arc<dyn SecretSeal>, ServerError> {
    fs::create_dir_all(storage_path).map_err(|e| ServerError::Io(e.to_string()))?;
    let key_path = storage_path.join(DEFAULT_SEAL_KEY_FILE);

    if key_path.exists() {
        let raw = fs::read(&key_path).map_err(|e| ServerError::Io(e.to_string()))?;
        let key_bytes: [u8; 32] = if raw.len() == 32 {
            let mut arr = [0u8; 32];
            arr.copy_from_slice(&raw);
            arr
        } else {
            let text = std::str::from_utf8(&raw).map_err(|e| {
                ServerError::Io(format!(
                    "invalid `{}` length {} and non-UTF-8 content: {e}",
                    key_path.display(),
                    raw.len()
                ))
            })?;
            let trimmed = text.trim();
            if trimmed.len() != 64 {
                return Err(ServerError::Io(format!(
                    "expected 32 raw bytes or 64 hex characters in `{}`, found {} bytes",
                    key_path.display(),
                    raw.len()
                )));
            }
            let decoded = hex::decode(trimmed).map_err(|e| {
                ServerError::Io(format!("invalid hex in `{}`: {e}", key_path.display()))
            })?;
            decoded.as_slice().try_into().map_err(|_| {
                ServerError::Io(format!(
                    "decoded hex key in `{}` is not 32 bytes",
                    key_path.display()
                ))
            })?
        };
        let seal = AeadSecretSeal::try_new(DEFAULT_SEAL_KEY_ID, key_bytes)?;
        return Ok(Arc::new(seal));
    }

    let (sk, _) = generate_p256_keypair()
        .map_err(|e| ServerError::Io(format!("failed to generate random master key: {e}")))?;
    let key_bytes = *sk.as_bytes();
    let seal = AeadSecretSeal::try_new(DEFAULT_SEAL_KEY_ID, key_bytes)?;

    let staging_path = storage_path.join(format!("{DEFAULT_SEAL_KEY_FILE}.new"));
    {
        use std::io::Write as _;
        #[cfg(unix)]
        let mut file = {
            use std::os::unix::fs::OpenOptionsExt as _;
            fs::OpenOptions::new()
                .create(true)
                .truncate(true)
                .write(true)
                .mode(0o600)
                .open(&staging_path)
                .map_err(|e| ServerError::Io(e.to_string()))?
        };
        #[cfg(not(unix))]
        let mut file = fs::OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .open(&staging_path)
            .map_err(|e| ServerError::Io(e.to_string()))?;

        file.write_all(&key_bytes)
            .map_err(|e| ServerError::Io(e.to_string()))?;
        file.sync_all()
            .map_err(|e| ServerError::Io(e.to_string()))?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(&staging_path, fs::Permissions::from_mode(0o600))
            .map_err(|e| ServerError::Io(e.to_string()))?;
    }
    fs::rename(&staging_path, &key_path).map_err(|e| ServerError::Io(e.to_string()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(&key_path, fs::Permissions::from_mode(0o600))
            .map_err(|e| ServerError::Io(e.to_string()))?;
    }

    Ok(Arc::new(seal))
}

/// Typed errors returned by [`MatterServer`], [`MatterServerBuilder`], and [`MatterServerSnapshot`].
#[derive(Debug, thiserror::Error)]
pub enum ServerError {
    /// CLI parsing, interface resolution, or Unix socket preparation failure.
    #[error("{0}")]
    Cli(#[from] CliError),

    /// Logging or rotating file logger failure.
    #[error("{0}")]
    Logging(#[from] LoggingError),

    /// Persistent `ConfigStorage` failure.
    #[error("{0}")]
    ConfigStorage(#[from] ConfigStorageError),

    /// Legacy Python Matter Server / `matterjs-server` migration failure.
    #[error("{0}")]
    LegacyMigration(#[from] LegacyMigrationError),

    /// Startup directory loader (`--revocation-sets-dir`, `--certificates-dir`, `--ota-provider-dir`) failure.
    #[error("{0}")]
    StartupLoader(#[from] StartupLoaderError),

    /// OTA upload ticket registry failure.
    #[error("{0}")]
    OtaUpload(#[from] OtaUploadError),

    /// WebSocket BLE Proxy failure.
    #[error("{0}")]
    BleProxy(#[from] BleProxyError),

    /// WebSocket controller command failure.
    #[error("{0}")]
    ServerCommand(#[from] ServerCommandError),

    /// Underlying `MatterController` failure.
    #[error("{0}")]
    Controller(#[from] ControllerError),

    /// Underlying `ControllerStore` failure.
    #[error("{0}")]
    Storage(#[from] StorageError),

    /// Startup cannot open the Controller's store `<storage_path>/<server_id>/controller.redb`, so
    /// it stops before it opens `ConfigStorage`, migrates the Legacy Data Store, or binds a
    /// listener. It never falls back to an empty store.
    #[error("cannot open the Controller store `{}`: {reason}", path.display())]
    ControllerStoreUnavailable {
        /// Path of `controller.redb`.
        path: PathBuf,
        /// Why the store cannot be opened.
        reason: ControllerStoreUnavailableReason,
    },

    /// Underlying `OtaBlobStore` or `OtaManager` failure.
    #[error("{0}")]
    Ota(#[from] OtaError),

    /// Underlying `DclClient` configuration failure.
    #[error("{0}")]
    Dcl(#[from] DclError),

    /// Underlying `FabricAuthority` failure.
    #[error("{0}")]
    Authority(#[from] AuthorityError),

    /// Socket bind or filesystem I/O failure.
    #[error("server I/O error: {0}")]
    Io(String),

    /// Invalid [`MatterServerSnapshot`] invariant.
    #[error("invalid MatterServerSnapshot: {0}")]
    InvalidSnapshot(String),
}

/// Why [`ServerError::ControllerStoreUnavailable`] stopped startup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ControllerStoreUnavailableReason {
    /// Another running Matter Server holds the store: one in this process, or the process whose
    /// PID the lock file `controller.redb.lock` next to the store records.
    HeldByAnotherMatterServer {
        /// PID of the process that holds the store, when known.
        holder_pid: Option<u32>,
    },
    /// The lock file `controller.redb.lock` next to the store cannot be opened or locked.
    LockFileUnusable {
        /// Path of the lock file.
        lock_path: PathBuf,
        /// The I/O error.
        detail: String,
    },
    /// The store file cannot be opened as a Controller store, for example because it is damaged,
    /// is not a database, or cannot be read.
    Unreadable {
        /// The error that `RedbControllerStore::open` reported.
        detail: String,
    },
}

impl fmt::Display for ControllerStoreUnavailableReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::HeldByAnotherMatterServer {
                holder_pid: Some(pid),
            } => write!(f, "another Matter Server (PID {pid}) holds it"),
            Self::HeldByAnotherMatterServer { holder_pid: None } => {
                f.write_str("another Matter Server holds it")
            }
            Self::LockFileUnusable { lock_path, detail } => write!(
                f,
                "its lock file `{}` cannot be used: {detail}",
                lock_path.display()
            ),
            Self::Unreadable { detail } => write!(f, "the file is unreadable: {detail}"),
        }
    }
}

impl LogLevelController for DynamicLogController {
    fn get_log_levels(&self) -> rs_matter_ws_client::LogLevelResponse {
        self.get_loglevel()
    }

    fn set_log_levels(
        &self,
        console_loglevel: Option<&str>,
        file_loglevel: Option<&str>,
    ) -> Result<rs_matter_ws_client::LogLevelResponse, String> {
        self.set_loglevel(console_loglevel, file_loglevel)
            .map_err(|e| e.to_string())
    }
}

/// JSON payload returned by `GET /health` (`{"version": "<version>", "node_count": <real + test>}`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HealthStatusResponse {
    /// Server version string.
    pub version: String,
    /// Total node count (`real_commissioned_nodes + test_nodes`).
    pub node_count: usize,
}

/// HTTP `/health` endpoint handler (`200 OK` on `GET`, `405 Method Not Allowed` with `Allow: GET` otherwise).
#[derive(Clone, Debug)]
pub struct HealthHandler {
    version: String,
    ws_controller: Arc<WebSocketControllerHandler>,
}

impl HealthHandler {
    /// Construct a new [`HealthHandler`].
    #[must_use]
    pub fn new(version: impl Into<String>, ws_controller: Arc<WebSocketControllerHandler>) -> Self {
        Self {
            version: version.into(),
            ws_controller,
        }
    }

    /// Evaluate a `/health` HTTP request and return `(status_code, status_text, headers, body)`.
    pub async fn handle_request(
        &self,
        method: &str,
    ) -> (u16, &'static str, Vec<(&'static str, String)>, Vec<u8>) {
        if !method.trim().eq_ignore_ascii_case("GET") {
            return (
                405,
                "Method Not Allowed",
                vec![("Allow", "GET".to_string())],
                Vec::new(),
            );
        }

        let real_nodes = match self.ws_controller.controller().store().list_nodes().await {
            Ok(nodes) => nodes.len(),
            Err(_) => {
                let err_body = br#"{"error":"Health check failed"}"#.to_vec();
                return (
                    500,
                    "Internal Server Error",
                    vec![("Content-Type", "application/json".to_string())],
                    err_body,
                );
            }
        };
        let test_nodes = self.ws_controller.test_nodes().node_count();
        let payload = HealthStatusResponse {
            version: self.version.clone(),
            node_count: real_nodes.saturating_add(test_nodes),
        };
        let body = serde_json::to_vec(&payload)
            .unwrap_or_else(|_| br#"{"version":"0.1.0","node_count":0}"#.to_vec());
        (
            200,
            "OK",
            vec![("Content-Type", "application/json".to_string())],
            body,
        )
    }
}

/// HTTP `/ota-upload/:ticket_id` endpoint handler delegating to [`OtaUploadRegistry`].
#[derive(Clone)]
pub struct OtaUploadHandler {
    registry: OtaUploadRegistry,
    ota_blob_store: Arc<dyn OtaBlobStore>,
    controller: MatterController,
    shutting_down: Arc<AtomicBool>,
}

impl fmt::Debug for OtaUploadHandler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OtaUploadHandler")
            .field("registry", &self.registry)
            .field("shutting_down", &self.shutting_down.load(Ordering::Relaxed))
            .finish()
    }
}

impl OtaUploadHandler {
    /// Construct a new [`OtaUploadHandler`].
    #[must_use]
    pub fn new(
        registry: OtaUploadRegistry,
        ota_blob_store: Arc<dyn OtaBlobStore>,
        controller: MatterController,
        shutting_down: Arc<AtomicBool>,
    ) -> Self {
        Self {
            registry,
            ota_blob_store,
            controller,
            shutting_down,
        }
    }

    /// Handle an HTTP upload request to `/ota-upload` or `/ota-upload/:ticket_id`.
    pub async fn handle_request(
        &self,
        method: &str,
        raw_path: &str,
        peer_ip: &str,
        content_length: Option<u64>,
        body_chunks: &[&[u8]],
    ) -> OtaHttpUploadResponse {
        let is_shutting_down = self.shutting_down.load(Ordering::SeqCst);
        self.registry
            .handle_http_upload(
                method,
                raw_path,
                peer_ip,
                content_length,
                body_chunks,
                is_shutting_down,
                &*self.ota_blob_store,
                &**self.controller.store(),
            )
            .await
    }
}

/// Point-in-time diagnostic snapshot of [`MatterServer`] (`CODING_STANDARDS.md` Sections 3 & 4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "RawMatterServerSnapshot", into = "RawMatterServerSnapshot")]
pub struct MatterServerSnapshot {
    /// Resolved server storage identifier (e.g. `"server-1-fff1"`).
    pub server_id: String,
    /// Formatted listener endpoint strings (`"http://<addr>:<port>"` or `"unix://<path>"`).
    pub listen_endpoints: Vec<String>,
    /// Bound TCP socket addresses.
    pub bound_tcp_addrs: Vec<SocketAddr>,
    /// Bound Unix domain socket paths.
    pub bound_unix_paths: Vec<PathBuf>,
    /// Whether `initiate_shutdown` / `stop` has been triggered.
    pub shutting_down: bool,
    /// Point-in-time `MatterController` diagnostic snapshot.
    pub controller: MatterControllerSnapshot,
    /// Point-in-time `WebSocketControllerHandler` diagnostic snapshot.
    pub ws_controller: WebSocketControllerSnapshot,
    /// Optional point-in-time `BleProxyHandler` diagnostic snapshot when `--ble-proxy` is enabled.
    pub ble_proxy: Option<BleProxyHubSnapshot>,
    /// Optional point-in-time `OtaUploadRegistry` diagnostic snapshot when `!disable_ota`.
    pub ota_uploads: Option<OtaUploadRegistrySnapshot>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawMatterServerSnapshot {
    server_id: String,
    listen_endpoints: Vec<String>,
    #[serde(default)]
    bound_tcp_addrs: Vec<SocketAddr>,
    #[serde(default)]
    bound_unix_paths: Vec<PathBuf>,
    shutting_down: bool,
    controller: MatterControllerSnapshot,
    ws_controller: WebSocketControllerSnapshot,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ble_proxy: Option<BleProxyHubSnapshot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ota_uploads: Option<OtaUploadRegistrySnapshot>,
}

impl MatterServerSnapshot {
    /// Validate structural and subsystem invariants on [`MatterServerSnapshot`] (`CODING_STANDARDS.md` Section 3).
    pub fn validate(&self) -> Result<(), ServerError> {
        if self.server_id.trim().is_empty() {
            return Err(ServerError::InvalidSnapshot(
                "MatterServerSnapshot server_id must not be empty".to_string(),
            ));
        }
        self.ws_controller
            .validate()
            .map_err(|e| ServerError::InvalidSnapshot(e.to_string()))?;
        if let Some(ref bp) = self.ble_proxy {
            bp.validate()
                .map_err(|e| ServerError::InvalidSnapshot(e.to_string()))?;
        }
        if let Some(ref ota) = self.ota_uploads {
            ota.validate()
                .map_err(|e| ServerError::InvalidSnapshot(e.to_string()))?;
        }
        Ok(())
    }
}

impl TryFrom<RawMatterServerSnapshot> for MatterServerSnapshot {
    type Error = ServerError;

    fn try_from(raw: RawMatterServerSnapshot) -> Result<Self, Self::Error> {
        let candidate = Self {
            server_id: raw.server_id,
            listen_endpoints: raw.listen_endpoints,
            bound_tcp_addrs: raw.bound_tcp_addrs,
            bound_unix_paths: raw.bound_unix_paths,
            shutting_down: raw.shutting_down,
            controller: raw.controller,
            ws_controller: raw.ws_controller,
            ble_proxy: raw.ble_proxy,
            ota_uploads: raw.ota_uploads,
        };
        candidate.validate()?;
        Ok(candidate)
    }
}

impl From<MatterServerSnapshot> for RawMatterServerSnapshot {
    fn from(snap: MatterServerSnapshot) -> Self {
        Self {
            server_id: snap.server_id,
            listen_endpoints: snap.listen_endpoints,
            bound_tcp_addrs: snap.bound_tcp_addrs,
            bound_unix_paths: snap.bound_unix_paths,
            shutting_down: snap.shutting_down,
            controller: snap.controller,
            ws_controller: snap.ws_controller,
            ble_proxy: snap.ble_proxy,
            ota_uploads: snap.ota_uploads,
        }
    }
}

/// Builder for configuring and launching a [`MatterServer`] instance (including in-process
/// [`VirtualFabricNetwork`] injection for deterministic end-to-end integration tests).
pub struct MatterServerBuilder {
    options: CliOptions,
    vnet: Option<Arc<VirtualFabricNetwork>>,
    store: Option<Arc<dyn ControllerStore>>,
    ota_blob_store: Option<Arc<dyn OtaBlobStore>>,
    seal: Option<Arc<dyn SecretSeal>>,
    dcl_client: Option<Arc<DclClient>>,
    ble_central: Option<Arc<dyn BleCentral>>,
    ble_proxy_config: Option<BleProxyConfig>,
    dashboard_override_dir: Option<PathBuf>,
    legacy_debounce_delay: Option<Duration>,
    discovery_scan_timeout: Option<Duration>,
}

impl fmt::Debug for MatterServerBuilder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MatterServerBuilder")
            .field("options", &self.options)
            .field("has_virtual_network", &self.vnet.is_some())
            .finish()
    }
}

impl MatterServerBuilder {
    /// Create a new [`MatterServerBuilder`] from validated [`CliOptions`].
    #[must_use]
    pub fn new(options: CliOptions) -> Self {
        Self {
            options,
            vnet: None,
            store: None,
            ota_blob_store: None,
            seal: None,
            dcl_client: None,
            ble_central: None,
            ble_proxy_config: None,
            dashboard_override_dir: None,
            legacy_debounce_delay: None,
            discovery_scan_timeout: None,
        }
    }

    /// Create a [`MatterServerBuilder`] by parsing [`CliOptions::parse_env()`].
    pub fn from_env() -> Result<Self, ServerError> {
        let options = CliOptions::parse_env()?;
        Ok(Self::new(options))
    }

    /// Inject an in-process [`VirtualFabricNetwork`] into the underlying [`MatterController`]
    /// (the primary end-to-end testing seam).
    #[must_use]
    pub fn with_virtual_network(mut self, vnet: Arc<VirtualFabricNetwork>) -> Self {
        self.vnet = Some(vnet);
        self
    }

    /// Override the [`ControllerStore`] backend (defaults to `RedbControllerStore` under `<storage_path>/<server_id>/controller.redb`).
    #[must_use]
    pub fn with_controller_store(mut self, store: Arc<dyn ControllerStore>) -> Self {
        self.store = Some(store);
        self
    }

    /// Override the [`OtaBlobStore`] backend (defaults to `FsOtaBlobStore` under `<storage_path>/<server_id>/ota-blobs`).
    #[must_use]
    pub fn with_ota_blob_store(mut self, blob_store: Arc<dyn OtaBlobStore>) -> Self {
        self.ota_blob_store = Some(blob_store);
        self
    }

    /// Override the [`SecretSeal`] implementation (defaults to [`AeadSecretSeal`] backed by `<storage_path>/seal-master.key`).
    #[must_use]
    pub fn with_secret_seal(mut self, seal: Arc<dyn SecretSeal>) -> Self {
        self.seal = Some(seal);
        self
    }

    /// Override the [`DclClient`] instance.
    #[must_use]
    pub fn with_dcl_client(mut self, dcl: Arc<DclClient>) -> Self {
        self.dcl_client = Some(dcl);
        self
    }

    /// Override the [`BleCentral`] adapter.
    #[must_use]
    pub fn with_ble_central(mut self, central: Arc<dyn BleCentral>) -> Self {
        self.ble_central = Some(central);
        self
    }

    /// Override the [`BleProxyConfig`] parameters when `--ble-proxy` is enabled.
    #[must_use]
    pub fn with_ble_proxy_config(mut self, config: BleProxyConfig) -> Self {
        self.ble_proxy_config = Some(config);
        self
    }

    /// Override the filesystem directory for [`StaticFileHandler`] assets.
    #[must_use]
    pub fn with_dashboard_override_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.dashboard_override_dir = Some(dir.into());
        self
    }

    /// Override the debounce delay for [`LegacyDataWriter`] (defaults to `30s`).
    #[must_use]
    pub fn with_legacy_debounce_delay(mut self, delay: Duration) -> Self {
        self.legacy_debounce_delay = Some(delay);
        self
    }

    /// Override the commissionable discovery scan duration (defaults to `3s`, or `100ms` when a `VirtualFabricNetwork` is attached).
    #[must_use]
    pub fn with_discovery_scan_timeout(mut self, timeout: Duration) -> Self {
        self.discovery_scan_timeout = Some(timeout);
        self
    }

    /// Execute the deterministic 10-step startup sequence and return a running [`MatterServer`]:
    ///
    /// 1. CLI & logging initialization (`DynamicLogController` + optional `RotatingFileLogger`)
    /// 2. Legacy Data Store detection (`LegacyDataLoader` for `chip.json` + `<compressed_fabric_id>.json` / `.backup` or `<server_id>.json`)
    /// 3. `ConfigStorage` open & `fabric_label_locked` resolution
    /// 4. `BleProxyHandler` & `WebSocketBleProxy` creation (when `--ble-proxy`)
    /// 5. `MatterController` build & start (with optional `VirtualFabricNetwork` injection)
    /// 6. Awaited `--revocation-sets-dir` load (`load_revocation_sets_dir`) before HTTP listen
    /// 7. Background/async `--certificates-dir` import (`import_certificates_dir`)
    /// 8. OTA orphan cleanup (`OtaUploadRegistry::cleanup_orphan_uploads`) & `--ota-provider-dir` import (`import_ota_provider_dir`)
    /// 9. `LegacyDataWriter` attach (when legacy Python/matterjs files were migrated)
    /// 10. Multi-listener HTTP/WebSocket bind & start (`GET /health`, `GET /ws`, `POST /ota-upload/:ticket_id`, `GET /ble`, and `StaticFileHandler`)
    pub async fn start(mut self) -> Result<Arc<MatterServer>, ServerError> {
        // Step 1: Validate CLI options and initialize logging (`DynamicLogController` + optional `RotatingFileLogger`)
        self.options.validate()?;

        let mut background_tasks: Vec<JoinHandle<()>> = Vec::new();
        let file_logger = match self.options.log_file {
            Some(ref log_path) => {
                let logger = RotatingFileLogger::open(log_path)?;
                logger.write_line("matter-server starting")?;
                logger.flush()?;
                let rot_task = logger.spawn_rotation_task(LOG_ROTATION_INTERVAL);
                background_tasks.push(rot_task);
                Some(logger)
            }
            None => None,
        };

        let log_controller = init_dynamic_log_controller(
            self.options.log_level,
            file_logger.as_ref().map(|_| self.options.log_level),
            file_logger.clone(),
        );

        let mut cleanup_config_storage: Option<ConfigStorage> = None;
        let mut cleanup_ble_proxy: Option<BleProxyHandler> = None;
        let mut cleanup_controller: Option<MatterController> = None;
        let mut cleanup_cert_task: Option<JoinHandle<Option<CertificateImportReport>>> = None;
        let mut cleanup_legacy_writer: Option<LegacyDataWriter> = None;

        let startup_res: Result<Arc<MatterServer>, ServerError> = async {
            // Step 2: Legacy Data Store detection & `server_id` resolution
            fs::create_dir_all(&self.options.storage_path)
                .map_err(|e| ServerError::Io(e.to_string()))?;
            let server_id = ServerIdResolver::resolve(
                &self.options.storage_path,
                self.options.fabric_id,
                self.options.vendor_id,
                None,
            )?;
            let legacy_loader = LegacyDataLoader::new(
                &self.options.storage_path,
                self.options.vendor_id,
                self.options.fabric_id,
            );

            // Step 3: `ConfigStorage` open, first-start legacy migration, and `fabric_label_locked` resolution
            let seal: Arc<dyn SecretSeal> = match self.seal.take() {
                Some(custom_seal) => custom_seal,
                None => load_or_create_default_aead_seal(&self.options.storage_path)?,
            };

            let server_storage_dir = self.options.storage_path.join(&server_id);
            fs::create_dir_all(&server_storage_dir).map_err(|e| ServerError::Io(e.to_string()))?;

            let store: Arc<dyn ControllerStore> = match self.store.take() {
                Some(custom_store) => custom_store,
                None => {
                    let (opened_store, store_lease) =
                        controller_store_lock::open_controller_store(&server_storage_dir).await?;
                    // `stop()` and the startup failure cleanup abort `background_tasks`, which
                    // ends this server's lease on the store.
                    background_tasks.push(tokio::spawn(async move {
                        let _store_lease = store_lease;
                        std::future::pending::<()>().await;
                    }));
                    opened_store
                }
            };

            let config_storage = ConfigStorage::open_with_seal(
                &self.options.storage_path,
                &server_id,
                Arc::clone(&seal),
            )?;
            cleanup_config_storage = Some(config_storage.clone());

            let legacy_migration_report = legacy_loader
                .migrate_if_needed(&*store, &*seal, &config_storage, None)
                .await?;

            if let Some(ref cli_label) = self.options.default_fabric_label {
                config_storage.lock_fabric_label(cli_label)?;
            }

            if self.options.disable_auto_subscription {
                let _group_keys = ConfigStorage::load_cert_context_group_key_sets(
                    &self.options.storage_path,
                    true,
                )?;
            }

            // Step 4: `BleProxyHandler` & `WebSocketBleProxy` creation (when `--ble-proxy`)
            let ble_proxy_handler = if self.options.ble_proxy {
                let proxy_cfg = self.ble_proxy_config.unwrap_or_default();
                Some(BleProxyHandler::with_config(proxy_cfg))
            } else {
                None
            };
            cleanup_ble_proxy = ble_proxy_handler.clone();
            let ws_ble_proxy: Option<Arc<dyn BleCentral>> = ble_proxy_handler
                .as_ref()
                .map(|h| Arc::new(h.proxy()) as Arc<dyn BleCentral>);

            // Step 5: `MatterController` build & start
            let ota_blob_store: Arc<dyn OtaBlobStore> = match self.ota_blob_store.take() {
                Some(custom_blobs) => custom_blobs,
                None => Arc::new(FsOtaBlobStore::open(server_storage_dir.join("ota-blobs"))?),
            };

            let dcl_client: Arc<DclClient> = match self.dcl_client.take() {
                Some(custom_dcl) => custom_dcl,
                None => {
                    let dcl_cfg = build_dcl_source_config(&self.options, self.vnet.is_some())?;
                    Arc::new(DclClient::new(dcl_cfg))
                }
            };

            let auth_cfg = SelfManagedAuthorityConfig::try_new(
                self.options.fabric_id,
                DEFAULT_CONTROLLER_NODE_ID,
                1u8,
                self.options.vendor_id,
                Vec::new(),
                AuthorityTopology::DirectRoot,
                CertValidity::default(),
            )?;

            let mut controller_builder =
                MatterControllerBuilder::new(Arc::clone(&store), Arc::clone(&seal))
                    .with_self_managed_authority(auth_cfg)
                    .with_ota_blob_store(Arc::clone(&ota_blob_store))
                    .with_dcl_client(dcl_client);

            if let Some(ref vnet) = self.vnet {
                controller_builder = controller_builder.with_virtual_network(Arc::clone(vnet));
            }

            if let Some(ble_c) = self.ble_central.take().or(ws_ble_proxy) {
                controller_builder = controller_builder.with_ble_central(ble_c);
            }

            let controller = controller_builder.build().await?;
            cleanup_controller = Some(controller.clone());

            if legacy_migration_report.migrated {
                for &nid in &legacy_migration_report.imported_node_ids {
                    controller.attribute_cache().hydrate_node(nid).await.ok();
                }
            }

            let initial_controller_snapshot =
                controller_snapshot_tolerating_topology(&controller).await?;

            // Step 6: Awaited `--revocation-sets-dir` load (`load_revocation_sets_dir`) before HTTP listen
            let revocation_load_report = match self.options.revocation_sets_dir {
                Some(ref rev_dir) => {
                    let report = load_revocation_sets_dir(rev_dir, &**controller.store()).await?;
                    Some(report)
                }
                None => None,
            };

            // Step 7: Background/async `--certificates-dir` import (`import_certificates_dir`)
            let cert_import_slot: Arc<Mutex<Option<CertificateImportReport>>> =
                Arc::new(Mutex::new(None));
            cleanup_cert_task = match self.options.certificates_dir {
                Some(ref certs_dir) => {
                    let dir_clone = certs_dir.clone();
                    let store_clone = Arc::clone(controller.store());
                    let slot_clone = Arc::clone(&cert_import_slot);
                    Some(tokio::spawn(async move {
                        match import_certificates_dir(&dir_clone, &*store_clone).await {
                            Ok(report) => {
                                *slot_clone.lock().unwrap_or_else(|e| e.into_inner()) =
                                    Some(report.clone());
                                Some(report)
                            }
                            Err(err) => {
                                tracing::warn!(
                                    dir = %dir_clone.display(),
                                    error = %err,
                                    "background PAA certificate import failed"
                                );
                                None
                            }
                        }
                    }))
                }
                None => None,
            };

            // Step 8: OTA orphan cleanup & `--ota-provider-dir` import
            let ota_base_dir = self
                .options
                .ota_provider_dir
                .clone()
                .unwrap_or_else(|| self.options.storage_path.clone());
            let ota_upload_cfg = OtaUploadConfig::try_new(
                self.options.ota_upload_max_in_flight,
                self.options.ota_upload_max_size_mb,
                DEFAULT_OTA_UPLOAD_TTL_SECS,
            )?
            .with_ota_enabled(!self.options.disable_ota);
            let ota_uploads = OtaUploadRegistry::new(&ota_base_dir, ota_upload_cfg);

            let ota_import_report = if !self.options.disable_ota {
                ota_uploads.cleanup_orphan_uploads()?;
                match self.options.ota_provider_dir {
                    Some(ref provider_dir) => {
                        let report = import_ota_provider_dir(
                            provider_dir,
                            (Arc::clone(&ota_blob_store), Arc::clone(controller.store())),
                            self.options.enable_test_net_dcl,
                        )
                        .await?;
                        Some(report)
                    }
                    None => None,
                }
            } else {
                None
            };

            // Step 9: `LegacyDataWriter` attach (when legacy Python/matterjs files were migrated or exist and `--write-legacy-data` is enabled)
            let legacy_data_writer = if self.options.write_legacy_data
                && (legacy_migration_report.migrated || legacy_loader.has_legacy_files())
            {
                let compressed_fabric_id = legacy_migration_report
                    .compressed_fabric_id
                    .unwrap_or_else(|| controller.identity().compressed_fabric_id());
                let loaded_from_main_file = if legacy_migration_report.migrated {
                    legacy_migration_report.loaded_from_main_file
                } else {
                    matches!(
                        legacy_loader.load_server_file_by_compressed_fabric_id(compressed_fabric_id),
                        Ok(Some((_, true)))
                    )
                };
                let mut writer = LegacyDataWriter::new(
                    &self.options.storage_path,
                    compressed_fabric_id,
                    loaded_from_main_file,
                );
                if let Some(delay) = self.legacy_debounce_delay {
                    writer = writer.with_debounce_delay(delay);
                }
                let writer_for_events = writer.clone();
                let mut node_ev_rx = controller.subscribe_node_events();
                let writer_task = tokio::spawn(async move {
                    while let Ok(ev) = node_ev_rx.recv().await {
                        match ev {
                            NodeEvent::Commissioned { node_id } => {
                                let date_str = get_date_as_string(SystemTime::now());
                                writer_for_events.queue_addition(node_id, date_str);
                            }
                            NodeEvent::Decommissioned { node_id } => {
                                writer_for_events.queue_removal(node_id);
                            }
                            NodeEvent::IcdCheckedIn { .. } => {}
                        }
                    }
                });
                background_tasks.push(writer_task);
                Some(writer)
            } else {
                None
            };
            cleanup_legacy_writer = legacy_data_writer.clone();

            // Step 10: Build `WebSocketControllerHandler`, `StaticFileHandler`, and bind multi-listener HTTP/WebSocket server
            let default_scan_timeout = if self.vnet.is_some() {
                Duration::from_millis(120)
            } else {
                Duration::from_millis(DEFAULT_DISCOVERY_SCAN_TIMEOUT_MS)
            };
            let ver = env!("CARGO_PKG_VERSION");
            let ws_config = WebSocketControllerConfig {
                sdk_version: format!("matter-server/{ver} (rs-matter-controller/{ver})"),
                auto_subscription_enabled: !self.options.disable_auto_subscription,
                ota_enabled: !self.options.disable_ota,
                bluetooth_enabled: self.options.bluetooth_enabled(),
                ble_proxy_enabled: self.options.ble_proxy,
                fabric_label_cli_locked: self.options.default_fabric_label.is_some(),
                time_sync_enabled: self.options.enable_time_sync,
                thread_diagnostics_enabled: !self.options.disable_thread_diagnostics,
                thread_rest_probe_port: self.options.thread_rest_probe_port,
                custom_cluster_poll_interval: Duration::from_secs(
                    self.options.custom_cluster_poll_interval,
                ),
                discovery_scan_timeout: self.discovery_scan_timeout.unwrap_or(default_scan_timeout),
                case_connection_timeout: Duration::from_millis(DEFAULT_CASE_CONNECTION_TIMEOUT_MS),
            };

            let ws_controller = WebSocketControllerHandler::new(
                controller.clone(),
                config_storage.clone(),
                ota_uploads.clone(),
                ble_proxy_handler.clone(),
                ws_config,
            );
            if let Some(ref writer) = legacy_data_writer {
                ws_controller.set_legacy_data_writer(writer.clone());
            }

            if let Some(ref bph) = ble_proxy_handler {
                let mut ble_state_rx = bph.subscribe_connection_state();
                let ws_ctrl_clone = Arc::clone(&ws_controller);
                let ble_bridge_task = tokio::spawn(async move {
                    while ble_state_rx.recv().await.is_ok() {
                        ws_ctrl_clone.broadcast_server_info_updated();
                    }
                });
                background_tasks.push(ble_bridge_task);
            }

            let dashboard = StaticFileHandler::from_cli_options(
                &self.options,
                self.dashboard_override_dir.clone(),
            );
            let shutting_down = Arc::new(AtomicBool::new(false));
            let stopping = Arc::new(AtomicBool::new(false));
            let (stop_tx, stop_rx) = watch::channel(false);

            let health_handler = HealthHandler::new(ver, Arc::clone(&ws_controller));
            let ota_upload_handler = OtaUploadHandler::new(
                ota_uploads.clone(),
                Arc::clone(&ota_blob_store),
                controller.clone(),
                Arc::clone(&shutting_down),
            );

            let bound_listeners = bind_all_listeners(&self.options).await?;

            let bound_tcp_addrs = bound_listeners.bound_tcp_addrs.clone();
            let bound_unix_paths = bound_listeners.bound_unix_paths.clone();
            let listen_endpoints = bound_listeners.listen_endpoints.clone();

            let active_connection_tasks: Arc<Mutex<Vec<JoinHandle<()>>>> =
                Arc::new(Mutex::new(Vec::new()));
            let mut listener_tasks: Vec<JoinHandle<()>> = Vec::new();

            let shared_http_ctx = Arc::new(HttpConnectionContext {
                options: self.options.clone(),
                ws_controller: Arc::clone(&ws_controller),
                ble_proxy: ble_proxy_handler.clone(),
                health_handler: health_handler.clone(),
                ota_upload_handler: ota_upload_handler.clone(),
                dashboard: dashboard.clone(),
                log_controller: log_controller.clone(),
                file_logger: file_logger.clone(),
                shutting_down: Arc::clone(&shutting_down),
                stop_rx: stop_rx.clone(),
            });

            for tcp_listener in bound_listeners.tcp_listeners {
                let ctx = Arc::clone(&shared_http_ctx);
                let mut listener_stop_rx = stop_rx.clone();
                let conn_tasks_reg = Arc::clone(&active_connection_tasks);
                listener_tasks.push(tokio::spawn(async move {
                    loop {
                        tokio::select! {
                            _ = listener_stop_rx.changed() => {
                                if *listener_stop_rx.borrow() {
                                    break;
                                }
                            }
                            accept_res = tcp_listener.accept() => {
                                let Ok((stream, peer_sock)) = accept_res else {
                                    break;
                                };
                                stream.set_nodelay(true).ok();
                                let peer_str = peer_sock.ip().to_string();
                                let ctx_conn = Arc::clone(&ctx);
                                let h = tokio::spawn(async move {
                                    handle_incoming_stream(stream, peer_str, ctx_conn).await;
                                });
                                let mut guard = conn_tasks_reg.lock().unwrap_or_else(|e| e.into_inner());
                                guard.retain(|t| !t.is_finished());
                                guard.push(h);
                            }
                        }
                    }
                }));
            }

            #[cfg(unix)]
            for unix_listener in bound_listeners.unix_listeners {
                let ctx = Arc::clone(&shared_http_ctx);
                let mut listener_stop_rx = stop_rx.clone();
                let conn_tasks_reg = Arc::clone(&active_connection_tasks);
                listener_tasks.push(tokio::spawn(async move {
                    loop {
                        tokio::select! {
                            _ = listener_stop_rx.changed() => {
                                if *listener_stop_rx.borrow() {
                                    break;
                                }
                            }
                            accept_res = unix_listener.accept() => {
                                let Ok((stream, _peer_addr)) = accept_res else {
                                    break;
                                };
                                let ctx_conn = Arc::clone(&ctx);
                                let h = tokio::spawn(async move {
                                    handle_incoming_stream(stream, "unix".to_string(), ctx_conn).await;
                                });
                                let mut guard = conn_tasks_reg.lock().unwrap_or_else(|e| e.into_inner());
                                guard.retain(|t| !t.is_finished());
                                guard.push(h);
                            }
                        }
                    }
                }));
            }

            let cert_import_task = cleanup_cert_task.take();
            let remaining_bg_tasks = std::mem::take(&mut background_tasks);

            Ok(Arc::new(MatterServer {
                options: self.options,
                server_id,
                bound_tcp_addrs,
                bound_unix_paths: Mutex::new(bound_unix_paths),
                listen_endpoints,
                shutting_down,
                stopping,
                stop_tx,
                controller,
                last_controller_snapshot: Mutex::new(initial_controller_snapshot),
                ws_controller,
                config_storage,
                ota_uploads,
                ota_blob_store,
                ble_proxy: ble_proxy_handler,
                dashboard,
                health_handler,
                ota_upload_handler,
                log_controller: log_controller.clone(),
                file_logger: file_logger.clone(),
                legacy_migration_report,
                legacy_data_writer,
                revocation_load_report,
                ota_import_report,
                cert_import_slot,
                cert_import_task: AsyncMutex::new(cert_import_task),
                listener_tasks: AsyncMutex::new(listener_tasks),
                active_connection_tasks,
                background_tasks: Mutex::new(remaining_bg_tasks),
            }))
        }
        .await;

        match startup_res {
            Ok(server) => Ok(server),
            Err(err) => {
                cleanup_after_start_failure(
                    cleanup_controller.as_ref(),
                    cleanup_ble_proxy.as_ref(),
                    background_tasks,
                    cleanup_cert_task,
                    cleanup_legacy_writer.as_ref(),
                    cleanup_config_storage.as_ref(),
                    file_logger.as_ref(),
                )
                .await;
                Err(err)
            }
        }
    }
}

/// Running multi-listener HTTP and WebSocket **Matter Server** daemon (`GLOSSARY.md`, `ADR-0001`).
pub struct MatterServer {
    options: CliOptions,
    server_id: String,
    bound_tcp_addrs: Vec<SocketAddr>,
    bound_unix_paths: Mutex<Vec<PathBuf>>,
    listen_endpoints: Vec<String>,
    shutting_down: Arc<AtomicBool>,
    stopping: Arc<AtomicBool>,
    stop_tx: watch::Sender<bool>,
    controller: MatterController,
    last_controller_snapshot: Mutex<MatterControllerSnapshot>,
    ws_controller: Arc<WebSocketControllerHandler>,
    config_storage: ConfigStorage,
    ota_uploads: OtaUploadRegistry,
    ota_blob_store: Arc<dyn OtaBlobStore>,
    ble_proxy: Option<BleProxyHandler>,
    dashboard: StaticFileHandler,
    health_handler: HealthHandler,
    ota_upload_handler: OtaUploadHandler,
    log_controller: DynamicLogController,
    file_logger: Option<RotatingFileLogger>,
    legacy_migration_report: LegacyMigrationReport,
    legacy_data_writer: Option<LegacyDataWriter>,
    revocation_load_report: Option<RevocationLoadReport>,
    ota_import_report: Option<OtaImportReport>,
    cert_import_slot: Arc<Mutex<Option<CertificateImportReport>>>,
    cert_import_task: AsyncMutex<Option<JoinHandle<Option<CertificateImportReport>>>>,
    listener_tasks: AsyncMutex<Vec<JoinHandle<()>>>,
    active_connection_tasks: Arc<Mutex<Vec<JoinHandle<()>>>>,
    background_tasks: Mutex<Vec<JoinHandle<()>>>,
}

/// Canonical alias matching `GLOSSARY.md` (`MatterServer`, `WebServer`).
pub type WebServer = MatterServer;

impl fmt::Debug for MatterServer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MatterServer")
            .field("server_id", &self.server_id)
            .field("listen_endpoints", &self.listen_endpoints)
            .field("shutting_down", &self.is_shutting_down())
            .finish()
    }
}

impl MatterServer {
    /// Create a [`MatterServerBuilder`] from [`CliOptions`].
    #[must_use]
    pub fn builder(options: CliOptions) -> MatterServerBuilder {
        MatterServerBuilder::new(options)
    }

    /// Start a [`MatterServer`] with the given [`CliOptions`].
    pub async fn start(options: CliOptions) -> Result<Arc<Self>, ServerError> {
        MatterServerBuilder::new(options).start().await
    }

    /// Parse [`CliOptions::parse_env()`] and start a [`MatterServer`].
    pub async fn start_from_env() -> Result<Arc<Self>, ServerError> {
        MatterServerBuilder::from_env()?.start().await
    }

    /// Return the active [`CliOptions`].
    #[must_use]
    pub const fn options(&self) -> &CliOptions {
        &self.options
    }

    /// Return the resolved `server_id` (e.g. `"server-1-fff1"`).
    #[must_use]
    pub fn server_id(&self) -> &str {
        &self.server_id
    }

    /// Return all bound TCP `SocketAddr`s (including the OS-assigned port when `--port 0` was passed).
    #[must_use]
    pub fn bound_tcp_addrs(&self) -> Vec<SocketAddr> {
        self.bound_tcp_addrs.clone()
    }

    /// Return all currently bound Unix domain socket paths.
    #[must_use]
    pub fn bound_unix_paths(&self) -> Vec<PathBuf> {
        self.bound_unix_paths
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Return the formatted listener endpoints (`"http://<addr>:<port>"` and `"unix://<path>"`).
    #[must_use]
    pub fn listen_endpoints(&self) -> Vec<String> {
        self.listen_endpoints.clone()
    }

    /// Return a dialable `ws://` (or `unix://`) URL for the primary `/ws` endpoint.
    #[must_use]
    pub fn ws_url(&self) -> Option<String> {
        if let Some(addr) = self.bound_tcp_addrs.first() {
            let dial_addr = dialable_socket_addr(*addr);
            return Some(format!("ws://{dial_addr}/ws"));
        }
        let unix_paths = self
            .bound_unix_paths
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        unix_paths
            .first()
            .map(|p| format!("unix://{}", p.display()))
    }

    /// Return a dialable `ws://` URL for the `/ble` WebSocket BLE Proxy endpoint.
    #[must_use]
    pub fn ble_ws_url(&self) -> Option<String> {
        let addr = self.bound_tcp_addrs.first()?;
        let dial_addr = dialable_socket_addr(*addr);
        Some(format!("ws://{dial_addr}/ble"))
    }

    /// Return a dialable `http://` base URL for the primary TCP listener.
    #[must_use]
    pub fn http_base_url(&self) -> Option<String> {
        let addr = self.bound_tcp_addrs.first()?;
        let dial_addr = dialable_socket_addr(*addr);
        Some(format!("http://{dial_addr}"))
    }

    /// Return `true` if `initiate_shutdown` or `stop` has been called.
    #[must_use]
    pub fn is_shutting_down(&self) -> bool {
        self.shutting_down.load(Ordering::SeqCst)
    }

    /// Return a reference to the underlying [`MatterController`].
    #[must_use]
    pub const fn controller(&self) -> &MatterController {
        &self.controller
    }

    /// Return a reference to the [`WebSocketControllerHandler`].
    #[must_use]
    pub const fn ws_controller(&self) -> &Arc<WebSocketControllerHandler> {
        &self.ws_controller
    }

    /// Return a reference to [`ConfigStorage`].
    #[must_use]
    pub const fn config_storage(&self) -> &ConfigStorage {
        &self.config_storage
    }

    /// Return a reference to [`OtaUploadRegistry`].
    #[must_use]
    pub const fn ota_uploads(&self) -> &OtaUploadRegistry {
        &self.ota_uploads
    }

    /// Return a reference to the [`OtaBlobStore`].
    #[must_use]
    pub const fn ota_blob_store(&self) -> &Arc<dyn OtaBlobStore> {
        &self.ota_blob_store
    }

    /// Return a reference to [`BleProxyHandler`] when `--ble-proxy` is enabled.
    #[must_use]
    pub const fn ble_proxy(&self) -> Option<&BleProxyHandler> {
        self.ble_proxy.as_ref()
    }

    /// Return a reference to [`StaticFileHandler`].
    #[must_use]
    pub const fn dashboard(&self) -> &StaticFileHandler {
        &self.dashboard
    }

    /// Return a reference to [`HealthHandler`].
    #[must_use]
    pub const fn health_handler(&self) -> &HealthHandler {
        &self.health_handler
    }

    /// Return a reference to [`OtaUploadHandler`].
    #[must_use]
    pub const fn ota_upload_handler(&self) -> &OtaUploadHandler {
        &self.ota_upload_handler
    }

    /// Return a reference to [`DynamicLogController`].
    #[must_use]
    pub const fn log_controller(&self) -> &DynamicLogController {
        &self.log_controller
    }

    /// Return a reference to [`RotatingFileLogger`] when `--log-file` is configured.
    #[must_use]
    pub const fn file_logger(&self) -> Option<&RotatingFileLogger> {
        self.file_logger.as_ref()
    }

    /// Return the first-start [`LegacyMigrationReport`].
    #[must_use]
    pub const fn legacy_migration_report(&self) -> &LegacyMigrationReport {
        &self.legacy_migration_report
    }

    /// Return the attached [`LegacyDataWriter`] when legacy Python/matterjs files were migrated.
    #[must_use]
    pub const fn legacy_data_writer(&self) -> Option<&LegacyDataWriter> {
        self.legacy_data_writer.as_ref()
    }

    /// Return the startup [`RevocationLoadReport`] if `--revocation-sets-dir` was configured.
    #[must_use]
    pub const fn revocation_load_report(&self) -> Option<&RevocationLoadReport> {
        self.revocation_load_report.as_ref()
    }

    /// Return the startup [`OtaImportReport`] if `--ota-provider-dir` was configured.
    #[must_use]
    pub const fn ota_import_report(&self) -> Option<&OtaImportReport> {
        self.ota_import_report.as_ref()
    }

    /// Await completion of the background `--certificates-dir` PAA import task (if configured)
    /// and return its [`CertificateImportReport`].
    pub async fn wait_for_certificate_import(&self) -> Option<CertificateImportReport> {
        let maybe_task = self.cert_import_task.lock().await.take();
        if let Some(handle) = maybe_task
            && let Ok(Some(report)) = handle.await
        {
            *self
                .cert_import_slot
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = Some(report.clone());
            return Some(report);
        }
        self.cert_import_slot
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Synchronously mark the server as shutting down before any `.await` so new `/ws` upgrades
    /// immediately close with `1001` and `/ota-upload` immediately returns `503 Service Unavailable`.
    pub fn initiate_shutdown(&self) {
        self.shutting_down.store(true, Ordering::SeqCst);
    }

    /// Execute the deterministic graceful shutdown sequence (`SIGINT` / `SIGTERM`):
    ///
    /// 1. Synchronously set `shutting_down = true` (`initiate_shutdown()`).
    /// 2. Broadcast `EventMessage { event: "server_shutdown", data: {} }` to all active `/ws` sessions
    ///    and close all `/ws` and `/ble` WebSockets with code `1001`.
    /// 3. Stop all TCP and Unix accept loops and unlink bound Unix domain socket files.
    /// 4. Await active connection tasks so `server_shutdown` and `1001` Close frames flush to clients.
    /// 5. Await any in-flight background certificate import and abort periodic background tasks.
    /// 6. Capture a final `MatterControllerSnapshot` and shut down `MatterController`.
    /// 7. Flush `LegacyDataWriter`, `ConfigStorage`, `ControllerStore`, and `RotatingFileLogger`.
    pub async fn stop(&self) -> Result<(), ServerError> {
        self.initiate_shutdown();
        if self.stopping.swap(true, Ordering::SeqCst) {
            return Ok(());
        }

        // Capture the final controller snapshot while the Exchange Actor is still running
        match controller_snapshot_tolerating_topology(&self.controller).await {
            Ok(snap) => {
                *self
                    .last_controller_snapshot
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = snap;
            }
            Err(err) => {
                tracing::warn!(
                    error = %err,
                    "final controller snapshot unavailable; keeping the last one captured"
                );
            }
        }

        // Broadcast `server_shutdown` and close all active `/ws` sessions
        self.ws_controller.shutdown_all_sessions();

        // Close all active `/ble` proxy connections
        if let Some(ref bph) = self.ble_proxy {
            bph.close_all().await;
        }

        // Stop all TCP and Unix accept loops
        self.stop_tx.send(true).ok();
        let listener_handles = {
            let mut guard = self.listener_tasks.lock().await;
            std::mem::take(&mut *guard)
        };
        for handle in listener_handles {
            tokio::time::timeout(Duration::from_secs(2), handle)
                .await
                .ok();
        }

        // Unlink bound Unix socket files
        let unix_paths = {
            let mut guard = self
                .bound_unix_paths
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            std::mem::take(&mut *guard)
        };
        for sock_path in unix_paths {
            if sock_path.exists() {
                fs::remove_file(&sock_path).ok();
            }
        }

        // Give active `/ws` and `/ble` connection tasks time to flush `server_shutdown` and `1001` Close
        let conn_handles = {
            let mut guard = self
                .active_connection_tasks
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            std::mem::take(&mut *guard)
        };
        for handle in conn_handles {
            tokio::time::timeout(Duration::from_secs(2), handle)
                .await
                .ok();
        }

        // Wait for background certificate import if still running
        let _cert_rep = self.wait_for_certificate_import().await;

        // Stop background tasks
        let bg_handles = {
            let mut guard = self
                .background_tasks
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            std::mem::take(&mut *guard)
        };
        for handle in bg_handles {
            handle.abort();
        }

        // Shut down MatterController
        self.controller.shutdown();

        // Flush LegacyDataWriter, ConfigStorage, ControllerStore, and RotatingFileLogger
        if let Some(ref writer) = self.legacy_data_writer
            && let Err(err) = writer.flush().await
        {
            tracing::warn!(error = %err, "LegacyDataWriter flush failed during shutdown");
        }
        if let Err(err) = self.config_storage.flush() {
            tracing::warn!(error = %err, "ConfigStorage flush failed during shutdown");
        }
        if let Err(err) = self.controller.store().flush().await {
            tracing::warn!(error = %err, "ControllerStore flush failed during shutdown");
        }
        if let Some(ref fl) = self.file_logger {
            fl.write_line("matter-server stopped").ok();
            if let Err(err) = fl.shutdown() {
                tracing::warn!(error = %err, "RotatingFileLogger shutdown failed");
            }
        }

        Ok(())
    }

    /// Capture a deterministic point-in-time [`MatterServerSnapshot`] (`CODING_STANDARDS.md` Section 4).
    ///
    /// The `controller` part tolerates a Fabric Topology that fails to load (it is then empty, see
    /// `controller_snapshot_tolerating_topology`). When the controller snapshot fails for any other
    /// reason, for example once `stop()` has shut the Exchange Actor down, the `controller` part is
    /// the last one captured.
    pub async fn diagnostic_snapshot(&self) -> MatterServerSnapshot {
        let refreshed = controller_snapshot_tolerating_topology(&self.controller).await;
        let controller_snap = match refreshed {
            Ok(fresh) => {
                *self
                    .last_controller_snapshot
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = fresh.clone();
                fresh
            }
            Err(err) => {
                tracing::debug!(
                    error = %err,
                    "controller snapshot unavailable; serving the last one captured"
                );
                self.last_controller_snapshot
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .clone()
            }
        };

        let ws_controller_snap = self.ws_controller.diagnostic_snapshot();
        let ble_proxy_snap = self
            .ble_proxy
            .as_ref()
            .map(BleProxyHandler::diagnostic_snapshot);
        let ota_uploads_snap =
            (!self.options.disable_ota).then(|| self.ota_uploads.diagnostic_snapshot());

        MatterServerSnapshot {
            server_id: self.server_id.clone(),
            listen_endpoints: self.listen_endpoints.clone(),
            bound_tcp_addrs: self.bound_tcp_addrs(),
            bound_unix_paths: self.bound_unix_paths(),
            shutting_down: self.is_shutting_down(),
            controller: controller_snap,
            ws_controller: ws_controller_snap,
            ble_proxy: ble_proxy_snap,
            ota_uploads: ota_uploads_snap,
        }
    }

    /// Capture a [`MatterServerSnapshot`] and write a formatted diagnostic dump to the logger
    /// (and `RotatingFileLogger` if active) for `SIGUSR2` inspection without stopping the server.
    pub async fn log_diagnostic_dump(&self) -> MatterServerSnapshot {
        let snapshot = self.diagnostic_snapshot().await;
        let serialized =
            serde_json::to_string(&snapshot).unwrap_or_else(|_| format!("{snapshot:?}"));
        let already_logged_to_file = self.log_controller.should_log_file(LogLevelValue::Info)
            && self
                .log_controller
                .file_logger()
                .as_ref()
                .zip(self.file_logger.as_ref())
                .is_some_and(|(a, b)| a.path() == b.path() && !a.is_closed());
        tracing::info!(
            server_id = %snapshot.server_id,
            active_sessions = snapshot.ws_controller.active_session_count,
            shutting_down = snapshot.shutting_down,
            snapshot_json = %serialized,
            "SIGUSR2 MatterServer diagnostic snapshot"
        );
        if let Some(ref fl) = self.file_logger {
            if !already_logged_to_file {
                fl.write_line(&format!(
                    "SIGUSR2 MatterServer diagnostic snapshot: {serialized}"
                ))
                .ok();
            }
            fl.flush().ok();
        }
        snapshot
    }

    /// Spawn a Unix `SIGUSR2` signal listener that logs a [`MatterServerSnapshot`] whenever
    /// `SIGUSR2` is received without stopping the server.
    #[cfg(unix)]
    pub fn spawn_sigusr2_handler(self: &Arc<Self>) -> Result<JoinHandle<()>, ServerError> {
        use tokio::signal::unix::{SignalKind, signal};
        let mut sigusr2 =
            signal(SignalKind::user_defined2()).map_err(|e| ServerError::Io(e.to_string()))?;
        let mut stop_rx = self.stop_tx.subscribe();
        let weak_server = Arc::downgrade(self);

        let handle = tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = stop_rx.changed() => {
                        if *stop_rx.borrow() {
                            break;
                        }
                    }
                    maybe_sig = sigusr2.recv() => {
                        if maybe_sig.is_none() {
                            break;
                        }
                        let Some(server) = weak_server.upgrade() else {
                            break;
                        };
                        let _dump = server.log_diagnostic_dump().await;
                    }
                }
            }
        });
        Ok(handle)
    }
}

// ============================================================================
// Internal Helpers: Controller Store Lock (`controller.redb.lock`)
// ============================================================================

/// Startup step 3 opens `<storage_path>/<server_id>/controller.redb` through
/// `controller_store_lock::open_controller_store` and never falls back to an empty store.
///
/// The lock file `controller.redb.lock` next to the store, locked with [`fs::File::try_lock`] and
/// holding the PID of the process that locked it, tells Matter Servers in other processes that
/// the store is open. A per-process registry tells this process. Upstream `rs-matter-controller`
/// keeps a reference to the store in a process-wide subscription registry after its
/// `MatterController` is dropped, so a store can outlive the Matter Server that opened it: the
/// registry keeps the lock file locked while the store stays open, and a later start in this
/// process reuses that store unless a running Matter Server still holds its lease. Dropping a
/// lease, or the next start, unlocks the lock files of stores that have closed.
mod controller_store_lock {
    use std::collections::BTreeMap;
    use std::fs;
    use std::io::{self, Seek as _, SeekFrom, Write as _};
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex, Weak};
    use std::time::Duration;

    use rs_matter_controller::store::{ControllerStore, RedbControllerStore};

    use super::{ControllerStoreUnavailableReason, ServerError};

    const CONTROLLER_STORE_FILE: &str = "controller.redb";
    const CONTROLLER_STORE_LOCK_FILE: &str = "controller.redb.lock";

    /// How long startup waits for another Matter Server to release the store before it fails.
    const RELEASE_WAIT: Duration = Duration::from_secs(2);
    const RELEASE_POLL_INTERVAL: Duration = Duration::from_millis(25);

    /// Marks an opened store as used by a running Matter Server until it is dropped.
    #[derive(Debug)]
    pub(super) struct ControllerStoreLease;

    impl Drop for ControllerStoreLease {
        fn drop(&mut self) {
            // A start that failed before it built its `MatterController` has closed its store:
            // unlock the lock file now instead of at the next start in this process.
            OPEN_STORES
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .retain(|_, open| open.store.strong_count() > 0);
        }
    }

    /// A store this process opened, keyed in [`OPEN_STORES`] by its canonical path.
    struct OpenStore {
        store: Weak<dyn ControllerStore>,
        lease: Weak<ControllerStoreLease>,
        /// Stays locked while the store may be open in this process.
        _lock_file: fs::File,
    }

    static OPEN_STORES: Mutex<BTreeMap<PathBuf, OpenStore>> = Mutex::new(BTreeMap::new());

    enum OpenAttempt {
        Opened(Arc<dyn ControllerStore>, Arc<ControllerStoreLease>),
        Held { holder_pid: Option<u32> },
    }

    /// Open `<server_storage_dir>/controller.redb`, waiting up to [`RELEASE_WAIT`] for another
    /// Matter Server to release it, or fail with [`ServerError::ControllerStoreUnavailable`]
    /// without changing anything on disk.
    pub(super) async fn open_controller_store(
        server_storage_dir: &Path,
    ) -> Result<(Arc<dyn ControllerStore>, Arc<ControllerStoreLease>), ServerError> {
        let store_path = server_storage_dir.join(CONTROLLER_STORE_FILE);
        let deadline = tokio::time::Instant::now() + RELEASE_WAIT;
        loop {
            let holder_pid = match try_open(server_storage_dir, &store_path)? {
                OpenAttempt::Opened(store, lease) => return Ok((store, lease)),
                OpenAttempt::Held { holder_pid } => holder_pid,
            };
            if tokio::time::Instant::now() >= deadline {
                return Err(unavailable(
                    &store_path,
                    ControllerStoreUnavailableReason::HeldByAnotherMatterServer { holder_pid },
                ));
            }
            tokio::time::sleep(RELEASE_POLL_INTERVAL).await;
        }
    }

    fn try_open(server_storage_dir: &Path, store_path: &Path) -> Result<OpenAttempt, ServerError> {
        let key = fs::canonicalize(server_storage_dir)
            .unwrap_or_else(|_| server_storage_dir.to_path_buf())
            .join(CONTROLLER_STORE_FILE);
        let mut open_stores = OPEN_STORES.lock().unwrap_or_else(|e| e.into_inner());
        // Dropping the entry of a closed store unlocks its lock file.
        open_stores.retain(|_, open| open.store.strong_count() > 0);
        if let Some(open) = open_stores.get_mut(&key)
            && let Some(store) = open.store.upgrade()
        {
            if open.lease.strong_count() > 0 {
                return Ok(OpenAttempt::Held {
                    holder_pid: Some(std::process::id()),
                });
            }
            let lease = Arc::new(ControllerStoreLease);
            open.lease = Arc::downgrade(&lease);
            tracing::info!(
                path = %store_path.display(),
                "reusing the Controller store that an earlier Matter Server in this process left open"
            );
            return Ok(OpenAttempt::Opened(store, lease));
        }
        // Not open in this process, or closed since `retain`: unlock its lock file first.
        open_stores.remove(&key);

        let lock_path = store_path.with_file_name(CONTROLLER_STORE_LOCK_FILE);
        let (lock_file, created) = match open_lock_file(&lock_path) {
            Ok(opened) => opened,
            Err(err) => return Err(lock_file_unusable(store_path, &lock_path, &err)),
        };
        match lock_file.try_lock() {
            Ok(()) => {}
            Err(fs::TryLockError::WouldBlock) => {
                return Ok(OpenAttempt::Held {
                    holder_pid: read_holder_pid(&lock_path),
                });
            }
            Err(fs::TryLockError::Error(err)) => {
                discard_lock_file(lock_file, created, &lock_path);
                return Err(lock_file_unusable(store_path, &lock_path, &err));
            }
        }
        if store_file_locked(store_path) {
            discard_lock_file(lock_file, created, &lock_path);
            return Ok(OpenAttempt::Held { holder_pid: None });
        }
        let store: Arc<dyn ControllerStore> = match RedbControllerStore::open(store_path) {
            Ok(store) => Arc::new(store),
            Err(err) => {
                discard_lock_file(lock_file, created, &lock_path);
                return Err(unavailable(
                    store_path,
                    ControllerStoreUnavailableReason::Unreadable {
                        detail: err.to_string(),
                    },
                ));
            }
        };
        if let Err(err) = record_holder_pid(&lock_file) {
            tracing::warn!(
                path = %lock_path.display(),
                error = %err,
                "cannot record this process in the Controller store lock file"
            );
        }
        let lease = Arc::new(ControllerStoreLease);
        open_stores.insert(
            key,
            OpenStore {
                store: Arc::downgrade(&store),
                lease: Arc::downgrade(&lease),
                _lock_file: lock_file,
            },
        );
        Ok(OpenAttempt::Opened(store, lease))
    }

    /// Open the lock file, creating it when missing; `true` when this call created it.
    fn open_lock_file(lock_path: &Path) -> io::Result<(fs::File, bool)> {
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(lock_path)
        {
            Ok(file) => Ok((file, true)),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
                let file = fs::OpenOptions::new().write(true).open(lock_path)?;
                Ok((file, false))
            }
            Err(err) => Err(err),
        }
    }

    /// Close a lock file this start cannot use, removing it when this start created it, so a
    /// failed start leaves the storage directory as it found it.
    fn discard_lock_file(lock_file: fs::File, created: bool, lock_path: &Path) {
        if created && let Err(err) = fs::remove_file(lock_path) {
            tracing::warn!(
                path = %lock_path.display(),
                error = %err,
                "cannot remove the Controller store lock file of a failed start"
            );
        }
        drop(lock_file);
    }

    /// Whether an open `redb` database still locks `controller.redb`: a store of this process
    /// that another thread is still closing (dropping it commits and syncs the file after its
    /// last reference is gone), or a store opened by a process that does not use the lock file.
    /// `redb` locks the file as [`fs::File::try_lock`] does (`flock` on Unix, `LockFile` on
    /// Windows), so the two locks exclude each other.
    fn store_file_locked(store_path: &Path) -> bool {
        fs::File::open(store_path)
            .is_ok_and(|file| matches!(file.try_lock(), Err(fs::TryLockError::WouldBlock)))
    }

    fn read_holder_pid(lock_path: &Path) -> Option<u32> {
        fs::read_to_string(lock_path).ok()?.trim().parse().ok()
    }

    fn record_holder_pid(mut lock_file: &fs::File) -> io::Result<()> {
        lock_file.set_len(0)?;
        lock_file.seek(SeekFrom::Start(0))?;
        writeln!(lock_file, "{}", std::process::id())
    }

    fn unavailable(store_path: &Path, reason: ControllerStoreUnavailableReason) -> ServerError {
        ServerError::ControllerStoreUnavailable {
            path: store_path.to_path_buf(),
            reason,
        }
    }

    fn lock_file_unusable(store_path: &Path, lock_path: &Path, err: &io::Error) -> ServerError {
        unavailable(
            store_path,
            ControllerStoreUnavailableReason::LockFileUnusable {
                lock_path: lock_path.to_path_buf(),
                detail: err.to_string(),
            },
        )
    }
}

// ============================================================================
// Internal Helpers: Logging, DCL Config, Multi-Listener Bind & HTTP/WS Engine
// ============================================================================

fn init_dynamic_log_controller(
    console_level: LogLevelValue,
    file_level: Option<LogLevelValue>,
    file_logger: Option<RotatingFileLogger>,
) -> DynamicLogController {
    let controller = DynamicLogController::new(console_level, file_level);
    controller.set_file_logger(file_logger);
    controller
}

async fn cleanup_after_start_failure(
    controller: Option<&MatterController>,
    ble_proxy_handler: Option<&BleProxyHandler>,
    mut background_tasks: Vec<JoinHandle<()>>,
    cert_import_task: Option<JoinHandle<Option<CertificateImportReport>>>,
    legacy_data_writer: Option<&LegacyDataWriter>,
    config_storage: Option<&ConfigStorage>,
    file_logger: Option<&RotatingFileLogger>,
) {
    let cleanup_fut = async {
        for handle in background_tasks.drain(..) {
            handle.abort();
        }
        if let Some(cert_handle) = cert_import_task {
            cert_handle.abort();
        }
        if let Some(bph) = ble_proxy_handler {
            bph.close_all().await;
        }
        if let Some(ctrl) = controller {
            ctrl.shutdown();
        }
        if let Some(writer) = legacy_data_writer
            && let Err(err) = writer.flush().await
        {
            tracing::warn!(
                error = %err,
                "LegacyDataWriter flush failed during startup error cleanup"
            );
        }
        if let Some(cfg) = config_storage
            && let Err(err) = cfg.flush()
        {
            tracing::warn!(
                error = %err,
                "ConfigStorage flush failed during startup error cleanup"
            );
        }
        if let Some(ctrl) = controller
            && let Err(err) = ctrl.store().flush().await
        {
            tracing::warn!(
                error = %err,
                "ControllerStore flush failed during startup error cleanup"
            );
        }
        if let Some(fl) = file_logger
            && let Err(err) = fl.shutdown()
        {
            tracing::warn!(
                error = %err,
                "RotatingFileLogger shutdown failed during startup error cleanup"
            );
        }
    };

    if tokio::time::timeout(SHUTDOWN_AFTER_START_FAILURE_TIMEOUT, cleanup_fut)
        .await
        .is_err()
    {
        tracing::error!(
            timeout_secs = SHUTDOWN_AFTER_START_FAILURE_TIMEOUT.as_secs(),
            "startup failure cleanup timed out"
        );
    }
}

/// Capture a [`MatterControllerSnapshot`], tolerating only a Fabric Topology that fails to load.
///
/// Startup step 5, `MatterServer::diagnostic_snapshot()` (and so the `SIGUSR2` dump), and the
/// final snapshot of `MatterServer::stop()` all capture the controller snapshot here.
/// `rs-matter-controller` reads the cached General Diagnostics `NetworkInterfaces` attribute
/// (`0/51/0`) back as its own JSON when it loads node diagnostics for the Fabric Topology, so the
/// TLV value that a Legacy Data Store migration or a live report caches there fails every
/// `MatterController::diagnostic_snapshot()` call. When the Fabric Topology alone fails, every
/// other part is taken from its public source as `diagnostic_snapshot()` takes it, with an empty
/// `FabricTopologySnapshot`. The first such snapshot in a process logs a warning and later ones log
/// at debug level, so a caller that polls `MatterServer::diagnostic_snapshot()` does not flood the
/// log. Any other failure is returned: it fails startup, and the runtime callers keep the last
/// snapshot they captured (for example once `stop()` has shut the Exchange Actor down). Drop this
/// fallback once `rs-matter-controller` keeps that JSON under a private attribute ID or decodes the
/// TLV.
async fn controller_snapshot_tolerating_topology(
    controller: &MatterController,
) -> Result<MatterControllerSnapshot, ControllerError> {
    static EMPTY_TOPOLOGY_WARNED: AtomicBool = AtomicBool::new(false);

    let snapshot_err = match controller.diagnostic_snapshot().await {
        Ok(snapshot) => return Ok(snapshot),
        Err(err) => err,
    };
    let Err(topology_err) = controller.topology_snapshot().await else {
        return Err(snapshot_err);
    };

    let actor = controller.actor_snapshot().await?;
    let store = controller.store().diagnostic_snapshot().await?;
    let attribute_cache = controller.attribute_cache().snapshot();
    let ota_manager = controller.ota_manager();
    let ota = ota_manager.snapshot();
    let ota_blob_store = ota_manager.blob_store_snapshot().await?;
    let dcl_client = controller.dcl().snapshot();
    let fabric_authority = controller.authority_snapshot()?;
    let mut commissioned_nodes = controller.nodes().await?;
    commissioned_nodes.sort_by_key(|node| node.id());
    let nodes = commissioned_nodes
        .iter()
        .map(|node| node.diagnostic_snapshot())
        .collect::<Result<Vec<_>, _>>()?;
    if EMPTY_TOPOLOGY_WARNED.swap(true, Ordering::Relaxed) {
        tracing::debug!(
            error = %topology_err,
            "Fabric Topology unavailable; using an empty Fabric Topology snapshot"
        );
    } else {
        tracing::warn!(
            error = %topology_err,
            "Fabric Topology unavailable; using an empty Fabric Topology snapshot"
        );
    }
    Ok(MatterControllerSnapshot {
        fabric_identity: controller.identity().clone(),
        actor,
        store,
        attribute_cache,
        ota,
        ota_blob_store,
        dcl_client,
        fabric_authority,
        topology: rs_matter_controller::topology::FabricTopologySnapshot::default(),
        nodes,
    })
}

fn build_dcl_source_config(
    options: &CliOptions,
    has_virtual_network: bool,
) -> Result<DclSourceConfig, ServerError> {
    if options.dcl_offline
        || (has_virtual_network && options.dcl_url.is_none() && options.dcl_test_url.is_none())
    {
        return Ok(DclSourceConfig::OfflineOnly);
    }
    let mut custom_urls = Vec::new();
    if let Some(ref main_url) = options.dcl_url {
        let trimmed = main_url.trim();
        if !trimmed.is_empty() {
            custom_urls.push(trimmed.to_string());
        }
    }
    if options.enable_test_net_dcl
        && let Some(ref test_url) = options.dcl_test_url
    {
        let trimmed = test_url.trim();
        if !trimmed.is_empty() {
            custom_urls.push(trimmed.to_string());
        }
    }
    if !custom_urls.is_empty() {
        return Ok(DclSourceConfig::try_custom_urls(custom_urls)?);
    }
    if options.enable_test_net_dcl {
        Ok(DclSourceConfig::MainNetAndTestNet)
    } else {
        Ok(DclSourceConfig::MainNetOnly)
    }
}

fn dialable_socket_addr(addr: SocketAddr) -> SocketAddr {
    match addr {
        SocketAddr::V4(v4) if v4.ip().is_unspecified() => {
            SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::LOCALHOST, v4.port()))
        }
        SocketAddr::V6(v6) if v6.ip().is_unspecified() => {
            SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::LOCALHOST, v6.port()))
        }
        other => other,
    }
}

struct BoundListeners {
    tcp_listeners: Vec<TcpListener>,
    #[cfg(unix)]
    unix_listeners: Vec<UnixListener>,
    bound_tcp_addrs: Vec<SocketAddr>,
    bound_unix_paths: Vec<PathBuf>,
    listen_endpoints: Vec<String>,
}

async fn bind_all_listeners(options: &CliOptions) -> Result<BoundListeners, ServerError> {
    let mut tcp_listeners = Vec::new();
    #[cfg(unix)]
    let mut unix_listeners = Vec::new();
    let mut bound_tcp_addrs = Vec::new();
    let mut bound_unix_paths: Vec<PathBuf> = Vec::new();
    let mut listen_endpoints = Vec::new();

    if options.listen_address.is_empty() {
        let v6_addr = SocketAddr::V6(SocketAddrV6::new(Ipv6Addr::UNSPECIFIED, options.port, 0, 0));
        let v4_addr = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, options.port));
        let listener = match TcpListener::bind(v6_addr).await {
            Ok(l) => l,
            Err(_) => TcpListener::bind(v4_addr)
                .await
                .map_err(|e| ServerError::Io(e.to_string()))?,
        };
        let local_addr = listener
            .local_addr()
            .map_err(|e| ServerError::Io(e.to_string()))?;
        tracing::warn!("{ALL_INTERFACES_SECURITY_WARNING}");
        tracing::info!("Webserver listening on http://{local_addr}");
        bound_tcp_addrs.push(local_addr);
        listen_endpoints.push(format!("http://{local_addr}"));
        tcp_listeners.push(listener);

        return Ok(BoundListeners {
            tcp_listeners,
            #[cfg(unix)]
            unix_listeners,
            bound_tcp_addrs,
            bound_unix_paths,
            listen_endpoints,
        });
    }

    let targets = options.resolve_bind_targets()?;
    let mut effective_port = options.port;

    for target in targets {
        match target {
            ResolvedBindTarget::Tcp(mut sock_addr) => {
                if sock_addr.port() == 0 && effective_port != 0 {
                    sock_addr.set_port(effective_port);
                }
                match TcpListener::bind(sock_addr).await {
                    Ok(listener) => {
                        let local_addr = match listener.local_addr() {
                            Ok(a) => a,
                            Err(e) => {
                                cleanup_bound_unix_files(&bound_unix_paths);
                                return Err(ServerError::Io(e.to_string()));
                            }
                        };
                        if effective_port == 0 {
                            effective_port = local_addr.port();
                        }
                        tracing::info!("Webserver listening on http://{local_addr}");
                        bound_tcp_addrs.push(local_addr);
                        listen_endpoints.push(format!("http://{local_addr}"));
                        tcp_listeners.push(listener);
                    }
                    Err(err) => {
                        cleanup_bound_unix_files(&bound_unix_paths);
                        return Err(ServerError::Io(format!(
                            "failed to bind TCP address `{sock_addr}`: {err}"
                        )));
                    }
                }
            }
            ResolvedBindTarget::Unix(path) => {
                if let Err(err) = prepare_unix_socket_path(&path) {
                    cleanup_bound_unix_files(&bound_unix_paths);
                    return Err(ServerError::Cli(err));
                }
                if let Some(parent) = path.parent()
                    && !parent.as_os_str().is_empty()
                    && !parent.exists()
                    && let Err(err) = fs::create_dir_all(parent)
                {
                    cleanup_bound_unix_files(&bound_unix_paths);
                    return Err(ServerError::Io(err.to_string()));
                }
                #[cfg(unix)]
                {
                    match UnixListener::bind(&path) {
                        Ok(listener) => {
                            tracing::info!("Webserver listening on unix socket {}", path.display());
                            listen_endpoints.push(format!("unix://{}", path.display()));
                            bound_unix_paths.push(path);
                            unix_listeners.push(listener);
                        }
                        Err(err) => {
                            cleanup_bound_unix_files(&bound_unix_paths);
                            return Err(ServerError::Io(format!(
                                "failed to bind Unix socket `{}`: {err}",
                                path.display()
                            )));
                        }
                    }
                }
                #[cfg(not(unix))]
                {
                    cleanup_bound_unix_files(&bound_unix_paths);
                    return Err(ServerError::Io(
                        "Unix domain sockets are not supported on this platform".to_string(),
                    ));
                }
            }
        }
    }

    Ok(BoundListeners {
        tcp_listeners,
        #[cfg(unix)]
        unix_listeners,
        bound_tcp_addrs,
        bound_unix_paths,
        listen_endpoints,
    })
}

fn cleanup_bound_unix_files(paths: &[PathBuf]) {
    for p in paths {
        if p.exists() {
            fs::remove_file(p).ok();
        }
    }
}

struct HttpConnectionContext {
    options: CliOptions,
    ws_controller: Arc<WebSocketControllerHandler>,
    ble_proxy: Option<BleProxyHandler>,
    health_handler: HealthHandler,
    ota_upload_handler: OtaUploadHandler,
    dashboard: StaticFileHandler,
    log_controller: DynamicLogController,
    file_logger: Option<RotatingFileLogger>,
    shutting_down: Arc<AtomicBool>,
    stop_rx: watch::Receiver<bool>,
}

struct ParsedHttpRequest {
    method: String,
    raw_path: String,
    clean_path: String,
    headers: Vec<(String, String)>,
}

impl ParsedHttpRequest {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    fn has_websocket_upgrade(&self) -> bool {
        self.headers.iter().any(|(k, v)| {
            k.eq_ignore_ascii_case("upgrade") && v.trim().eq_ignore_ascii_case("websocket")
        })
    }

    fn content_length(&self) -> Option<u64> {
        self.header("content-length")
            .and_then(|v| v.trim().parse::<u64>().ok())
    }

    fn is_chunked(&self) -> bool {
        self.header("transfer-encoding")
            .is_some_and(|v| v.to_ascii_lowercase().contains("chunked"))
    }
}

fn strip_query_and_fragment(raw_path: &str) -> &str {
    let without_query = raw_path.split('?').next().unwrap_or(raw_path);
    without_query.split('#').next().unwrap_or(without_query)
}

async fn read_http_request_head<R>(reader: &mut BufReader<R>) -> Option<ParsedHttpRequest>
where
    R: AsyncRead + Unpin,
{
    let mut total_bytes = 0usize;
    let mut request_line = String::new();
    let n = reader.read_line(&mut request_line).await.ok()?;
    if n == 0 {
        return None;
    }
    total_bytes = total_bytes.saturating_add(n);
    if total_bytes > MAX_HTTP_HEADER_BYTES {
        return None;
    }

    let trimmed_req = request_line.trim();
    let mut parts = trimmed_req.split_whitespace();
    let method = parts.next()?.to_string();
    let raw_path = parts.next()?.to_string();
    let clean_path = strip_query_and_fragment(&raw_path).to_string();

    let mut headers = Vec::new();
    loop {
        let mut line = String::new();
        let line_len = reader.read_line(&mut line).await.ok()?;
        if line_len == 0 {
            break;
        }
        total_bytes = total_bytes.saturating_add(line_len);
        if total_bytes > MAX_HTTP_HEADER_BYTES {
            return None;
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            headers.push((k.trim().to_string(), v.trim().to_string()));
        }
    }

    Some(ParsedHttpRequest {
        method,
        raw_path,
        clean_path,
        headers,
    })
}

async fn handle_incoming_stream<S>(stream: S, peer_ip: String, ctx: Arc<HttpConnectionContext>)
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (read_half, mut write_half) = tokio::io::split(stream);
    let mut reader = BufReader::new(read_half);

    let Some(req) = read_http_request_head(&mut reader).await else {
        return;
    };

    // 1. Check WebSocket `Upgrade: websocket` requests first
    if req.has_websocket_upgrade() {
        if !ctx.dashboard.is_claimed_websocket_upgrade(&req.raw_path) {
            write_half
                .write_all(UNCLAIMED_WEBSOCKET_UPGRADE_HTTP_RESPONSE)
                .await
                .ok();
            write_half.flush().await.ok();
            return;
        }

        if !req.method.eq_ignore_ascii_case("GET") {
            let resp = format_http_response(
                405,
                "Method Not Allowed",
                &[("Allow", "GET".to_string())],
                b"",
            );
            write_half.write_all(&resp).await.ok();
            write_half.flush().await.ok();
            return;
        }

        let Some(sec_key) = req.header("sec-websocket-key").map(str::to_string) else {
            let resp = format_http_response(400, "Bad Request", &[], b"Missing Sec-WebSocket-Key");
            write_half.write_all(&resp).await.ok();
            write_half.flush().await.ok();
            return;
        };

        let accept_val = rfc6455_sec_websocket_accept(&sec_key);
        let upgrade_resp = format!(
            "HTTP/1.1 101 Switching Protocols\r\n\
             Upgrade: websocket\r\n\
             Connection: Upgrade\r\n\
             Sec-WebSocket-Accept: {accept_val}\r\n\r\n"
        );
        if write_half.write_all(upgrade_resp.as_bytes()).await.is_err()
            || write_half.flush().await.is_err()
        {
            return;
        }

        if req.clean_path == "/ws" {
            handle_ws_controller_connection(reader, write_half, peer_ip, ctx).await;
            return;
        }

        if req.clean_path == "/ble" && ctx.options.ble_proxy {
            handle_ble_proxy_connection(reader, write_half, ctx).await;
            return;
        }

        write_half
            .write_all(UNCLAIMED_WEBSOCKET_UPGRADE_HTTP_RESPONSE)
            .await
            .ok();
        write_half.flush().await.ok();
        return;
    }

    // 2. Route `/health`
    if req.clean_path == "/health" {
        let (status, reason, headers, body) = ctx.health_handler.handle_request(&req.method).await;
        let wire = format_http_response(status, reason, &headers, &body);
        write_half.write_all(&wire).await.ok();
        write_half.flush().await.ok();
        return;
    }

    // 3. Route `/ota-upload` and `/ota-upload/:ticket_id` when `!disable_ota`
    if !ctx.options.disable_ota
        && (req.clean_path == "/ota-upload" || req.clean_path.starts_with("/ota-upload/"))
    {
        let content_length = req.content_length();
        let max_size_bytes = ctx.options.ota_upload_max_size_bytes();
        let max_read_cap = max_size_bytes.saturating_add(1024);

        let body_bytes = if !req.method.eq_ignore_ascii_case("POST") {
            Vec::new()
        } else if let Some(declared_len) = content_length {
            if declared_len > max_size_bytes {
                Vec::new()
            } else {
                read_bounded_body(&mut reader, declared_len).await
            }
        } else if req.is_chunked() {
            read_chunked_body(&mut reader, max_read_cap).await
        } else {
            read_bounded_body(&mut reader, max_read_cap).await
        };

        let chunk_slice: &[u8] = &body_bytes;
        let chunks: &[&[u8]] = if chunk_slice.is_empty() {
            &[]
        } else {
            std::slice::from_ref(&chunk_slice)
        };

        let ota_resp = ctx
            .ota_upload_handler
            .handle_request(
                &req.method,
                &req.clean_path,
                &peer_ip,
                content_length,
                chunks,
            )
            .await;

        let wire = format_ota_http_response(&ota_resp);
        write_half.write_all(&wire).await.ok();
        write_half.flush().await.ok();
        return;
    }

    // 4. All other paths: delegate to `StaticFileHandler`
    let dash_resp = ctx
        .dashboard
        .handle_request(&req.method, &req.raw_path, &req.headers);
    let wire = dash_resp.to_http_bytes();
    write_half.write_all(&wire).await.ok();
    write_half.flush().await.ok();
}

async fn read_bounded_body<R>(reader: &mut BufReader<R>, max_bytes: u64) -> Vec<u8>
where
    R: AsyncRead + Unpin,
{
    let mut buf = Vec::new();
    let mut limited = reader.take(max_bytes);
    limited.read_to_end(&mut buf).await.ok();
    buf
}

async fn read_chunked_body<R>(reader: &mut BufReader<R>, max_bytes: u64) -> Vec<u8>
where
    R: AsyncRead + Unpin,
{
    let mut out = Vec::new();
    loop {
        let mut size_line = String::new();
        if reader.read_line(&mut size_line).await.unwrap_or(0) == 0 {
            break;
        }
        let hex_part = size_line.trim().split(';').next().unwrap_or("").trim();
        let Ok(chunk_len) = usize::from_str_radix(hex_part, 16) else {
            break;
        };
        if chunk_len == 0 {
            let mut trailer = String::new();
            reader.read_line(&mut trailer).await.ok();
            break;
        }
        let mut chunk = vec![0u8; chunk_len];
        if reader.read_exact(&mut chunk).await.is_err() {
            break;
        }
        out.extend_from_slice(&chunk);
        let mut crlf = [0u8; 2];
        reader.read_exact(&mut crlf).await.ok();
        if out.len() as u64 > max_bytes {
            break;
        }
    }
    out
}

fn format_http_response(
    status: u16,
    reason: &str,
    headers: &[(&str, String)],
    body: &[u8],
) -> Vec<u8> {
    let mut head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Length: {}\r\nConnection: close\r\n",
        body.len()
    );
    for (k, v) in headers {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    head.push_str("\r\n");
    let mut out = head.into_bytes();
    out.extend_from_slice(body);
    out
}

fn format_ota_http_response(resp: &OtaHttpUploadResponse) -> Vec<u8> {
    let reason = match resp.status_code {
        200 => "OK",
        400 => "Bad Request",
        404 => "Not Found",
        405 => "Method Not Allowed",
        413 => "Payload Too Large",
        503 => "Service Unavailable",
        _ => "Error",
    };
    let body_bytes = if resp.body.is_null() {
        Vec::new()
    } else {
        serde_json::to_vec(&resp.body).unwrap_or_default()
    };
    let mut headers_vec: Vec<(&str, String)> = Vec::with_capacity(resp.headers.len());
    for (k, v) in &resp.headers {
        headers_vec.push((k.as_str(), v.clone()));
    }
    format_http_response(resp.status_code, reason, &headers_vec, &body_bytes)
}

// ============================================================================
// `/ws` and `/ble` RFC 6455 WebSocket Session Loops
// ============================================================================

async fn handle_ws_controller_connection<R, W>(
    mut reader: BufReader<R>,
    mut writer: W,
    peer_ip: String,
    ctx: Arc<HttpConnectionContext>,
) where
    R: AsyncRead + Unpin + Send + 'static,
    W: AsyncWrite + Unpin + Send + 'static,
{
    if ctx.shutting_down.load(Ordering::SeqCst) {
        let close_frame = encode_rfc6455_close_frame(CLOSE_CODE_GOING_AWAY, "server shutting down");
        writer.write_all(&close_frame).await.ok();
        writer.flush().await.ok();
        return;
    }

    let Ok(session) = ctx.ws_controller.open_session(peer_ip) else {
        let close_frame = encode_rfc6455_close_frame(CLOSE_CODE_GOING_AWAY, "server shutting down");
        writer.write_all(&close_frame).await.ok();
        writer.flush().await.ok();
        return;
    };

    if session.is_closed() {
        let close_frame = encode_rfc6455_close_frame(
            session.close_code().unwrap_or(CLOSE_CODE_GOING_AWAY),
            "server shutting down",
        );
        writer.write_all(&close_frame).await.ok();
        writer.flush().await.ok();
        return;
    }

    let writer_shared = Arc::new(AsyncMutex::new(writer));
    let writer_for_outbound = Arc::clone(&writer_shared);
    let session_for_outbound = Arc::clone(&session);

    let outbound_task = tokio::spawn(async move {
        while let Some(frame) = session_for_outbound.recv_frame().await {
            let is_close = matches!(frame, WsOutboundFrame::Close { .. });
            let raw_bytes = match frame {
                WsOutboundFrame::Text(text) => encode_rfc6455_frame(0x01, text.as_bytes()),
                WsOutboundFrame::Ping(payload) => encode_rfc6455_frame(0x09, &payload),
                WsOutboundFrame::Pong(payload) => encode_rfc6455_frame(0x0A, &payload),
                WsOutboundFrame::Close { code, reason } => {
                    encode_rfc6455_close_frame(code, &reason)
                }
            };
            let mut guard = writer_for_outbound.lock().await;
            if guard.write_all(&raw_bytes).await.is_err() || guard.flush().await.is_err() {
                break;
            }
            if is_close {
                break;
            }
        }
    });

    let writer_for_inbound = Arc::clone(&writer_shared);
    let session_for_inbound = Arc::clone(&session);
    let ctx_for_inbound = Arc::clone(&ctx);

    let inbound_task = tokio::spawn(async move {
        let mut fragmented_buf: Vec<u8> = Vec::new();
        while let Ok((fin, opcode, payload)) = read_rfc6455_frame(&mut reader).await {
            match opcode {
                0x01 => {
                    if fin && fragmented_buf.is_empty() {
                        if let Ok(text) = String::from_utf8(payload) {
                            let ctx_cmd = Arc::clone(&ctx_for_inbound);
                            let sess_cmd = Arc::clone(&session_for_inbound);
                            tokio::spawn(async move {
                                dispatch_ws_text_frame(&ctx_cmd, &sess_cmd, &text).await;
                            });
                        }
                    } else {
                        fragmented_buf.extend_from_slice(&payload);
                        if fin {
                            let bytes = std::mem::take(&mut fragmented_buf);
                            if let Ok(text) = String::from_utf8(bytes) {
                                let ctx_cmd = Arc::clone(&ctx_for_inbound);
                                let sess_cmd = Arc::clone(&session_for_inbound);
                                tokio::spawn(async move {
                                    dispatch_ws_text_frame(&ctx_cmd, &sess_cmd, &text).await;
                                });
                            }
                        }
                    }
                }
                0x00 => {
                    fragmented_buf.extend_from_slice(&payload);
                    if fin {
                        let bytes = std::mem::take(&mut fragmented_buf);
                        if let Ok(text) = String::from_utf8(bytes) {
                            let ctx_cmd = Arc::clone(&ctx_for_inbound);
                            let sess_cmd = Arc::clone(&session_for_inbound);
                            tokio::spawn(async move {
                                dispatch_ws_text_frame(&ctx_cmd, &sess_cmd, &text).await;
                            });
                        }
                    }
                }
                0x09 => {
                    session_for_inbound.record_inbound_activity();
                    let pong = encode_rfc6455_frame(0x0A, &payload);
                    let mut guard = writer_for_inbound.lock().await;
                    if guard.write_all(&pong).await.is_err() || guard.flush().await.is_err() {
                        break;
                    }
                }
                0x0A => {
                    session_for_inbound.record_pong();
                }
                0x08 => {
                    break;
                }
                _ => {}
            }
        }
    });

    let mut outbound_task = outbound_task;
    let mut inbound_task = inbound_task;

    tokio::select! {
        _ = &mut outbound_task => {
            inbound_task.abort();
        }
        _ = &mut inbound_task => {
            ctx.ws_controller.disconnect_session(session.session_id());
            tokio::time::timeout(Duration::from_millis(250), outbound_task)
                .await
                .ok();
        }
    }

    ctx.ws_controller.disconnect_session(session.session_id());
}

async fn dispatch_ws_text_frame(
    ctx: &HttpConnectionContext,
    session: &Arc<WebSocketSession>,
    raw_text: &str,
) {
    // Intercept `get_loglevel` and `set_loglevel` so `DynamicLogController` and `RotatingFileLogger`
    // stay authoritative and synchronized.
    if let Ok(raw_cmd) = serde_json::from_str::<RawCommandMessage>(raw_text)
        && let Ok(cmd) = CommandMessage::try_from(raw_cmd)
    {
        match cmd.command {
            ApiCommand::GetLoglevel => {
                session.record_inbound_activity();
                let resp = ctx.log_controller.get_loglevel();
                let result_val = serde_json::to_value(resp)
                    .unwrap_or_else(|_| ctx.log_controller.get_loglevel_json());
                let msg = WsResultMessage::Success(SuccessResultMessage {
                    message_id: cmd.message_id,
                    result: result_val,
                });
                session.send_result_message(&msg).ok();
                return;
            }
            ApiCommand::SetLoglevel => {
                session.record_inbound_activity();
                match ctx.log_controller.set_loglevel_from_json(&cmd.args) {
                    Ok(resp) => {
                        if let Some(ref fl) = ctx.file_logger {
                            fl.write_line(&format!(
                                "log levels updated: console={}, file={:?}",
                                resp.console_loglevel, resp.file_loglevel
                            ))
                            .ok();
                            fl.flush().ok();
                        }
                        let result_val = serde_json::to_value(resp)
                            .unwrap_or_else(|_| ctx.log_controller.get_loglevel_json());
                        let msg = WsResultMessage::Success(SuccessResultMessage {
                            message_id: cmd.message_id,
                            result: result_val,
                        });
                        session.send_result_message(&msg).ok();
                    }
                    Err(err) => {
                        let err_msg = ErrorResultMessage {
                            message_id: cmd.message_id,
                            error_code: ServerErrorCode::InvalidArguments,
                            details: Some(err.to_string()),
                            status: None,
                            cluster_status: None,
                            reason: None,
                            admin_vendor_ids: None,
                            missing_clusters: None,
                        };
                        session
                            .send_result_message(&WsResultMessage::Error(err_msg))
                            .ok();
                    }
                }
                return;
            }
            _ => {}
        }
    }

    ctx.ws_controller
        .handle_raw_message(session, raw_text)
        .await
        .ok();
}

async fn handle_ble_proxy_connection<R, W>(
    mut reader: BufReader<R>,
    mut writer: W,
    ctx: Arc<HttpConnectionContext>,
) where
    R: AsyncRead + Unpin + Send + 'static,
    W: AsyncWrite + Unpin + Send + 'static,
{
    let Some(ref ble_handler) = ctx.ble_proxy else {
        let close_frame = encode_rfc6455_close_frame(CLOSE_CODE_GOING_AWAY, "BLE proxy disabled");
        writer.write_all(&close_frame).await.ok();
        writer.flush().await.ok();
        return;
    };

    if ctx.shutting_down.load(Ordering::SeqCst) {
        let close_frame = encode_rfc6455_close_frame(CLOSE_CODE_GOING_AWAY, "Server shutting down");
        writer.write_all(&close_frame).await.ok();
        writer.flush().await.ok();
        return;
    }

    let (conn, mut outbound_rx) = ble_handler.register_connection();
    let writer_shared = Arc::new(AsyncMutex::new(writer));
    let writer_for_out = Arc::clone(&writer_shared);

    let outbound_task = tokio::spawn(async move {
        while let Some(frame) = outbound_rx.recv().await {
            let (raw_bytes, should_break) = match frame {
                BleWsOutboundFrame::Text(text) => {
                    (encode_rfc6455_frame(0x01, text.as_bytes()), false)
                }
                BleWsOutboundFrame::Binary(bytes) => (encode_rfc6455_frame(0x02, &bytes), false),
                BleWsOutboundFrame::Ping(payload) => (encode_rfc6455_frame(0x09, &payload), false),
                BleWsOutboundFrame::Pong(payload) => (encode_rfc6455_frame(0x0A, &payload), false),
                BleWsOutboundFrame::Close { code, reason } => {
                    (encode_rfc6455_close_frame(code, &reason), true)
                }
                BleWsOutboundFrame::Terminate => (Vec::new(), true),
            };
            if !raw_bytes.is_empty() {
                let mut guard = writer_for_out.lock().await;
                if guard.write_all(&raw_bytes).await.is_err() || guard.flush().await.is_err() {
                    break;
                }
            }
            if should_break {
                break;
            }
        }
    });

    let conn_for_in = Arc::clone(&conn);
    let inbound_task = tokio::spawn(async move {
        let mut fragmented_buf: Vec<u8> = Vec::new();
        let mut fragmented_opcode: u8 = 0;
        while let Ok((fin, opcode, payload)) = read_rfc6455_frame(&mut reader).await {
            match opcode {
                0x01 | 0x02 => {
                    if fin && fragmented_buf.is_empty() {
                        dispatch_ble_inbound_frame(&conn_for_in, opcode, payload).await;
                    } else {
                        fragmented_opcode = opcode;
                        fragmented_buf.extend_from_slice(&payload);
                        if fin {
                            let bytes = std::mem::take(&mut fragmented_buf);
                            dispatch_ble_inbound_frame(&conn_for_in, fragmented_opcode, bytes)
                                .await;
                        }
                    }
                }
                0x00 => {
                    fragmented_buf.extend_from_slice(&payload);
                    if fin {
                        let bytes = std::mem::take(&mut fragmented_buf);
                        dispatch_ble_inbound_frame(&conn_for_in, fragmented_opcode, bytes).await;
                    }
                }
                0x09 => {
                    conn_for_in.handle_ping(payload);
                }
                0x0A => {
                    conn_for_in.handle_pong();
                }
                0x08 => {
                    conn_for_in.handle_disconnect().await;
                    break;
                }
                _ => {}
            }
            if conn_for_in.is_closed() {
                break;
            }
        }
        conn_for_in.handle_disconnect().await;
    });

    let mut outbound_task = outbound_task;
    let mut inbound_task = inbound_task;
    let mut stop_rx = ctx.stop_rx.clone();

    tokio::select! {
        _ = &mut outbound_task => {
            inbound_task.abort();
        }
        _ = &mut inbound_task => {
            tokio::time::timeout(Duration::from_millis(250), outbound_task)
                .await
                .ok();
        }
        _ = stop_rx.changed() => {
            conn.close_with_code(CLOSE_CODE_GOING_AWAY, "Server shutting down").await;
            inbound_task.abort();
            tokio::time::timeout(Duration::from_millis(250), outbound_task)
                .await
                .ok();
        }
    }

    conn.handle_disconnect().await;
}

async fn dispatch_ble_inbound_frame(conn: &Arc<BleProxyConnection>, opcode: u8, payload: Vec<u8>) {
    match opcode {
        0x01 => {
            if let Ok(text) = String::from_utf8(payload) {
                conn.handle_text(&text).await;
            }
        }
        0x02 => {
            conn.handle_binary(&payload).await;
        }
        _ => {}
    }
}

fn encode_rfc6455_frame(opcode: u8, payload: &[u8]) -> Vec<u8> {
    let len = payload.len();
    let mut frame = Vec::with_capacity(10 + len);
    frame.push(0x80 | (opcode & 0x0f));
    if len < 126 {
        frame.push(len as u8);
    } else if len <= usize::from(u16::MAX) {
        frame.push(126);
        frame.extend_from_slice(&(len as u16).to_be_bytes());
    } else {
        frame.push(127);
        frame.extend_from_slice(&(len as u64).to_be_bytes());
    }
    frame.extend_from_slice(payload);
    frame
}

fn encode_rfc6455_close_frame(code: u16, reason: &str) -> Vec<u8> {
    let mut payload = Vec::with_capacity(2 + reason.len());
    payload.extend_from_slice(&code.to_be_bytes());
    payload.extend_from_slice(reason.as_bytes());
    encode_rfc6455_frame(0x08, &payload)
}

async fn read_rfc6455_frame<R>(reader: &mut R) -> Result<(bool, u8, Vec<u8>), std::io::Error>
where
    R: AsyncRead + Unpin,
{
    let mut header = [0u8; 2];
    reader.read_exact(&mut header).await?;
    let fin = (header[0] & 0x80) != 0;
    let opcode = header[0] & 0x0f;
    let masked = (header[1] & 0x80) != 0;
    let mut len = usize::from(header[1] & 0x7f);
    if len == 126 {
        let mut ext = [0u8; 2];
        reader.read_exact(&mut ext).await?;
        len = usize::from(u16::from_be_bytes(ext));
    } else if len == 127 {
        let mut ext = [0u8; 8];
        reader.read_exact(&mut ext).await?;
        let len_u64 = u64::from_be_bytes(ext);
        len = usize::try_from(len_u64).map_err(|_| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "WebSocket frame length overflow",
            )
        })?;
    }
    if len > 64 * 1024 * 1024 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "WebSocket frame exceeds 64 MiB limit",
        ));
    }
    let mask_key = if masked {
        let mut key = [0u8; 4];
        reader.read_exact(&mut key).await?;
        Some(key)
    } else {
        None
    };
    let mut payload = vec![0u8; len];
    reader.read_exact(&mut payload).await?;
    if let Some(key) = mask_key {
        for (i, b) in payload.iter_mut().enumerate() {
            *b ^= key[i & 3];
        }
    }
    Ok((fin, opcode, payload))
}
