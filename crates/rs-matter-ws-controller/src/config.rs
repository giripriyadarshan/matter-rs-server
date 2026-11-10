//! Server configuration storage (`ServerIdResolver`, `ConfigStorage`, `ServerConfigRecord`, `NamedCredentialEntry`).

use std::collections::BTreeSet;
use std::fmt;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use rs_matter_controller::domain::{
    MAX_OPERATIONAL_NODE_ID, MIN_OPERATIONAL_NODE_ID, is_valid_operational_node_id,
};
use rs_matter_controller::error::SealError;
use rs_matter_controller::seal::{PlaintextSeal, SealedSecret, SecretSeal};

/// Default fabric label when none is configured.
pub const DEFAULT_FABRIC_LABEL: &str = "Home";

/// Legacy default fabric label used by Python Matter Server and `matterjs-server`.
pub const LEGACY_DEFAULT_FABRIC_LABEL: &str = "HomeAssistant";

/// Default legacy single-fabric server storage identifier.
pub const DEFAULT_SERVER_ID: &str = "server";

/// Maximum UTF-8 character length for a Matter `fabric_label` (32 characters per Matter Spec and `ADR-0003`).
pub const MAX_FABRIC_LABEL_CHARS: usize = 32;

/// Legacy alias for [`MAX_FABRIC_LABEL_CHARS`].
pub const MAX_FABRIC_LABEL_BYTES: usize = MAX_FABRIC_LABEL_CHARS;

/// Maximum byte length for a Wi-Fi SSID per Matter Core Specification Section 11.8.
pub const MAX_WIFI_SSID_BYTES: usize = 32;

/// Maximum byte length for Wi-Fi credentials per Matter Core Specification Section 11.8.
pub const MAX_WIFI_CREDENTIALS_BYTES: usize = 64;

/// Maximum byte length for a Thread Operational Dataset TLV per Matter Core Specification Section 11.8.
pub const MAX_THREAD_DATASET_BYTES: usize = 254;

/// Domain-separated AAD context for sealing default and named Wi-Fi credentials at rest.
pub const AAD_CONFIG_WIFI_CREDENTIALS: &str = "matter-rs:config:wifi-credentials:v1";

/// Domain-separated AAD context for sealing default and named Thread operational datasets at rest.
pub const AAD_CONFIG_THREAD_DATASET: &str = "matter-rs:config:thread-dataset:v1";

/// Reserved credential profile identifiers rejected for named profiles (case-insensitive).
pub const RESERVED_CREDENTIAL_IDS: [&str; 2] = ["default", "delete"];

/// Typed errors returned by `ServerIdResolver`, `ServerConfigRecord`, `NamedCredentialEntry`, and `ConfigStorage`.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ConfigStorageError {
    #[error("config storage I/O error: {0}")]
    Io(String),

    #[error("config storage JSON serialization/deserialization error: {0}")]
    Codec(String),

    #[error("invalid fabric_label: {0}")]
    InvalidFabricLabel(String),

    #[error("invalid operational next_node_id 0x{0:016X}: must lie in operational range")]
    InvalidNextNodeId(u64),

    #[error("operational Node ID space exhausted")]
    NodeIdExhausted,

    #[error("invalid credential profile id `{0}`: must not be empty")]
    EmptyCredentialId(String),

    #[error("reserved credential profile id `{0}`: `default` and `delete` are reserved")]
    ReservedCredentialId(String),

    #[error("duplicate credential profile id `{0}` (case-insensitive collision)")]
    DuplicateCredentialId(String),

    #[error("invalid Wi-Fi SSID `{0}`: byte length must lie in 1..=32")]
    InvalidWifiSsid(String),

    #[error("invalid Wi-Fi credentials: {0}")]
    InvalidWifiCredentials(String),

    #[error("invalid Thread operational dataset: {0}")]
    InvalidThreadDataset(String),

    #[error("invalid NamedCredentialEntry `{0}`: must specify either Wi-Fi or Thread credentials")]
    InvalidNamedCredentialShape(String),

    #[error("secret seal error in ConfigStorage: {0}")]
    Seal(#[from] SealError),

    #[error(
        "stored {credential} cannot be unsealed with the current `seal-master.key` ({source}); restore the original `seal-master.key`, or set or remove the credential"
    )]
    UnreadableCredential {
        credential: StoredCredential,
        source: SealError,
    },

    #[error("invalid ConfigStorageSnapshot: {0}")]
    InvalidSnapshot(String),
}

/// A stored default or named Wi-Fi or Thread credential profile.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum StoredCredential {
    DefaultWifi,
    NamedWifi(String),
    DefaultThread,
    NamedThread(String),
}

impl fmt::Display for StoredCredential {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DefaultWifi => f.write_str("default Wi-Fi credentials"),
            Self::NamedWifi(id) => write!(f, "Wi-Fi credentials `{id}`"),
            Self::DefaultThread => f.write_str("default Thread dataset"),
            Self::NamedThread(id) => write!(f, "Thread dataset `{id}`"),
        }
    }
}

/// Truncate a UTF-8 string to at most `max_chars` Unicode scalar values (`char`s).
#[must_use]
pub fn truncate_utf8_chars(input: &str, max_chars: usize) -> &str {
    match input.char_indices().nth(max_chars) {
        Some((byte_idx, _)) => &input[..byte_idx],
        None => input,
    }
}

/// Truncate a UTF-8 string to at most `max_chars` UTF-8 characters at a valid character boundary.
#[must_use]
pub fn truncate_utf8_bytes(input: &str, max_chars: usize) -> &str {
    truncate_utf8_chars(input, max_chars)
}

fn is_valid_next_node_id_cursor(node_id: u64) -> bool {
    is_valid_operational_node_id(node_id) || node_id == MAX_OPERATIONAL_NODE_ID.saturating_add(1)
}

fn is_reserved_credential_id(id: &str) -> bool {
    let trimmed = id.trim();
    RESERVED_CREDENTIAL_IDS
        .iter()
        .any(|reserved| trimmed.eq_ignore_ascii_case(reserved))
}

/// Parsed MeshCoP metadata extracted from a hex-encoded Thread Operational Dataset TLV.
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThreadDatasetMetadata {
    pub raw_bytes: Vec<u8>,
    pub network_name: Option<String>,
    pub ext_pan_id: Option<String>,
    pub pskc: Option<[u8; 16]>,
    pub network_key: Option<[u8; 16]>,
}

/// Validate a Thread Operational Dataset hex string (`1..=254` decoded bytes) and best-effort extract
/// MeshCoP TLVs (`networkName` type `0x03`, `extPanId` type `0x02`, `pskc` type `0x04`, `networkKey` type `0x05`).
pub fn parse_thread_dataset_hex(
    dataset_hex: &str,
) -> Result<ThreadDatasetMetadata, ConfigStorageError> {
    let trimmed = dataset_hex.trim();
    if trimmed.is_empty() {
        return Err(ConfigStorageError::InvalidThreadDataset(
            "Thread dataset hex string must not be empty".to_string(),
        ));
    }
    if !trimmed.len().is_multiple_of(2) {
        return Err(ConfigStorageError::InvalidThreadDataset(
            "Thread dataset hex string must have an even number of hex digits".to_string(),
        ));
    }
    let raw_bytes = hex::decode(trimmed).map_err(|e| {
        ConfigStorageError::InvalidThreadDataset(format!("invalid hex in Thread dataset: {e}"))
    })?;
    if raw_bytes.is_empty() || raw_bytes.len() > MAX_THREAD_DATASET_BYTES {
        return Err(ConfigStorageError::InvalidThreadDataset(format!(
            "Thread dataset decoded length {} must lie in 1..={MAX_THREAD_DATASET_BYTES} bytes",
            raw_bytes.len()
        )));
    }

    let mut network_name = None;
    let mut ext_pan_id = None;
    let mut pskc = None;
    let mut network_key = None;

    let mut pos = 0usize;
    let mut valid_tlv_walk = true;
    while pos < raw_bytes.len() {
        if pos + 2 > raw_bytes.len() {
            valid_tlv_walk = false;
            break;
        }
        let tlv_type = raw_bytes[pos];
        let len_byte = raw_bytes[pos + 1];
        pos += 2;
        let tlv_len = if len_byte == 0xFF {
            if pos + 2 > raw_bytes.len() {
                valid_tlv_walk = false;
                break;
            }
            let ext_len = u16::from_be_bytes([raw_bytes[pos], raw_bytes[pos + 1]]) as usize;
            pos += 2;
            ext_len
        } else {
            usize::from(len_byte)
        };
        if pos + tlv_len > raw_bytes.len() {
            valid_tlv_walk = false;
            break;
        }
        let val = &raw_bytes[pos..pos + tlv_len];
        pos += tlv_len;

        match tlv_type {
            0x02 if tlv_len == 8 => {
                ext_pan_id = Some(hex::encode(val));
            }
            0x03 if (1..=16).contains(&tlv_len) => {
                if let Ok(name_str) = std::str::from_utf8(val) {
                    network_name = Some(name_str.to_string());
                }
            }
            0x04 if tlv_len == 16 => {
                if let Ok(arr) = <[u8; 16]>::try_from(val) {
                    pskc = Some(arr);
                }
            }
            0x05 if tlv_len == 16 => {
                if let Ok(arr) = <[u8; 16]>::try_from(val) {
                    network_key = Some(arr);
                }
            }
            _ => {}
        }
    }

    if !valid_tlv_walk {
        network_name = None;
        ext_pan_id = None;
        pskc = None;
        network_key = None;
    }

    Ok(ThreadDatasetMetadata {
        raw_bytes,
        network_name,
        ext_pan_id,
        pskc,
        network_key,
    })
}

