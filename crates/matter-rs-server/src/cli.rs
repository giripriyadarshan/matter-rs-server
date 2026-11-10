//! CLI argument and environment variable parser (`CliOptions`), interface expansion, and Unix socket preparation.

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV4, SocketAddrV6};
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::{Deserialize, Serialize};

use crate::logging::{DEFAULT_LOG_LEVEL, LogLevelValue, validate_log_file_path};

/// Canonical binary name displayed in `--help` output.
pub const BINARY_NAME: &str = "matter-server";

/// Canonical binary description displayed in `--help` output.
pub const BINARY_DESCRIPTION: &str = "Matter Controller Server using WebSockets.";

/// Default `--storage-path` directory name (`.matter_server`), joined to `HOME` or `USERPROFILE`
/// (`~/.matter_server` in `--help`), or used alone when neither is set.
pub const DEFAULT_STORAGE_DIR_NAME: &str = ".matter_server";

/// Default Matter Vendor ID (`0xFFF1` / `65521`).
pub const DEFAULT_VENDOR_ID: u16 = 0xFFF1;

/// Default Matter Fabric ID (`1`).
pub const DEFAULT_FABRIC_ID: u64 = 1;

/// Default HTTP/WebSocket listen port (`5580`).
pub const DEFAULT_PORT: u16 = 5580;

/// Default maximum concurrent OTA upload tickets in flight (`5`).
pub const DEFAULT_OTA_UPLOAD_MAX_IN_FLIGHT: usize = 5;

/// Default maximum OTA upload payload size in MiB (`64`).
pub const DEFAULT_OTA_UPLOAD_MAX_SIZE_MB: u64 = 64;

/// Default OpenThread Border Router REST probe port (`8081`), defined once as the Thread
/// diagnostics default [`rs_matter_ws_controller::thread_diag::DEFAULT_REST_PROBE_PORT`].
pub const DEFAULT_THREAD_REST_PROBE_PORT: u16 =
    rs_matter_ws_controller::thread_diag::DEFAULT_REST_PROBE_PORT;

/// Default Custom Cluster Poller interval in seconds (`60`).
pub const DEFAULT_CUSTOM_CLUSTER_POLL_INTERVAL: u64 = 60;

/// Minimum allowed Custom Cluster Poller interval in seconds (`60`).
pub const MIN_CUSTOM_CLUSTER_POLL_INTERVAL: u64 = 60;

/// Maximum allowed Custom Cluster Poller interval in seconds (`86400`).
pub const MAX_CUSTOM_CLUSTER_POLL_INTERVAL: u64 = 86_400;

/// Maximum UTF-8 characters retained for `--default-fabric-label` (`32`).
pub const MAX_DEFAULT_FABRIC_LABEL_CHARS: usize = 32;

/// Conflict message when `--dcl-offline` and `--disable-dcl-seed` are combined.
pub const DCL_OFFLINE_SEED_CONFLICT_MSG: &str =
    "error: --dcl-offline needs the DCL seed, so it cannot be combined with --disable-dcl-seed";

/// Warning message when both `--ble-proxy` and `--bluetooth-adapter` are specified.
pub const BLE_PROXY_ADAPTER_MUTUAL_EXCLUSION_WARNING: &str =
    "--ble-proxy and --bluetooth-adapter are mutually exclusive. Using --ble-proxy.";

/// Error message on Linux when `--bluetooth-adapter` is passed without an explicit HCI ID.
pub const BLUETOOTH_ADAPTER_ID_REQUIRED_MSG: &str = "--bluetooth-adapter needs the HCI ID of the adapter (e.g. 0 for hci0). Only Windows and macOS accept it without an ID";

/// Typed errors returned by [`CliOptions`] parsing, validation, interface expansion, and Unix socket preparation.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CliError {
    /// Invalid boolean string passed to a boolean flag or environment variable.
    #[error("Invalid boolean value: \"{0}\". Use true/false, 1/0, yes/no, or on/off.")]
    InvalidBoolean(String),

    /// Conflicting CLI flags (such as `--dcl-offline` + `--disable-dcl-seed`).
    #[error("{0}")]
    ConflictingFlags(String),

    /// Existing Unix socket path is actively listening or is not a socket file.
    #[error("Unix socket path `{}` is already in use or is not a socket", .0.display())]
    UnixSocketInUse(PathBuf),

    /// Unrecognized CLI flag.
    #[error("Unknown CLI flag: {0}")]
    UnknownFlag(String),

    /// Required flag value was omitted.
    #[error("Missing value for flag: {0}")]
    MissingValue(String),

    /// Invalid value for a flag or environment variable.
    #[error("Invalid value for {flag}: {reason}")]
    InvalidValue {
        /// Flag or environment variable name.
        flag: String,
        /// Human-readable validation failure reason.
        reason: String,
    },

    /// `--bluetooth-adapter` was passed without an HCI adapter ID on Linux.
    #[error("{0}")]
    BluetoothAdapterIdRequired(String),

    /// Named network interface in `--listen-address` has no assigned IP addresses.
    #[error("No valid IP address found for interface {0}")]
    InterfaceHasNoAddresses(String),

    /// Malformed IP or socket address in `--listen-address`.
    #[error("Invalid listen address `{address}`: {reason}")]
    InvalidListenAddress {
        /// Raw address string.
        address: String,
        /// Failure reason.
        reason: String,
    },

    /// Filesystem or OS error while inspecting sockets or network interfaces.
    #[error("CLI I/O error: {0}")]
    Io(String),
}

/// Host network interface entry used for deterministic `--listen-address` expansion.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NetworkInterfaceInfo {
    /// Interface name (e.g. `"eth0"`, `"end0"`, `"lo"`).
    pub name: String,
    /// OS interface index (`if_nametoindex`) used as IPv6 `scope_id` for link-local `fe80::` addresses.
    pub scope_id: u32,
    /// Assigned IPv4 addresses in interface order.
    pub ipv4_addrs: Vec<Ipv4Addr>,
    /// Assigned IPv6 addresses in interface order.
    pub ipv6_addrs: Vec<Ipv6Addr>,
}

/// Resolved bind target produced from `--listen-address` / `LISTEN_ADDRESS`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ResolvedBindTarget {
    /// TCP socket address (IPv4 or IPv6, including `fe80::` link-local addresses with `scope_id`).
    Tcp(SocketAddr),
    /// Unix domain socket path (any `--listen-address` entry starting with `'/'`).
    Unix(PathBuf),
}

/// Type alias matching `ADR-0001` terminology.
pub type ListenTarget = ResolvedBindTarget;

impl fmt::Display for ResolvedBindTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Tcp(addr) => write!(f, "{addr}"),
            Self::Unix(path) => write!(f, "{}", path.display()),
        }
    }
}

/// Parse a boolean flag value according to the Matter Server boolean rules:
/// - Bare flag (`None`) -> `Ok(true)`
/// - `"true" | "1" | "yes" | "on" | ""` (case-insensitive) -> `Ok(true)`
/// - `"false" | "0" | "no" | "off"` (case-insensitive) -> `Ok(false)`
/// - Any other string -> `Err(CliError::InvalidBoolean)`
pub fn parse_bool_flag(raw: Option<&str>) -> Result<bool, CliError> {
    match raw {
        None => Ok(true),
        Some(val) => parse_bool_str(val),
    }
}

/// Parse a boolean string literal according to the Matter Server boolean rules:
/// - `"true" | "1" | "yes" | "on" | ""` (case-insensitive) -> `Ok(true)`
/// - `"false" | "0" | "no" | "off"` (case-insensitive) -> `Ok(false)`
/// - Any other string -> `Err(CliError::InvalidBoolean)`
pub fn parse_bool_str(raw: &str) -> Result<bool, CliError> {
    let normalized = raw.trim().to_ascii_lowercase();
    match normalized.as_str() {
        "" | "true" | "1" | "yes" | "on" => Ok(true),
        "false" | "0" | "no" | "off" => Ok(false),
        _ => Err(CliError::InvalidBoolean(raw.to_string())),
    }
}

/// Format the deprecation warning emitted to stderr for a deprecated CLI flag.
#[must_use]
pub fn format_deprecated_warning(flag: &str) -> String {
    format!("Warning: {flag} is deprecated and no longer supported. This option will be ignored.")
}

fn default_storage_path() -> PathBuf {
    if let Ok(home) = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")) {
        let trimmed = home.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed).join(DEFAULT_STORAGE_DIR_NAME);
        }
    }
    PathBuf::from(DEFAULT_STORAGE_DIR_NAME)
}

const fn default_vendor_id() -> u16 {
    DEFAULT_VENDOR_ID
}

const fn default_fabric_id() -> u64 {
    DEFAULT_FABRIC_ID
}

const fn default_port() -> u16 {
    DEFAULT_PORT
}

fn default_log_level() -> LogLevelValue {
    DEFAULT_LOG_LEVEL
}

const fn default_ota_upload_max_in_flight() -> usize {
    DEFAULT_OTA_UPLOAD_MAX_IN_FLIGHT
}

const fn default_ota_upload_max_size_mb() -> u64 {
    DEFAULT_OTA_UPLOAD_MAX_SIZE_MB
}

const fn default_thread_rest_probe_port() -> u16 {
    DEFAULT_THREAD_REST_PROBE_PORT
}

