//! Two-step HTTP **OTA Upload Ticket** registry (`OtaUploadRegistry`, `OtaUploadTicket`, `OtaUploadConfig`)
//! staging `.ota` firmware images into `OtaBlobStore` and `ControllerStore` (`ADR-0004`).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::time::Instant;

use rs_matter_controller::controller::MatterController;
use rs_matter_controller::rs_matter::ota::{OtaDigestType, OtaImageHeader};
use rs_matter_controller::store::{
    ControllerStore, OtaBlobStore, OtaImageMetadataRecord, OtaImageSource, compute_ota_digest,
};

/// Default maximum concurrent OTA upload reservations/streams (`--ota-upload-max-in-flight`, default `5`).
pub const DEFAULT_OTA_UPLOAD_MAX_IN_FLIGHT: usize = 5;
/// Default maximum OTA firmware image size in megabytes (`--ota-upload-max-size-mb`, default `64` MiB).
pub const DEFAULT_OTA_UPLOAD_MAX_SIZE_MB: u64 = 64;
/// Default reservation time-to-live in seconds (`60` seconds).
pub const DEFAULT_OTA_UPLOAD_TTL_SECS: u64 = 60;
/// Default reservation time-to-live duration (`60` seconds).
pub const RESERVATION_TTL: Duration = Duration::from_secs(DEFAULT_OTA_UPLOAD_TTL_SECS);
/// Subdirectory under `<storage_path>` or `<ota_provider_dir>` used for temporary `.ota` staging.
pub const OTA_UPLOADS_SUBDIR: &str = "ota-uploads";
/// Open Home Foundation `ServerErrorCode::OtaUploadError` numeric code (`101`).
pub const OTA_UPLOAD_ERROR_CODE: u16 = 101;

/// Typed error taxonomy for **OTA Upload Ticket** reservation and HTTP upload staging (`CODING_STANDARDS.md`).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum OtaUploadError {
    #[error("OTA updates are disabled (--disable-ota)")]
    OtaDisabled,

    #[error("maximum concurrent OTA uploads in flight reached (limit {max_in_flight})")]
    MaxInFlightExceeded { max_in_flight: usize },

    #[error("invalid OTA upload configuration: {0}")]
    InvalidConfig(String),

    #[error("invalid OTA upload ticket: {0}")]
    InvalidTicket(String),

    #[error("unknown OTA upload id")]
    UnknownTicket,

    #[error("OTA upload ticket has expired")]
    TicketExpired,

    #[error("OTA upload ticket has already been used")]
    TicketAlreadyConsumed,

    #[error("OTA upload ticket was issued to a different peer IP")]
    PeerIpMismatch,

    #[error("OTA upload staging directory security check failed: {0}")]
    StagingDirectory(String),

    #[error("OTA upload payload exceeds maximum allowed size of {max_size_bytes} bytes")]
    PayloadTooLarge { max_size_bytes: u64 },

    #[error("OTA image validation or storage failed: {0}")]
    ValidationFailed(String),
}

impl OtaUploadError {
    /// Return the Open Home Foundation `ServerErrorCode` (`101` for `OtaUploadError`).
    #[must_use]
    pub const fn error_code(&self) -> u16 {
        OTA_UPLOAD_ERROR_CODE
    }
}

const fn default_max_in_flight() -> usize {
    DEFAULT_OTA_UPLOAD_MAX_IN_FLIGHT
}

const fn default_max_size_mb() -> u64 {
    DEFAULT_OTA_UPLOAD_MAX_SIZE_MB
}

const fn default_ttl_secs() -> u64 {
    DEFAULT_OTA_UPLOAD_TTL_SECS
}

const fn default_ota_enabled() -> bool {
    true
}

/// Configuration for [`OtaUploadRegistry`] (`ADR-0004`, `CODING_STANDARDS.md`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "RawOtaUploadConfig", into = "RawOtaUploadConfig")]
pub struct OtaUploadConfig {
    pub max_in_flight: usize,
    pub max_size_mb: u64,
    pub ttl_secs: u64,
    pub ota_enabled: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawOtaUploadConfig {
    #[serde(default = "default_max_in_flight")]
    max_in_flight: usize,
    #[serde(default = "default_max_size_mb")]
    max_size_mb: u64,
    #[serde(default = "default_ttl_secs")]
    ttl_secs: u64,
    #[serde(default = "default_ota_enabled")]
    ota_enabled: bool,
}

impl Default for OtaUploadConfig {
    fn default() -> Self {
        Self {
            max_in_flight: DEFAULT_OTA_UPLOAD_MAX_IN_FLIGHT,
            max_size_mb: DEFAULT_OTA_UPLOAD_MAX_SIZE_MB,
            ttl_secs: DEFAULT_OTA_UPLOAD_TTL_SECS,
            ota_enabled: true,
        }
    }
}

impl OtaUploadConfig {
    /// Construct and validate an [`OtaUploadConfig`].
    pub fn try_new(
        max_in_flight: usize,
        max_size_mb: u64,
        ttl_secs: u64,
    ) -> Result<Self, OtaUploadError> {
        let cfg = Self {
            max_in_flight,
            max_size_mb,
            ttl_secs,
            ota_enabled: true,
        };
        cfg.validate()?;
        Ok(cfg)
    }

    /// Validate bounds on [`OtaUploadConfig`].
    pub fn validate(&self) -> Result<(), OtaUploadError> {
        if self.max_in_flight == 0 {
            return Err(OtaUploadError::InvalidConfig(
                "OtaUploadConfig max_in_flight must be >= 1".to_string(),
            ));
        }
        if self.max_size_mb == 0 {
            return Err(OtaUploadError::InvalidConfig(
                "OtaUploadConfig max_size_mb must be >= 1".to_string(),
            ));
        }
        if self.max_size_mb.checked_mul(1024 * 1024).is_none() {
            return Err(OtaUploadError::InvalidConfig(
                "OtaUploadConfig max_size_mb overflows byte count".to_string(),
            ));
        }
        if self.ttl_secs == 0 {
            return Err(OtaUploadError::InvalidConfig(
                "OtaUploadConfig ttl_secs must be >= 1".to_string(),
            ));
        }
        Ok(())
    }

    /// Maximum allowed upload size in bytes (`max_size_mb * 1024 * 1024`).
    #[must_use]
    pub const fn max_size_bytes(&self) -> u64 {
        self.max_size_mb.saturating_mul(1024 * 1024)
    }