/// Write-only Wi-Fi credential summary returned by `ConfigStorage::get_all_credentials`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WifiCredentialSummary {
    pub id: String,
    pub ssid: String,
}

/// Write-only Thread credential summary returned by `ConfigStorage::get_all_credentials`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ThreadCredentialSummary {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub network_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ext_pan_id: Option<String>,
}

/// Combined write-only credentials summary returned by `ConfigStorage::get_all_credentials`.
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CredentialsSummary {
    pub wifi: Vec<WifiCredentialSummary>,
    pub thread: Vec<ThreadCredentialSummary>,
}

/// Outcome returned when mutating Wi-Fi or Thread credentials in `ConfigStorage`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CredentialChangeOutcome {
    /// Whether `wifi_credentials_set` readiness on `ServerInfoMessage` changed.
    pub wifi_credentials_set_changed: bool,
    /// Whether `thread_credentials_set` readiness on `ServerInfoMessage` changed.
    pub thread_credentials_set_changed: bool,
    /// Whether any `ServerInfoMessage` field (`wifi_credentials_set`, `wifi_ssid`, or `thread_credentials_set`) changed.
    pub server_info_changed: bool,
}

/// Named Wi-Fi or Thread credential profile persisted in `ServerConfigRecord` (`ADR-0003`).
#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "RawNamedCredentialEntry", into = "RawNamedCredentialEntry")]
pub struct NamedCredentialEntry {
    id: String,
    ssid: Option<String>,
    credentials: Option<String>,
    sealed_credentials: Option<SealedSecret>,
    dataset: Option<String>,
    sealed_dataset: Option<SealedSecret>,
    network_name: Option<String>,
    ext_pan_id: Option<String>,
}

impl fmt::Debug for NamedCredentialEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NamedCredentialEntry")
            .field("id", &self.id)
            .field("ssid", &self.ssid)
            .field(
                "credentials",
                &self.credentials.as_ref().map(|_| "<redacted>"),
            )
            .field(
                "sealed_credentials",
                &self.sealed_credentials.as_ref().map(|_| "<sealed>"),
            )
            .field("dataset", &self.dataset.as_ref().map(|_| "<redacted>"))
            .field(
                "sealed_dataset",
                &self.sealed_dataset.as_ref().map(|_| "<sealed>"),
            )
            .field("network_name", &self.network_name)
            .field("ext_pan_id", &self.ext_pan_id)
            .finish()
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RawNamedCredentialEntry {
    id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ssid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    credentials: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sealed_credentials: Option<SealedSecret>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    dataset: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sealed_dataset: Option<SealedSecret>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    network_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ext_pan_id: Option<String>,
}

impl NamedCredentialEntry {
    /// Construct and validate a [`NamedCredentialEntry`].
    pub fn try_new(
        id: impl Into<String>,
        ssid: Option<String>,
        credentials: Option<String>,
        dataset: Option<String>,
    ) -> Result<Self, ConfigStorageError> {
        let raw_id = id.into();
        let trimmed_id = raw_id.trim().to_string();
        let (network_name, ext_pan_id) = if let Some(ref ds) = dataset {
            let meta = parse_thread_dataset_hex(ds)?;
            (meta.network_name, meta.ext_pan_id)
        } else {
            (None, None)
        };
        let entry = Self {
            id: trimmed_id,
            ssid,
            credentials,
            sealed_credentials: None,
            dataset,
            sealed_dataset: None,
            network_name,
            ext_pan_id,
        };
        entry.validate()?;
        Ok(entry)
    }

    /// Construct and validate a named Wi-Fi credential entry.
    pub fn try_new_wifi(
        id: impl Into<String>,
        ssid: impl Into<String>,
        credentials: impl Into<String>,
    ) -> Result<Self, ConfigStorageError> {
        Self::try_new(id, Some(ssid.into()), Some(credentials.into()), None)
    }

    /// Construct and validate a named Thread operational dataset entry.
    pub fn try_new_thread(
        id: impl Into<String>,
        dataset: impl Into<String>,
    ) -> Result<Self, ConfigStorageError> {
        Self::try_new(id, None, None, Some(dataset.into()))
    }

    /// Validate all structural and Matter Spec Section 11.8 bounds on this [`NamedCredentialEntry`].
    pub fn validate(&self) -> Result<(), ConfigStorageError> {
        let trimmed_id = self.id.trim();
        if trimmed_id.is_empty() {
            return Err(ConfigStorageError::EmptyCredentialId(self.id.clone()));
        }
        if is_reserved_credential_id(trimmed_id) {
            return Err(ConfigStorageError::ReservedCredentialId(
                trimmed_id.to_string(),
            ));
        }

        let has_wifi =
            self.ssid.is_some() || self.credentials.is_some() || self.sealed_credentials.is_some();
        let has_thread = self.dataset.is_some() || self.sealed_dataset.is_some();

        if has_wifi == has_thread {
            return Err(ConfigStorageError::InvalidNamedCredentialShape(
                self.id.clone(),
            ));
        }

        if has_wifi {
            let Some(ref ssid) = self.ssid else {
                return Err(ConfigStorageError::InvalidWifiSsid(String::new()));
            };
            if ssid.is_empty() || ssid.len() > MAX_WIFI_SSID_BYTES {
                return Err(ConfigStorageError::InvalidWifiSsid(ssid.clone()));
            }
            if let Some(ref creds) = self.credentials
                && creds.len() > MAX_WIFI_CREDENTIALS_BYTES
            {
                return Err(ConfigStorageError::InvalidWifiCredentials(format!(
                    "Wi-Fi password byte length {} exceeds maximum {MAX_WIFI_CREDENTIALS_BYTES}",
                    creds.len()
                )));
            }
            if let Some(ref sealed) = self.sealed_credentials {
                sealed.validate()?;
            }
            if self.credentials.is_none() && self.sealed_credentials.is_none() {
                return Err(ConfigStorageError::InvalidWifiCredentials(
                    "named Wi-Fi entry requires credentials or sealed_credentials".to_string(),
                ));
            }
        }

        if has_thread {
            if let Some(ref ds) = self.dataset {
                parse_thread_dataset_hex(ds)?;
            }
            if let Some(ref sealed) = self.sealed_dataset {
                sealed.validate()?;
                if sealed.ciphertext().is_empty() {
                    return Err(ConfigStorageError::InvalidThreadDataset(
                        "sealed Thread dataset ciphertext must not be empty".to_string(),
                    ));
                }
            }
        }

        Ok(())
    }

    #[must_use]
    pub fn id(&self) -> &str {
        &self.id
    }

    #[must_use]
    pub fn is_wifi(&self) -> bool {
        self.ssid.is_some()
    }

    #[must_use]
    pub fn is_thread(&self) -> bool {
        self.dataset.is_some() || self.sealed_dataset.is_some()
    }

    #[must_use]
    pub fn ssid(&self) -> Option<&str> {
        self.ssid.as_deref()
    }

    #[must_use]
    pub fn credentials(&self) -> Option<&str> {
        self.credentials.as_deref()
    }

    #[must_use]
    pub fn sealed_credentials(&self) -> Option<&SealedSecret> {
        self.sealed_credentials.as_ref()
    }

    #[must_use]
    pub fn dataset(&self) -> Option<&str> {
        self.dataset.as_deref()
    }

    #[must_use]
    pub fn sealed_dataset(&self) -> Option<&SealedSecret> {
        self.sealed_dataset.as_ref()
    }

    #[must_use]
    pub fn network_name(&self) -> Option<&str> {
        self.network_name.as_deref()
    }

    #[must_use]
    pub fn ext_pan_id(&self) -> Option<&str> {
        self.ext_pan_id.as_deref()
    }

    /// Seal plaintext secret fields on this entry using `seal`.
    pub fn seal_in_place(&mut self, seal: &dyn SecretSeal) -> Result<(), ConfigStorageError> {
        if let Some(creds) = self.credentials.take() {
            let sealed = seal.seal(AAD_CONFIG_WIFI_CREDENTIALS, creds.as_bytes())?;
            self.sealed_credentials = Some(sealed);
        }
        if let Some(ds) = self.dataset.take() {
            let meta = parse_thread_dataset_hex(&ds)?;
            if self.network_name.is_none() {
                self.network_name = meta.network_name;
            }
            if self.ext_pan_id.is_none() {
                self.ext_pan_id = meta.ext_pan_id;
            }
            let sealed = seal.seal(AAD_CONFIG_THREAD_DATASET, ds.as_bytes())?;
            self.sealed_dataset = Some(sealed);
        }
        Ok(())
    }

    /// Unseal secret fields using `seal` and return the plaintext Wi-Fi password or Thread dataset hex.
    pub fn open_secret(&self, seal: &dyn SecretSeal) -> Result<String, ConfigStorageError> {
        if let Some(ref creds) = self.credentials {
            return Ok(creds.clone());
        }
        if let Some(ref sealed) = self.sealed_credentials {
            let bytes = seal
                .open(AAD_CONFIG_WIFI_CREDENTIALS, sealed)
                .map_err(|source| ConfigStorageError::UnreadableCredential {
                    credential: StoredCredential::NamedWifi(self.id.clone()),
                    source,
                })?;
            return String::from_utf8(bytes).map_err(|e| {
                ConfigStorageError::InvalidWifiCredentials(format!(
                    "unsealed Wi-Fi credentials are not valid UTF-8: {e}"
                ))
            });
        }
        if let Some(ref ds) = self.dataset {
            return Ok(ds.clone());
        }
        if let Some(ref sealed) = self.sealed_dataset {
            let bytes = seal
                .open(AAD_CONFIG_THREAD_DATASET, sealed)
                .map_err(|source| ConfigStorageError::UnreadableCredential {
                    credential: StoredCredential::NamedThread(self.id.clone()),
                    source,
                })?;
            return String::from_utf8(bytes).map_err(|e| {
                ConfigStorageError::InvalidThreadDataset(format!(
                    "unsealed Thread dataset is not valid UTF-8: {e}"
                ))
            });
        }
        Err(ConfigStorageError::InvalidNamedCredentialShape(
            self.id.clone(),
        ))
    }
}