const fn default_custom_cluster_poll_interval() -> u64 {
    DEFAULT_CUSTOM_CLUSTER_POLL_INTERVAL
}

const fn default_write_legacy_data() -> bool {
    true
}

/// Raw serde carrier for [`CliOptions`] enforcing `#[serde(deny_unknown_fields)]`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RawCliOptions {
    #[serde(default = "default_storage_path")]
    pub storage_path: PathBuf,
    #[serde(default = "default_vendor_id")]
    pub vendor_id: u16,
    #[serde(default = "default_fabric_id")]
    pub fabric_id: u64,
    #[serde(default = "default_port")]
    pub port: u16,
    #[serde(default)]
    pub listen_address: Vec<String>,
    #[serde(default)]
    pub primary_interface: Option<String>,
    #[serde(default)]
    pub default_fabric_label: Option<String>,
    #[serde(default = "default_log_level")]
    pub log_level: LogLevelValue,
    #[serde(default)]
    pub log_file: Option<PathBuf>,
    #[serde(default)]
    pub bluetooth_adapter: Option<u16>,
    #[serde(default)]
    pub ble_proxy: bool,
    #[serde(default)]
    pub enable_test_net_dcl: bool,
    #[serde(default)]
    pub disable_ota: bool,
    #[serde(default)]
    pub ota_provider_dir: Option<PathBuf>,
    #[serde(default = "default_ota_upload_max_in_flight")]
    pub ota_upload_max_in_flight: usize,
    #[serde(default = "default_ota_upload_max_size_mb")]
    pub ota_upload_max_size_mb: u64,
    #[serde(default)]
    pub enable_time_sync: bool,
    #[serde(default)]
    pub disable_dashboard: bool,
    #[serde(default)]
    pub production_mode: bool,
    #[serde(default)]
    pub revocation_sets_dir: Option<PathBuf>,
    #[serde(default)]
    pub certificates_dir: Option<PathBuf>,
    #[serde(default)]
    pub dcl_url: Option<String>,
    #[serde(default)]
    pub dcl_test_url: Option<String>,
    #[serde(default)]
    pub dcl_offline: bool,
    #[serde(default)]
    pub disable_dcl_seed: bool,
    #[serde(default)]
    pub disable_thread_diagnostics: bool,
    #[serde(default = "default_thread_rest_probe_port")]
    pub thread_rest_probe_port: u16,
    #[serde(default = "default_custom_cluster_poll_interval")]
    pub custom_cluster_poll_interval: u64,
    #[serde(default)]
    pub disable_auto_subscription: bool,
    #[serde(default = "default_write_legacy_data")]
    pub write_legacy_data: bool,
    #[serde(default)]
    pub deprecated_warnings: Vec<String>,
}

/// Validated Matter Server CLI and environment options (`ADR-0001`, `CODING_STANDARDS.md`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "RawCliOptions", into = "RawCliOptions")]
pub struct CliOptions {
    /// Persistent storage directory (`--storage-path` / `STORAGE_PATH`, default `~/.matter_server`).
    pub storage_path: PathBuf,
    /// Matter Vendor ID (`--vendorid` / `VENDOR_ID`, default `0xFFF1` / `65521`).
    pub vendor_id: u16,
    /// Matter Fabric ID (`--fabricid` / `FABRIC_ID`, default `1`).
    pub fabric_id: u64,
    /// HTTP/WebSocket listen port (`--port` / `PORT`, default `5580`).
    pub port: u16,
    /// Configured listen addresses, interface names, or Unix socket paths (`--listen-address` / `LISTEN_ADDRESS`).
    pub listen_address: Vec<String>,
    /// Optional primary network interface for mDNS discovery (`--primary-interface` / `PRIMARY_INTERFACE`).
    pub primary_interface: Option<String>,
    /// Optional locked default fabric label (`--default-fabric-label` / `DEFAULT_FABRIC_LABEL`, max 32 UTF-8 chars).
    pub default_fabric_label: Option<String>,
    /// Initial log level (`--log-level` / `LOG_LEVEL`, default `info`).
    pub log_level: LogLevelValue,
    /// Optional rotating log file path (`--log-file` / `LOG_FILE`).
    pub log_file: Option<PathBuf>,
    /// Optional local Bluetooth HCI adapter ID (`--bluetooth-adapter` / `BLUETOOTH_ADAPTER`).
    pub bluetooth_adapter: Option<u16>,
    /// Enable `/ble` WebSocket BLE Proxy (`--ble-proxy` / `BLE_PROXY`).
    pub ble_proxy: bool,
    /// Enable TestNet DCL (`--enable-test-net-dcl` / `ENABLE_TEST_NET_DCL`).
    pub enable_test_net_dcl: bool,
    /// Disable OTA updates and `/ota-upload` endpoint (`--disable-ota` / `DISABLE_OTA`).
    pub disable_ota: bool,
    /// Optional directory for local `.ota` provider images (`--ota-provider-dir` / `OTA_PROVIDER_DIR`).
    pub ota_provider_dir: Option<PathBuf>,
    /// Maximum concurrent OTA uploads in flight (`--ota-upload-max-in-flight` / `OTA_UPLOAD_MAX_IN_FLIGHT`, default `5`).
    pub ota_upload_max_in_flight: usize,
    /// Maximum OTA upload payload size in MiB (`--ota-upload-max-size-mb` / `OTA_UPLOAD_MAX_SIZE_MB`, default `64`).
    pub ota_upload_max_size_mb: u64,
    /// Enable `TimeSynchronization` cluster sync (`--enable-time-sync` / `ENABLE_TIME_SYNC`).
    pub enable_time_sync: bool,
    /// Disable static web dashboard serving (`--disable-dashboard` / `DISABLE_DASHBOARD`).
    pub disable_dashboard: bool,
    /// Inject `window.__MATTERJS_PRODUCTION_MODE__ = true` into dashboard `index.html` (`--production-mode` / `PRODUCTION_MODE`).
    pub production_mode: bool,
    /// Optional directory of `*.json` revocation sets (`--revocation-sets-dir` / `REVOCATION_SETS_DIR`).
    pub revocation_sets_dir: Option<PathBuf>,
    /// Optional directory of PAA root certificates (`--certificates-dir` / `CERTIFICATES_DIR`).
    pub certificates_dir: Option<PathBuf>,
    /// Optional custom MainNet DCL base URL (`--dcl-url` / `DCL_URL`).
    pub dcl_url: Option<String>,
    /// Optional custom TestNet DCL base URL (`--dcl-test-url` / `DCL_TEST_URL`).
    pub dcl_test_url: Option<String>,
    /// Never contact network DCL (`--dcl-offline` / `DCL_OFFLINE`).
    pub dcl_offline: bool,
    /// Disable bundled DCL seed data (`--disable-dcl-seed` / `DISABLE_DCL_SEED`).
    pub disable_dcl_seed: bool,
    /// Disable background Thread diagnostics service (`--disable-thread-diagnostics` / `DISABLE_THREAD_DIAGNOSTICS`).
    pub disable_thread_diagnostics: bool,
    /// OpenThread Border Router REST probe port (`--thread-rest-probe-port` / `THREAD_REST_PROBE_PORT`, default `8081`).
    pub thread_rest_probe_port: u16,
    /// Custom cluster polling interval in seconds (`--custom-cluster-poll-interval` / `CUSTOM_CLUSTER_POLL_INTERVAL`, `60..=86400`, default `60`).
    pub custom_cluster_poll_interval: u64,
    /// Disable automatic node subscriptions and background polling (`--disable-auto-subscription` / `DISABLE_AUTO_SUBSCRIPTION`).
    pub disable_auto_subscription: bool,
    /// Maintain backward-compatible `<compressed_fabric_id>.json` writes after legacy migration (`--write-legacy-data` / `WRITE_LEGACY_DATA`, default `true`).
    pub write_legacy_data: bool,
    /// Recorded deprecation and flag precedence warnings emitted during CLI parsing.
    pub deprecated_warnings: Vec<String>,
}

impl Default for CliOptions {
    fn default() -> Self {
        Self {
            storage_path: default_storage_path(),
            vendor_id: DEFAULT_VENDOR_ID,
            fabric_id: DEFAULT_FABRIC_ID,
            port: DEFAULT_PORT,
            listen_address: Vec::new(),
            primary_interface: None,
            default_fabric_label: None,
            log_level: DEFAULT_LOG_LEVEL,
            log_file: None,
            bluetooth_adapter: None,
            ble_proxy: false,
            enable_test_net_dcl: false,
            disable_ota: false,
            ota_provider_dir: None,
            ota_upload_max_in_flight: DEFAULT_OTA_UPLOAD_MAX_IN_FLIGHT,
            ota_upload_max_size_mb: DEFAULT_OTA_UPLOAD_MAX_SIZE_MB,
            enable_time_sync: false,
            disable_dashboard: false,
            production_mode: false,
            revocation_sets_dir: None,
            certificates_dir: None,
            dcl_url: None,
            dcl_test_url: None,
            dcl_offline: false,
            disable_dcl_seed: false,
            disable_thread_diagnostics: false,
            thread_rest_probe_port: DEFAULT_THREAD_REST_PROBE_PORT,
            custom_cluster_poll_interval: DEFAULT_CUSTOM_CLUSTER_POLL_INTERVAL,
            disable_auto_subscription: false,
            write_legacy_data: true,
            deprecated_warnings: Vec::new(),
        }
    }
}