    /// Reservation TTL as a [`Duration`].
    #[must_use]
    pub const fn ttl(&self) -> Duration {
        Duration::from_secs(self.ttl_secs)
    }

    /// Set whether OTA uploads are enabled (`false` when `--disable-ota` is active).
    #[must_use]
    pub const fn with_ota_enabled(mut self, enabled: bool) -> Self {
        self.ota_enabled = enabled;
        self
    }
}

impl TryFrom<RawOtaUploadConfig> for OtaUploadConfig {
    type Error = OtaUploadError;

    fn try_from(raw: RawOtaUploadConfig) -> Result<Self, Self::Error> {
        let candidate = Self {
            max_in_flight: raw.max_in_flight,
            max_size_mb: raw.max_size_mb,
            ttl_secs: raw.ttl_secs,
            ota_enabled: raw.ota_enabled,
        };
        candidate.validate()?;
        Ok(candidate)
    }
}

impl From<OtaUploadConfig> for RawOtaUploadConfig {
    fn from(cfg: OtaUploadConfig) -> Self {
        Self {
            max_in_flight: cfg.max_in_flight,
            max_size_mb: cfg.max_size_mb,
            ttl_secs: cfg.ttl_secs,
            ota_enabled: cfg.ota_enabled,
        }
    }
}

/// Return `true` if `s` is a 32-character lowercase ASCII hexadecimal string (`/^[0-9a-f]{32}$/`).
#[must_use]
pub fn is_valid_upload_id(s: &str) -> bool {
    s.len() == 32
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn default_loopback_peer() -> String {
    "loopback".to_string()
}

fn is_loopback_peer(s: &str) -> bool {
    s == "loopback"
}

const fn is_false(b: &bool) -> bool {
    !*b
}

/// Single-use **OTA Upload Ticket** returned by `initiate_ota_upload` (`ADR-0004`, `CODING_STANDARDS.md`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "RawOtaUploadTicket", into = "RawOtaUploadTicket")]
pub struct OtaUploadTicket {
    upload_id: String,
    expires_in: u64,
    max_size: u64,
    peer_ip: String,
    consumed: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawOtaUploadTicket {
    upload_id: String,
    #[serde(alias = "expires_in_secs")]
    expires_in: u64,
    #[serde(alias = "max_size_bytes")]
    max_size: u64,
    #[serde(
        default = "default_loopback_peer",
        skip_serializing_if = "is_loopback_peer"
    )]
    peer_ip: String,
    #[serde(default, skip_serializing_if = "is_false")]
    consumed: bool,
}

impl OtaUploadTicket {
    /// Construct and validate a new unconsumed [`OtaUploadTicket`].
    pub fn try_new(
        upload_id: impl Into<String>,
        peer_ip: impl Into<String>,
        expires_in: u64,
        max_size: u64,
    ) -> Result<Self, OtaUploadError> {
        let raw_peer = peer_ip.into();
        let normalized_peer = if raw_peer.trim().is_empty() {
            String::new()
        } else {
            normalize_peer_ip(&raw_peer)
        };
        let ticket = Self {
            upload_id: upload_id.into(),
            expires_in,
            max_size,
            peer_ip: normalized_peer,
            consumed: false,
        };
        ticket.validate()?;
        Ok(ticket)
    }

    /// Validate structural invariants on [`OtaUploadTicket`] (`CODING_STANDARDS.md` Section 3):
    /// - 32-character lowercase hexadecimal `upload_id`
    /// - non-empty normalized `peer_ip`
    /// - `expires_in == 60`
    /// - `max_size > 0`
    pub fn validate(&self) -> Result<(), OtaUploadError> {
        if !is_valid_upload_id(&self.upload_id) {
            return Err(OtaUploadError::InvalidTicket(format!(
                "OtaUploadTicket upload_id `{}` must be 32 lowercase hexadecimal characters",
                self.upload_id
            )));
        }
        if self.peer_ip.trim().is_empty() {
            return Err(OtaUploadError::InvalidTicket(
                "OtaUploadTicket peer_ip must not be empty".to_string(),
            ));
        }
        if self.expires_in != DEFAULT_OTA_UPLOAD_TTL_SECS {
            return Err(OtaUploadError::InvalidTicket(format!(
                "OtaUploadTicket expires_in must be {DEFAULT_OTA_UPLOAD_TTL_SECS}, found {}",
                self.expires_in
            )));
        }
        if self.max_size == 0 {
            return Err(OtaUploadError::InvalidTicket(
                "OtaUploadTicket max_size must be > 0".to_string(),
            ));
        }
        Ok(())
    }

    /// Transition this ticket from unconsumed (`false`) to consumed (`true`).
    /// Fails if the ticket has already been consumed.
    pub fn mark_consumed(&mut self) -> Result<(), OtaUploadError> {
        if self.consumed {
            return Err(OtaUploadError::TicketAlreadyConsumed);
        }
        self.consumed = true;
        Ok(())
    }

    #[must_use]
    pub fn upload_id(&self) -> &str {
        &self.upload_id
    }

    #[must_use]
    pub const fn expires_in(&self) -> u64 {
        self.expires_in
    }

    #[must_use]
    pub const fn expires_in_secs(&self) -> u64 {
        self.expires_in
    }

    #[must_use]
    pub const fn max_size(&self) -> u64 {
        self.max_size
    }

    #[must_use]
    pub const fn max_size_bytes(&self) -> u64 {
        self.max_size
    }

    #[must_use]
    pub fn peer_ip(&self) -> &str {
        &self.peer_ip
    }

    #[must_use]
    pub const fn is_consumed(&self) -> bool {
        self.consumed
    }

    /// Serialize the wire response payload (`{ "upload_id": ..., "expires_in": 60, "max_size": ... }`).
    #[must_use]
    pub fn to_wire_json(&self) -> serde_json::Value {
        serde_json::json!({
            "upload_id": self.upload_id,
            "expires_in": self.expires_in,
            "max_size": self.max_size,
        })
    }
}

impl TryFrom<RawOtaUploadTicket> for OtaUploadTicket {
    type Error = OtaUploadError;