impl TryFrom<RawNamedCredentialEntry> for NamedCredentialEntry {
    type Error = ConfigStorageError;

    fn try_from(raw: RawNamedCredentialEntry) -> Result<Self, Self::Error> {
        let mut network_name = raw.network_name;
        let mut ext_pan_id = raw.ext_pan_id;
        if let Some(ref ds) = raw.dataset {
            let meta = parse_thread_dataset_hex(ds)?;
            if network_name.is_none() {
                network_name = meta.network_name;
            }
            if ext_pan_id.is_none() {
                ext_pan_id = meta.ext_pan_id;
            }
        }
        let candidate = Self {
            id: raw.id.trim().to_string(),
            ssid: raw.ssid,
            credentials: raw.credentials,
            sealed_credentials: raw.sealed_credentials,
            dataset: raw.dataset,
            sealed_dataset: raw.sealed_dataset,
            network_name,
            ext_pan_id,
        };
        candidate.validate()?;
        Ok(candidate)
    }
}

impl From<NamedCredentialEntry> for RawNamedCredentialEntry {
    fn from(entry: NamedCredentialEntry) -> Self {
        Self {
            id: entry.id,
            ssid: entry.ssid,
            credentials: entry.credentials,
            sealed_credentials: entry.sealed_credentials,
            dataset: entry.dataset,
            sealed_dataset: entry.sealed_dataset,
            network_name: entry.network_name,
            ext_pan_id: entry.ext_pan_id,
        }
    }
}

fn default_fabric_label_home() -> String {
    DEFAULT_FABRIC_LABEL.to_string()
}

const fn default_next_node_id() -> u64 {
    1
}

/// Persistent server configuration record (`<storage_path>/<server_id>/config.json`, `ADR-0003`).
#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "RawServerConfigRecord", into = "RawServerConfigRecord")]
pub struct ServerConfigRecord {
    pub fabric_label: String,
    pub fabric_label_locked: bool,
    pub next_node_id: u64,
    pub wifi_ssid: Option<String>,
    pub wifi_credentials: Option<String>,
    pub sealed_wifi_credentials: Option<SealedSecret>,
    pub thread_dataset: Option<String>,
    pub sealed_thread_dataset: Option<SealedSecret>,
    pub thread_network_name: Option<String>,
    pub thread_ext_pan_id: Option<String>,
    pub additional_wifi_credentials: Vec<NamedCredentialEntry>,
    pub additional_thread_credentials: Vec<NamedCredentialEntry>,
    pub peer_settings_repaired_for: Vec<String>,
}

impl fmt::Debug for ServerConfigRecord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ServerConfigRecord")
            .field("fabric_label", &self.fabric_label)
            .field("fabric_label_locked", &self.fabric_label_locked)
            .field("next_node_id", &self.next_node_id)
            .field("wifi_ssid", &self.wifi_ssid)
            .field(
                "wifi_credentials",
                &self.wifi_credentials.as_ref().map(|_| "<redacted>"),
            )
            .field(
                "sealed_wifi_credentials",
                &self.sealed_wifi_credentials.as_ref().map(|_| "<sealed>"),
            )
            .field(
                "thread_dataset",
                &self.thread_dataset.as_ref().map(|_| "<redacted>"),
            )
            .field(
                "sealed_thread_dataset",
                &self.sealed_thread_dataset.as_ref().map(|_| "<sealed>"),
            )
            .field("thread_network_name", &self.thread_network_name)
            .field("thread_ext_pan_id", &self.thread_ext_pan_id)
            .field(
                "additional_wifi_credentials",
                &self.additional_wifi_credentials,
            )
            .field(
                "additional_thread_credentials",
                &self.additional_thread_credentials,
            )
            .field(
                "peer_settings_repaired_for",
                &self.peer_settings_repaired_for,
            )
            .finish()
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RawServerConfigRecord {
    #[serde(default = "default_fabric_label_home")]
    fabric_label: String,
    #[serde(default)]
    fabric_label_locked: bool,
    #[serde(default = "default_next_node_id")]
    next_node_id: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    wifi_ssid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    wifi_credentials: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sealed_wifi_credentials: Option<SealedSecret>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    thread_dataset: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sealed_thread_dataset: Option<SealedSecret>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    thread_network_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    thread_ext_pan_id: Option<String>,
    #[serde(default)]
    additional_wifi_credentials: Vec<NamedCredentialEntry>,
    #[serde(default)]
    additional_thread_credentials: Vec<NamedCredentialEntry>,
    #[serde(default)]
    peer_settings_repaired_for: Vec<String>,
}

impl Default for ServerConfigRecord {
    fn default() -> Self {
        Self {
            fabric_label: DEFAULT_FABRIC_LABEL.to_string(),
            fabric_label_locked: false,
            next_node_id: 1,
            wifi_ssid: None,
            wifi_credentials: None,
            sealed_wifi_credentials: None,
            thread_dataset: None,
            sealed_thread_dataset: None,
            thread_network_name: None,
            thread_ext_pan_id: None,
            additional_wifi_credentials: Vec::new(),
            additional_thread_credentials: Vec::new(),
            peer_settings_repaired_for: Vec::new(),
        }
    }
}

impl ServerConfigRecord {
    /// Construct and validate a [`ServerConfigRecord`].
    pub fn try_new(
        fabric_label: impl Into<String>,
        fabric_label_locked: bool,
        next_node_id: u64,
    ) -> Result<Self, ConfigStorageError> {
        let record = Self {
            fabric_label: fabric_label.into(),
            fabric_label_locked,
            next_node_id,
            ..Self::default()
        };
        record.validate()?;
        Ok(record)
    }

    /// Validate all structural, label, Node ID, and credential invariants on this [`ServerConfigRecord`].
    pub fn validate(&self) -> Result<(), ConfigStorageError> {
        let trimmed_label = self.fabric_label.trim();
        if trimmed_label.is_empty() {
            return Err(ConfigStorageError::InvalidFabricLabel(
                "fabric_label must not be empty".to_string(),
            ));
        }
        let label_char_count = self.fabric_label.chars().count();
        if label_char_count > MAX_FABRIC_LABEL_CHARS {
            return Err(ConfigStorageError::InvalidFabricLabel(format!(
                "fabric_label length {label_char_count} exceeds maximum {MAX_FABRIC_LABEL_CHARS} UTF-8 characters",
            )));
        }
        if !is_valid_next_node_id_cursor(self.next_node_id) {
            return Err(ConfigStorageError::InvalidNextNodeId(self.next_node_id));
        }
        if let Some(ref ssid) = self.wifi_ssid
            && (ssid.is_empty() || ssid.len() > MAX_WIFI_SSID_BYTES)
        {
            return Err(ConfigStorageError::InvalidWifiSsid(ssid.clone()));
        }
        if let Some(ref creds) = self.wifi_credentials
            && creds.len() > MAX_WIFI_CREDENTIALS_BYTES
        {
            return Err(ConfigStorageError::InvalidWifiCredentials(format!(
                "Wi-Fi credentials length {} exceeds {MAX_WIFI_CREDENTIALS_BYTES} bytes",
                creds.len()
            )));
        }
        if let Some(ref sealed) = self.sealed_wifi_credentials {
            sealed.validate()?;
        }
        if let Some(ref ds) = self.thread_dataset {
            parse_thread_dataset_hex(ds)?;
        }
        if let Some(ref sealed) = self.sealed_thread_dataset {
            sealed.validate()?;
            if sealed.ciphertext().is_empty() {
                return Err(ConfigStorageError::InvalidThreadDataset(
                    "sealed_thread_dataset ciphertext must not be empty".to_string(),
                ));
            }
        }

        let mut wifi_ids = BTreeSet::new();
        for entry in &self.additional_wifi_credentials {
            entry.validate()?;
            if !entry.is_wifi() {
                return Err(ConfigStorageError::InvalidNamedCredentialShape(
                    entry.id().to_string(),
                ));
            }
            let lower = entry.id().to_ascii_lowercase();
            if !wifi_ids.insert(lower) {
                return Err(ConfigStorageError::DuplicateCredentialId(
                    entry.id().to_string(),
                ));
            }
        }

        let mut thread_ids = BTreeSet::new();
        for entry in &self.additional_thread_credentials {
            entry.validate()?;
            if !entry.is_thread() {
                return Err(ConfigStorageError::InvalidNamedCredentialShape(
                    entry.id().to_string(),
                ));
            }
            let lower = entry.id().to_ascii_lowercase();
            if !thread_ids.insert(lower) {
                return Err(ConfigStorageError::DuplicateCredentialId(
                    entry.id().to_string(),
                ));
            }
        }

        Ok(())
    }

    /// Return `true` if default Wi-Fi credentials (both SSID and password) are stored, whether or not
    /// the seal key opens them ([`ConfigStorage::wifi_credentials_set`] reports usable ones).
    #[must_use]
    pub fn wifi_credentials_set(&self) -> bool {
        let has_ssid = self.wifi_ssid.as_ref().is_some_and(|s| !s.is_empty());
        let has_password =
            self.wifi_credentials.is_some() || self.sealed_wifi_credentials.is_some();
        has_ssid && has_password
    }

    /// Return `true` if a default Thread operational dataset is stored, whether or not the seal key
    /// opens it ([`ConfigStorage::thread_credentials_set`] reports a usable one).
    #[must_use]
    pub fn thread_credentials_set(&self) -> bool {
        self.thread_dataset.is_some() || self.sealed_thread_dataset.is_some()
    }
}