impl TryFrom<RawCliOptions> for CliOptions {
    type Error = CliError;

    fn try_from(raw: RawCliOptions) -> Result<Self, Self::Error> {
        let mut options = Self {
            storage_path: raw.storage_path,
            vendor_id: raw.vendor_id,
            fabric_id: raw.fabric_id,
            port: raw.port,
            listen_address: raw.listen_address,
            primary_interface: raw.primary_interface,
            default_fabric_label: raw.default_fabric_label,
            log_level: raw.log_level,
            log_file: raw.log_file,
            bluetooth_adapter: raw.bluetooth_adapter,
            ble_proxy: raw.ble_proxy,
            enable_test_net_dcl: raw.enable_test_net_dcl,
            disable_ota: raw.disable_ota,
            ota_provider_dir: raw.ota_provider_dir,
            ota_upload_max_in_flight: raw.ota_upload_max_in_flight,
            ota_upload_max_size_mb: raw.ota_upload_max_size_mb,
            enable_time_sync: raw.enable_time_sync,
            disable_dashboard: raw.disable_dashboard,
            production_mode: raw.production_mode,
            revocation_sets_dir: raw.revocation_sets_dir,
            certificates_dir: raw.certificates_dir,
            dcl_url: raw.dcl_url,
            dcl_test_url: raw.dcl_test_url,
            dcl_offline: raw.dcl_offline,
            disable_dcl_seed: raw.disable_dcl_seed,
            disable_thread_diagnostics: raw.disable_thread_diagnostics,
            thread_rest_probe_port: raw.thread_rest_probe_port,
            custom_cluster_poll_interval: raw.custom_cluster_poll_interval,
            disable_auto_subscription: raw.disable_auto_subscription,
            write_legacy_data: raw.write_legacy_data,
            deprecated_warnings: raw.deprecated_warnings,
        };
        options.validate()?;
        Ok(options)
    }
}

impl From<CliOptions> for RawCliOptions {
    fn from(options: CliOptions) -> Self {
        Self {
            storage_path: options.storage_path,
            vendor_id: options.vendor_id,
            fabric_id: options.fabric_id,
            port: options.port,
            listen_address: options.listen_address,
            primary_interface: options.primary_interface,
            default_fabric_label: options.default_fabric_label,
            log_level: options.log_level,
            log_file: options.log_file,
            bluetooth_adapter: options.bluetooth_adapter,
            ble_proxy: options.ble_proxy,
            enable_test_net_dcl: options.enable_test_net_dcl,
            disable_ota: options.disable_ota,
            ota_provider_dir: options.ota_provider_dir,
            ota_upload_max_in_flight: options.ota_upload_max_in_flight,
            ota_upload_max_size_mb: options.ota_upload_max_size_mb,
            enable_time_sync: options.enable_time_sync,
            disable_dashboard: options.disable_dashboard,
            production_mode: options.production_mode,
            revocation_sets_dir: options.revocation_sets_dir,
            certificates_dir: options.certificates_dir,
            dcl_url: options.dcl_url,
            dcl_test_url: options.dcl_test_url,
            dcl_offline: options.dcl_offline,
            disable_dcl_seed: options.disable_dcl_seed,
            disable_thread_diagnostics: options.disable_thread_diagnostics,
            thread_rest_probe_port: options.thread_rest_probe_port,
            custom_cluster_poll_interval: options.custom_cluster_poll_interval,
            disable_auto_subscription: options.disable_auto_subscription,
            write_legacy_data: options.write_legacy_data,
            deprecated_warnings: options.deprecated_warnings,
        }
    }
}

impl CliOptions {
    /// Construct default [`CliOptions`] and validate all invariants.
    pub fn try_new() -> Result<Self, CliError> {
        let mut opts = Self::default();
        opts.validate()?;
        Ok(opts)
    }

    /// Parse [`CliOptions`] from process CLI arguments (`std::env::args()`) and `std::env::vars()`.
    pub fn parse_env() -> Result<Self, CliError> {
        Self::parse_from_with_env(std::env::args(), std::env::vars())
    }