    fn try_from(raw: RawOtaUploadTicket) -> Result<Self, Self::Error> {
        let normalized_peer = if raw.peer_ip.trim().is_empty() {
            String::new()
        } else {
            normalize_peer_ip(&raw.peer_ip)
        };
        let candidate = Self {
            upload_id: raw.upload_id,
            expires_in: raw.expires_in,
            max_size: raw.max_size,
            peer_ip: normalized_peer,
            consumed: raw.consumed,
        };
        candidate.validate()?;
        Ok(candidate)
    }
}

impl From<OtaUploadTicket> for RawOtaUploadTicket {
    fn from(ticket: OtaUploadTicket) -> Self {
        Self {
            upload_id: ticket.upload_id,
            expires_in: ticket.expires_in,
            max_size: ticket.max_size,
            peer_ip: ticket.peer_ip,
            consumed: ticket.consumed,
        }
    }
}

/// Normalize a client peer address or Unix domain socket identifier for **OTA Upload Ticket** IP binding (`ADR-0004`).
///
/// Maps `"127.0.0.1"`, `"::1"`, `"::ffff:127.0.0.1"`, `"[::1]"`, and Unix domain sockets to `"loopback"`.
#[must_use]
pub fn normalize_peer_ip(peer: &str) -> String {
    let trimmed = peer.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("loopback")
        || trimmed.eq_ignore_ascii_case("localhost")
        || trimmed.eq_ignore_ascii_case("unix")
        || trimmed.starts_with('/')
        || trimmed.starts_with('@')
        || trimmed.to_ascii_lowercase().starts_with("unix:")
    {
        return "loopback".to_string();
    }

    // Strip optional `[addr]:port` brackets or `ip:port` socket suffix.
    if let Ok(sock) = trimmed.parse::<SocketAddr>() {
        return normalize_ip_addr(sock.ip());
    }

    let unbracketed = if let Some(rest) = trimmed.strip_prefix('[') {
        if let Some(end_idx) = rest.find(']') {
            &rest[..end_idx]
        } else {
            rest
        }
    } else {
        trimmed
    };

    // Strip IPv6 `%scope` suffix if present before parsing.
    let without_scope = unbracketed.split('%').next().unwrap_or(unbracketed);

    if let Ok(ip) = without_scope.parse::<IpAddr>() {
        return normalize_ip_addr(ip);
    }

    let lower = without_scope.to_ascii_lowercase();
    if lower == "127.0.0.1" || lower == "::1" || lower == "::ffff:127.0.0.1" {
        return "loopback".to_string();
    }
    if let Some(v4_suffix) = lower.strip_prefix("::ffff:") {
        if let Ok(v4) = v4_suffix.parse::<std::net::Ipv4Addr>() {
            return normalize_ip_addr(IpAddr::V4(v4));
        }
    }

    lower
}

/// Alias for [`normalize_peer_ip`].
#[must_use]
pub fn normalize_peer(peer: &str) -> String {
    normalize_peer_ip(peer)
}

fn normalize_ip_addr(ip: IpAddr) -> String {
    match ip {
        IpAddr::V4(v4) => {
            if v4.is_loopback() {
                "loopback".to_string()
            } else {
                v4.to_string()
            }
        }
        IpAddr::V6(v6) => {
            if v6.is_loopback() {
                return "loopback".to_string();
            }
            if let Some(mapped_v4) = v6.to_ipv4_mapped() {
                if mapped_v4.is_loopback() {
                    "loopback".to_string()
                } else {
                    mapped_v4.to_string()
                }
            } else {
                v6.to_string().to_ascii_lowercase()
            }
        }
    }
}

/// Wire payload returned on `200 OK` from `POST /ota-upload/:ticket_id` and `check_node_update`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    try_from = "RawMatterSoftwareVersion",
    into = "RawMatterSoftwareVersion"
)]
pub struct MatterSoftwareVersion {
    pub vid: u16,
    pub pid: u16,
    pub software_version: u32,
    pub software_version_string: String,
    pub firmware_information: Option<String>,
    pub min_applicable_software_version: u32,
    pub max_applicable_software_version: u32,
    pub release_notes_url: Option<String>,
    pub update_source: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawMatterSoftwareVersion {
    vid: u16,
    pid: u16,
    software_version: u32,
    software_version_string: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    firmware_information: Option<String>,
    min_applicable_software_version: u32,
    max_applicable_software_version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    release_notes_url: Option<String>,
    update_source: String,
}

impl MatterSoftwareVersion {
    /// Construct a [`MatterSoftwareVersion`] from a verified [`OtaImageMetadataRecord`].
    #[must_use]
    pub fn from_metadata_record(
        record: &OtaImageMetadataRecord,
        release_notes_url: Option<String>,
    ) -> Self {
        let update_source = match record.source {
            OtaImageSource::DclMainNet => "main-net-dcl",
            OtaImageSource::DclTestNet => "test-net-dcl",
            OtaImageSource::LocalFile => "local",
        };
        Self {
            vid: record.vendor_id,
            pid: record.product_id,
            software_version: record.software_version,
            software_version_string: record.software_version_string.clone(),
            firmware_information: None,
            min_applicable_software_version: record.min_applicable_version.unwrap_or(0),
            max_applicable_software_version: record
                .max_applicable_version
                .unwrap_or_else(|| record.software_version.saturating_sub(1)),
            release_notes_url,
            update_source: update_source.to_string(),
        }
    }

    /// Validate structural invariants on [`MatterSoftwareVersion`].
    pub fn validate(&self) -> Result<(), OtaUploadError> {
        if self.vid == 0 || self.pid == 0 {
            return Err(OtaUploadError::ValidationFailed(
                "MatterSoftwareVersion vid and pid must be non-zero".to_string(),
            ));
        }
        if self.software_version_string.trim().is_empty() {
            return Err(OtaUploadError::ValidationFailed(
                "MatterSoftwareVersion software_version_string must not be empty".to_string(),
            ));
        }
        if !matches!(
            self.update_source.as_str(),
            "local" | "main-net-dcl" | "test-net-dcl"
        ) {
            return Err(OtaUploadError::ValidationFailed(format!(
                "invalid MatterSoftwareVersion update_source `{}`",
                self.update_source
            )));
        }
        Ok(())
    }
}

impl TryFrom<RawMatterSoftwareVersion> for MatterSoftwareVersion {
    type Error = OtaUploadError;