impl TryFrom<RawServerConfigRecord> for ServerConfigRecord {
    type Error = ConfigStorageError;

    fn try_from(raw: RawServerConfigRecord) -> Result<Self, Self::Error> {
        let mut thread_network_name = raw.thread_network_name;
        let mut thread_ext_pan_id = raw.thread_ext_pan_id;
        if let Some(ref ds) = raw.thread_dataset {
            let meta = parse_thread_dataset_hex(ds)?;
            if thread_network_name.is_none() {
                thread_network_name = meta.network_name;
            }
            if thread_ext_pan_id.is_none() {
                thread_ext_pan_id = meta.ext_pan_id;
            }
        }
        let candidate = Self {
            fabric_label: raw.fabric_label,
            fabric_label_locked: raw.fabric_label_locked,
            next_node_id: raw.next_node_id,
            wifi_ssid: raw.wifi_ssid,
            wifi_credentials: raw.wifi_credentials,
            sealed_wifi_credentials: raw.sealed_wifi_credentials,
            thread_dataset: raw.thread_dataset,
            sealed_thread_dataset: raw.sealed_thread_dataset,
            thread_network_name,
            thread_ext_pan_id,
            additional_wifi_credentials: raw.additional_wifi_credentials,
            additional_thread_credentials: raw.additional_thread_credentials,
            peer_settings_repaired_for: raw.peer_settings_repaired_for,
        };
        candidate.validate()?;
        Ok(candidate)
    }
}

impl From<ServerConfigRecord> for RawServerConfigRecord {
    fn from(record: ServerConfigRecord) -> Self {
        Self {
            fabric_label: record.fabric_label,
            fabric_label_locked: record.fabric_label_locked,
            next_node_id: record.next_node_id,
            wifi_ssid: record.wifi_ssid,
            wifi_credentials: record.wifi_credentials,
            sealed_wifi_credentials: record.sealed_wifi_credentials,
            thread_dataset: record.thread_dataset,
            sealed_thread_dataset: record.sealed_thread_dataset,
            thread_network_name: record.thread_network_name,
            thread_ext_pan_id: record.thread_ext_pan_id,
            additional_wifi_credentials: record.additional_wifi_credentials,
            additional_thread_credentials: record.additional_thread_credentials,
            peer_settings_repaired_for: record.peer_settings_repaired_for,
        }
    }
}

/// Redacted point-in-time diagnostic snapshot of [`ConfigStorage`] (`ADR-0003`, `CODING_STANDARDS.md`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(
    try_from = "RawConfigStorageSnapshot",
    into = "RawConfigStorageSnapshot"
)]
pub struct ConfigStorageSnapshot {
    pub server_id: String,
    pub config_path: PathBuf,
    pub fabric_label: String,
    pub fabric_label_locked: bool,
    pub next_node_id: u64,
    pub wifi_credentials_set: bool,
    pub wifi_ssid: Option<String>,
    pub thread_credentials_set: bool,
    pub named_wifi_ids: Vec<String>,
    pub named_thread_ids: Vec<String>,
    pub peer_settings_repaired_for: Vec<String>,
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RawConfigStorageSnapshot {
    server_id: String,
    config_path: PathBuf,
    fabric_label: String,
    fabric_label_locked: bool,
    next_node_id: u64,
    wifi_credentials_set: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    wifi_ssid: Option<String>,
    thread_credentials_set: bool,
    #[serde(default)]
    named_wifi_ids: Vec<String>,
    #[serde(default)]
    named_thread_ids: Vec<String>,
    #[serde(default)]
    peer_settings_repaired_for: Vec<String>,
}

impl ConfigStorageSnapshot {
    /// Validate structural invariants on this [`ConfigStorageSnapshot`].
    pub fn validate(&self) -> Result<(), ConfigStorageError> {
        if self.server_id.trim().is_empty() {
            return Err(ConfigStorageError::InvalidSnapshot(
                "ConfigStorageSnapshot server_id must not be empty".to_string(),
            ));
        }
        if self.fabric_label.trim().is_empty()
            || self.fabric_label.chars().count() > MAX_FABRIC_LABEL_CHARS
        {
            return Err(ConfigStorageError::InvalidFabricLabel(
                self.fabric_label.clone(),
            ));
        }
        if !is_valid_next_node_id_cursor(self.next_node_id) {
            return Err(ConfigStorageError::InvalidNextNodeId(self.next_node_id));
        }
        if let Some(ref ssid) = self.wifi_ssid
            && (ssid.is_empty() || ssid.len() > MAX_WIFI_SSID_BYTES)
        {
            return Err(ConfigStorageError::InvalidWifiSsid(ssid.clone()));
        }
        for id in &self.named_wifi_ids {
            if id.trim().is_empty() || is_reserved_credential_id(id) {
                return Err(ConfigStorageError::InvalidSnapshot(format!(
                    "invalid named_wifi_id `{id}` in ConfigStorageSnapshot"
                )));
            }
        }
        for id in &self.named_thread_ids {
            if id.trim().is_empty() || is_reserved_credential_id(id) {
                return Err(ConfigStorageError::InvalidSnapshot(format!(
                    "invalid named_thread_id `{id}` in ConfigStorageSnapshot"
                )));
            }
        }
        Ok(())
    }
}

impl TryFrom<RawConfigStorageSnapshot> for ConfigStorageSnapshot {
    type Error = ConfigStorageError;

    fn try_from(raw: RawConfigStorageSnapshot) -> Result<Self, Self::Error> {
        let candidate = Self {
            server_id: raw.server_id,
            config_path: raw.config_path,
            fabric_label: raw.fabric_label,
            fabric_label_locked: raw.fabric_label_locked,
            next_node_id: raw.next_node_id,
            wifi_credentials_set: raw.wifi_credentials_set,
            wifi_ssid: raw.wifi_ssid,
            thread_credentials_set: raw.thread_credentials_set,
            named_wifi_ids: raw.named_wifi_ids,
            named_thread_ids: raw.named_thread_ids,
            peer_settings_repaired_for: raw.peer_settings_repaired_for,
        };
        candidate.validate()?;
        Ok(candidate)
    }
}

impl From<ConfigStorageSnapshot> for RawConfigStorageSnapshot {
    fn from(snap: ConfigStorageSnapshot) -> Self {
        Self {
            server_id: snap.server_id,
            config_path: snap.config_path,
            fabric_label: snap.fabric_label,
            fabric_label_locked: snap.fabric_label_locked,
            next_node_id: snap.next_node_id,
            wifi_credentials_set: snap.wifi_credentials_set,
            wifi_ssid: snap.wifi_ssid,
            thread_credentials_set: snap.thread_credentials_set,
            named_wifi_ids: snap.named_wifi_ids,
            named_thread_ids: snap.named_thread_ids,
            peer_settings_repaired_for: snap.peer_settings_repaired_for,
        }
    }
}

/// Group key set entry loaded from `cert-context.json` when `--disable-auto-subscription` is active.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct CertContextGroupKeySet {
    #[serde(alias = "group_key_set_id")]
    pub group_key_set_id: u16,
    #[serde(default, alias = "group_key_security_policy")]
    pub group_key_security_policy: u8,
    #[serde(default, alias = "epoch_key0")]
    pub epoch_key0: Option<String>,
    #[serde(default, alias = "epoch_start_time0")]
    pub epoch_start_time0: Option<u64>,
    #[serde(default, alias = "epoch_key1")]
    pub epoch_key1: Option<String>,
    #[serde(default, alias = "epoch_start_time1")]
    pub epoch_start_time1: Option<u64>,
    #[serde(default, alias = "epoch_key2")]
    pub epoch_key2: Option<String>,
    #[serde(default, alias = "epoch_start_time2")]
    pub epoch_start_time2: Option<u64>,
}

/// Resolves the per-fabric server storage identifier (`"server-<hex(fabric_id)>-<hex(vendor_id)>"`)
/// and migrates a legacy single-fabric `"server"` directory or `"server.json"` file when its
/// stored fabric matches `(fabric_id, vendor_id)` (`ADR-0003`).
#[derive(Debug, Default, Clone, Copy)]
pub struct ServerIdResolver;

impl ServerIdResolver {
    /// Compute the canonical server ID `"server-<hex(fabric_id)>-<hex(vendor_id)>"` in lowercase hex.
    #[must_use]
    pub fn compute_server_id(fabric_id: u64, vendor_id: u16) -> String {
        format!("server-{fabric_id:x}-{vendor_id:x}")
    }

    /// Resolve the server storage identifier under `storage_path`, migrating `<storage_path>/server`
    /// or `<storage_path>/server.json` in place when it contains a single matching fabric.
    pub fn resolve(
        storage_path: impl AsRef<Path>,
        fabric_id: u64,
        vendor_id: u16,
        explicit_server_id: Option<&str>,
    ) -> Result<String, ConfigStorageError> {
        if let Some(explicit) = explicit_server_id {
            let trimmed = explicit.trim();
            if !trimmed.is_empty() && trimmed != DEFAULT_SERVER_ID {
                return Ok(trimmed.to_string());
            }
        }

        let storage_dir = storage_path.as_ref();
        let candidate_id = Self::compute_server_id(fabric_id, vendor_id);
        let candidate_dir = storage_dir.join(&candidate_id);
        let candidate_file = storage_dir.join(format!("{candidate_id}.json"));

        if candidate_dir.exists() || candidate_file.exists() {
            return Ok(candidate_id);
        }

        let legacy_dir = storage_dir.join(DEFAULT_SERVER_ID);
        let legacy_file = storage_dir.join("server.json");

        let dir_matches = if legacy_dir.is_dir() {
            Self::legacy_dir_matches_single_fabric(&legacy_dir, fabric_id, vendor_id)
        } else {
            None
        };

        let file_matches = if legacy_file.is_file() {
            Self::legacy_file_matches_single_fabric(&legacy_file, fabric_id, vendor_id)
        } else {
            None
        };

        // If either explicitly mismatched (e.g. multiple fabrics or different fabric_id/vendor_id), do not rename.
        if dir_matches == Some(false) || file_matches == Some(false) {
            return Ok(candidate_id);
        }

        if (dir_matches == Some(true) || (legacy_dir.is_dir() && file_matches == Some(true)))
            && fs::rename(&legacy_dir, &candidate_dir).is_err()
        {
            return Ok(DEFAULT_SERVER_ID.to_string());
        }

        if file_matches == Some(true)
            && legacy_file.is_file()
            && !candidate_file.exists()
            && fs::rename(&legacy_file, &candidate_file).is_err()
            && !candidate_dir.exists()
        {
            return Ok(DEFAULT_SERVER_ID.to_string());
        }

        Ok(candidate_id)
    }