    /// Parse [`CliOptions`] from explicit CLI arguments with an empty environment map.
    pub fn parse_from<I, S>(args: I) -> Result<Self, CliError>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let empty_env: [(&str, &str); 0] = [];
        Self::parse_from_with_env(args, empty_env)
    }

    /// Parse [`CliOptions`] from explicit CLI arguments and an explicit environment variable collection.
    pub fn parse_from_with_env<I, S, E, K, V>(args: I, env: E) -> Result<Self, CliError>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
        E: IntoIterator<Item = (K, V)>,
        K: AsRef<str>,
        V: AsRef<str>,
    {
        let allow_default_bt = cfg!(any(target_os = "macos", target_os = "windows"));
        Self::parse_from_with_env_and_platform(args, env, allow_default_bt)
    }

    /// Parse [`CliOptions`] from explicit CLI arguments, environment variables, and target platform flag
    /// controlling whether bare `--bluetooth-adapter` defaults to `Some(0)` (macOS/Windows) or requires an HCI ID (Linux).
    pub fn parse_from_with_env_and_platform<I, S, E, K, V>(
        args: I,
        env: E,
        allow_default_bluetooth_adapter: bool,
    ) -> Result<Self, CliError>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
        E: IntoIterator<Item = (K, V)>,
        K: AsRef<str>,
        V: AsRef<str>,
    {
        let env_map: BTreeMap<String, String> = env
            .into_iter()
            .map(|(k, v)| (k.as_ref().to_string(), v.as_ref().to_string()))
            .collect();

        let raw_args: Vec<String> = args.into_iter().map(|s| s.as_ref().to_string()).collect();
        let mut idx = 0;
        if let Some(first) = raw_args.first()
            && !first.starts_with('-')
        {
            idx = 1;
        }

        let mut options = Self::default();
        if let Some(home) = env_map.get("HOME").or_else(|| env_map.get("USERPROFILE")) {
            let trimmed = home.trim();
            if !trimmed.is_empty() {
                options.storage_path = PathBuf::from(trimmed).join(DEFAULT_STORAGE_DIR_NAME);
            }
        }

        // 1. Apply environment variables first (CLI flags override environment variables).
        let mut pending_bt_id_required = false;

        if let Some(val) = env_map.get("STORAGE_PATH") {
            options.storage_path = expand_tilde_path(val, &env_map);
        }
        if let Some(val) = env_map.get("VENDOR_ID") {
            options.vendor_id = parse_vendor_id("VENDOR_ID", val)?;
        }
        if let Some(val) = env_map.get("FABRIC_ID") {
            options.fabric_id = parse_fabric_id("FABRIC_ID", val)?;
        }
        if let Some(val) = env_map.get("PORT") {
            options.port = parse_u16("PORT", val)?;
        }
        if let Some(val) = env_map.get("LISTEN_ADDRESS") {
            let parts = split_comma_list(val);
            if parts.is_empty() {
                options.listen_address = vec![val.clone()];
            } else {
                options.listen_address = parts;
            }
        }
        if let Some(val) = env_map.get("PRIMARY_INTERFACE") {
            let trimmed = val.trim();
            options.primary_interface = (!trimmed.is_empty()).then(|| trimmed.to_string());
        }
        if let Some(val) = env_map.get("DEFAULT_FABRIC_LABEL") {
            options.default_fabric_label = normalize_fabric_label(val);
        }
        if let Some(val) = env_map.get("LOG_LEVEL") {
            options.log_level =
                LogLevelValue::parse(val).map_err(|err| CliError::InvalidValue {
                    flag: "LOG_LEVEL".to_string(),
                    reason: err.to_string(),
                })?;
        }
        if let Some(val) = env_map.get("LOG_FILE") {
            let path = PathBuf::from(val);
            validate_log_file_path(&path).map_err(|err| CliError::InvalidValue {
                flag: "LOG_FILE".to_string(),
                reason: err.to_string(),
            })?;
            options.log_file = Some(path);
        }
        if let Some(val) = env_map.get("BLUETOOTH_ADAPTER") {
            match parse_bluetooth_adapter_value(
                "BLUETOOTH_ADAPTER",
                Some(val.as_str()),
                allow_default_bluetooth_adapter,
            ) {
                Ok(parsed) => {
                    options.bluetooth_adapter = parsed;
                    pending_bt_id_required = false;
                }
                Err(CliError::BluetoothAdapterIdRequired(_)) => {
                    options.bluetooth_adapter = Some(0);
                    pending_bt_id_required = true;
                }
                Err(other) => return Err(other),
            }
        }
        if let Some(val) = env_map.get("BLE_PROXY") {
            options.ble_proxy = parse_bool_str(val)?;
        }
        if let Some(val) = env_map.get("ENABLE_TEST_NET_DCL") {
            options.enable_test_net_dcl = parse_bool_str(val)?;
        }
        if let Some(val) = env_map.get("DISABLE_OTA") {
            options.disable_ota = parse_bool_str(val)?;
        }
        if let Some(val) = env_map.get("OTA_PROVIDER_DIR") {
            let trimmed = val.trim();
            options.ota_provider_dir = (!trimmed.is_empty()).then(|| PathBuf::from(trimmed));
        }
        if let Some(val) = env_map.get("OTA_UPLOAD_MAX_IN_FLIGHT") {
            options.ota_upload_max_in_flight =
                parse_positive_usize("OTA_UPLOAD_MAX_IN_FLIGHT", val)?;
        }
        if let Some(val) = env_map.get("OTA_UPLOAD_MAX_SIZE_MB") {
            options.ota_upload_max_size_mb = parse_positive_u64("OTA_UPLOAD_MAX_SIZE_MB", val)?;
        }
        if let Some(val) = env_map.get("ENABLE_TIME_SYNC") {
            options.enable_time_sync = parse_bool_str(val)?;
        }
        if let Some(val) = env_map.get("DISABLE_DASHBOARD") {
            options.disable_dashboard = parse_bool_str(val)?;
        }
        if let Some(val) = env_map.get("PRODUCTION_MODE") {
            options.production_mode = parse_bool_str(val)?;
        }
        if let Some(val) = env_map.get("REVOCATION_SETS_DIR") {
            let trimmed = val.trim();
            options.revocation_sets_dir = (!trimmed.is_empty()).then(|| PathBuf::from(trimmed));
        }
        if let Some(val) = env_map.get("CERTIFICATES_DIR") {
            let trimmed = val.trim();
            options.certificates_dir = (!trimmed.is_empty()).then(|| PathBuf::from(trimmed));
        }
        if let Some(val) = env_map.get("DCL_URL") {
            let trimmed = val.trim();
            options.dcl_url = (!trimmed.is_empty()).then(|| trimmed.to_string());
        }
        if let Some(val) = env_map.get("DCL_TEST_URL") {
            let trimmed = val.trim();
            options.dcl_test_url = (!trimmed.is_empty()).then(|| trimmed.to_string());
        }
        if let Some(val) = env_map.get("DCL_OFFLINE") {
            options.dcl_offline = parse_bool_str(val)?;
        }
        if let Some(val) = env_map.get("DISABLE_DCL_SEED") {
            options.disable_dcl_seed = parse_bool_str(val)?;
        }
        if let Some(val) = env_map.get("DISABLE_THREAD_DIAGNOSTICS") {
            options.disable_thread_diagnostics = parse_bool_str(val)?;
        }
        if let Some(val) = env_map.get("THREAD_REST_PROBE_PORT") {
            options.thread_rest_probe_port = parse_non_zero_u16("THREAD_REST_PROBE_PORT", val)?;
        }
        if let Some(val) = env_map.get("CUSTOM_CLUSTER_POLL_INTERVAL") {
            options.custom_cluster_poll_interval =
                parse_poll_interval("CUSTOM_CLUSTER_POLL_INTERVAL", val)?;
        }
        if let Some(val) = env_map.get("DISABLE_AUTO_SUBSCRIPTION") {
            options.disable_auto_subscription = parse_bool_str(val)?;
        }
        if let Some(val) = env_map.get("WRITE_LEGACY_DATA") {
            options.write_legacy_data = parse_bool_str(val)?;
        }

        // Deprecated environment variables
        for (env_key, flag_name) in [
            ("LOG_LEVEL_SDK", "--log-level-sdk"),
            ("LOG_NODE_IDS", "--log-node-ids"),
            ("PAA_ROOT_CERT_DIR", "--paa-root-cert-dir"),
            (
                "DISABLE_SERVER_INTERACTIONS",
                "--disable-server-interactions",
            ),
        ] {
            if env_map.contains_key(env_key) {
                let warning = format_deprecated_warning(flag_name);
                eprintln!("{warning}");
                options.deprecated_warnings.push(warning);
            }
        }

        // 2. Parse CLI arguments (overriding env vars)
        let mut cli_listen_addresses: Option<Vec<String>> = None;

        while idx < raw_args.len() {
            let token = &raw_args[idx];
            idx += 1;

            let (flag, inline_val) = match token.split_once('=') {
                Some((f, v)) => (f, Some(v)),
                None => (token.as_str(), None),
            };

            match flag {
                "--storage-path" => {
                    let val = take_required_value(flag, inline_val, &raw_args, &mut idx)?;
                    options.storage_path = expand_tilde_path(&val, &env_map);
                }
                "--vendorid" | "--vendor-id" => {
                    let val = take_required_value(flag, inline_val, &raw_args, &mut idx)?;
                    options.vendor_id = parse_vendor_id(flag, &val)?;
                }
                "--fabricid" | "--fabric-id" => {
                    let val = take_required_value(flag, inline_val, &raw_args, &mut idx)?;
                    options.fabric_id = parse_fabric_id(flag, &val)?;
                }
                "--port" => {
                    let val = take_required_value(flag, inline_val, &raw_args, &mut idx)?;
                    options.port = parse_u16(flag, &val)?;
                }
                "--listen-address" => {
                    let val = take_required_value(flag, inline_val, &raw_args, &mut idx)?;
                    let list = cli_listen_addresses.get_or_insert_with(Vec::new);
                    let parts = split_comma_list(&val);
                    if parts.is_empty() {
                        list.push(val);
                    } else {
                        list.extend(parts);
                    }
                }
                "--primary-interface" => {
                    let val = take_required_value(flag, inline_val, &raw_args, &mut idx)?;
                    let trimmed = val.trim();
                    options.primary_interface = (!trimmed.is_empty()).then(|| trimmed.to_string());
                }
                "--default-fabric-label" => {
                    let val = take_required_value(flag, inline_val, &raw_args, &mut idx)?;
                    options.default_fabric_label = normalize_fabric_label(&val);
                }
                "--log-level" => {
                    let val = take_required_value(flag, inline_val, &raw_args, &mut idx)?;
                    options.log_level =
                        LogLevelValue::parse(&val).map_err(|err| CliError::InvalidValue {
                            flag: flag.to_string(),
                            reason: err.to_string(),
                        })?;
                }
                "--log-file" => {
                    let val = take_required_value(flag, inline_val, &raw_args, &mut idx)?;
                    let path = PathBuf::from(&val);
                    validate_log_file_path(&path).map_err(|err| CliError::InvalidValue {
                        flag: flag.to_string(),
                        reason: err.to_string(),
                    })?;
                    options.log_file = Some(path);
                }
                "--bluetooth-adapter" => {
                    let opt_val = take_optional_value(inline_val, &raw_args, &mut idx);
                    match parse_bluetooth_adapter_value(
                        flag,
                        opt_val.as_deref(),
                        allow_default_bluetooth_adapter,
                    ) {
                        Ok(parsed) => {
                            options.bluetooth_adapter = parsed;
                            pending_bt_id_required = false;
                        }
                        Err(CliError::BluetoothAdapterIdRequired(_)) => {
                            options.bluetooth_adapter = Some(0);
                            pending_bt_id_required = true;
                        }
                        Err(other) => return Err(other),
                    }
                }
                "--ble-proxy" => {
                    let opt_val = take_optional_value(inline_val, &raw_args, &mut idx);
                    options.ble_proxy = parse_bool_flag(opt_val.as_deref())?;
                }
                "--enable-test-net-dcl" => {
                    let opt_val = take_optional_value(inline_val, &raw_args, &mut idx);
                    options.enable_test_net_dcl = parse_bool_flag(opt_val.as_deref())?;
                }
                "--disable-ota" => {
                    let opt_val = take_optional_value(inline_val, &raw_args, &mut idx);
                    options.disable_ota = parse_bool_flag(opt_val.as_deref())?;
                }
                "--ota-provider-dir" => {
                    let val = take_required_value(flag, inline_val, &raw_args, &mut idx)?;
                    let trimmed = val.trim();
                    options.ota_provider_dir =
                        (!trimmed.is_empty()).then(|| PathBuf::from(trimmed));
                }
                "--ota-upload-max-in-flight" => {
                    let val = take_required_value(flag, inline_val, &raw_args, &mut idx)?;
                    options.ota_upload_max_in_flight = parse_positive_usize(flag, &val)?;
                }
                "--ota-upload-max-size-mb" => {
                    let val = take_required_value(flag, inline_val, &raw_args, &mut idx)?;
                    options.ota_upload_max_size_mb = parse_positive_u64(flag, &val)?;
                }
                "--enable-time-sync" => {
                    let opt_val = take_optional_value(inline_val, &raw_args, &mut idx);
                    options.enable_time_sync = parse_bool_flag(opt_val.as_deref())?;
                }
                "--disable-dashboard" => {
                    let opt_val = take_optional_value(inline_val, &raw_args, &mut idx);
                    options.disable_dashboard = parse_bool_flag(opt_val.as_deref())?;
                }
                "--production-mode" => {
                    let opt_val = take_optional_value(inline_val, &raw_args, &mut idx);
                    options.production_mode = parse_bool_flag(opt_val.as_deref())?;
                }
                "--revocation-sets-dir" => {
                    let val = take_required_value(flag, inline_val, &raw_args, &mut idx)?;
                    let trimmed = val.trim();
                    options.revocation_sets_dir =
                        (!trimmed.is_empty()).then(|| PathBuf::from(trimmed));
                }
                "--certificates-dir" => {
                    let val = take_required_value(flag, inline_val, &raw_args, &mut idx)?;
                    let trimmed = val.trim();
                    options.certificates_dir =
                        (!trimmed.is_empty()).then(|| PathBuf::from(trimmed));
                }
                "--dcl-url" => {
                    let val = take_required_value(flag, inline_val, &raw_args, &mut idx)?;
                    let trimmed = val.trim();
                    options.dcl_url = (!trimmed.is_empty()).then(|| trimmed.to_string());
                }
                "--dcl-test-url" => {
                    let val = take_required_value(flag, inline_val, &raw_args, &mut idx)?;
                    let trimmed = val.trim();
                    options.dcl_test_url = (!trimmed.is_empty()).then(|| trimmed.to_string());
                }
                "--dcl-offline" => {
                    let opt_val = take_optional_value(inline_val, &raw_args, &mut idx);
                    options.dcl_offline = parse_bool_flag(opt_val.as_deref())?;
                }
                "--disable-dcl-seed" => {
                    let opt_val = take_optional_value(inline_val, &raw_args, &mut idx);
                    options.disable_dcl_seed = parse_bool_flag(opt_val.as_deref())?;
                }
                "--disable-thread-diagnostics" => {
                    let opt_val = take_optional_value(inline_val, &raw_args, &mut idx);
                    options.disable_thread_diagnostics = parse_bool_flag(opt_val.as_deref())?;
                }
                "--thread-rest-probe-port" => {
                    let val = take_required_value(flag, inline_val, &raw_args, &mut idx)?;
                    options.thread_rest_probe_port = parse_non_zero_u16(flag, &val)?;
                }
                "--custom-cluster-poll-interval" => {
                    let val = take_required_value(flag, inline_val, &raw_args, &mut idx)?;
                    options.custom_cluster_poll_interval = parse_poll_interval(flag, &val)?;
                }
                "--disable-auto-subscription" => {
                    let opt_val = take_optional_value(inline_val, &raw_args, &mut idx);
                    options.disable_auto_subscription = parse_bool_flag(opt_val.as_deref())?;
                }
                "--write-legacy-data" => {
                    let opt_val = take_optional_value(inline_val, &raw_args, &mut idx);
                    options.write_legacy_data = parse_bool_flag(opt_val.as_deref())?;
                }
                "--log-level-sdk" | "--paa-root-cert-dir" => {
                    let _ignored = take_optional_value(inline_val, &raw_args, &mut idx);
                    let warning = format_deprecated_warning(flag);
                    eprintln!("{warning}");
                    options.deprecated_warnings.push(warning);
                }
                "--log-node-ids" => {
                    if inline_val.is_none() {
                        while idx < raw_args.len() && !raw_args[idx].starts_with('-') {
                            idx += 1;
                        }
                    }
                    let warning = format_deprecated_warning(flag);
                    eprintln!("{warning}");
                    options.deprecated_warnings.push(warning);
                }
                "--disable-server-interactions" => {
                    if inline_val.is_none()
                        && let Some(next) = raw_args.get(idx)
                        && !next.starts_with('-')
                        && parse_bool_str(next).is_ok()
                    {
                        idx += 1;
                    }
                    let warning = format_deprecated_warning(flag);
                    eprintln!("{warning}");
                    options.deprecated_warnings.push(warning);
                }
                other => {
                    return Err(CliError::UnknownFlag(other.to_string()));
                }
            }
        }

        if let Some(cli_addrs) = cli_listen_addresses {
            options.listen_address = cli_addrs;
        }

        if pending_bt_id_required && !options.ble_proxy {
            return Err(CliError::BluetoothAdapterIdRequired(
                BLUETOOTH_ADAPTER_ID_REQUIRED_MSG.to_string(),
            ));
        }

        options.validate()?;
        Ok(options)
    }

    /// Validate all cross-field and range invariants on [`CliOptions`].
    pub fn validate(&mut self) -> Result<(), CliError> {
        if self.storage_path.as_os_str().is_empty()
            || self.storage_path.to_string_lossy().trim().is_empty()
        {
            return Err(CliError::InvalidValue {
                flag: "--storage-path".to_string(),
                reason: "storage_path must not be empty".to_string(),
            });
        }
        if self.vendor_id == 0 {
            return Err(CliError::InvalidValue {
                flag: "--vendorid".to_string(),
                reason: "vendor_id must lie in 1..=65535".to_string(),
            });
        }
        if self.fabric_id == 0 {
            return Err(CliError::InvalidValue {
                flag: "--fabricid".to_string(),
                reason: "fabric_id must be >= 1".to_string(),
            });
        }
        if self.ota_upload_max_in_flight == 0 {
            return Err(CliError::InvalidValue {
                flag: "--ota-upload-max-in-flight".to_string(),
                reason: "must be >= 1".to_string(),
            });
        }
        if self.ota_upload_max_size_mb == 0 {
            return Err(CliError::InvalidValue {
                flag: "--ota-upload-max-size-mb".to_string(),
                reason: "must be >= 1".to_string(),
            });
        }
        if self.thread_rest_probe_port == 0 {
            return Err(CliError::InvalidValue {
                flag: "--thread-rest-probe-port".to_string(),
                reason: "port must lie in 1..=65535".to_string(),
            });
        }
        if !(MIN_CUSTOM_CLUSTER_POLL_INTERVAL..=MAX_CUSTOM_CLUSTER_POLL_INTERVAL)
            .contains(&self.custom_cluster_poll_interval)
        {
            return Err(CliError::InvalidValue {
                flag: "--custom-cluster-poll-interval".to_string(),
                reason: format!(
                    "must lie in {MIN_CUSTOM_CLUSTER_POLL_INTERVAL}..={MAX_CUSTOM_CLUSTER_POLL_INTERVAL} seconds"
                ),
            });
        }
        if let Some(log_file) = &self.log_file {
            validate_log_file_path(log_file).map_err(|err| CliError::InvalidValue {
                flag: "--log-file".to_string(),
                reason: err.to_string(),
            })?;
        }
        for entry in &self.listen_address {
            if !entry.split(',').any(|part| !part.trim().is_empty()) {
                return Err(CliError::InvalidListenAddress {
                    address: entry.clone(),
                    reason: "listen address must not be empty".to_string(),
                });
            }
        }
        if let Some(label) = self.default_fabric_label.take() {
            self.default_fabric_label = normalize_fabric_label(&label);
        }

        if self.dcl_offline && self.disable_dcl_seed {
            return Err(CliError::ConflictingFlags(
                DCL_OFFLINE_SEED_CONFLICT_MSG.to_string(),
            ));
        }

        if self.ble_proxy && self.bluetooth_adapter.is_some() {
            self.bluetooth_adapter = None;
            let warning = BLE_PROXY_ADAPTER_MUTUAL_EXCLUSION_WARNING.to_string();
            if !self.deprecated_warnings.contains(&warning) {
                eprintln!("{warning}");
                self.deprecated_warnings.push(warning);
            }
        }

        Ok(())
    }

    /// Return all recorded deprecation and flag precedence warnings.
    #[must_use]
    pub fn warnings(&self) -> &[String] {
        &self.deprecated_warnings
    }

    /// Return whether Bluetooth commissioning is enabled (either via `--ble-proxy` or `--bluetooth-adapter`).
    #[must_use]
    pub const fn bluetooth_enabled(&self) -> bool {
        self.ble_proxy || self.bluetooth_adapter.is_some()
    }

    /// Return the maximum OTA upload size in bytes (`ota_upload_max_size_mb * 1024 * 1024`).
    #[must_use]
    pub const fn ota_upload_max_size_bytes(&self) -> u64 {
        self.ota_upload_max_size_mb.saturating_mul(1024 * 1024)
    }

    /// Resolve `--listen-address` entries into deduplicated [`ResolvedBindTarget`]s using the host's
    /// network interfaces (`/proc/net/if_inet6` and `ip -o addr show`).
    pub fn resolve_bind_targets(&self) -> Result<Vec<ResolvedBindTarget>, CliError> {
        let interfaces = discover_host_network_interfaces();
        self.resolve_bind_targets_with_interfaces(&interfaces)
    }

    /// Resolve `--listen-address` entries into deduplicated [`ResolvedBindTarget`]s using an explicit
    /// network interface table (for deterministic testing).
    pub fn resolve_bind_targets_with_interfaces(
        &self,
        interfaces: &[NetworkInterfaceInfo],
    ) -> Result<Vec<ResolvedBindTarget>, CliError> {
        resolve_listen_addresses(&self.listen_address, self.port, interfaces)
    }

    /// Render the `--help` output for `matter-server` (omitting hidden `--log-level-sdk`).
    #[must_use]
    pub fn help_text() -> String {
        format!(
            "{BINARY_NAME} - {BINARY_DESCRIPTION}\n\n\
             Options:\n  \
               --storage-path <path>                  Storage path (env: STORAGE_PATH, default: ~/{DEFAULT_STORAGE_DIR_NAME})\n  \
               --vendorid <id>                        Vendor ID (env: VENDOR_ID, default: {DEFAULT_VENDOR_ID:#x})\n  \
               --fabricid <id>                        Fabric ID (env: FABRIC_ID, default: {DEFAULT_FABRIC_ID})\n  \
               --port <port>                          Listen port (env: PORT, default: {DEFAULT_PORT})\n  \
               --listen-address <address>             Listen address, interface, or Unix socket (env: LISTEN_ADDRESS)\n  \
               --primary-interface <interface>        Primary mDNS network interface (env: PRIMARY_INTERFACE)\n  \
               --default-fabric-label <label>         Locked default fabric label (env: DEFAULT_FABRIC_LABEL)\n  \
               --log-level <level>                    Log level (env: LOG_LEVEL, default: {DEFAULT_LOG_LEVEL})\n  \
               --log-file <path>                      Rotating log file path (env: LOG_FILE)\n  \
               --bluetooth-adapter [id]               Bluetooth HCI adapter ID (env: BLUETOOTH_ADAPTER)\n  \
               --ble-proxy [value]                    Enable WebSocket BLE Proxy (env: BLE_PROXY)\n  \
               --enable-test-net-dcl [value]          Enable TestNet DCL (env: ENABLE_TEST_NET_DCL)\n  \
               --disable-ota [value]                  Disable OTA updates (env: DISABLE_OTA)\n  \
               --ota-provider-dir <path>              Local OTA provider directory (env: OTA_PROVIDER_DIR)\n  \
               --ota-upload-max-in-flight <count>     Max concurrent OTA uploads (env: OTA_UPLOAD_MAX_IN_FLIGHT, default: {DEFAULT_OTA_UPLOAD_MAX_IN_FLIGHT})\n  \
               --ota-upload-max-size-mb <size>        Max OTA upload size in MiB (env: OTA_UPLOAD_MAX_SIZE_MB, default: {DEFAULT_OTA_UPLOAD_MAX_SIZE_MB})\n  \
               --enable-time-sync [value]             Enable automatic TimeSynchronization (env: ENABLE_TIME_SYNC)\n  \
               --disable-dashboard [value]            Disable web dashboard (env: DISABLE_DASHBOARD)\n  \
               --production-mode [value]              Enable dashboard production mode (env: PRODUCTION_MODE)\n  \
               --revocation-sets-dir <path>           Revocation sets directory (env: REVOCATION_SETS_DIR)\n  \
               --certificates-dir <path>              PAA certificates directory (env: CERTIFICATES_DIR)\n  \
               --dcl-url <url>                        Custom MainNet DCL URL (env: DCL_URL)\n  \
               --dcl-test-url <url>                   Custom TestNet DCL URL (env: DCL_TEST_URL)\n  \
               --dcl-offline [value]                  Never contact network DCL (env: DCL_OFFLINE)\n  \
               --disable-dcl-seed [value]             Disable bundled DCL seed (env: DISABLE_DCL_SEED)\n  \
               --disable-thread-diagnostics [value]   Disable Thread diagnostics (env: DISABLE_THREAD_DIAGNOSTICS)\n  \
               --thread-rest-probe-port <port>        OTBR REST probe port (env: THREAD_REST_PROBE_PORT, default: {DEFAULT_THREAD_REST_PROBE_PORT})\n  \
               --custom-cluster-poll-interval <secs>  Custom cluster poll interval (env: CUSTOM_CLUSTER_POLL_INTERVAL, default: {DEFAULT_CUSTOM_CLUSTER_POLL_INTERVAL})\n  \
               --disable-auto-subscription [value]    Disable automatic node subscriptions (env: DISABLE_AUTO_SUBSCRIPTION)\n"
        )
    }
}