    fn try_from(raw: RawMatterSoftwareVersion) -> Result<Self, Self::Error> {
        let candidate = Self {
            vid: raw.vid,
            pid: raw.pid,
            software_version: raw.software_version,
            software_version_string: raw.software_version_string,
            firmware_information: raw.firmware_information,
            min_applicable_software_version: raw.min_applicable_software_version,
            max_applicable_software_version: raw.max_applicable_software_version,
            release_notes_url: raw.release_notes_url,
            update_source: raw.update_source,
        };
        candidate.validate()?;
        Ok(candidate)
    }
}

impl From<MatterSoftwareVersion> for RawMatterSoftwareVersion {
    fn from(ver: MatterSoftwareVersion) -> Self {
        Self {
            vid: ver.vid,
            pid: ver.pid,
            software_version: ver.software_version,
            software_version_string: ver.software_version_string,
            firmware_information: ver.firmware_information,
            min_applicable_software_version: ver.min_applicable_software_version,
            max_applicable_software_version: ver.max_applicable_software_version,
            release_notes_url: ver.release_notes_url,
            update_source: ver.update_source,
        }
    }
}

/// Point-in-time diagnostic snapshot of [`OtaUploadRegistry`] (`ADR-0004`, `CODING_STANDARDS.md`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    try_from = "RawOtaUploadRegistrySnapshot",
    into = "RawOtaUploadRegistrySnapshot"
)]
pub struct OtaUploadRegistrySnapshot {
    pub active_reservations: usize,
    pub active_in_flight_uploads: usize,
    pub max_in_flight: usize,
    pub max_size_bytes: u64,
    pub total_committed_uploads: u64,
    pub total_rejected_uploads: u64,
    pub expired_tickets_swept: u64,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawOtaUploadRegistrySnapshot {
    active_reservations: usize,
    active_in_flight_uploads: usize,
    max_in_flight: usize,
    max_size_bytes: u64,
    total_committed_uploads: u64,
    total_rejected_uploads: u64,
    expired_tickets_swept: u64,
}

impl OtaUploadRegistrySnapshot {
    /// Validate invariants on [`OtaUploadRegistrySnapshot`] (`CODING_STANDARDS.md` Section 3):
    /// - `max_in_flight > 0`
    /// - `max_size_bytes > 0`
    /// - `active_reservations <= max_in_flight`
    /// - `active_in_flight_uploads <= max_in_flight`
    pub fn validate(&self) -> Result<(), OtaUploadError> {
        if self.max_in_flight == 0 {
            return Err(OtaUploadError::InvalidConfig(
                "OtaUploadRegistrySnapshot max_in_flight must be > 0".to_string(),
            ));
        }
        if self.max_size_bytes == 0 {
            return Err(OtaUploadError::InvalidConfig(
                "OtaUploadRegistrySnapshot max_size_bytes must be > 0".to_string(),
            ));
        }
        if self.active_reservations > self.max_in_flight {
            return Err(OtaUploadError::InvalidConfig(format!(
                "OtaUploadRegistrySnapshot active_reservations ({}) exceeds max_in_flight ({})",
                self.active_reservations, self.max_in_flight
            )));
        }
        if self.active_in_flight_uploads > self.max_in_flight {
            return Err(OtaUploadError::InvalidConfig(format!(
                "OtaUploadRegistrySnapshot active_in_flight_uploads ({}) exceeds max_in_flight ({})",
                self.active_in_flight_uploads, self.max_in_flight
            )));
        }
        Ok(())
    }
}

impl TryFrom<RawOtaUploadRegistrySnapshot> for OtaUploadRegistrySnapshot {
    type Error = OtaUploadError;

    fn try_from(raw: RawOtaUploadRegistrySnapshot) -> Result<Self, Self::Error> {
        let candidate = Self {
            active_reservations: raw.active_reservations,
            active_in_flight_uploads: raw.active_in_flight_uploads,
            max_in_flight: raw.max_in_flight,
            max_size_bytes: raw.max_size_bytes,
            total_committed_uploads: raw.total_committed_uploads,
            total_rejected_uploads: raw.total_rejected_uploads,
            expired_tickets_swept: raw.expired_tickets_swept,
        };
        candidate.validate()?;
        Ok(candidate)
    }
}

impl From<OtaUploadRegistrySnapshot> for RawOtaUploadRegistrySnapshot {
    fn from(snap: OtaUploadRegistrySnapshot) -> Self {
        Self {
            active_reservations: snap.active_reservations,
            active_in_flight_uploads: snap.active_in_flight_uploads,
            max_in_flight: snap.max_in_flight,
            max_size_bytes: snap.max_size_bytes,
            total_committed_uploads: snap.total_committed_uploads,
            total_rejected_uploads: snap.total_rejected_uploads,
            expired_tickets_swept: snap.expired_tickets_swept,
        }
    }
}

/// Structured HTTP response produced by [`OtaUploadRegistry::handle_http_upload`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OtaHttpUploadResponse {
    pub status_code: u16,
    pub headers: BTreeMap<String, String>,
    pub body: serde_json::Value,
    pub software_version: Option<MatterSoftwareVersion>,
}

impl OtaHttpUploadResponse {
    /// Return the HTTP status code (`200`, `400`, `404`, `405`, `413`, `503`).
    #[must_use]
    pub const fn status(&self) -> u16 {
        self.status_code
    }

    /// Look up a response header by case-insensitive name (e.g., `"Allow"`).
    #[must_use]
    pub fn header(&self, name: &str) -> Option<&str> {
        for (k, v) in &self.headers {
            if k.eq_ignore_ascii_case(name) {
                return Some(v.as_str());
            }
        }
        None
    }

    /// Extract `"error_code"` from a `400 Bad Request` JSON response body.
    #[must_use]
    pub fn error_code(&self) -> Option<u16> {
        self.body
            .get("error_code")
            .and_then(serde_json::Value::as_u64)
            .and_then(|v| u16::try_from(v).ok())
    }

    /// Extract `"message"` or `"error"` from a JSON error response body.
    #[must_use]
    pub fn message(&self) -> Option<&str> {
        self.body
            .get("message")
            .or_else(|| self.body.get("error"))
            .and_then(serde_json::Value::as_str)
    }

    fn json_response(status_code: u16, body: serde_json::Value) -> Self {
        let mut headers = BTreeMap::new();
        headers.insert("Content-Type".to_string(), "application/json".to_string());
        Self {
            status_code,
            headers,
            body,
            software_version: None,
        }
    }

    fn bad_request_101(message: impl Into<String>) -> Self {
        Self::json_response(
            400,
            serde_json::json!({
                "error_code": OTA_UPLOAD_ERROR_CODE,
                "message": message.into(),
            }),
        )
    }

    fn not_found() -> Self {
        Self::json_response(
            404,
            serde_json::json!({
                "error": "Upload id missing; request one via the initiate_ota_upload command",
            }),
        )
    }