    fn legacy_dir_matches_single_fabric(
        legacy_dir: &Path,
        expected_fabric_id: u64,
        expected_vendor_id: u16,
    ) -> Option<bool> {
        let fabric_json = legacy_dir.join("fabric.json");
        if fabric_json.is_file()
            && let Ok(bytes) = fs::read(&fabric_json)
            && let Ok(val) = serde_json::from_slice::<serde_json::Value>(&bytes)
            && let Some(matched) =
                Self::json_value_matches_single_fabric(&val, expected_fabric_id, expected_vendor_id)
        {
            return Some(matched);
        }

        for candidate_name in ["fabrics.json", "fabrics", "context.json", "config.json"] {
            let path = legacy_dir.join(candidate_name);
            if path.is_file()
                && let Ok(bytes) = fs::read(&path)
                && let Ok(val) = serde_json::from_slice::<serde_json::Value>(&bytes)
                && let Some(matched) = Self::json_value_matches_single_fabric(
                    &val,
                    expected_fabric_id,
                    expected_vendor_id,
                )
            {
                return Some(matched);
            }
        }

        // If `legacy_dir` exists without conflicting fabric records, allow single-fabric migration.
        Some(true)
    }

    fn legacy_file_matches_single_fabric(
        legacy_file: &Path,
        expected_fabric_id: u64,
        expected_vendor_id: u16,
    ) -> Option<bool> {
        let bytes = fs::read(legacy_file).ok()?;
        let val = serde_json::from_slice::<serde_json::Value>(&bytes).ok()?;
        Self::json_value_matches_single_fabric(&val, expected_fabric_id, expected_vendor_id)
    }

    fn json_value_matches_single_fabric(
        val: &serde_json::Value,
        expected_fabric_id: u64,
        expected_vendor_id: u16,
    ) -> Option<bool> {
        if let Some(arr) = val.as_array() {
            if arr.len() != 1 {
                return Some(false);
            }
            return Self::fabric_object_matches(&arr[0], expected_fabric_id, expected_vendor_id);
        }

        let obj = val.as_object()?;
        if let Some(fabrics_val) = obj
            .get("fabrics")
            .or_else(|| obj.get("values").and_then(|v| v.get("fabrics")))
        {
            if let Some(arr) = fabrics_val.as_array() {
                if arr.len() != 1 {
                    return Some(false);
                }
                return Self::fabric_object_matches(
                    &arr[0],
                    expected_fabric_id,
                    expected_vendor_id,
                );
            }
            if let Some(map) = fabrics_val.as_object() {
                if map.len() != 1 {
                    return Some(false);
                }
                let first = map.values().next()?;
                return Self::fabric_object_matches(first, expected_fabric_id, expected_vendor_id);
            }
        }

        if let Some(identity) = obj.get("identity") {
            return Self::fabric_object_matches(identity, expected_fabric_id, expected_vendor_id);
        }

        Self::fabric_object_matches(val, expected_fabric_id, expected_vendor_id)
    }

    fn fabric_object_matches(
        val: &serde_json::Value,
        expected_fabric_id: u64,
        expected_vendor_id: u16,
    ) -> Option<bool> {
        let obj = val.as_object()?;
        let fid = obj
            .get("fabric_id")
            .or_else(|| obj.get("fabricId"))
            .and_then(parse_json_u64)?;
        let vid = obj
            .get("admin_vendor_id")
            .or_else(|| obj.get("rootVendorId"))
            .or_else(|| obj.get("vendor_id"))
            .or_else(|| obj.get("vendorId"))
            .and_then(parse_json_u64)
            .and_then(|v| u16::try_from(v).ok())?;
        Some(fid == expected_fabric_id && vid == expected_vendor_id)
    }
}

fn parse_json_u64(val: &serde_json::Value) -> Option<u64> {
    if let Some(n) = val.as_u64() {
        return Some(n);
    }
    if let Some(s) = val.as_str() {
        let cleaned = s.trim();
        return cleaned.parse::<u64>().ok();
    }
    None
}

fn atomic_write_json<T: serde::Serialize>(
    path: &Path,
    value: &T,
) -> Result<(), ConfigStorageError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| ConfigStorageError::Io(e.to_string()))?;
    }
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("config.json");
    let tmp_path = path.with_file_name(format!(".{file_name}.tmp"));
    let payload =
        serde_json::to_vec_pretty(value).map_err(|e| ConfigStorageError::Codec(e.to_string()))?;

    let mut file =
        fs::File::create(&tmp_path).map_err(|e| ConfigStorageError::Io(e.to_string()))?;
    file.write_all(&payload)
        .map_err(|e| ConfigStorageError::Io(e.to_string()))?;
    file.sync_all()
        .map_err(|e| ConfigStorageError::Io(e.to_string()))?;
    drop(file);

    fs::rename(&tmp_path, path).map_err(|e| ConfigStorageError::Io(e.to_string()))?;
    Ok(())
}

fn unseal_default_wifi(
    record: &ServerConfigRecord,
    seal: &dyn SecretSeal,
) -> Result<Option<(String, String)>, ConfigStorageError> {
    let Some(ref ssid) = record.wifi_ssid else {
        return Ok(None);
    };
    if let Some(ref plain) = record.wifi_credentials {
        return Ok(Some((ssid.clone(), plain.clone())));
    }
    let Some(ref sealed) = record.sealed_wifi_credentials else {
        return Ok(None);
    };
    let bytes = seal
        .open(AAD_CONFIG_WIFI_CREDENTIALS, sealed)
        .map_err(|source| ConfigStorageError::UnreadableCredential {
            credential: StoredCredential::DefaultWifi,
            source,
        })?;
    let password = String::from_utf8(bytes).map_err(|e| {
        ConfigStorageError::InvalidWifiCredentials(format!(
            "unsealed Wi-Fi password is not valid UTF-8: {e}"
        ))
    })?;
    Ok(Some((ssid.clone(), password)))
}

fn unseal_default_thread(
    record: &ServerConfigRecord,
    seal: &dyn SecretSeal,
) -> Result<Option<String>, ConfigStorageError> {
    if let Some(ref plain) = record.thread_dataset {
        return Ok(Some(plain.clone()));
    }
    let Some(ref sealed) = record.sealed_thread_dataset else {
        return Ok(None);
    };
    let bytes = seal
        .open(AAD_CONFIG_THREAD_DATASET, sealed)
        .map_err(|source| ConfigStorageError::UnreadableCredential {
            credential: StoredCredential::DefaultThread,
            source,
        })?;
    let dataset = String::from_utf8(bytes).map_err(|e| {
        ConfigStorageError::InvalidThreadDataset(format!(
            "unsealed Thread dataset is not valid UTF-8: {e}"
        ))
    })?;
    Ok(Some(dataset))
}

/// Try to unseal every stored credential in `record` and return each one that cannot be read.
fn find_unusable_credentials(
    record: &ServerConfigRecord,
    seal: &dyn SecretSeal,
) -> Vec<(StoredCredential, ConfigStorageError)> {
    let mut unusable = Vec::new();
    if let Err(err) = unseal_default_wifi(record, seal) {
        unusable.push((StoredCredential::DefaultWifi, err));
    }
    for entry in &record.additional_wifi_credentials {
        if let Err(err) = entry.open_secret(seal) {
            unusable.push((StoredCredential::NamedWifi(entry.id().to_string()), err));
        }
    }
    if let Err(err) = unseal_default_thread(record, seal) {
        unusable.push((StoredCredential::DefaultThread, err));
    }
    for entry in &record.additional_thread_credentials {
        if let Err(err) = entry.open_secret(seal) {
            unusable.push((StoredCredential::NamedThread(entry.id().to_string()), err));
        }
    }
    unusable
}

/// Persistent server configuration store (`<storage_path>/<server_id>/config.json`, `ADR-0003`).
///
/// Every stored credential is unsealed when the store opens and after each credential change, so
/// the readiness flags report usable default credentials without decrypting on each read (`ADR-0002`).
#[derive(Clone)]
pub struct ConfigStorage {
    server_id: String,
    config_path: PathBuf,
    seal: Arc<dyn SecretSeal>,
    record: Arc<Mutex<ServerConfigRecord>>,
    /// Stored credentials that cannot be read with `seal`; lock only while holding `record`.
    unusable: Arc<Mutex<BTreeSet<StoredCredential>>>,
}

impl fmt::Debug for ConfigStorage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let guard = self.record.lock().unwrap_or_else(|e| e.into_inner());
        f.debug_struct("ConfigStorage")
            .field("server_id", &self.server_id)
            .field("config_path", &self.config_path)
            .field("record", &*guard)
            .finish()
    }
}

impl ConfigStorage {
    /// Open or initialize `ConfigStorage` at `<storage_path>/<server_id>/config.json` using `PlaintextSeal`.
    pub fn open(
        storage_path: impl AsRef<Path>,
        server_id: impl Into<String>,
    ) -> Result<Self, ConfigStorageError> {
        Self::open_with_seal(storage_path, server_id, Arc::new(PlaintextSeal))
    }