fn take_required_value(
    flag: &str,
    inline_val: Option<&str>,
    raw_args: &[String],
    idx: &mut usize,
) -> Result<String, CliError> {
    if let Some(v) = inline_val {
        return Ok(v.to_string());
    }
    if let Some(next) = raw_args.get(*idx)
        && !next.starts_with("--")
    {
        *idx += 1;
        return Ok(next.clone());
    }
    Err(CliError::MissingValue(flag.to_string()))
}

fn take_optional_value(
    inline_val: Option<&str>,
    raw_args: &[String],
    idx: &mut usize,
) -> Option<String> {
    if let Some(v) = inline_val {
        return Some(v.to_string());
    }
    if let Some(next) = raw_args.get(*idx)
        && !next.starts_with('-')
    {
        *idx += 1;
        return Some(next.clone());
    }
    None
}

fn expand_tilde_path(raw: &str, env_map: &BTreeMap<String, String>) -> PathBuf {
    let trimmed = raw.trim();
    if (trimmed == "~" || trimmed.starts_with("~/"))
        && let Some(home) = env_map
            .get("HOME")
            .or_else(|| env_map.get("USERPROFILE"))
            .cloned()
            .or_else(|| std::env::var("HOME").ok())
    {
        let home_trimmed = home.trim();
        if !home_trimmed.is_empty() {
            if trimmed == "~" {
                return PathBuf::from(home_trimmed);
            }
            return PathBuf::from(home_trimmed).join(&trimmed[2..]);
        }
    }
    PathBuf::from(trimmed)
}