    fn method_not_allowed() -> Self {
        let mut headers = BTreeMap::new();
        headers.insert("Allow".to_string(), "POST".to_string());
        Self {
            status_code: 405,
            headers,
            body: serde_json::Value::Null,
            software_version: None,
        }
    }

    fn payload_too_large(max_size_mb: u64) -> Self {
        Self::json_response(
            413,
            serde_json::json!({
                "error": format!("Firmware image exceeds the {max_size_mb} MB limit"),
            }),
        )
    }

    fn service_unavailable() -> Self {
        Self::json_response(
            503,
            serde_json::json!({
                "error": "Server is shutting down",
            }),
        )
    }
}

struct ReservationEntry {
    ticket: OtaUploadTicket,
    created_at: Instant,
    in_flight: bool,
    released: bool,
}

#[derive(Default)]
struct OtaUploadRegistryState {
    reservations: HashMap<String, ReservationEntry>,
    invalidated_vid_pids: BTreeSet<(u16, u16)>,
    total_committed_uploads: u64,
    total_rejected_uploads: u64,
    expired_tickets_swept: u64,
    fallback_counter: u64,
}

fn resolve_staging_temp_dir(base_or_temp_dir: &Path) -> PathBuf {
    if base_or_temp_dir
        .file_name()
        .and_then(|n| n.to_str())
        .map(|s| s == OTA_UPLOADS_SUBDIR)
        .unwrap_or(false)
    {
        base_or_temp_dir.to_path_buf()
    } else {
        base_or_temp_dir.join(OTA_UPLOADS_SUBDIR)
    }
}

fn is_orphan_ota_filename(file_name: &str) -> bool {
    let Some(stem) = file_name.strip_suffix(".ota") else {
        return false;
    };
    is_valid_upload_id(stem)
}

fn extract_ticket_id_segment(raw_ticket_id: &str) -> &str {
    let without_query = raw_ticket_id.split('?').next().unwrap_or(raw_ticket_id);
    let trimmed = without_query.trim();
    if let Some(after_prefix) = trimmed.strip_prefix("/ota-upload/") {
        after_prefix
    } else if trimmed == "/ota-upload" {
        ""
    } else {
        trimmed
    }
}

fn sanitize_error_paths(raw_msg: &str, staged_path: &Path, temp_dir: &Path) -> String {
    let mut sanitized = raw_msg.to_string();
    let staged_str = staged_path.to_string_lossy();
    if !staged_str.is_empty() {
        sanitized = sanitized.replace(staged_str.as_ref(), "<staged upload>");
    }
    let dir_str = temp_dir.to_string_lossy();
    if !dir_str.is_empty() {
        sanitized = sanitized.replace(dir_str.as_ref(), "<ota-uploads>");
    }
    sanitized
}

/// Two-step HTTP **OTA Upload Ticket** registry (`ADR-0004`).
#[derive(Clone)]
pub struct OtaUploadRegistry {
    base_dir: PathBuf,
    temp_dir: PathBuf,
    config: OtaUploadConfig,
    ttl_override: Option<Duration>,
    state: Arc<Mutex<OtaUploadRegistryState>>,
}

impl fmt::Debug for OtaUploadRegistry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let snap = self.diagnostic_snapshot();
        f.debug_struct("OtaUploadRegistry")
            .field("temp_dir", &self.temp_dir)
            .field("config", &self.config)
            .field("active_reservations", &snap.active_reservations)
            .field("active_in_flight_uploads", &snap.active_in_flight_uploads)
            .finish()
    }
}

impl OtaUploadRegistry {
    /// Construct an [`OtaUploadRegistry`] storing staged `.ota` uploads under `<base_dir>/ota-uploads`.
    #[must_use]
    pub fn new(base_dir: impl AsRef<Path>, config: OtaUploadConfig) -> Self {
        let base_path = base_dir.as_ref().to_path_buf();
        let temp_dir = resolve_staging_temp_dir(&base_path);
        Self {
            base_dir: base_path,
            temp_dir,
            config,
            ttl_override: None,
            state: Arc::new(Mutex::new(OtaUploadRegistryState::default())),
        }
    }

    /// Override the effective reservation expiration duration while preserving `expires_in = 60` on wire tickets.
    #[must_use]
    pub const fn with_reservation_ttl(mut self, ttl: Duration) -> Self {
        self.ttl_override = Some(ttl);
        self
    }

    fn effective_ttl(&self) -> Duration {
        self.ttl_override.unwrap_or_else(|| self.config.ttl())
    }

    /// Return the base directory configured for this registry.
    #[must_use]
    pub fn base_dir(&self) -> &Path {
        &self.base_dir
    }

    /// Return the `<base_dir>/ota-uploads` staging directory path.
    #[must_use]
    pub fn temp_dir(&self) -> &Path {
        &self.temp_dir
    }

    /// Return the [`OtaUploadConfig`] for this registry.
    #[must_use]
    pub const fn config(&self) -> &OtaUploadConfig {
        &self.config
    }

    /// Return all `(vendor_id, product_id)` pairs whose cached update lookups were invalidated by local uploads.
    #[must_use]
    pub fn invalidated_vid_pids(&self) -> Vec<(u16, u16)> {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .invalidated_vid_pids
            .iter()
            .copied()
            .collect()
    }

    /// Ensure `<base_dir>/ota-uploads` exists as a real non-symlink directory with mode `0o700`.
    pub fn ensure_secure_temp_dir(&self) -> Result<(), OtaUploadError> {
        if let Some(parent) = self.temp_dir.parent() {
            if !parent.as_os_str().is_empty() && !parent.exists() {
                fs::create_dir_all(parent).map_err(|e| {
                    OtaUploadError::StagingDirectory(format!(
                        "failed to create parent directory: {e}"
                    ))
                })?;
            }
        }

        match fs::symlink_metadata(&self.temp_dir) {
            Ok(meta) => {
                if meta.file_type().is_symlink() {
                    return Err(OtaUploadError::StagingDirectory(
                        "OTA upload staging directory must not be a symlink".to_string(),
                    ));
                }
                if !meta.file_type().is_dir() {
                    return Err(OtaUploadError::StagingDirectory(
                        "OTA upload staging path is not a directory".to_string(),
                    ));
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::DirBuilderExt as _;
                    let mut builder = fs::DirBuilder::new();
                    builder.recursive(true).mode(0o700);
                    builder.create(&self.temp_dir).map_err(|e| {
                        OtaUploadError::StagingDirectory(format!(
                            "failed to create 0o700 staging directory: {e}"
                        ))
                    })?;
                }
                #[cfg(not(unix))]
                {
                    fs::create_dir_all(&self.temp_dir).map_err(|e| {
                        OtaUploadError::StagingDirectory(format!(
                            "failed to create staging directory: {e}"
                        ))
                    })?;
                }
            }
            Err(err) => {
                return Err(OtaUploadError::StagingDirectory(format!(
                    "failed to inspect staging directory metadata: {err}"
                )));
            }
        }

        let verified_meta = fs::symlink_metadata(&self.temp_dir).map_err(|e| {
            OtaUploadError::StagingDirectory(format!(
                "failed to verify staging directory symlink_metadata: {e}"
            ))
        })?;
        if verified_meta.file_type().is_symlink() || !verified_meta.file_type().is_dir() {
            return Err(OtaUploadError::StagingDirectory(
                "OTA upload staging path is not a real directory".to_string(),
            ));
        }

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let perms = fs::Permissions::from_mode(0o700);
            fs::set_permissions(&self.temp_dir, perms).map_err(|e| {
                OtaUploadError::StagingDirectory(format!(
                    "failed to set mode 0o700 on staging directory: {e}"
                ))
            })?;
        }