    /// Open or initialize `ConfigStorage` at `<storage_path>/<server_id>/config.json` with an explicit `SecretSeal`.
    pub fn open_with_seal(
        storage_path: impl AsRef<Path>,
        server_id: impl Into<String>,
        seal: Arc<dyn SecretSeal>,
    ) -> Result<Self, ConfigStorageError> {
        let server_id = server_id.into();
        if server_id.trim().is_empty() {
            return Err(ConfigStorageError::InvalidSnapshot(
                "server_id must not be empty".to_string(),
            ));
        }
        let server_dir = storage_path.as_ref().join(&server_id);
        fs::create_dir_all(&server_dir).map_err(|e| ConfigStorageError::Io(e.to_string()))?;
        let config_path = server_dir.join("config.json");

        let record = if config_path.is_file() {
            let bytes =
                fs::read(&config_path).map_err(|e| ConfigStorageError::Io(e.to_string()))?;
            serde_json::from_slice::<ServerConfigRecord>(&bytes)
                .map_err(|e| ConfigStorageError::Codec(e.to_string()))?
        } else {
            let initial = ServerConfigRecord::default();
            atomic_write_json(&config_path, &initial)?;
            initial
        };

        let storage = Self {
            server_id,
            config_path,
            seal,
            record: Arc::new(Mutex::new(record)),
            unusable: Arc::new(Mutex::new(BTreeSet::new())),
        };
        {
            let guard = storage.record.lock().unwrap_or_else(|e| e.into_inner());
            storage.revalidate_credentials(&guard);
        }
        Ok(storage)
    }

    /// Unseal every credential in `record` (the current record, locked by the caller), log each
    /// one that has become unusable, and keep the result for the readiness flags.
    fn revalidate_credentials(&self, record: &ServerConfigRecord) {
        let found = find_unusable_credentials(record, &*self.seal);
        let mut unusable = self.unusable.lock().unwrap_or_else(|e| e.into_inner());
        for (credential, err) in &found {
            if !unusable.contains(credential) {
                tracing::warn!(
                    config_path = %self.config_path.display(),
                    credential = %credential,
                    error = %err,
                    "stored credential is not usable"
                );
            }
        }
        *unusable = found
            .into_iter()
            .map(|(credential, _)| credential)
            .collect();
    }

    fn is_usable(&self, credential: &StoredCredential) -> bool {
        !self
            .unusable
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(credential)
    }

    fn default_wifi_usable(&self, record: &ServerConfigRecord) -> bool {
        record.wifi_credentials_set() && self.is_usable(&StoredCredential::DefaultWifi)
    }

    fn default_thread_usable(&self, record: &ServerConfigRecord) -> bool {
        record.thread_credentials_set() && self.is_usable(&StoredCredential::DefaultThread)
    }

    /// Return the resolved `server_id` for this `ConfigStorage`.
    #[must_use]
    pub fn server_id(&self) -> &str {
        &self.server_id
    }

    /// Return the path to `config.json`.
    #[must_use]
    pub fn config_path(&self) -> &Path {
        &self.config_path
    }