fn normalize_fabric_label(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let truncated: String = trimmed
        .chars()
        .take(MAX_DEFAULT_FABRIC_LABEL_CHARS)
        .collect();
    Some(truncated)
}

fn split_comma_list(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .collect()
}

fn parse_vendor_id(flag: &str, raw: &str) -> Result<u16, CliError> {
    let trimmed = raw.trim();
    let parsed = if let Some(hex_part) = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
    {
        u16::from_str_radix(hex_part, 16)
    } else {
        trimmed.parse::<u16>()
    }
    .map_err(|_| CliError::InvalidValue {
        flag: flag.to_string(),
        reason: format!("invalid vendor ID `{raw}` (expected 1..=0xFFFF)"),
    })?;

    if parsed == 0 {
        return Err(CliError::InvalidValue {
            flag: flag.to_string(),
            reason: "vendor ID must not be 0".to_string(),
        });
    }
    Ok(parsed)
}

fn parse_fabric_id(flag: &str, raw: &str) -> Result<u64, CliError> {
    let trimmed = raw.trim();
    let parsed = if let Some(hex_part) = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
    {
        u64::from_str_radix(hex_part, 16)
    } else {
        trimmed.parse::<u64>()
    }
    .map_err(|_| CliError::InvalidValue {
        flag: flag.to_string(),
        reason: format!("invalid fabric ID `{raw}` (expected >= 1)"),
    })?;

    if parsed == 0 {
        return Err(CliError::InvalidValue {
            flag: flag.to_string(),
            reason: "fabric ID must be >= 1".to_string(),
        });
    }
    Ok(parsed)
}

fn parse_u16(flag: &str, raw: &str) -> Result<u16, CliError> {
    raw.trim()
        .parse::<u16>()
        .map_err(|_| CliError::InvalidValue {
            flag: flag.to_string(),
            reason: format!("invalid 16-bit integer `{raw}`"),
        })
}

fn parse_non_zero_u16(flag: &str, raw: &str) -> Result<u16, CliError> {
    let val = parse_u16(flag, raw)?;
    if val == 0 {
        return Err(CliError::InvalidValue {
            flag: flag.to_string(),
            reason: "port must be in 1..=65535".to_string(),
        });
    }
    Ok(val)
}

fn parse_positive_usize(flag: &str, raw: &str) -> Result<usize, CliError> {
    let val = raw
        .trim()
        .parse::<usize>()
        .map_err(|_| CliError::InvalidValue {
            flag: flag.to_string(),
            reason: format!("invalid positive integer `{raw}`"),
        })?;
    if val == 0 {
        return Err(CliError::InvalidValue {
            flag: flag.to_string(),
            reason: "value must be >= 1".to_string(),
        });
    }
    Ok(val)
}

fn parse_positive_u64(flag: &str, raw: &str) -> Result<u64, CliError> {
    let val = raw
        .trim()
        .parse::<u64>()
        .map_err(|_| CliError::InvalidValue {
            flag: flag.to_string(),
            reason: format!("invalid positive integer `{raw}`"),
        })?;
    if val == 0 {
        return Err(CliError::InvalidValue {
            flag: flag.to_string(),
            reason: "value must be >= 1".to_string(),
        });
    }
    Ok(val)
}

fn parse_poll_interval(flag: &str, raw: &str) -> Result<u64, CliError> {
    let val = raw
        .trim()
        .parse::<u64>()
        .map_err(|_| CliError::InvalidValue {
            flag: flag.to_string(),
            reason: format!("invalid integer `{raw}`"),
        })?;
    if !(MIN_CUSTOM_CLUSTER_POLL_INTERVAL..=MAX_CUSTOM_CLUSTER_POLL_INTERVAL).contains(&val) {
        return Err(CliError::InvalidValue {
            flag: flag.to_string(),
            reason: format!(
                "poll interval {val} must lie in {MIN_CUSTOM_CLUSTER_POLL_INTERVAL}..={MAX_CUSTOM_CLUSTER_POLL_INTERVAL}"
            ),
        });
    }
    Ok(val)
}