        Ok(())
    }

    /// Delete any leftover `/^[0-9a-f]{32}\.ota$/` staging files in `<base_dir>/ota-uploads` on startup
    /// and verify `0o700` directory permissions (`symlink_metadata` check rejecting symlinks).
    pub fn cleanup_orphan_uploads(&self) -> Result<usize, OtaUploadError> {
        self.ensure_secure_temp_dir()?;
        let entries = fs::read_dir(&self.temp_dir).map_err(|e| {
            OtaUploadError::StagingDirectory(format!("failed to read staging directory: {e}"))
        })?;

        let mut removed = 0usize;
        for entry_res in entries {
            let entry = entry_res.map_err(|e| {
                OtaUploadError::StagingDirectory(format!(
                    "failed to read staging directory entry: {e}"
                ))
            })?;
            let file_name = entry.file_name();
            let Some(name_str) = file_name.to_str() else {
                continue;
            };
            if !is_orphan_ota_filename(name_str) {
                continue;
            }
            let file_type = entry.file_type().map_err(|e| {
                OtaUploadError::StagingDirectory(format!("failed to inspect entry type: {e}"))
            })?;
            if file_type.is_file() || file_type.is_symlink() {
                fs::remove_file(entry.path()).map_err(|e| {
                    OtaUploadError::StagingDirectory(format!(
                        "failed to remove orphan staging file `{name_str}`: {e}"
                    ))
                })?;
                removed = removed.saturating_add(1);
            }
        }

        Ok(removed)
    }

    /// Alias for [`OtaUploadRegistry::cleanup_orphan_uploads`].
    pub fn cleanup_orphans(&self) -> Result<usize, OtaUploadError> {
        self.cleanup_orphan_uploads()
    }

    fn sweep_expired_locked(state: &mut OtaUploadRegistryState, now: Instant, ttl: Duration) {
        let mut expired_ids = Vec::new();
        for (id, entry) in &state.reservations {
            if !entry.in_flight && now.duration_since(entry.created_at) >= ttl {
                expired_ids.push((id.clone(), entry.ticket.is_consumed()));
            }
        }
        for (id, was_consumed) in expired_ids {
            state.reservations.remove(&id);
            if !was_consumed {
                state.expired_tickets_swept = state.expired_tickets_swept.saturating_add(1);
            }
        }
    }

    fn active_slot_count_locked(state: &OtaUploadRegistryState) -> usize {
        state
            .reservations
            .values()
            .filter(|entry| !entry.released)
            .count()
    }

    /// Sweep expired unconsumed tickets and return the total count of swept tickets so far.
    pub fn sweep_expired(&self) -> u64 {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        Self::sweep_expired_locked(&mut state, Instant::now(), self.effective_ttl());
        state.expired_tickets_swept
    }

    /// Reserve a single-use 32-char lowercase hex **OTA Upload Ticket** bound to `normalize_peer_ip(peer_ip)`.
    pub fn reserve_ticket(&self, peer_ip: &str) -> Result<OtaUploadTicket, OtaUploadError> {
        self.config.validate()?;
        if !self.config.ota_enabled {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.total_rejected_uploads = state.total_rejected_uploads.saturating_add(1);
            return Err(OtaUploadError::OtaDisabled);
        }

        self.ensure_secure_temp_dir()?;

        let now = Instant::now();
        let ttl = self.effective_ttl();
        let normalized_peer = normalize_peer_ip(peer_ip);

        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        Self::sweep_expired_locked(&mut state, now, ttl);

        let active_slots = Self::active_slot_count_locked(&state);
        if active_slots >= self.config.max_in_flight {
            state.total_rejected_uploads = state.total_rejected_uploads.saturating_add(1);
            return Err(OtaUploadError::MaxInFlightExceeded {
                max_in_flight: self.config.max_in_flight,
            });
        }

        let upload_id = loop {
            let mut random_bytes = [0u8; 16];
            if getrandom::getrandom(&mut random_bytes).is_err() {
                state.fallback_counter = state.fallback_counter.wrapping_add(1);
                let counter_bytes = state.fallback_counter.to_le_bytes();
                random_bytes[..8].copy_from_slice(&counter_bytes);
                random_bytes[8..].copy_from_slice(&counter_bytes);
            }
            let candidate = hex::encode(random_bytes);
            if !state.reservations.contains_key(&candidate) {
                break candidate;
            }
        };

        let ticket = OtaUploadTicket {
            upload_id: upload_id.clone(),
            expires_in: self.config.ttl_secs,
            max_size: self.config.max_size_bytes(),
            peer_ip: normalized_peer,
            consumed: false,
        };

        state.reservations.insert(
            upload_id,
            ReservationEntry {
                ticket: ticket.clone(),
                created_at: now,
                in_flight: false,
                released: false,
            },
        );

        Ok(ticket)
    }

    /// WebSocket command entrypoint (`initiate_ota_upload`).
    pub fn initiate_ota_upload(&self, peer_ip: &str) -> Result<OtaUploadTicket, OtaUploadError> {
        self.reserve_ticket(peer_ip)
    }

    /// Alias for [`OtaUploadRegistry::reserve_ticket`] (`reserve_ota_upload`).
    pub fn reserve_ota_upload(&self, peer_ip: &str) -> Result<OtaUploadTicket, OtaUploadError> {
        self.reserve_ticket(peer_ip)
    }

    /// Cancel an unconsumed **OTA Upload Ticket** if owned by `peer_ip`.
    pub fn cancel_ota_upload(
        &self,
        ticket_id: &str,
        peer_ip: &str,
    ) -> Result<bool, OtaUploadError> {
        let clean_id = extract_ticket_id_segment(ticket_id);
        if !is_valid_upload_id(clean_id) {
            return Ok(false);
        }
        let norm_peer = normalize_peer_ip(peer_ip);
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let Some(entry) = state.reservations.get(clean_id) else {
            return Ok(false);
        };
        if entry.ticket.is_consumed() || entry.in_flight {
            return Ok(false);
        }
        if entry.ticket.peer_ip() != norm_peer {
            return Err(OtaUploadError::PeerIpMismatch);
        }
        state.reservations.remove(clean_id);
        Ok(true)
    }

    fn release_slot(&self, upload_id: &str, committed: bool) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = state.reservations.get_mut(upload_id) {
            entry.in_flight = false;
            entry.released = true;
        }
        if committed {
            state.total_committed_uploads = state.total_committed_uploads.saturating_add(1);
        } else {
            state.total_rejected_uploads = state.total_rejected_uploads.saturating_add(1);
        }
    }

    /// Handle an HTTP upload request to `/ota-upload/:ticket_id` (`ADR-0004`):
    /// - `shutting_down` -> `503 Service Unavailable`
    /// - `method != "POST"` -> `405 Method Not Allowed` (`Allow: POST`)
    /// - Missing or non-32-hex `ticket_id` -> `404 Not Found`
    /// - Unknown, expired, already consumed (`consumed = true`), or peer IP mismatch -> `400 Bad Request` (`error_code: 101`)
    /// - `Content-Length > max_size_bytes` or streamed bytes `> max_size_bytes` -> `413 Payload Too Large`
    /// - Stages `<temp_dir>/<upload_id>.ota` with `create_new(true)` (`O_CREAT | O_EXCL`), validates `OtaImageHeader` + inner payload digest, commits to `OtaBlobStore` + `ControllerStore`, removes staged file, and returns `200 OK` with [`MatterSoftwareVersion`] (`update_source: "local"`).
    #[allow(clippy::too_many_arguments)]
    pub async fn handle_http_upload(
        &self,
        method: &str,
        ticket_id: &str,
        peer_ip: &str,
        content_length: Option<u64>,
        body_chunks: &[&[u8]],
        shutting_down: bool,
        ota_blob_store: &dyn OtaBlobStore,
        controller_store: &dyn ControllerStore,
    ) -> OtaHttpUploadResponse {
        if shutting_down {
            return OtaHttpUploadResponse::service_unavailable();
        }
        if !method.trim().eq_ignore_ascii_case("POST") {
            return OtaHttpUploadResponse::method_not_allowed();
        }

        let clean_ticket_id = extract_ticket_id_segment(ticket_id);
        if !is_valid_upload_id(clean_ticket_id) {
            return OtaHttpUploadResponse::not_found();
        }

        if !self.config.ota_enabled {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.total_rejected_uploads = state.total_rejected_uploads.saturating_add(1);
            return OtaHttpUploadResponse::bad_request_101("OTA is disabled");
        }

        let norm_peer = normalize_peer_ip(peer_ip);
        let now = Instant::now();
        let ttl = self.effective_ttl();
        let max_size_bytes = self.config.max_size_bytes();

        // Atomically validate and claim the reservation before streaming begins.
        {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let Some(entry) = state.reservations.get_mut(clean_ticket_id) else {
                state.total_rejected_uploads = state.total_rejected_uploads.saturating_add(1);
                Self::sweep_expired_locked(&mut state, now, ttl);
                return OtaHttpUploadResponse::bad_request_101("Unknown OTA upload id");
            };

            if entry.ticket.is_consumed() {
                state.total_rejected_uploads = state.total_rejected_uploads.saturating_add(1);
                return OtaHttpUploadResponse::bad_request_101(
                    "OTA upload ticket has already been used",
                );
            }

            if now.duration_since(entry.created_at) >= ttl {
                state.reservations.remove(clean_ticket_id);
                state.expired_tickets_swept = state.expired_tickets_swept.saturating_add(1);
                state.total_rejected_uploads = state.total_rejected_uploads.saturating_add(1);
                return OtaHttpUploadResponse::bad_request_101("OTA upload ticket has expired");
            }

            if entry.ticket.peer_ip() != norm_peer {
                state.total_rejected_uploads = state.total_rejected_uploads.saturating_add(1);
                return OtaHttpUploadResponse::bad_request_101(
                    "OTA upload ticket was issued to a different peer IP",
                );
            }

            if entry.ticket.mark_consumed().is_err() {
                state.total_rejected_uploads = state.total_rejected_uploads.saturating_add(1);
                return OtaHttpUploadResponse::bad_request_101(
                    "OTA upload ticket has already been used",
                );
            }
            entry.in_flight = true;
        }

        // Enforce Content-Length upfront before opening the staging file.
        if let Some(declared_len) = content_length {
            if declared_len > max_size_bytes {
                self.release_slot(clean_ticket_id, false);
                return OtaHttpUploadResponse::payload_too_large(self.config.max_size_mb);
            }
        }

        if let Err(err) = self.ensure_secure_temp_dir() {
            self.release_slot(clean_ticket_id, false);
            let sanitized = sanitize_error_paths(&err.to_string(), &self.temp_dir, &self.temp_dir);
            return OtaHttpUploadResponse::bad_request_101(sanitized);
        }

        let staged_path = self.temp_dir.join(format!("{clean_ticket_id}.ota"));

        let open_res = {
            let mut opts = OpenOptions::new();
            opts.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt as _;
                opts.mode(0o600);
            }
            opts.open(&staged_path)
        };

        let mut staged_file = match open_res {
            Ok(f) => f,
            Err(err) => {
                self.release_slot(clean_ticket_id, false);
                let sanitized =
                    sanitize_error_paths(&err.to_string(), &staged_path, &self.temp_dir);
                return OtaHttpUploadResponse::bad_request_101(format!(
                    "Failed to create staged OTA file: {sanitized}"
                ));
            }
        };

        let mut streamed_bytes = 0u64;
        for chunk in body_chunks {
            let next_total = streamed_bytes.saturating_add(chunk.len() as u64);
            if next_total > max_size_bytes {
                drop(staged_file);
                fs::remove_file(&staged_path).ok();
                self.release_slot(clean_ticket_id, false);
                return OtaHttpUploadResponse::payload_too_large(self.config.max_size_mb);
            }
            if let Err(err) = staged_file.write_all(chunk) {
                drop(staged_file);
                fs::remove_file(&staged_path).ok();
                self.release_slot(clean_ticket_id, false);
                let sanitized =
                    sanitize_error_paths(&err.to_string(), &staged_path, &self.temp_dir);
                return OtaHttpUploadResponse::bad_request_101(format!(
                    "Failed to write staged OTA file: {sanitized}"
                ));
            }
            streamed_bytes = next_total;
        }

        if let Err(err) = staged_file.sync_all() {
            drop(staged_file);
            fs::remove_file(&staged_path).ok();
            self.release_slot(clean_ticket_id, false);
            let sanitized = sanitize_error_paths(&err.to_string(), &staged_path, &self.temp_dir);
            return OtaHttpUploadResponse::bad_request_101(format!(
                "Failed to sync staged OTA file: {sanitized}"
            ));
        }
        drop(staged_file);

        let image_bytes = match fs::read(&staged_path) {
            Ok(bytes) => bytes,
            Err(err) => {
                fs::remove_file(&staged_path).ok();
                self.release_slot(clean_ticket_id, false);
                let sanitized =
                    sanitize_error_paths(&err.to_string(), &staged_path, &self.temp_dir);
                return OtaHttpUploadResponse::bad_request_101(format!(
                    "Failed to read staged OTA file: {sanitized}"
                ));
            }
        };

        // Always remove the staged file in `<temp_dir>/<upload_id>.ota` once read into memory.
        fs::remove_file(&staged_path).ok();

        let (header, _) = match OtaImageHeader::load(&image_bytes) {
            Ok(parsed) => parsed,
            Err(err) => {
                self.release_slot(clean_ticket_id, false);
                let sanitized =
                    sanitize_error_paths(&err.to_string(), &staged_path, &self.temp_dir);
                return OtaHttpUploadResponse::bad_request_101(format!(
                    "Invalid Matter OTA image header: {sanitized}"
                ));
            }
        };

        let outer_digest = match compute_ota_digest(OtaDigestType::Sha256, &image_bytes) {
            Ok(d) => d,
            Err(err) => {
                self.release_slot(clean_ticket_id, false);
                return OtaHttpUploadResponse::bad_request_101(format!(
                    "Failed to compute OTA digest: {err}"
                ));
            }
        };

        let designator = format!(
            "{:04x}-{:04x}-v{}",
            header.vendor_id, header.product_id, header.software_version
        );

        if let Err(err) = ota_blob_store
            .put_stream(&designator, &[&image_bytes])
            .await
        {
            self.release_slot(clean_ticket_id, false);
            let sanitized = sanitize_error_paths(&err.to_string(), &staged_path, &self.temp_dir);
            return OtaHttpUploadResponse::bad_request_101(format!(
                "Failed to store OTA image blob: {sanitized}"
            ));
        }

        let record = match ota_blob_store
            .verify_and_commit(
                &designator,
                image_bytes.len() as u64,
                OtaDigestType::Sha256,
                &outer_digest,
                OtaImageSource::LocalFile,
                controller_store,
            )
            .await
        {
            Ok(rec) => rec,
            Err(err) => {
                ota_blob_store.remove(&designator).await.ok();
                self.release_slot(clean_ticket_id, false);
                let sanitized =
                    sanitize_error_paths(&err.to_string(), &staged_path, &self.temp_dir);
                return OtaHttpUploadResponse::bad_request_101(format!(
                    "Invalid Matter OTA image: {sanitized}"
                ));
            }
        };

        {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state
                .invalidated_vid_pids
                .insert((record.vendor_id, record.product_id));
        }
        self.release_slot(clean_ticket_id, true);

        let sw_version =
            MatterSoftwareVersion::from_metadata_record(&record, header.release_notes_url);
        let body = serde_json::to_value(&sw_version).unwrap_or_else(|_| {
            serde_json::json!({
                "vid": sw_version.vid,
                "pid": sw_version.pid,
                "software_version": sw_version.software_version,
                "software_version_string": sw_version.software_version_string,
                "min_applicable_software_version": sw_version.min_applicable_software_version,
                "max_applicable_software_version": sw_version.max_applicable_software_version,
                "update_source": sw_version.update_source,
            })
        });

        let mut headers = BTreeMap::new();
        headers.insert("Content-Type".to_string(), "application/json".to_string());
        OtaHttpUploadResponse {
            status_code: 200,
            headers,
            body,
            software_version: Some(sw_version),
        }
    }

    /// Convenience wrapper around [`OtaUploadRegistry::handle_http_upload`] accepting a [`MatterController`].
    #[allow(clippy::too_many_arguments)]
    pub async fn claim_and_stream_upload(
        &self,
        ticket_id: &str,
        peer_ip: &str,
        content_length: Option<u64>,
        body_chunks: &[&[u8]],
        shutting_down: bool,
        ota_blob_store: &dyn OtaBlobStore,
        controller: &MatterController,
    ) -> OtaHttpUploadResponse {
        self.handle_http_upload(
            "POST",
            ticket_id,
            peer_ip,
            content_length,
            body_chunks,
            shutting_down,
            ota_blob_store,
            &**controller.store(),
        )
        .await
    }

    /// Capture a deterministic point-in-time [`OtaUploadRegistrySnapshot`] (`ADR-0004`, `CODING_STANDARDS.md`).
    #[must_use]
    pub fn diagnostic_snapshot(&self) -> OtaUploadRegistrySnapshot {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        Self::sweep_expired_locked(&mut state, Instant::now(), self.effective_ttl());

        let active_reservations =
            Self::active_slot_count_locked(&state).min(self.config.max_in_flight);
        let active_in_flight_uploads = state
            .reservations
            .values()
            .filter(|entry| entry.in_flight && !entry.released)
            .count()
            .min(self.config.max_in_flight);

        OtaUploadRegistrySnapshot {
            active_reservations,
            active_in_flight_uploads,
            max_in_flight: self.config.max_in_flight,
            max_size_bytes: self.config.max_size_bytes(),
            total_committed_uploads: state.total_committed_uploads,
            total_rejected_uploads: state.total_rejected_uploads,
            expired_tickets_swept: state.expired_tickets_swept,
        }
    }
}