    /// Return a clone of the current [`ServerConfigRecord`].
    #[must_use]
    pub fn record(&self) -> ServerConfigRecord {
        self.record
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Return the current `fabric_label`.
    #[must_use]
    pub fn fabric_label(&self) -> String {
        self.record
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .fabric_label
            .clone()
    }

    /// Return `true` if `fabric_label_locked` is set.
    #[must_use]
    pub fn fabric_label_locked(&self) -> bool {
        self.record
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .fabric_label_locked
    }

    /// Apply `--default-fabric-label` from CLI startup:
    /// - Trims and truncates `label` to at most 32 UTF-8 bytes.
    /// - If `fabric_label_locked` is already `true` on restart, ignores the CLI flag and returns `Ok(false)`.
    /// - Otherwise updates `fabric_label`, sets `fabric_label_locked = true`, persists to disk, and returns `Ok(true)`.
    pub fn apply_cli_default_fabric_label(&self, label: &str) -> Result<bool, ConfigStorageError> {
        let trimmed = label.trim();
        let truncated = truncate_utf8_bytes(trimmed, MAX_FABRIC_LABEL_BYTES);
        if truncated.is_empty() {
            return Err(ConfigStorageError::InvalidFabricLabel(
                "default fabric label must not be empty".to_string(),
            ));
        }
        let mut guard = self.record.lock().unwrap_or_else(|e| e.into_inner());
        if guard.fabric_label_locked {
            return Ok(false);
        }
        guard.fabric_label = truncated.to_string();
        guard.fabric_label_locked = true;
        atomic_write_json(&self.config_path, &*guard)?;
        Ok(true)
    }

    /// Alias for [`Self::apply_cli_default_fabric_label`].
    pub fn lock_fabric_label(&self, label: &str) -> Result<bool, ConfigStorageError> {
        self.apply_cli_default_fabric_label(label)
    }

    /// Update `fabric_label` via the `set_default_fabric_label` command, locking `fabric_label_locked = true`
    /// so subsequent restarts ignore `--default-fabric-label`.
    pub fn set_default_fabric_label(&self, label: &str) -> Result<String, ConfigStorageError> {
        let trimmed = label.trim();
        let normalized = if trimmed.is_empty() {
            DEFAULT_FABRIC_LABEL
        } else {
            truncate_utf8_bytes(trimmed, MAX_FABRIC_LABEL_BYTES)
        };
        let mut guard = self.record.lock().unwrap_or_else(|e| e.into_inner());
        guard.fabric_label = normalized.to_string();
        guard.fabric_label_locked = true;
        atomic_write_json(&self.config_path, &*guard)?;
        Ok(guard.fabric_label.clone())
    }

    /// Set the migrated `most_common_fabric_label` during first-start legacy migration if
    /// `fabric_label_locked` is `false` and the current label is still `"Home"` or `"HomeAssistant"`.
    pub fn set_migrated_fabric_label_if_default(
        &self,
        label: &str,
    ) -> Result<bool, ConfigStorageError> {
        let trimmed = label.trim();
        let truncated = truncate_utf8_bytes(trimmed, MAX_FABRIC_LABEL_BYTES);
        if truncated.is_empty()
            || truncated == DEFAULT_FABRIC_LABEL
            || truncated == LEGACY_DEFAULT_FABRIC_LABEL
        {
            return Ok(false);
        }
        let mut guard = self.record.lock().unwrap_or_else(|e| e.into_inner());
        if guard.fabric_label_locked
            || (guard.fabric_label != DEFAULT_FABRIC_LABEL
                && guard.fabric_label != LEGACY_DEFAULT_FABRIC_LABEL)
        {
            return Ok(false);
        }
        guard.fabric_label = truncated.to_string();
        atomic_write_json(&self.config_path, &*guard)?;
        Ok(true)
    }

    /// Return the current monotonic `next_node_id` cursor without advancing it.
    #[must_use]
    pub fn next_node_id(&self) -> u64 {
        self.record
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .next_node_id
    }

    /// Monotonically allocate the next operational `NodeId`, skipping any ID for which `is_in_use(id)`
    /// returns `true`, and persist `candidate + 1`.
    pub fn allocate_node_id<F>(&self, is_in_use: F) -> Result<u64, ConfigStorageError>
    where
        F: Fn(u64) -> bool,
    {
        let mut guard = self.record.lock().unwrap_or_else(|e| e.into_inner());
        let mut candidate = guard.next_node_id.max(MIN_OPERATIONAL_NODE_ID);
        if !is_valid_operational_node_id(candidate) {
            return Err(ConfigStorageError::NodeIdExhausted);
        }
        while is_in_use(candidate) {
            candidate = candidate
                .checked_add(1)
                .filter(|&id| is_valid_operational_node_id(id))
                .ok_or(ConfigStorageError::NodeIdExhausted)?;
        }
        guard.next_node_id = candidate.saturating_add(1);
        atomic_write_json(&self.config_path, &*guard)?;
        Ok(candidate)
    }

    /// Advance `next_node_id` to `max(self.next_node_id, min_next_node_id)` and persist.
    pub fn advance_next_node_id(&self, min_next_node_id: u64) -> Result<u64, ConfigStorageError> {
        if !is_valid_operational_node_id(min_next_node_id) {
            return Err(ConfigStorageError::InvalidNextNodeId(min_next_node_id));
        }
        let mut guard = self.record.lock().unwrap_or_else(|e| e.into_inner());
        if min_next_node_id > guard.next_node_id {
            guard.next_node_id = min_next_node_id;
            atomic_write_json(&self.config_path, &*guard)?;
        }
        Ok(guard.next_node_id)
    }

    /// Return `true` if default Wi-Fi credentials are stored and usable: the seal key unsealed them
    /// when this store opened or when they last changed (`ADR-0002`).
    #[must_use]
    pub fn wifi_credentials_set(&self) -> bool {
        let guard = self.record.lock().unwrap_or_else(|e| e.into_inner());
        self.default_wifi_usable(&guard)
    }

    /// Return the default Wi-Fi SSID if configured.
    #[must_use]
    pub fn wifi_ssid(&self) -> Option<String> {
        self.record
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .wifi_ssid
            .clone()
    }

    /// Return `true` if a default Thread operational dataset is stored and usable: the seal key
    /// unsealed it when this store opened or when it last changed (`ADR-0002`).
    #[must_use]
    pub fn thread_credentials_set(&self) -> bool {
        let guard = self.record.lock().unwrap_or_else(|e| e.into_inner());
        self.default_thread_usable(&guard)
    }

    /// Set or update default (`None` or `Some("default")`) or named Wi-Fi credentials.
    ///
    /// Rules enforced:
    /// - Rejects `"delete"` (case-insensitive) and non-lowercase `"default"` variants (such as `"DEFAULT"`).
    /// - Updating `"default"` with the same `ssid` and an empty `""` password preserves the existing password,
    ///   and fails with [`ConfigStorageError::UnreadableCredential`], storing nothing, when that password
    ///   cannot be unsealed.
    /// - Updating `"default"` with a new `ssid` and an empty `""` password fails.
    /// - Tracks whether `wifi_credentials_set` or `wifi_ssid` changed so callers can broadcast `server_info_updated`.
    pub fn set_wifi_credentials(
        &self,
        id: Option<&str>,
        ssid: &str,
        credentials: &str,
    ) -> Result<CredentialChangeOutcome, ConfigStorageError> {
        if ssid.is_empty() || ssid.len() > MAX_WIFI_SSID_BYTES {
            return Err(ConfigStorageError::InvalidWifiSsid(ssid.to_string()));
        }
        if credentials.len() > MAX_WIFI_CREDENTIALS_BYTES {
            return Err(ConfigStorageError::InvalidWifiCredentials(format!(
                "Wi-Fi credentials length {} exceeds {MAX_WIFI_CREDENTIALS_BYTES} bytes",
                credentials.len()
            )));
        }

        let is_default = match id {
            None => true,
            Some(raw_id) => {
                let trimmed = raw_id.trim();
                if trimmed.is_empty() {
                    return Err(ConfigStorageError::EmptyCredentialId(raw_id.to_string()));
                }
                if trimmed.eq_ignore_ascii_case("delete") {
                    return Err(ConfigStorageError::ReservedCredentialId(
                        trimmed.to_string(),
                    ));
                }
                if trimmed == "default" {
                    true
                } else if trimmed.eq_ignore_ascii_case("default") {
                    return Err(ConfigStorageError::ReservedCredentialId(
                        trimmed.to_string(),
                    ));
                } else {
                    false
                }
            }
        };

        let mut guard = self.record.lock().unwrap_or_else(|e| e.into_inner());
        let was_wifi_set = self.default_wifi_usable(&guard);
        let old_ssid = guard.wifi_ssid.clone();

        if is_default {
            if credentials.is_empty() {
                let same_ssid = guard.wifi_ssid.as_deref() == Some(ssid);
                let has_existing_password =
                    guard.wifi_credentials.is_some() || guard.sealed_wifi_credentials.is_some();
                if !same_ssid || !has_existing_password {
                    return Err(ConfigStorageError::InvalidWifiCredentials(
                        "Wi-Fi password must not be empty when setting a new SSID".to_string(),
                    ));
                }
                // Keeping a stored password that cannot be unsealed would leave it unusable.
                unseal_default_wifi(&guard, &*self.seal)?;
            } else {
                let sealed = self
                    .seal
                    .seal(AAD_CONFIG_WIFI_CREDENTIALS, credentials.as_bytes())?;
                guard.wifi_ssid = Some(ssid.to_string());
                guard.wifi_credentials = None;
                guard.sealed_wifi_credentials = Some(sealed);
            }
        } else {
            let trimmed_id = id.map(str::trim).unwrap_or_default();
            if credentials.is_empty() {
                return Err(ConfigStorageError::InvalidWifiCredentials(
                    "named Wi-Fi credential password must not be empty".to_string(),
                ));
            }
            if guard
                .additional_wifi_credentials
                .iter()
                .any(|e| e.id().eq_ignore_ascii_case(trimmed_id) && e.id() != trimmed_id)
            {
                return Err(ConfigStorageError::DuplicateCredentialId(
                    trimmed_id.to_string(),
                ));
            }
            let mut entry = NamedCredentialEntry::try_new_wifi(trimmed_id, ssid, credentials)?;
            entry.seal_in_place(&*self.seal)?;
            if let Some(existing) = guard
                .additional_wifi_credentials
                .iter_mut()
                .find(|e| e.id() == trimmed_id)
            {
                *existing = entry;
            } else {
                guard.additional_wifi_credentials.push(entry);
            }
        }

        self.revalidate_credentials(&guard);
        atomic_write_json(&self.config_path, &*guard)?;
        Ok(self.wifi_change_outcome(was_wifi_set, old_ssid, &guard))
    }

    /// Compare Wi-Fi readiness, and the SSID that Server Info shows only while ready, before and
    /// after a change to `record`.
    fn wifi_change_outcome(
        &self,
        was_wifi_set: bool,
        old_ssid: Option<String>,
        record: &ServerConfigRecord,
    ) -> CredentialChangeOutcome {
        let now_wifi_set = self.default_wifi_usable(record);
        let shown_ssid_before = old_ssid.filter(|_| was_wifi_set);
        let shown_ssid_now = record.wifi_ssid.clone().filter(|_| now_wifi_set);
        let wifi_credentials_set_changed = was_wifi_set != now_wifi_set;
        CredentialChangeOutcome {
            wifi_credentials_set_changed,
            thread_credentials_set_changed: false,
            server_info_changed: wifi_credentials_set_changed
                || shown_ssid_before != shown_ssid_now,
        }
    }

    /// Compare Thread readiness before and after a change to `record`.
    fn thread_change_outcome(
        &self,
        was_thread_set: bool,
        record: &ServerConfigRecord,
    ) -> CredentialChangeOutcome {
        let thread_credentials_set_changed = was_thread_set != self.default_thread_usable(record);
        CredentialChangeOutcome {
            wifi_credentials_set_changed: false,
            thread_credentials_set_changed,
            server_info_changed: thread_credentials_set_changed,
        }
    }

    /// Create a new named Wi-Fi credential profile, rejecting reserved IDs (`"default"`, `"delete"`)
    /// and any case-insensitive duplicate ID.
    pub fn add_named_wifi_credentials(
        &self,
        id: &str,
        ssid: &str,
        credentials: &str,
    ) -> Result<(), ConfigStorageError> {
        let trimmed_id = id.trim();
        if trimmed_id.is_empty() {
            return Err(ConfigStorageError::EmptyCredentialId(id.to_string()));
        }
        if is_reserved_credential_id(trimmed_id) {
            return Err(ConfigStorageError::ReservedCredentialId(
                trimmed_id.to_string(),
            ));
        }
        if credentials.is_empty() {
            return Err(ConfigStorageError::InvalidWifiCredentials(
                "named Wi-Fi credential password must not be empty".to_string(),
            ));
        }
        let mut entry = NamedCredentialEntry::try_new_wifi(trimmed_id, ssid, credentials)?;
        entry.seal_in_place(&*self.seal)?;

        let mut guard = self.record.lock().unwrap_or_else(|e| e.into_inner());
        if guard
            .additional_wifi_credentials
            .iter()
            .any(|e| e.id().eq_ignore_ascii_case(trimmed_id))
        {
            return Err(ConfigStorageError::DuplicateCredentialId(
                trimmed_id.to_string(),
            ));
        }
        guard.additional_wifi_credentials.push(entry);
        self.revalidate_credentials(&guard);
        atomic_write_json(&self.config_path, &*guard)?;
        Ok(())
    }

    /// Remove default (`"default"`) or named Wi-Fi credentials.
    pub fn remove_wifi_credentials(
        &self,
        id: &str,
    ) -> Result<CredentialChangeOutcome, ConfigStorageError> {
        let trimmed = id.trim();
        let mut guard = self.record.lock().unwrap_or_else(|e| e.into_inner());
        let was_wifi_set = self.default_wifi_usable(&guard);
        let old_ssid = guard.wifi_ssid.clone();

        if trimmed == "default" {
            guard.wifi_ssid = None;
            guard.wifi_credentials = None;
            guard.sealed_wifi_credentials = None;
        } else {
            guard
                .additional_wifi_credentials
                .retain(|e| e.id() != trimmed);
        }

        self.revalidate_credentials(&guard);
        atomic_write_json(&self.config_path, &*guard)?;
        Ok(self.wifi_change_outcome(was_wifi_set, old_ssid, &guard))
    }

    /// Retrieve and unseal Wi-Fi `(ssid, credentials)` by ID (`None` or `Some("default")` for default).
    pub fn get_wifi_credentials(
        &self,
        id: Option<&str>,
    ) -> Result<Option<(String, String)>, ConfigStorageError> {
        let target_id = id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("default");
        let guard = self.record.lock().unwrap_or_else(|e| e.into_inner());
        if target_id == "default" {
            return unseal_default_wifi(&guard, &*self.seal);
        }

        let Some(entry) = guard
            .additional_wifi_credentials
            .iter()
            .find(|e| e.id() == target_id)
        else {
            return Ok(None);
        };
        let Some(ssid) = entry.ssid() else {
            return Ok(None);
        };
        let password = entry.open_secret(&*self.seal)?;
        Ok(Some((ssid.to_string(), password)))
    }

    /// Set or update the default (`None` or `Some("default")`) or named Thread operational dataset.
    pub fn set_thread_dataset(
        &self,
        id: Option<&str>,
        dataset_hex: &str,
    ) -> Result<CredentialChangeOutcome, ConfigStorageError> {
        let meta = parse_thread_dataset_hex(dataset_hex)?;
        let trimmed_dataset = dataset_hex.trim();

        let is_default = match id {
            None => true,
            Some(raw_id) => {
                let trimmed = raw_id.trim();
                if trimmed.is_empty() {
                    return Err(ConfigStorageError::EmptyCredentialId(raw_id.to_string()));
                }
                if trimmed.eq_ignore_ascii_case("delete") {
                    return Err(ConfigStorageError::ReservedCredentialId(
                        trimmed.to_string(),
                    ));
                }
                if trimmed == "default" {
                    true
                } else if trimmed.eq_ignore_ascii_case("default") {
                    return Err(ConfigStorageError::ReservedCredentialId(
                        trimmed.to_string(),
                    ));
                } else {
                    false
                }
            }
        };

        let mut guard = self.record.lock().unwrap_or_else(|e| e.into_inner());
        let was_thread_set = self.default_thread_usable(&guard);

        if is_default {
            let sealed = self
                .seal
                .seal(AAD_CONFIG_THREAD_DATASET, trimmed_dataset.as_bytes())?;
            guard.thread_dataset = None;
            guard.sealed_thread_dataset = Some(sealed);
            guard.thread_network_name = meta.network_name;
            guard.thread_ext_pan_id = meta.ext_pan_id;
        } else {
            let trimmed_id = id.map(str::trim).unwrap_or_default();
            if guard
                .additional_thread_credentials
                .iter()
                .any(|e| e.id().eq_ignore_ascii_case(trimmed_id) && e.id() != trimmed_id)
            {
                return Err(ConfigStorageError::DuplicateCredentialId(
                    trimmed_id.to_string(),
                ));
            }
            let mut entry = NamedCredentialEntry::try_new_thread(trimmed_id, trimmed_dataset)?;
            entry.seal_in_place(&*self.seal)?;
            if let Some(existing) = guard
                .additional_thread_credentials
                .iter_mut()
                .find(|e| e.id() == trimmed_id)
            {
                *existing = entry;
            } else {
                guard.additional_thread_credentials.push(entry);
            }
        }

        self.revalidate_credentials(&guard);
        atomic_write_json(&self.config_path, &*guard)?;
        Ok(self.thread_change_outcome(was_thread_set, &guard))
    }

    /// Create a new named Thread dataset profile, rejecting reserved IDs (`"default"`, `"delete"`)
    /// and any case-insensitive duplicate ID.
    pub fn add_named_thread_dataset(
        &self,
        id: &str,
        dataset_hex: &str,
    ) -> Result<(), ConfigStorageError> {
        let trimmed_id = id.trim();
        if trimmed_id.is_empty() {
            return Err(ConfigStorageError::EmptyCredentialId(id.to_string()));
        }
        if is_reserved_credential_id(trimmed_id) {
            return Err(ConfigStorageError::ReservedCredentialId(
                trimmed_id.to_string(),
            ));
        }
        let mut entry = NamedCredentialEntry::try_new_thread(trimmed_id, dataset_hex.trim())?;
        entry.seal_in_place(&*self.seal)?;

        let mut guard = self.record.lock().unwrap_or_else(|e| e.into_inner());
        if guard
            .additional_thread_credentials
            .iter()
            .any(|e| e.id().eq_ignore_ascii_case(trimmed_id))
        {
            return Err(ConfigStorageError::DuplicateCredentialId(
                trimmed_id.to_string(),
            ));
        }
        guard.additional_thread_credentials.push(entry);
        self.revalidate_credentials(&guard);
        atomic_write_json(&self.config_path, &*guard)?;
        Ok(())
    }

    /// Remove the default (`"default"`) or named Thread operational dataset.
    pub fn remove_thread_dataset(
        &self,
        id: &str,
    ) -> Result<CredentialChangeOutcome, ConfigStorageError> {
        let trimmed = id.trim();
        let mut guard = self.record.lock().unwrap_or_else(|e| e.into_inner());
        let was_thread_set = self.default_thread_usable(&guard);

        if trimmed == "default" {
            guard.thread_dataset = None;
            guard.sealed_thread_dataset = None;
            guard.thread_network_name = None;
            guard.thread_ext_pan_id = None;
        } else {
            guard
                .additional_thread_credentials
                .retain(|e| e.id() != trimmed);
        }

        self.revalidate_credentials(&guard);
        atomic_write_json(&self.config_path, &*guard)?;
        Ok(self.thread_change_outcome(was_thread_set, &guard))
    }

    /// Retrieve and unseal a Thread operational dataset hex string by ID (`None` or `Some("default")` for default).
    pub fn get_thread_dataset(
        &self,
        id: Option<&str>,
    ) -> Result<Option<String>, ConfigStorageError> {
        let target_id = id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("default");
        let guard = self.record.lock().unwrap_or_else(|e| e.into_inner());
        if target_id == "default" {
            return unseal_default_thread(&guard, &*self.seal);
        }

        let Some(entry) = guard
            .additional_thread_credentials
            .iter()
            .find(|e| e.id() == target_id)
        else {
            return Ok(None);
        };
        let ds = entry.open_secret(&*self.seal)?;
        Ok(Some(ds))
    }

    /// Return write-only summaries of all stored Wi-Fi and Thread credentials (`"default"` listed first),
    /// including ones the seal key cannot open, so clients can still replace or remove them.
    #[must_use]
    pub fn get_all_credentials(&self) -> CredentialsSummary {
        let guard = self.record.lock().unwrap_or_else(|e| e.into_inner());
        let mut wifi = Vec::new();
        if guard.wifi_credentials_set()
            && let Some(ref ssid) = guard.wifi_ssid
        {
            wifi.push(WifiCredentialSummary {
                id: "default".to_string(),
                ssid: ssid.clone(),
            });
        }
        for entry in &guard.additional_wifi_credentials {
            if let Some(ssid) = entry.ssid() {
                wifi.push(WifiCredentialSummary {
                    id: entry.id().to_string(),
                    ssid: ssid.to_string(),
                });
            }
        }

        let mut thread = Vec::new();
        if guard.thread_credentials_set() {
            thread.push(ThreadCredentialSummary {
                id: "default".to_string(),
                network_name: guard.thread_network_name.clone(),
                ext_pan_id: guard.thread_ext_pan_id.clone(),
            });
        }
        for entry in &guard.additional_thread_credentials {
            thread.push(ThreadCredentialSummary {
                id: entry.id().to_string(),
                network_name: entry.network_name().map(str::to_string),
                ext_pan_id: entry.ext_pan_id().map(str::to_string),
            });
        }

        CredentialsSummary { wifi, thread }
    }

    /// Record that `repair_restored_peers` has completed for `scope_server_id`.
    /// Returns `Ok(true)` if `scope_server_id` was newly added, or `Ok(false)` if already recorded.
    pub fn mark_peer_settings_repaired(
        &self,
        scope_server_id: &str,
    ) -> Result<bool, ConfigStorageError> {
        let trimmed = scope_server_id.trim();
        if trimmed.is_empty() {
            return Ok(false);
        }
        let mut guard = self.record.lock().unwrap_or_else(|e| e.into_inner());
        if guard
            .peer_settings_repaired_for
            .iter()
            .any(|s| s == trimmed)
        {
            return Ok(false);
        }
        guard.peer_settings_repaired_for.push(trimmed.to_string());
        atomic_write_json(&self.config_path, &*guard)?;
        Ok(true)
    }

    /// Load optional `cert-context.json` group key sets when `disable_auto_subscription` is `true`.
    pub fn load_cert_context_group_key_sets(
        storage_path: impl AsRef<Path>,
        disable_auto_subscription: bool,
    ) -> Result<Vec<CertContextGroupKeySet>, ConfigStorageError> {
        if !disable_auto_subscription {
            return Ok(Vec::new());
        }
        let base = storage_path.as_ref();
        let candidate = if base.extension().and_then(|s| s.to_str()) == Some("json") {
            base.to_path_buf()
        } else {
            base.join("cert-context.json")
        };
        if !candidate.is_file() {
            return Ok(Vec::new());
        }
        let bytes = fs::read(&candidate).map_err(|e| ConfigStorageError::Io(e.to_string()))?;
        let val: serde_json::Value =
            serde_json::from_slice(&bytes).map_err(|e| ConfigStorageError::Codec(e.to_string()))?;
        if let Some(arr) = val
            .get("groupKeySets")
            .or_else(|| val.get("group_key_sets"))
            .or_else(|| val.get("values").and_then(|v| v.get("groupKeySets")))
        {
            let sets: Vec<CertContextGroupKeySet> = serde_json::from_value(arr.clone())
                .map_err(|e| ConfigStorageError::Codec(e.to_string()))?;
            return Ok(sets);
        }
        if val.is_array() {
            let sets: Vec<CertContextGroupKeySet> = serde_json::from_value(val)
                .map_err(|e| ConfigStorageError::Codec(e.to_string()))?;
            return Ok(sets);
        }
        Ok(Vec::new())
    }

    /// Flush current state atomically to `config.json`.
    pub fn flush(&self) -> Result<(), ConfigStorageError> {
        let guard = self.record.lock().unwrap_or_else(|e| e.into_inner());
        atomic_write_json(&self.config_path, &*guard)
    }

    /// Capture a redacted point-in-time [`ConfigStorageSnapshot`] (`ADR-0003`).
    pub fn diagnostic_snapshot(&self) -> Result<ConfigStorageSnapshot, ConfigStorageError> {
        let guard = self.record.lock().unwrap_or_else(|e| e.into_inner());
        let snap = ConfigStorageSnapshot {
            server_id: self.server_id.clone(),
            config_path: self.config_path.clone(),
            fabric_label: guard.fabric_label.clone(),
            fabric_label_locked: guard.fabric_label_locked,
            next_node_id: guard.next_node_id,
            wifi_credentials_set: self.default_wifi_usable(&guard),
            wifi_ssid: guard.wifi_ssid.clone(),
            thread_credentials_set: self.default_thread_usable(&guard),
            named_wifi_ids: guard
                .additional_wifi_credentials
                .iter()
                .map(|e| e.id().to_string())
                .collect(),
            named_thread_ids: guard
                .additional_thread_credentials
                .iter()
                .map(|e| e.id().to_string())
                .collect(),
            peer_settings_repaired_for: guard.peer_settings_repaired_for.clone(),
        };
        snap.validate()?;
        Ok(snap)
    }
}