fn parse_bluetooth_adapter_value(
    flag: &str,
    raw: Option<&str>,
    allow_default_adapter: bool,
) -> Result<Option<u16>, CliError> {
    let Some(val) = raw else {
        if allow_default_adapter {
            return Ok(Some(0));
        }
        return Err(CliError::BluetoothAdapterIdRequired(
            BLUETOOTH_ADAPTER_ID_REQUIRED_MSG.to_string(),
        ));
    };

    let trimmed = val.trim();
    if let Ok(adapter_id) = trimmed.parse::<u16>() {
        return Ok(Some(adapter_id));
    }

    let lower = trimmed.to_ascii_lowercase();
    match lower.as_str() {
        "" | "true" | "yes" | "on" => {
            if allow_default_adapter {
                Ok(Some(0))
            } else {
                Err(CliError::BluetoothAdapterIdRequired(
                    BLUETOOTH_ADAPTER_ID_REQUIRED_MSG.to_string(),
                ))
            }
        }
        "false" | "no" | "off" => Ok(None),
        _ => Err(CliError::InvalidValue {
            flag: flag.to_string(),
            reason: format!("expected HCI adapter ID (e.g. 0) or boolean, got `{val}`"),
        }),
    }
}

/// Check whether an IPv6 address is in the link-local `fe80::/10` range (`fe80`..=`febf`).
#[must_use]
pub const fn is_ipv6_link_local(addr: &Ipv6Addr) -> bool {
    (addr.segments()[0] & 0xffc0) == 0xfe80
}

/// Resolve `--listen-address` entries into deduplicated [`ResolvedBindTarget`]s preserving first-seen order.
pub fn resolve_listen_addresses<S: AsRef<str>>(
    entries: &[S],
    port: u16,
    interfaces: &[NetworkInterfaceInfo],
) -> Result<Vec<ResolvedBindTarget>, CliError> {
    let mut out = Vec::new();

    for raw_entry in entries {
        for part in raw_entry.as_ref().split(',') {
            let entry = part.trim();
            if entry.is_empty() {
                continue;
            }

            if entry.starts_with('/') {
                push_unique(&mut out, ResolvedBindTarget::Unix(PathBuf::from(entry)));
                continue;
            }

            if let Some(iface) = interfaces.iter().find(|i| i.name == entry) {
                if iface.ipv4_addrs.is_empty() && iface.ipv6_addrs.is_empty() {
                    return Err(CliError::InterfaceHasNoAddresses(entry.to_string()));
                }
                for v4 in &iface.ipv4_addrs {
                    push_unique(
                        &mut out,
                        ResolvedBindTarget::Tcp(SocketAddr::V4(SocketAddrV4::new(*v4, port))),
                    );
                }
                for v6 in &iface.ipv6_addrs {
                    let scope_id = if is_ipv6_link_local(v6) {
                        iface.scope_id
                    } else {
                        0
                    };
                    push_unique(
                        &mut out,
                        ResolvedBindTarget::Tcp(SocketAddr::V6(SocketAddrV6::new(
                            *v6, port, 0, scope_id,
                        ))),
                    );
                }
                continue;
            }

            if let Some(target) = try_parse_scoped_ipv6(entry, port, interfaces)? {
                push_unique(&mut out, ResolvedBindTarget::Tcp(target));
                continue;
            }

            if let Ok(ip) = entry.parse::<IpAddr>() {
                let sock = match ip {
                    IpAddr::V4(v4) => SocketAddr::V4(SocketAddrV4::new(v4, port)),
                    IpAddr::V6(v6) => SocketAddr::V6(SocketAddrV6::new(v6, port, 0, 0)),
                };
                push_unique(&mut out, ResolvedBindTarget::Tcp(sock));
                continue;
            }

            if let Ok(sock) = entry.parse::<SocketAddr>() {
                push_unique(&mut out, ResolvedBindTarget::Tcp(sock));
                continue;
            }

            return Err(CliError::InvalidListenAddress {
                address: entry.to_string(),
                reason: "not a valid IP address, scoped IPv6 address, known network interface, or absolute Unix socket path".to_string(),
            });
        }
    }

    if !entries.is_empty() && out.is_empty() {
        let first = entries
            .first()
            .map(|s| s.as_ref().to_string())
            .unwrap_or_default();
        return Err(CliError::InvalidListenAddress {
            address: first,
            reason: "listen address must not be empty".to_string(),
        });
    }

    Ok(out)
}

fn push_unique(out: &mut Vec<ResolvedBindTarget>, target: ResolvedBindTarget) {
    if !out.contains(&target) {
        out.push(target);
    }
}

fn try_parse_scoped_ipv6(
    entry: &str,
    default_port: u16,
    interfaces: &[NetworkInterfaceInfo],
) -> Result<Option<SocketAddr>, CliError> {
    if !entry.contains('%') {
        return Ok(None);
    }

    let (addr_and_zone, target_port) = if let Some(bracketed) = entry.strip_prefix('[') {
        if let Some((inside, rest)) = bracketed.split_once(']') {
            let port = if let Some(port_str) = rest.strip_prefix(':') {
                port_str
                    .parse::<u16>()
                    .map_err(|_| CliError::InvalidListenAddress {
                        address: entry.to_string(),
                        reason: format!("invalid port `{port_str}`"),
                    })?
            } else if rest.is_empty() {
                default_port
            } else {
                return Err(CliError::InvalidListenAddress {
                    address: entry.to_string(),
                    reason: "malformed bracketed IPv6 address".to_string(),
                });
            };
            (inside, port)
        } else {
            return Err(CliError::InvalidListenAddress {
                address: entry.to_string(),
                reason: "missing closing `]` in IPv6 address".to_string(),
            });
        }
    } else {
        (entry, default_port)
    };

    let Some((addr_str, zone_str)) = addr_and_zone.split_once('%') else {
        return Ok(None);
    };
    if zone_str.is_empty() {
        return Err(CliError::InvalidListenAddress {
            address: entry.to_string(),
            reason: "empty IPv6 scope zone after `%`".to_string(),
        });
    }

    let v6 = addr_str
        .parse::<Ipv6Addr>()
        .map_err(|_| CliError::InvalidListenAddress {
            address: entry.to_string(),
            reason: format!("invalid IPv6 address `{addr_str}`"),
        })?;

    let scope_id = if let Ok(id) = zone_str.parse::<u32>() {
        id
    } else if let Some(iface) = interfaces.iter().find(|i| i.name == zone_str) {
        iface.scope_id
    } else if let Some(sys_idx) = read_sysfs_ifindex(zone_str) {
        sys_idx
    } else {
        return Err(CliError::InvalidListenAddress {
            address: entry.to_string(),
            reason: format!("unknown IPv6 scope interface `{zone_str}`"),
        });
    };

    if scope_id == 0 {
        return Err(CliError::InvalidListenAddress {
            address: entry.to_string(),
            reason: format!("IPv6 scope ID for `{zone_str}` resolved to 0"),
        });
    }

    Ok(Some(SocketAddr::V6(SocketAddrV6::new(
        v6,
        target_port,
        0,
        scope_id,
    ))))
}

/// Discover host network interfaces by combining `/proc/net/if_inet6`, `ip -o addr show`, `/sys/class/net`,
/// and a portable `ifconfig` fallback (for macOS/BSD or environments without `iproute2`).
#[must_use]
pub fn discover_host_network_interfaces() -> Vec<NetworkInterfaceInfo> {
    let mut map: BTreeMap<String, NetworkInterfaceInfo> = BTreeMap::new();

    if let Ok(entries) = fs::read_dir("/sys/class/net") {
        for entry in entries.flatten() {
            if let Some(name) = entry.file_name().to_str() {
                let scope_id = read_sysfs_ifindex(name).unwrap_or(0);
                map.entry(name.to_string())
                    .or_insert_with(|| NetworkInterfaceInfo {
                        name: name.to_string(),
                        scope_id,
                        ipv4_addrs: Vec::new(),
                        ipv6_addrs: Vec::new(),
                    });
            }
        }
    }

    if let Ok(output) = Command::new("ip").args(["-o", "addr", "show"]).output()
        && output.status.success()
    {
        let stdout = String::from_utf8_lossy(&output.stdout);
        merge_ip_o_addr_output(&mut map, &stdout);
    }

    if let Ok(inet6_content) = fs::read_to_string("/proc/net/if_inet6") {
        merge_proc_if_inet6(&mut map, &inet6_content);
    }

    let has_addresses = map
        .values()
        .any(|iface| !iface.ipv4_addrs.is_empty() || !iface.ipv6_addrs.is_empty());
    if (map.is_empty() || !has_addresses)
        && let Ok(output) = Command::new("ifconfig").output()
        && output.status.success()
    {
        let stdout = String::from_utf8_lossy(&output.stdout);
        merge_ifconfig_output(&mut map, &stdout);
    }

    map.into_values().collect()
}

/// Parse `/proc/net/if_inet6` lines into `NetworkInterfaceInfo` entries.
pub fn merge_proc_if_inet6(map: &mut BTreeMap<String, NetworkInterfaceInfo>, content: &str) {
    for line in content.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() < 6 {
            continue;
        }
        let hex_ip = parts[0];
        let hex_ifindex = parts[1];
        let ifname = parts[5];

        if hex_ip.len() != 32 {
            continue;
        }
        let Ok(raw_ip) = u128::from_str_radix(hex_ip, 16) else {
            continue;
        };
        let Ok(ifindex) = u32::from_str_radix(hex_ifindex, 16) else {
            continue;
        };
        let v6 = Ipv6Addr::from(raw_ip);

        let entry = map
            .entry(ifname.to_string())
            .or_insert_with(|| NetworkInterfaceInfo {
                name: ifname.to_string(),
                scope_id: ifindex,
                ipv4_addrs: Vec::new(),
                ipv6_addrs: Vec::new(),
            });
        if entry.scope_id == 0 {
            entry.scope_id = ifindex;
        }
        if !entry.ipv6_addrs.contains(&v6) {
            entry.ipv6_addrs.push(v6);
        }
    }
}

/// Parse `ip -o addr show` output into `NetworkInterfaceInfo` entries.
pub fn merge_ip_o_addr_output(map: &mut BTreeMap<String, NetworkInterfaceInfo>, content: &str) {
    for line in content.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() < 4 {
            continue;
        }
        let idx_str = parts[0].trim_end_matches(':');
        let Ok(scope_id) = idx_str.parse::<u32>() else {
            continue;
        };
        let raw_name = parts[1].trim_end_matches(':');
        let ifname = raw_name.split('@').next().unwrap_or(raw_name);
        let family = parts[2];
        let cidr = parts[3];
        let ip_str = cidr.split('/').next().unwrap_or(cidr);

        let entry = map
            .entry(ifname.to_string())
            .or_insert_with(|| NetworkInterfaceInfo {
                name: ifname.to_string(),
                scope_id,
                ipv4_addrs: Vec::new(),
                ipv6_addrs: Vec::new(),
            });
        if entry.scope_id == 0 {
            entry.scope_id = scope_id;
        }

        match family {
            "inet" => {
                if let Ok(v4) = ip_str.parse::<Ipv4Addr>()
                    && !entry.ipv4_addrs.contains(&v4)
                {
                    entry.ipv4_addrs.push(v4);
                }
            }
            "inet6" => {
                if let Ok(v6) = ip_str.parse::<Ipv6Addr>()
                    && !entry.ipv6_addrs.contains(&v6)
                {
                    entry.ipv6_addrs.push(v6);
                }
            }
            _ => {}
        }
    }
}

/// Parse portable `ifconfig` output (macOS, BSD, and Linux net-tools) into `NetworkInterfaceInfo` entries.
pub fn merge_ifconfig_output(map: &mut BTreeMap<String, NetworkInterfaceInfo>, content: &str) {
    let mut current_ifname: Option<String> = None;
    let mut next_ordinal_scope_id: u32 = u32::try_from(map.len()).unwrap_or(0).saturating_add(1);

    for line in content.lines() {
        if line.trim().is_empty() {
            continue;
        }

        let tokens: Vec<&str> = line.split_whitespace().collect();
        let Some(&first) = tokens.first() else {
            continue;
        };

        let starts_with_ws = line.chars().next().is_some_and(char::is_whitespace);
        let is_body_keyword = matches!(
            first,
            "inet"
                | "inet6"
                | "ether"
                | "lladdr"
                | "options"
                | "media:"
                | "status:"
                | "nd6"
                | "RX"
                | "TX"
                | "UP"
                | " collisions:"
        ) || first.starts_with("options=");

        if !starts_with_ws && !is_body_keyword {
            let raw_name = first.trim_end_matches(':');
            let ifname = raw_name.split('@').next().unwrap_or(raw_name);
            if ifname.is_empty() {
                continue;
            }

            let mut explicit_index: Option<u32> = None;
            for pair in tokens.windows(2) {
                if pair[0] == "index"
                    && let Ok(idx) = pair[1].parse::<u32>()
                    && idx > 0
                {
                    explicit_index = Some(idx);
                }
            }

            let assigned_scope = explicit_index.unwrap_or_else(|| {
                let id = next_ordinal_scope_id;
                next_ordinal_scope_id = next_ordinal_scope_id.saturating_add(1);
                id
            });

            let entry = map
                .entry(ifname.to_string())
                .or_insert_with(|| NetworkInterfaceInfo {
                    name: ifname.to_string(),
                    scope_id: assigned_scope,
                    ipv4_addrs: Vec::new(),
                    ipv6_addrs: Vec::new(),
                });
            if let Some(exp_idx) = explicit_index {
                entry.scope_id = exp_idx;
            } else if entry.scope_id == 0 {
                entry.scope_id = assigned_scope;
            }

            current_ifname = Some(ifname.to_string());
            continue;
        }

        let Some(ref ifname) = current_ifname else {
            continue;
        };
        let family = first;

        match family {
            "inet" => {
                let raw_ip_token = match tokens.get(1) {
                    Some(&"addr:") => tokens.get(2).copied(),
                    Some(tok) => Some(tok.strip_prefix("addr:").unwrap_or(tok)),
                    None => None,
                };
                let Some(raw_ip_token) = raw_ip_token else {
                    continue;
                };
                let ip_candidate = raw_ip_token.split('/').next().unwrap_or(raw_ip_token);
                if let Ok(v4) = ip_candidate.parse::<Ipv4Addr>()
                    && let Some(entry) = map.get_mut(ifname)
                    && !entry.ipv4_addrs.contains(&v4)
                {
                    entry.ipv4_addrs.push(v4);
                }
            }
            "inet6" => {
                let raw_ip_token = match tokens.get(1) {
                    Some(&"addr:") => tokens.get(2).copied(),
                    Some(tok) => Some(tok.strip_prefix("addr:").unwrap_or(tok)),
                    None => None,
                };
                let Some(raw_ip_token) = raw_ip_token else {
                    continue;
                };
                let without_cidr = raw_ip_token.split('/').next().unwrap_or(raw_ip_token);
                let without_zone = without_cidr.split('%').next().unwrap_or(without_cidr);

                let mut explicit_scope_id: Option<u32> = None;
                for pair in tokens.windows(2) {
                    if pair[0] == "scopeid" && !pair[1].contains('<') {
                        let raw_scope = pair[1]
                            .strip_prefix("0x")
                            .or_else(|| pair[1].strip_prefix("0X"));
                        let parsed_scope = match raw_scope {
                            Some(hex_str) => u32::from_str_radix(hex_str, 16).ok(),
                            None => pair[1].parse::<u32>().ok(),
                        };
                        if let Some(sid) = parsed_scope
                            && sid > 0
                        {
                            explicit_scope_id = Some(sid);
                        }
                    }
                }

                if let Ok(v6) = without_zone.parse::<Ipv6Addr>()
                    && let Some(entry) = map.get_mut(ifname)
                {
                    if let Some(sid) = explicit_scope_id {
                        entry.scope_id = sid;
                    }
                    if !entry.ipv6_addrs.contains(&v6) {
                        entry.ipv6_addrs.push(v6);
                    }
                }
            }
            _ => {}
        }
    }
}

fn read_sysfs_ifindex(ifname: &str) -> Option<u32> {
    if ifname.contains('/') || ifname.contains('\0') || ifname == "." || ifname == ".." {
        return None;
    }
    let path = Path::new("/sys/class/net").join(ifname).join("ifindex");
    let text = fs::read_to_string(path).ok()?;
    text.trim().parse::<u32>().ok()
}

/// Prepare a Unix domain socket path prior to `UnixListener::bind`:
/// - If `path` does not exist, returns `Ok(())`.
/// - If `path` exists and is a Unix domain socket whose `UnixStream::connect(path)` fails with
///   `ErrorKind::ConnectionRefused` (`ECONNREFUSED`), removes the stale socket file and returns `Ok(())`.
/// - If `connect(path)` succeeds (an active server is listening) or `path` is not a socket file,
///   leaves the file untouched and returns `Err(CliError::UnixSocketInUse(path))`.
pub fn prepare_unix_socket_path(path: impl AsRef<Path>) -> Result<(), CliError> {
    let path = path.as_ref();
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(CliError::Io(err.to_string())),
    };

    #[cfg(unix)]
    {
        use std::os::unix::fs::FileTypeExt as _;
        use std::os::unix::net::UnixStream;

        if !meta.file_type().is_socket() {
            return Err(CliError::UnixSocketInUse(path.to_path_buf()));
        }

        match UnixStream::connect(path) {
            Ok(_active_stream) => Err(CliError::UnixSocketInUse(path.to_path_buf())),
            Err(err) if err.kind() == std::io::ErrorKind::ConnectionRefused => {
                fs::remove_file(path).map_err(|e| CliError::Io(e.to_string()))?;
                Ok(())
            }
            Err(_) => Err(CliError::UnixSocketInUse(path.to_path_buf())),
        }
    }

    #[cfg(not(unix))]
    {
        let _meta = meta;
        Err(CliError::UnixSocketInUse(path.to_path_buf()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_options_try_new_and_rejects_empty_or_whitespace_storage_path() {
        let mut opts = CliOptions::try_new().unwrap_or_else(|e| panic!("try_new failed: {e}"));
        assert!(!opts.storage_path.as_os_str().is_empty());

        opts.storage_path = PathBuf::new();
        assert_eq!(
            opts.validate(),
            Err(CliError::InvalidValue {
                flag: "--storage-path".to_string(),
                reason: "storage_path must not be empty".to_string(),
            })
        );

        opts.storage_path = PathBuf::from("   ");
        assert_eq!(
            opts.validate(),
            Err(CliError::InvalidValue {
                flag: "--storage-path".to_string(),
                reason: "storage_path must not be empty".to_string(),
            })
        );
    }
}
