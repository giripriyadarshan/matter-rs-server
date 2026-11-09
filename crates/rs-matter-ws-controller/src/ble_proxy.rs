//! WebSocket BLE Proxy v1 protocol handler (`BleProxyHandler`, `BleProxyConnection`, `WebSocketBleProxy`)
//! implementing `rs_matter_controller::btp::{BleCentral, BleGattConnection, BleAdvertisement}`
//! as specified in `ADR-0004`.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use serde::{Deserialize, Serialize};
use tokio::sync::{broadcast, mpsc, oneshot, Notify};
use tokio::time::Instant;

use rs_matter_controller::btp::{
    BleAdvertisement, BleCentral, BleGattConnection, BtpFlags, MIN_ATT_MTU,
};
use rs_matter_controller::domain::Discriminator;
use rs_matter_controller::error::BleError;
use rs_matter_controller::rs_matter::transport::network::BtAddr;
use rs_matter_controller::store::BoxFuture;

/// Supported `/ble` WebSocket BLE Proxy protocol version (`1`).
pub const BLE_PROXY_PROTOCOL_VERSION: u32 = 1;
/// 10-second handshake deadline before closing with WebSocket code `4001`.
pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// 15-second WebSocket control ping interval after handshake completion.
pub const PING_INTERVAL: Duration = Duration::from_secs(15);
/// 45-second silence threshold before terminating an unresponsive proxy client.
pub const LIVENESS_TIMEOUT: Duration = Duration::from_secs(45);
/// 30-second wait for a BLE proxy client to connect when a scan starts with no connected proxies.
pub const SCAN_CONNECT_WAIT: Duration = Duration::from_secs(30);
/// 60-second timeout for outbound JSON GATT commands on `/ble`.
pub const COMMAND_TIMEOUT: Duration = Duration::from_secs(60);
/// 15-minute maximum age for peripheral ownership entries.
pub const OWNER_MAX_AGE: Duration = Duration::from_secs(15 * 60);
/// Default GATT connect timeout in milliseconds (`30000` ms).
pub const DEFAULT_CONNECT_TIMEOUT_MS: u64 = 30_000;
/// 3-byte binary frame header size (`[opcode: u8, connection_handle: u16 BE]`).
pub const BINARY_FRAME_HEADER_SIZE: usize = 3;

/// WebSocket close code when the client fails to complete the `hello` handshake within 10 seconds.
pub const CLOSE_CODE_HANDSHAKE_TIMEOUT: u16 = 4001;
/// WebSocket close code when the first JSON message is not `{"type": "hello", ...}`.
pub const CLOSE_CODE_EXPECTED_HELLO: u16 = 4002;
/// WebSocket close code when the client requests an unsupported protocol version (`!= 1`).
pub const CLOSE_CODE_UNSUPPORTED_VERSION: u16 = 4003;

/// Canonical 128-bit UUID for Matter BLE service (`0xFFF6`).
pub const CANONICAL_MATTER_SERVICE_UUID: &str = "0000FFF6-0000-1000-8000-00805F9B34FB";
/// Canonical 128-bit UUID for Matter BTP C1 write characteristic.
pub const CANONICAL_MATTER_C1_UUID: &str = "18EE2EF5-263D-4559-959F-4F9C429F9D11";
/// Canonical 128-bit UUID for Matter BTP C2 indication/notification characteristic.
pub const CANONICAL_MATTER_C2_UUID: &str = "18EE2EF5-263D-4559-959F-4F9C429F9D12";
/// Canonical 128-bit UUID for Matter BTP C3 additional commissioning data characteristic (OHF / matter.js variant).
pub const CANONICAL_MATTER_C3_UUID: &str = "18EE2EF5-263D-4559-959F-4F9C429F9D13";
/// Canonical 128-bit UUID for Matter BTP C3 additional commissioning data characteristic (Matter Core Spec variant).
pub const CANONICAL_MATTER_C3_SPEC_UUID: &str = "64630238-8772-45F2-B87D-748A83218F04";

/// Typed error taxonomy for `/ble` WebSocket BLE Proxy operations (`CODING_STANDARDS.md`).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BleProxyError {
    #[error("BLE proxy handshake failed (close_code={close_code}): {reason}")]
    Handshake { close_code: u16, reason: String },

    #[error("BLE proxy client not connected: {0}")]
    NotConnected(String),

    #[error("BLE proxy client disconnected: {0}")]
    ClientDisconnected(String),

    #[error("BLE proxy command `{command}` (id={id}) timed out")]
    CommandTimeout { id: u16, command: String },

    #[error("BLE proxy command failed ({code}): {message}")]
    CommandFailed {
        code: BleProxyErrorCode,
        message: String,
    },

    #[error("invalid BLE proxy binary frame: {0}")]
    BinaryFrame(String),

    #[error("invalid BLE proxy message or parameter: {0}")]
    InvalidMessage(String),
}

impl From<BleProxyError> for BleError {
    fn from(err: BleProxyError) -> Self {
        match err {
            BleProxyError::Handshake { reason, .. } => BleError::HandshakeFailed(reason),
            BleProxyError::NotConnected(msg) => BleError::AdapterUnavailable(msg),
            BleProxyError::ClientDisconnected(msg) => BleError::ConnectionLost(msg),
            BleProxyError::CommandTimeout { id, command } => BleError::ConnectionLost(format!(
                "BLE proxy command `{command}` (id={id}) timed out"
            )),
            BleProxyError::CommandFailed { code, message } => match code {
                BleProxyErrorCode::BluetoothUnavailable => {
                    BleError::AdapterUnavailable(format!("{code}: {message}"))
                }
                BleProxyErrorCode::DeviceNotFound
                | BleProxyErrorCode::ConnectionFailed
                | BleProxyErrorCode::NotConnected
                | BleProxyErrorCode::Timeout => {
                    BleError::ConnectionLost(format!("{code}: {message}"))
                }
                _ => BleError::HandshakeFailed(format!("{code}: {message}")),
            },
            BleProxyError::BinaryFrame(msg) | BleProxyError::InvalidMessage(msg) => {
                BleError::Framing(msg)
            }
        }
    }
}

/// All 18 wire error codes defined by the `/ble` BLE Proxy v1 specification.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BleProxyErrorCode {
    BluetoothUnavailable,
    AlreadyScanning,
    NotScanning,
    DeviceNotFound,
    ConnectionFailed,
    AlreadyConnected,
    NotConnected,
    Timeout,
    ServiceNotFound,
    CharacteristicNotFound,
    ReadFailed,
    WriteFailed,
    SubscribeFailed,
    NotSubscribed,
    NotifyNotSupported,
    MtuRequestFailed,
    DiscoveryFailed,
    InternalError,
}

impl BleProxyErrorCode {
    /// Parse a wire error code string, falling back to `InternalError` for unrecognized strings.
    #[must_use]
    pub fn from_wire(code: &str) -> Self {
        match code.trim() {
            "bluetooth_unavailable" => Self::BluetoothUnavailable,
            "already_scanning" => Self::AlreadyScanning,
            "not_scanning" => Self::NotScanning,
            "device_not_found" => Self::DeviceNotFound,
            "connection_failed" => Self::ConnectionFailed,
            "already_connected" => Self::AlreadyConnected,
            "not_connected" => Self::NotConnected,
            "timeout" => Self::Timeout,
            "service_not_found" => Self::ServiceNotFound,
            "characteristic_not_found" => Self::CharacteristicNotFound,
            "read_failed" => Self::ReadFailed,
            "write_failed" => Self::WriteFailed,
            "subscribe_failed" => Self::SubscribeFailed,
            "not_subscribed" => Self::NotSubscribed,
            "notify_not_supported" => Self::NotifyNotSupported,
            "mtu_request_failed" => Self::MtuRequestFailed,
            "discovery_failed" => Self::DiscoveryFailed,
            _ => Self::InternalError,
        }
    }

    /// Return the canonical snake_case wire string for this error code.
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::BluetoothUnavailable => "bluetooth_unavailable",
            Self::AlreadyScanning => "already_scanning",
            Self::NotScanning => "not_scanning",
            Self::DeviceNotFound => "device_not_found",
            Self::ConnectionFailed => "connection_failed",
            Self::AlreadyConnected => "already_connected",
            Self::NotConnected => "not_connected",
            Self::Timeout => "timeout",
            Self::ServiceNotFound => "service_not_found",
            Self::CharacteristicNotFound => "characteristic_not_found",
            Self::ReadFailed => "read_failed",
            Self::WriteFailed => "write_failed",
            Self::SubscribeFailed => "subscribe_failed",
            Self::NotSubscribed => "not_subscribed",
            Self::NotifyNotSupported => "notify_not_supported",
            Self::MtuRequestFailed => "mtu_request_failed",
            Self::DiscoveryFailed => "discovery_failed",
            Self::InternalError => "internal_error",
        }
    }
}

impl fmt::Display for BleProxyErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Validated `/ble` client `hello` handshake message (`ADR-0004`, `CODING_STANDARDS.md`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "RawBleHelloMessage", into = "RawBleHelloMessage")]
pub struct BleHelloMessage {
    msg_type: String,
    version: u32,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawBleHelloMessage {
    #[serde(rename = "type")]
    msg_type: String,
    version: i64,
}

impl BleHelloMessage {
    /// Construct and validate a [`BleHelloMessage`].
    pub fn try_new(msg_type: impl Into<String>, version: u32) -> Result<Self, BleProxyError> {
        let candidate = Self {
            msg_type: msg_type.into(),
            version,
        };
        candidate.validate()?;
        Ok(candidate)
    }

    /// Validate that `type == "hello"` (`4002` otherwise) and `version == 1` (`4003` otherwise).
    pub fn validate(&self) -> Result<(), BleProxyError> {
        if self.msg_type != "hello" {
            return Err(BleProxyError::Handshake {
                close_code: CLOSE_CODE_EXPECTED_HELLO,
                reason: "Expected hello message".to_string(),
            });
        }
        if self.version != BLE_PROXY_PROTOCOL_VERSION {
            return Err(BleProxyError::Handshake {
                close_code: CLOSE_CODE_UNSUPPORTED_VERSION,
                reason: "Unsupported protocol version".to_string(),
            });
        }
        Ok(())
    }

    #[must_use]
    pub fn msg_type(&self) -> &str {
        &self.msg_type
    }

    #[must_use]
    pub const fn version(&self) -> u32 {
        self.version
    }
}

impl TryFrom<RawBleHelloMessage> for BleHelloMessage {
    type Error = BleProxyError;

    fn try_from(raw: RawBleHelloMessage) -> Result<Self, Self::Error> {
        if raw.msg_type != "hello" {
            return Err(BleProxyError::Handshake {
                close_code: CLOSE_CODE_EXPECTED_HELLO,
                reason: "Expected hello message".to_string(),
            });
        }
        let Ok(ver_u32) = u32::try_from(raw.version) else {
            return Err(BleProxyError::Handshake {
                close_code: CLOSE_CODE_UNSUPPORTED_VERSION,
                reason: "Unsupported protocol version".to_string(),
            });
        };
        Self::try_new(raw.msg_type, ver_u32)
    }
}

impl From<BleHelloMessage> for RawBleHelloMessage {
    fn from(msg: BleHelloMessage) -> Self {
        Self {
            msg_type: msg.msg_type,
            version: i64::from(msg.version),
        }
    }
}

/// Outbound `/ble` server `hello_response` message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    try_from = "RawBleHelloResponseMessage",
    into = "RawBleHelloResponseMessage"
)]
pub struct BleHelloResponseMessage {
    msg_type: String,
    version: u32,
    error: Option<String>,
    message: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawBleHelloResponseMessage {
    #[serde(rename = "type")]
    msg_type: String,
    version: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    message: Option<String>,
}

impl BleHelloResponseMessage {
    /// Build a successful `{"type": "hello_response", "version": 1}` reply.
    #[must_use]
    pub fn ok() -> Self {
        Self {
            msg_type: "hello_response".to_string(),
            version: BLE_PROXY_PROTOCOL_VERSION,
            error: None,
            message: None,
        }
    }

    /// Build a version-mismatch `hello_response` error frame.
    #[must_use]
    pub fn unsupported_version(client_version: impl fmt::Display) -> Self {
        Self {
            msg_type: "hello_response".to_string(),
            version: BLE_PROXY_PROTOCOL_VERSION,
            error: Some("unsupported_version".to_string()),
            message: Some(format!(
                "Server supports protocol version 1, client sent version {client_version}"
            )),
        }
    }

    /// Validate structural invariants on [`BleHelloResponseMessage`].
    pub fn validate(&self) -> Result<(), BleProxyError> {
        if self.msg_type != "hello_response" {
            return Err(BleProxyError::InvalidMessage(
                "BleHelloResponseMessage type must be `hello_response`".to_string(),
            ));
        }
        if self.version != BLE_PROXY_PROTOCOL_VERSION {
            return Err(BleProxyError::InvalidMessage(format!(
                "BleHelloResponseMessage version must be 1, found {}",
                self.version
            )));
        }
        Ok(())
    }

    #[must_use]
    pub const fn version(&self) -> u32 {
        self.version
    }

    #[must_use]
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    #[must_use]
    pub fn message(&self) -> Option<&str> {
        self.message.as_deref()
    }
}

impl TryFrom<RawBleHelloResponseMessage> for BleHelloResponseMessage {
    type Error = BleProxyError;

    fn try_from(raw: RawBleHelloResponseMessage) -> Result<Self, Self::Error> {
        let candidate = Self {
            msg_type: raw.msg_type,
            version: raw.version,
            error: raw.error,
            message: raw.message,
        };
        candidate.validate()?;
        Ok(candidate)
    }
}

impl From<BleHelloResponseMessage> for RawBleHelloResponseMessage {
    fn from(msg: BleHelloResponseMessage) -> Self {
        Self {
            msg_type: msg.msg_type,
            version: msg.version,
            error: msg.error,
            message: msg.message,
        }
    }
}

/// Opcode byte for 3-byte `/ble` binary WebSocket frames (`0x01..=0x03`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum BinaryFrameOpcode {
    /// `0x01`: Server -> Client write payload to the active write characteristic (C1).
    WriteData = 0x01,
    /// `0x02`: Client -> Server notification/indication payload from the subscribed characteristic (C2).
    Notification = 0x02,
    /// `0x03`: Client -> Server binary response payload for `read_characteristic` (C3).
    ReadResponse = 0x03,
}

impl BinaryFrameOpcode {
    /// Parse a single-byte binary frame opcode.
    pub fn from_u8(byte: u8) -> Result<Self, BleProxyError> {
        match byte {
            0x01 => Ok(Self::WriteData),
            0x02 => Ok(Self::Notification),
            0x03 => Ok(Self::ReadResponse),
            other => Err(BleProxyError::BinaryFrame(format!(
                "unsupported BLE binary frame opcode 0x{other:02X} (expected 0x01..=0x03)"
            ))),
        }
    }
}

/// Validated 3-byte header binary WebSocket frame (`[opcode: u8, connection_handle: u16 BE, payload..]`, `ADR-0004`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "RawBleBtpFrame", into = "RawBleBtpFrame")]
pub struct BleBtpFrame {
    opcode: BinaryFrameOpcode,
    connection_handle: u16,
    payload: Vec<u8>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawBleBtpFrame {
    opcode: u8,
    connection_handle: u16,
    payload: Vec<u8>,
}

impl BleBtpFrame {
    /// Construct and validate a [`BleBtpFrame`].
    pub fn try_new(
        opcode: BinaryFrameOpcode,
        connection_handle: u16,
        payload: Vec<u8>,
    ) -> Result<Self, BleProxyError> {
        let frame = Self {
            opcode,
            connection_handle,
            payload,
        };
        frame.validate()?;
        Ok(frame)
    }

    /// Validate that the BTP payload is non-empty.
    pub fn validate(&self) -> Result<(), BleProxyError> {
        if self.payload.is_empty() {
            return Err(BleProxyError::BinaryFrame(
                "BLE binary frame payload must not be empty".to_string(),
            ));
        }
        Ok(())
    }

    /// Decode a raw binary WebSocket frame (`>= 3` header bytes + non-empty payload).
    pub fn decode(raw: &[u8]) -> Result<Self, BleProxyError> {
        if raw.len() < BINARY_FRAME_HEADER_SIZE {
            return Err(BleProxyError::BinaryFrame(format!(
                "BLE binary frame shorter than {BINARY_FRAME_HEADER_SIZE} bytes (len={})",
                raw.len()
            )));
        }
        let opcode = BinaryFrameOpcode::from_u8(raw[0])?;
        let connection_handle = u16::from_be_bytes([raw[1], raw[2]]);
        let payload = raw[BINARY_FRAME_HEADER_SIZE..].to_vec();
        Self::try_new(opcode, connection_handle, payload)
    }

    /// Encode this frame into its wire binary format (`[opcode, handle_hi, handle_lo, payload..]`).
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(BINARY_FRAME_HEADER_SIZE + self.payload.len());
        out.push(self.opcode as u8);
        out.extend_from_slice(&self.connection_handle.to_be_bytes());
        out.extend_from_slice(&self.payload);
        out
    }

    #[must_use]
    pub const fn opcode(&self) -> BinaryFrameOpcode {
        self.opcode
    }

    #[must_use]
    pub const fn connection_handle(&self) -> u16 {
        self.connection_handle
    }

    #[must_use]
    pub fn payload(&self) -> &[u8] {
        &self.payload
    }

    #[must_use]
    pub fn into_payload(self) -> Vec<u8> {
        self.payload
    }
}

impl TryFrom<RawBleBtpFrame> for BleBtpFrame {
    type Error = BleProxyError;

    fn try_from(raw: RawBleBtpFrame) -> Result<Self, Self::Error> {
        let opcode = BinaryFrameOpcode::from_u8(raw.opcode)?;
        Self::try_new(opcode, raw.connection_handle, raw.payload)
    }
}

impl From<BleBtpFrame> for RawBleBtpFrame {
    fn from(frame: BleBtpFrame) -> Self {
        Self {
            opcode: frame.opcode as u8,
            connection_handle: frame.connection_handle,
            payload: frame.payload,
        }
    }
}

/// Arguments for the `start_scan` command (`{ service_uuids: ["fff6"], allow_duplicates: false }`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BleStartScanArgs {
    pub service_uuids: Vec<String>,
    pub allow_duplicates: bool,
}

impl Default for BleStartScanArgs {
    fn default() -> Self {
        Self::matter_default()
    }
}

impl BleStartScanArgs {
    /// Standard Matter `0xFFF6` BLE scan parameters.
    #[must_use]
    pub fn matter_default() -> Self {
        Self {
            service_uuids: vec!["fff6".to_string()],
            allow_duplicates: false,
        }
    }
}

/// Discovered GATT characteristic descriptor returned by `discover_characteristics`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BleCharacteristicInfo {
    pub uuid: String,
    #[serde(default)]
    pub properties: Vec<String>,
}

/// Discovered GATT service descriptor returned by `discover_services`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BleServiceInfo {
    pub uuid: String,
}

/// Inbound `device_discovered` event payload from a `/ble` proxy client.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BleDeviceDiscoveredData {
    pub address: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub rssi: Option<i16>,
    pub connectable: bool,
    #[serde(default)]
    pub service_data: BTreeMap<String, String>,
    #[serde(default)]
    pub manufacturer_data: BTreeMap<String, String>,
    #[serde(default)]
    pub service_uuids: Vec<String>,
}

/// Peripheral ownership record tracking the primary `owner` connection and backup `seers`.
#[derive(Debug, Clone)]
pub struct PeripheralOwner {
    pub address: String,
    pub bt_addr: BtAddr,
    pub owner: String,
    pub seers: BTreeSet<String>,
    pub last_reported_at: Instant,
    pub advertisement: BleAdvertisement,
    pub name: Option<String>,
}

/// Serializable point-in-time snapshot of a single peripheral ownership entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    try_from = "RawPeripheralOwnerSnapshot",
    into = "RawPeripheralOwnerSnapshot"
)]
pub struct PeripheralOwnerSnapshot {
    pub address: String,
    pub owner: String,
    pub seers: Vec<String>,
    pub discriminator: u16,
    pub vendor_id: u16,
    pub product_id: u16,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPeripheralOwnerSnapshot {
    address: String,
    owner: String,
    seers: Vec<String>,
    discriminator: u16,
    vendor_id: u16,
    product_id: u16,
}

impl PeripheralOwnerSnapshot {
    /// Validate invariants on [`PeripheralOwnerSnapshot`].
    pub fn validate(&self) -> Result<(), BleProxyError> {
        if self.address.trim().is_empty() {
            return Err(BleProxyError::InvalidMessage(
                "PeripheralOwnerSnapshot address must not be empty".to_string(),
            ));
        }
        if self.owner.trim().is_empty() {
            return Err(BleProxyError::InvalidMessage(
                "PeripheralOwnerSnapshot owner must not be empty".to_string(),
            ));
        }
        if !self.seers.iter().any(|s| s == &self.owner) {
            return Err(BleProxyError::InvalidMessage(
                "PeripheralOwnerSnapshot seers must include owner".to_string(),
            ));
        }
        Ok(())
    }
}

impl TryFrom<RawPeripheralOwnerSnapshot> for PeripheralOwnerSnapshot {
    type Error = BleProxyError;

    fn try_from(raw: RawPeripheralOwnerSnapshot) -> Result<Self, Self::Error> {
        let candidate = Self {
            address: raw.address,
            owner: raw.owner,
            seers: raw.seers,
            discriminator: raw.discriminator,
            vendor_id: raw.vendor_id,
            product_id: raw.product_id,
        };
        candidate.validate()?;
        Ok(candidate)
    }
}

impl From<PeripheralOwnerSnapshot> for RawPeripheralOwnerSnapshot {
    fn from(snap: PeripheralOwnerSnapshot) -> Self {
        Self {
            address: snap.address,
            owner: snap.owner,
            seers: snap.seers,
            discriminator: snap.discriminator,
            vendor_id: snap.vendor_id,
            product_id: snap.product_id,
        }
    }
}

/// Serializable point-in-time snapshot of an in-flight GATT command on a `/ble` proxy connection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    try_from = "RawInFlightCommandSnapshot",
    into = "RawInFlightCommandSnapshot"
)]
pub struct InFlightCommandSnapshot {
    pub connection_id: String,
    pub command_id: u16,
    pub command: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawInFlightCommandSnapshot {
    connection_id: String,
    command_id: u16,
    command: String,
}

impl InFlightCommandSnapshot {
    /// Validate invariants on [`InFlightCommandSnapshot`].
    pub fn validate(&self) -> Result<(), BleProxyError> {
        if self.connection_id.trim().is_empty() || self.command.trim().is_empty() {
            return Err(BleProxyError::InvalidMessage(
                "InFlightCommandSnapshot connection_id and command must not be empty".to_string(),
            ));
        }
        Ok(())
    }
}

impl TryFrom<RawInFlightCommandSnapshot> for InFlightCommandSnapshot {
    type Error = BleProxyError;

    fn try_from(raw: RawInFlightCommandSnapshot) -> Result<Self, Self::Error> {
        let candidate = Self {
            connection_id: raw.connection_id,
            command_id: raw.command_id,
            command: raw.command,
        };
        candidate.validate()?;
        Ok(candidate)
    }
}

impl From<InFlightCommandSnapshot> for RawInFlightCommandSnapshot {
    fn from(snap: InFlightCommandSnapshot) -> Self {
        Self {
            connection_id: snap.connection_id,
            command_id: snap.command_id,
            command: snap.command,
        }
    }
}

/// Point-in-time diagnostic snapshot of [`BleProxyHandler`] (`ADR-0004`, `CODING_STANDARDS.md`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "RawBleProxyHubSnapshot", into = "RawBleProxyHubSnapshot")]
pub struct BleProxyHubSnapshot {
    pub connected_proxy_count: usize,
    pub scanning_proxy_count: usize,
    pub scan_active: bool,
    pub owned_peripherals_count: usize,
    pub active_btp_connections: usize,
    pub in_flight_gatt_commands: usize,
    pub handshake_timeouts: u64,
    pub liveness_drops: u64,
    pub failover_count: u64,
    pub peripheral_owners: Vec<PeripheralOwnerSnapshot>,
    pub in_flight_commands: Vec<InFlightCommandSnapshot>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawBleProxyHubSnapshot {
    connected_proxy_count: usize,
    #[serde(default)]
    scanning_proxy_count: usize,
    scan_active: bool,
    owned_peripherals_count: usize,
    active_btp_connections: usize,
    #[serde(default)]
    in_flight_gatt_commands: usize,
    handshake_timeouts: u64,
    liveness_drops: u64,
    failover_count: u64,
    #[serde(default)]
    peripheral_owners: Vec<PeripheralOwnerSnapshot>,
    #[serde(default)]
    in_flight_commands: Vec<InFlightCommandSnapshot>,
}

impl BleProxyHubSnapshot {
    /// Validate invariants on [`BleProxyHubSnapshot`].
    pub fn validate(&self) -> Result<(), BleProxyError> {
        if self.scanning_proxy_count > self.connected_proxy_count {
            return Err(BleProxyError::InvalidMessage(format!(
                "BleProxyHubSnapshot scanning_proxy_count ({}) exceeds connected_proxy_count ({})",
                self.scanning_proxy_count, self.connected_proxy_count
            )));
        }
        if !self.peripheral_owners.is_empty()
            && self.owned_peripherals_count != self.peripheral_owners.len()
        {
            return Err(BleProxyError::InvalidMessage(format!(
                "BleProxyHubSnapshot owned_peripherals_count ({}) != peripheral_owners.len() ({})",
                self.owned_peripherals_count,
                self.peripheral_owners.len()
            )));
        }
        if !self.in_flight_commands.is_empty()
            && self.in_flight_gatt_commands != self.in_flight_commands.len()
        {
            return Err(BleProxyError::InvalidMessage(format!(
                "BleProxyHubSnapshot in_flight_gatt_commands ({}) != in_flight_commands.len() ({})",
                self.in_flight_gatt_commands,
                self.in_flight_commands.len()
            )));
        }
        for owner in &self.peripheral_owners {
            owner.validate()?;
        }
        for cmd in &self.in_flight_commands {
            cmd.validate()?;
        }
        Ok(())
    }
}

impl TryFrom<RawBleProxyHubSnapshot> for BleProxyHubSnapshot {
    type Error = BleProxyError;

    fn try_from(raw: RawBleProxyHubSnapshot) -> Result<Self, Self::Error> {
        let candidate = Self {
            connected_proxy_count: raw.connected_proxy_count,
            scanning_proxy_count: raw.scanning_proxy_count,
            scan_active: raw.scan_active,
            owned_peripherals_count: raw.owned_peripherals_count,
            active_btp_connections: raw.active_btp_connections,
            in_flight_gatt_commands: raw.in_flight_gatt_commands,
            handshake_timeouts: raw.handshake_timeouts,
            liveness_drops: raw.liveness_drops,
            failover_count: raw.failover_count,
            peripheral_owners: raw.peripheral_owners,
            in_flight_commands: raw.in_flight_commands,
        };
        candidate.validate()?;
        Ok(candidate)
    }
}

impl From<BleProxyHubSnapshot> for RawBleProxyHubSnapshot {
    fn from(snap: BleProxyHubSnapshot) -> Self {
        Self {
            connected_proxy_count: snap.connected_proxy_count,
            scanning_proxy_count: snap.scanning_proxy_count,
            scan_active: snap.scan_active,
            owned_peripherals_count: snap.owned_peripherals_count,
            active_btp_connections: snap.active_btp_connections,
            in_flight_gatt_commands: snap.in_flight_gatt_commands,
            handshake_timeouts: snap.handshake_timeouts,
            liveness_drops: snap.liveness_drops,
            failover_count: snap.failover_count,
            peripheral_owners: snap.peripheral_owners,
            in_flight_commands: snap.in_flight_commands,
        }
    }
}

/// Configurable timeouts for [`BleProxyHandler`] and [`BleProxyConnection`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BleProxyConfig {
    pub handshake_timeout: Duration,
    pub ping_interval: Duration,
    pub liveness_timeout: Duration,
    pub scan_connect_wait: Duration,
    pub command_timeout: Duration,
    pub owner_max_age: Duration,
    pub connect_timeout_ms: u64,
}

impl Default for BleProxyConfig {
    fn default() -> Self {
        Self {
            handshake_timeout: HANDSHAKE_TIMEOUT,
            ping_interval: PING_INTERVAL,
            liveness_timeout: LIVENESS_TIMEOUT,
            scan_connect_wait: SCAN_CONNECT_WAIT,
            command_timeout: COMMAND_TIMEOUT,
            owner_max_age: OWNER_MAX_AGE,
            connect_timeout_ms: DEFAULT_CONNECT_TIMEOUT_MS,
        }
    }
}

/// Inbound WebSocket frame delivered to a [`BleProxyConnection`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BleWsInboundFrame {
    Text(String),
    Binary(Vec<u8>),
    Pong(Vec<u8>),
    Ping(Vec<u8>),
    Close,
}

/// Outbound WebSocket frame emitted by a [`BleProxyConnection`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BleWsOutboundFrame {
    Text(String),
    Binary(Vec<u8>),
    Ping(Vec<u8>),
    Pong(Vec<u8>),
    Close { code: u16, reason: String },
    Terminate,
}

/// Normalize a 16-bit, 32-hex, or dashed 128-bit BLE UUID to uppercase canonical dashed `8-4-4-4-12` format.
#[must_use]
pub fn to_canonical_uuid(raw_uuid: &str) -> String {
    let trimmed = raw_uuid.trim();
    let stripped = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
        .unwrap_or(trimmed);
    let upper = stripped.to_ascii_uppercase();
    if upper.len() == 4 && upper.bytes().all(|b| b.is_ascii_hexdigit()) {
        return format!("0000{upper}-0000-1000-8000-00805F9B34FB");
    }
    if upper.len() == 32 && upper.bytes().all(|b| b.is_ascii_hexdigit()) {
        return format!(
            "{}-{}-{}-{}-{}",
            &upper[0..8],
            &upper[8..12],
            &upper[12..16],
            &upper[16..20],
            &upper[20..32]
        );
    }
    upper
}

/// Return `true` if `uuid` identifies the Matter BLE Service (`0xFFF6`).
#[must_use]
pub fn is_matter_service_uuid(uuid: &str) -> bool {
    to_canonical_uuid(uuid) == CANONICAL_MATTER_SERVICE_UUID
}

/// Return `true` if `uuid` identifies the Matter BTP C1 write characteristic.
#[must_use]
pub fn is_matter_c1_uuid(uuid: &str) -> bool {
    to_canonical_uuid(uuid) == CANONICAL_MATTER_C1_UUID
}

/// Return `true` if `uuid` identifies the Matter BTP C2 indication/notification characteristic.
#[must_use]
pub fn is_matter_c2_uuid(uuid: &str) -> bool {
    to_canonical_uuid(uuid) == CANONICAL_MATTER_C2_UUID
}

/// Return `true` if `uuid` identifies the Matter BTP C3 additional commissioning data characteristic.
#[must_use]
pub fn is_matter_c3_uuid(uuid: &str) -> bool {
    let canonical = to_canonical_uuid(uuid);
    canonical == CANONICAL_MATTER_C3_UUID || canonical == CANONICAL_MATTER_C3_SPEC_UUID
}

/// Format a 6-byte [`BtAddr`] as uppercase colon-separated MAC (`"AA:BB:CC:DD:EE:FF"`).
#[must_use]
pub fn format_bt_addr(addr: BtAddr) -> String {
    format!(
        "{:02X}:{:02X}:{:02X}:{:02X}:{:02X}:{:02X}",
        addr.0[0], addr.0[1], addr.0[2], addr.0[3], addr.0[4], addr.0[5]
    )
}

/// Parse a colon-separated, hyphen-separated, or 12-hex-character MAC string into a [`BtAddr`].
pub fn parse_bt_addr(raw: &str) -> Result<BtAddr, BleProxyError> {
    let trimmed = raw.trim();
    let hex_only: String = trimmed.chars().filter(|&c| c != ':' && c != '-').collect();
    if hex_only.len() != 12 || !hex_only.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(BleProxyError::InvalidMessage(format!(
            "invalid BLE MAC address `{raw}`"
        )));
    }
    let decoded = hex::decode(&hex_only).map_err(|e| {
        BleProxyError::InvalidMessage(format!("invalid BLE MAC address `{raw}`: {e}"))
    })?;
    let mut octets = [0u8; 6];
    octets.copy_from_slice(&decoded[..6]);
    Ok(BtAddr(octets))
}

/// Normalize a peripheral address string to uppercase `"AA:BB:CC:DD:EE:FF"`.
#[must_use]
pub fn normalize_bt_address(raw: &str) -> String {
    match parse_bt_addr(raw) {
        Ok(bt) => format_bt_addr(bt),
        Err(_) => raw.trim().to_ascii_uppercase(),
    }
}

struct PendingCommandEntry {
    command_name: String,
    reply_tx: oneshot::Sender<Result<serde_json::Value, BleProxyError>>,
}

struct GattHandleObserver {
    c2_uuid_canonical: String,
    early_c2_frames: VecDeque<Vec<u8>>,
    c2_tx: Option<mpsc::Sender<Vec<u8>>>,
    handshake_waiter: Option<oneshot::Sender<Vec<u8>>>,
    c3_read_waiter: Option<oneshot::Sender<Vec<u8>>>,
    disconnected_flag: Arc<AtomicBool>,
    counted_active: Arc<AtomicBool>,
}

impl GattHandleObserver {
    fn deliver_c2_frame(&mut self, payload: Vec<u8>) {
        if payload.len() == 6
            && payload[0] == BtpFlags::HANDSHAKE_CTRL
            && payload[1] == BtpFlags::HANDSHAKE_OPCODE
        {
            if let Some(waiter) = self.handshake_waiter.take() {
                waiter.send(payload.clone()).ok();
            }
        }
        if let Some(ref tx) = self.c2_tx {
            if tx.try_send(payload).is_err() {
                self.c2_tx = None;
            }
        } else {
            self.early_c2_frames.push_back(payload);
        }
    }

    fn attach_c2_receiver(&mut self) -> mpsc::Receiver<Vec<u8>> {
        let (tx, rx) = mpsc::channel(128);
        while let Some(frame) = self.early_c2_frames.pop_front() {
            if tx.try_send(frame).is_err() {
                break;
            }
        }
        self.c2_tx = Some(tx);
        rx
    }
}

/// Single `/ble` WebSocket client connection managed by [`BleProxyHandler`].
pub struct BleProxyConnection {
    id: String,
    config: BleProxyConfig,
    outbound_tx: mpsc::UnboundedSender<BleWsOutboundFrame>,
    handshake_complete: AtomicBool,
    closed: AtomicBool,
    last_seen: Mutex<Instant>,
    next_command_id: AtomicU16,
    pending_commands: Mutex<BTreeMap<u16, PendingCommandEntry>>,
    gatt_observers: Mutex<HashMap<u16, GattHandleObserver>>,
    handler_inner: Arc<BleProxyHandlerInner>,
}

impl fmt::Debug for BleProxyConnection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BleProxyConnection")
            .field("id", &self.id)
            .field("connected", &self.is_connected())
            .finish()
    }
}

impl BleProxyConnection {
    /// Return the rolling 16-bit connection identifier (`"ble0"`..`"bleffff"`).
    #[must_use]
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Return `true` if this connection has completed the v1 `hello` handshake and is open.
    #[must_use]
    pub fn is_connected(&self) -> bool {
        self.handshake_complete.load(Ordering::SeqCst) && !self.closed.load(Ordering::SeqCst)
    }

    /// Return `true` if this connection has been closed or terminated.
    #[must_use]
    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    fn touch_last_seen(&self) {
        let mut guard = self.last_seen.lock().unwrap_or_else(|e| e.into_inner());
        *guard = Instant::now();
    }

    fn send_outbound(&self, frame: BleWsOutboundFrame) -> Result<(), BleProxyError> {
        self.outbound_tx.send(frame).map_err(|_| {
            BleProxyError::ClientDisconnected("BLE proxy outbound channel closed".to_string())
        })
    }

    /// Process an inbound [`BleWsInboundFrame`] from the WebSocket transport.
    pub async fn handle_frame(self: &Arc<Self>, frame: BleWsInboundFrame) {
        match frame {
            BleWsInboundFrame::Text(text) => self.handle_text(&text).await,
            BleWsInboundFrame::Binary(bytes) => self.handle_binary(&bytes).await,
            BleWsInboundFrame::Pong(_) => self.handle_pong(),
            BleWsInboundFrame::Ping(payload) => self.handle_ping(payload),
            BleWsInboundFrame::Close => self.handle_disconnect().await,
        }
    }

    /// Record a received WebSocket control `Pong` frame, refreshing liveness `last_seen`.
    pub fn handle_pong(&self) {
        if !self.is_closed() {
            self.touch_last_seen();
        }
    }

    /// Record a received WebSocket control `Ping` frame, refreshing liveness and replying `Pong`.
    pub fn handle_ping(&self, payload: Vec<u8>) {
        if !self.is_closed() {
            self.touch_last_seen();
            self.send_outbound(BleWsOutboundFrame::Pong(payload)).ok();
        }
    }

    /// Process an incoming UTF-8 text WebSocket message on `/ble`.
    pub async fn handle_text(self: &Arc<Self>, raw_text: &str) {
        if self.is_closed() {
            return;
        }
        self.touch_last_seen();

        if !self.handshake_complete.load(Ordering::SeqCst) {
            self.handle_pre_handshake_text(raw_text).await;
            return;
        }

        let Ok(json_val) = serde_json::from_str::<serde_json::Value>(raw_text) else {
            tracing::warn!(
                connection_id = %self.id,
                "ignoring malformed JSON message from BLE proxy client"
            );
            return;
        };
        let Some(obj) = json_val.as_object() else {
            return;
        };

        // Check if this is a command response: `{ "id": u16, "success": bool, ... }`
        if let (Some(id_val), Some(success_val)) = (
            obj.get("id").and_then(serde_json::Value::as_u64),
            obj.get("success").and_then(serde_json::Value::as_bool),
        ) {
            if let Ok(cmd_id) = u16::try_from(id_val) {
                let entry = {
                    let mut pending = self
                        .pending_commands
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    pending.remove(&cmd_id)
                };
                if let Some(pending_entry) = entry {
                    if success_val {
                        let result_payload = obj
                            .get("result")
                            .cloned()
                            .unwrap_or_else(|| serde_json::Value::Object(serde_json::Map::new()));
                        pending_entry.reply_tx.send(Ok(result_payload)).ok();
                    } else {
                        let code_str = obj
                            .get("error")
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or("internal_error");
                        let msg_str = obj
                            .get("message")
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or("BLE proxy command failed")
                            .to_string();
                        pending_entry
                            .reply_tx
                            .send(Err(BleProxyError::CommandFailed {
                                code: BleProxyErrorCode::from_wire(code_str),
                                message: msg_str,
                            }))
                            .ok();
                    }
                }
            }
            return;
        }

        // Check if this is an unsolicited event: `{ "event": "<name>", "data": { ... } }`
        if let Some(event_name) = obj.get("event").and_then(serde_json::Value::as_str) {
            let data = obj
                .get("data")
                .cloned()
                .unwrap_or_else(|| serde_json::Value::Object(serde_json::Map::new()));
            self.handle_event(event_name, data);
        }
    }

    async fn handle_pre_handshake_text(self: &Arc<Self>, raw_text: &str) {
        let Ok(json_val) = serde_json::from_str::<serde_json::Value>(raw_text) else {
            // Non-JSON text frames before handshake are logged and ignored per protocol spec.
            tracing::debug!(
                connection_id = %self.id,
                "ignoring non-JSON text frame before BLE proxy handshake"
            );
            return;
        };
        let Some(obj) = json_val.as_object() else {
            tracing::debug!(
                connection_id = %self.id,
                "ignoring non-object JSON frame before BLE proxy handshake"
            );
            return;
        };

        let Some(msg_type) = obj.get("type").and_then(serde_json::Value::as_str) else {
            self.close_with_code(CLOSE_CODE_EXPECTED_HELLO, "Expected hello message")
                .await;
            return;
        };
        if msg_type != "hello" {
            self.close_with_code(CLOSE_CODE_EXPECTED_HELLO, "Expected hello message")
                .await;
            return;
        }

        let Some(version_val) = obj.get("version") else {
            self.close_with_code(CLOSE_CODE_EXPECTED_HELLO, "Expected hello message")
                .await;
            return;
        };

        let version_i64 = version_val.as_i64();
        if version_i64 != Some(i64::from(BLE_PROXY_PROTOCOL_VERSION)) {
            let ver_display = match version_i64 {
                Some(v) => v.to_string(),
                None => version_val.to_string(),
            };
            let err_resp = BleHelloResponseMessage::unsupported_version(ver_display);
            if let Ok(serialized) = serde_json::to_string(&err_resp) {
                self.send_outbound(BleWsOutboundFrame::Text(serialized))
                    .ok();
            }
            self.close_with_code(
                CLOSE_CODE_UNSUPPORTED_VERSION,
                "Unsupported protocol version",
            )
            .await;
            return;
        }

        // Validate full `BleHelloMessage` (including `#[serde(deny_unknown_fields)]`).
        if serde_json::from_value::<BleHelloMessage>(json_val).is_err() {
            self.close_with_code(CLOSE_CODE_EXPECTED_HELLO, "Expected hello message")
                .await;
            return;
        }

        let ok_resp = BleHelloResponseMessage::ok();
        if let Ok(serialized) = serde_json::to_string(&ok_resp) {
            self.send_outbound(BleWsOutboundFrame::Text(serialized))
                .ok();
        }
        self.handshake_complete.store(true, Ordering::SeqCst);
        self.touch_last_seen();

        self.spawn_liveness_loop();
        self.handler_inner.on_handshake_completed(Arc::clone(self));
    }

    fn spawn_liveness_loop(self: &Arc<Self>) {
        let conn = Arc::clone(self);
        let ping_interval = self.config.ping_interval;
        let liveness_timeout = self.config.liveness_timeout;
        tokio::spawn(async move {
            let mut ticker =
                tokio::time::interval_at(Instant::now() + ping_interval, ping_interval);
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                ticker.tick().await;
                if conn.is_closed() {
                    break;
                }
                let silence = {
                    let last = *conn.last_seen.lock().unwrap_or_else(|e| e.into_inner());
                    Instant::now().duration_since(last)
                };
                if silence >= liveness_timeout {
                    tracing::warn!(
                        connection_id = %conn.id,
                        silence_ms = silence.as_millis(),
                        "BLE proxy client exceeded liveness timeout; terminating connection"
                    );
                    conn.handler_inner
                        .liveness_drops
                        .fetch_add(1, Ordering::SeqCst);
                    conn.send_outbound(BleWsOutboundFrame::Terminate).ok();
                    conn.cleanup_on_close();
                    break;
                }
                if conn
                    .send_outbound(BleWsOutboundFrame::Ping(Vec::new()))
                    .is_err()
                {
                    conn.cleanup_on_close();
                    break;
                }
            }
        });
    }

    /// Process an incoming binary WebSocket frame (`0x02` Notification or `0x03` ReadResponse).
    pub async fn handle_binary(&self, raw_bytes: &[u8]) {
        if self.is_closed() {
            return;
        }
        self.touch_last_seen();

        // Pre-handshake binary frames are logged and dropped per protocol spec.
        if !self.handshake_complete.load(Ordering::SeqCst) {
            tracing::debug!(
                connection_id = %self.id,
                len = raw_bytes.len(),
                "dropping binary frame received before BLE proxy handshake completion"
            );
            return;
        }

        let Ok(frame) = BleBtpFrame::decode(raw_bytes) else {
            tracing::warn!(
                connection_id = %self.id,
                len = raw_bytes.len(),
                "dropping invalid binary frame from BLE proxy client"
            );
            return;
        };

        let handle = frame.connection_handle();
        let opcode = frame.opcode();
        let payload = frame.into_payload();

        let mut observers = self
            .gatt_observers
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let Some(obs) = observers.get_mut(&handle) else {
            return;
        };

        match opcode {
            BinaryFrameOpcode::Notification => {
                obs.deliver_c2_frame(payload);
            }
            BinaryFrameOpcode::ReadResponse => {
                if let Some(waiter) = obs.c3_read_waiter.take() {
                    waiter.send(payload).ok();
                }
            }
            BinaryFrameOpcode::WriteData => {}
        }
    }

    fn handle_event(self: &Arc<Self>, event_name: &str, data: serde_json::Value) {
        match event_name {
            "device_discovered" => {
                if let Ok(discovered) = serde_json::from_value::<BleDeviceDiscoveredData>(data) {
                    self.handler_inner.on_device_discovered(self, discovered);
                }
            }
            "disconnected" => {
                if let Some(handle_u64) = data
                    .get("connection_handle")
                    .and_then(serde_json::Value::as_u64)
                {
                    if let Ok(handle) = u16::try_from(handle_u64) {
                        let removed = {
                            let mut observers = self
                                .gatt_observers
                                .lock()
                                .unwrap_or_else(|e| e.into_inner());
                            observers.remove(&handle)
                        };
                        if let Some(obs) = removed {
                            obs.disconnected_flag.store(true, Ordering::SeqCst);
                            if obs.counted_active.swap(false, Ordering::SeqCst) {
                                self.handler_inner.decrement_active_btp();
                            }
                        }
                    }
                }
            }
            "scan_stopped" => {
                self.handler_inner.mark_not_scanning(&self.id);
            }
            "characteristic_notification" => {
                let handle_opt = data
                    .get("connection_handle")
                    .and_then(serde_json::Value::as_u64)
                    .and_then(|v| u16::try_from(v).ok());
                let uuid_opt = data
                    .get("characteristic_uuid")
                    .and_then(serde_json::Value::as_str);
                let val_opt = data.get("value").and_then(serde_json::Value::as_str);
                if let (Some(handle), Some(char_uuid), Some(val_b64)) =
                    (handle_opt, uuid_opt, val_opt)
                {
                    if let Ok(decoded) = BASE64.decode(val_b64.as_bytes()) {
                        if !decoded.is_empty() {
                            let canonical = to_canonical_uuid(char_uuid);
                            let mut observers = self
                                .gatt_observers
                                .lock()
                                .unwrap_or_else(|e| e.into_inner());
                            if let Some(obs) = observers.get_mut(&handle) {
                                if canonical == obs.c2_uuid_canonical
                                    || is_matter_c2_uuid(char_uuid)
                                {
                                    obs.deliver_c2_frame(decoded);
                                }
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }

    /// Send a JSON GATT command (`id: 1..=0xffff`) and await the correlated response up to `COMMAND_TIMEOUT` (`60s`).
    pub async fn send_command(
        &self,
        command: &str,
        args: Option<serde_json::Value>,
    ) -> Result<serde_json::Value, BleProxyError> {
        if !self.is_connected() {
            return Err(BleProxyError::NotConnected(
                "BLE proxy client not connected".to_string(),
            ));
        }

        let (reply_tx, reply_rx) = oneshot::channel();
        let cmd_id = {
            let mut pending = self
                .pending_commands
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if pending.len() >= usize::from(u16::MAX) {
                return Err(BleProxyError::CommandFailed {
                    code: BleProxyErrorCode::InternalError,
                    message: "all 65535 BLE proxy command IDs are currently in flight".to_string(),
                });
            }
            let mut candidate = self.next_command_id.load(Ordering::SeqCst);
            if candidate == 0 {
                candidate = 1;
            }
            let mut allocated = None;
            for _ in 0..u16::MAX {
                let next = if candidate == u16::MAX {
                    1
                } else {
                    candidate + 1
                };
                if !pending.contains_key(&candidate) {
                    self.next_command_id.store(next, Ordering::SeqCst);
                    allocated = Some(candidate);
                    break;
                }
                candidate = next;
            }
            let Some(cmd_id) = allocated else {
                return Err(BleProxyError::CommandFailed {
                    code: BleProxyErrorCode::InternalError,
                    message: "all 65535 BLE proxy command IDs are currently in flight".to_string(),
                });
            };
            pending.insert(
                cmd_id,
                PendingCommandEntry {
                    command_name: command.to_string(),
                    reply_tx,
                },
            );
            cmd_id
        };

        let mut envelope = serde_json::Map::new();
        envelope.insert("id".to_string(), serde_json::Value::from(cmd_id));
        envelope.insert(
            "command".to_string(),
            serde_json::Value::String(command.to_string()),
        );
        if let Some(args_val) = args {
            envelope.insert("args".to_string(), args_val);
        }

        let text = serde_json::to_string(&serde_json::Value::Object(envelope))
            .map_err(|e| BleProxyError::InvalidMessage(e.to_string()))?;

        if let Err(err) = self.send_outbound(BleWsOutboundFrame::Text(text)) {
            let mut pending = self
                .pending_commands
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            pending.remove(&cmd_id);
            return Err(err);
        }

        match tokio::time::timeout(self.config.command_timeout, reply_rx).await {
            Ok(Ok(res)) => res,
            Ok(Err(_)) => Err(BleProxyError::ClientDisconnected(
                "BLE proxy client disconnected".to_string(),
            )),
            Err(_) => {
                let mut pending = self
                    .pending_commands
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                pending.remove(&cmd_id);
                Err(BleProxyError::CommandTimeout {
                    id: cmd_id,
                    command: command.to_string(),
                })
            }
        }
    }

    /// Send a 3-byte binary frame (`[opcode, handle_hi, handle_lo, payload..]`) to the proxy client.
    pub fn send_binary_frame(
        &self,
        opcode: BinaryFrameOpcode,
        connection_handle: u16,
        payload: &[u8],
    ) -> Result<(), BleProxyError> {
        if !self.is_connected() {
            return Err(BleProxyError::NotConnected(
                "BLE proxy client not connected".to_string(),
            ));
        }
        let frame = BleBtpFrame::try_new(opcode, connection_handle, payload.to_vec())?;
        self.send_outbound(BleWsOutboundFrame::Binary(frame.encode()))
    }

    /// Close this connection with an explicit WebSocket close code and reason.
    pub async fn close_with_code(&self, code: u16, reason: &str) {
        if !self.closed.load(Ordering::SeqCst) {
            self.send_outbound(BleWsOutboundFrame::Close {
                code,
                reason: reason.to_string(),
            })
            .ok();
            self.cleanup_on_close();
        }
    }

    /// Handle client disconnect and trigger cleanup / peripheral ownership failover.
    pub async fn handle_disconnect(&self) {
        self.cleanup_on_close();
    }

    fn cleanup_on_close(&self) {
        if self.closed.swap(true, Ordering::SeqCst) {
            return;
        }
        let drained_commands: Vec<PendingCommandEntry> = {
            let mut pending = self
                .pending_commands
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let keys: Vec<u16> = pending.keys().copied().collect();
            let mut out = Vec::with_capacity(keys.len());
            for k in keys {
                if let Some(entry) = pending.remove(&k) {
                    out.push(entry);
                }
            }
            out
        };
        for entry in drained_commands {
            entry
                .reply_tx
                .send(Err(BleProxyError::ClientDisconnected(
                    "BLE proxy client disconnected".to_string(),
                )))
                .ok();
        }

        let drained_gatt: Vec<GattHandleObserver> = {
            let mut observers = self
                .gatt_observers
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            observers.drain().map(|(_, v)| v).collect()
        };
        for obs in drained_gatt {
            obs.disconnected_flag.store(true, Ordering::SeqCst);
            if obs.counted_active.swap(false, Ordering::SeqCst) {
                self.handler_inner.decrement_active_btp();
            }
        }

        self.handler_inner.on_connection_closed(&self.id);
    }
}

#[derive(Default)]
struct BleProxyScanState {
    scan_active: bool,
    scan_args: BleStartScanArgs,
    scanning: BTreeSet<String>,
    scan_stopped_at: Option<Instant>,
}

struct BleProxyHandlerInner {
    config: BleProxyConfig,
    next_conn_id: AtomicU16,
    connections: Mutex<BTreeMap<String, Arc<BleProxyConnection>>>,
    scan_state: Mutex<BleProxyScanState>,
    owners: Mutex<HashMap<String, PeripheralOwner>>,
    handshake_notify: Notify,
    scan_stopped_notify: Notify,
    advertisement_tx: broadcast::Sender<BleAdvertisement>,
    connection_state_tx: broadcast::Sender<bool>,
    active_btp_connections: AtomicUsize,
    handshake_timeouts: AtomicU64,
    liveness_drops: AtomicU64,
    failover_count: AtomicU64,
}

impl BleProxyHandlerInner {
    fn decrement_active_btp(&self) {
        let mut current = self.active_btp_connections.load(Ordering::SeqCst);
        while current > 0 {
            match self.active_btp_connections.compare_exchange(
                current,
                current - 1,
                Ordering::SeqCst,
                Ordering::SeqCst,
            ) {
                Ok(_) => break,
                Err(actual) => current = actual,
            }
        }
    }

    fn is_conn_connected_locked(
        connections: &BTreeMap<String, Arc<BleProxyConnection>>,
        conn_id: &str,
    ) -> bool {
        connections
            .get(conn_id)
            .map(|c| c.is_connected())
            .unwrap_or(false)
    }

    fn on_handshake_completed(&self, conn: Arc<BleProxyConnection>) {
        self.handshake_notify.notify_waiters();
        self.connection_state_tx.send(true).ok();

        let should_join_scan = {
            let mut scan = self.scan_state.lock().unwrap_or_else(|e| e.into_inner());
            if scan.scan_active {
                scan.scanning.insert(conn.id().to_string());
                Some(scan.scan_args.clone())
            } else {
                None
            }
        };

        if let Some(scan_args) = should_join_scan {
            let conn_clone = Arc::clone(&conn);
            tokio::spawn(async move {
                let args_val = serde_json::to_value(&scan_args).ok();
                match conn_clone.send_command("start_scan", args_val).await {
                    Ok(_)
                    | Err(BleProxyError::CommandFailed {
                        code: BleProxyErrorCode::AlreadyScanning,
                        ..
                    }) => {}
                    Err(_) => {
                        conn_clone.handler_inner.mark_not_scanning(conn_clone.id());
                    }
                }
            });
        }
    }

    fn mark_not_scanning(&self, conn_id: &str) {
        let emit_stopped = {
            let mut scan = self.scan_state.lock().unwrap_or_else(|e| e.into_inner());
            let removed = scan.scanning.remove(conn_id);
            removed && scan.scanning.is_empty()
        };
        if emit_stopped {
            self.scan_stopped_notify.notify_waiters();
        }
    }

    fn on_device_discovered(&self, conn: &Arc<BleProxyConnection>, data: BleDeviceDiscoveredData) {
        if !data.connectable {
            return;
        }
        let Ok(bt_addr) = parse_bt_addr(&data.address) else {
            return;
        };

        let mut matter_service_bytes: Option<Vec<u8>> = None;
        for (uuid, b64_val) in &data.service_data {
            if is_matter_service_uuid(uuid) {
                if let Ok(decoded) = BASE64.decode(b64_val.as_bytes()) {
                    if decoded.len() == 8 {
                        matter_service_bytes = Some(decoded);
                        break;
                    }
                }
            }
        }
        let Some(service_bytes) = matter_service_bytes else {
            return;
        };

        let Ok(advertisement) =
            BleAdvertisement::from_service_data(bt_addr, &service_bytes, data.rssi)
        else {
            return;
        };

        let norm_addr = format_bt_addr(bt_addr);
        let now = Instant::now();
        let conn_id = conn.id().to_string();

        {
            let connections = self.connections.lock().unwrap_or_else(|e| e.into_inner());
            let mut owners = self.owners.lock().unwrap_or_else(|e| e.into_inner());
            match owners.get_mut(&norm_addr) {
                None => {
                    let mut seers = BTreeSet::new();
                    seers.insert(conn_id.clone());
                    owners.insert(
                        norm_addr.clone(),
                        PeripheralOwner {
                            address: norm_addr,
                            bt_addr,
                            owner: conn_id,
                            seers,
                            last_reported_at: now,
                            advertisement: advertisement.clone(),
                            name: data.name,
                        },
                    );
                }
                Some(entry) => {
                    entry.seers.insert(conn_id.clone());
                    entry.last_reported_at = now;
                    entry.advertisement = advertisement.clone();
                    if data.name.is_some() {
                        entry.name = data.name;
                    }
                    if !Self::is_conn_connected_locked(&connections, &entry.owner)
                        && entry.owner != conn_id
                    {
                        entry.owner = conn_id;
                        self.failover_count.fetch_add(1, Ordering::SeqCst);
                    }
                }
            }
        }

        self.advertisement_tx.send(advertisement).ok();
    }

    fn on_connection_closed(&self, conn_id: &str) {
        self.mark_not_scanning(conn_id);

        let any_connected = {
            let mut connections = self.connections.lock().unwrap_or_else(|e| e.into_inner());
            connections.remove(conn_id);
            let mut owners = self.owners.lock().unwrap_or_else(|e| e.into_inner());
            let mut stale_addresses = Vec::new();

            for (addr, entry) in owners.iter_mut() {
                entry.seers.remove(conn_id);
                if entry.owner == conn_id
                    || !Self::is_conn_connected_locked(&connections, &entry.owner)
                {
                    let next_seer = entry
                        .seers
                        .iter()
                        .find(|s| Self::is_conn_connected_locked(&connections, s))
                        .cloned();
                    match next_seer {
                        Some(new_owner) => {
                            if entry.owner != new_owner {
                                entry.owner = new_owner;
                                self.failover_count.fetch_add(1, Ordering::SeqCst);
                            }
                        }
                        None => {
                            stale_addresses.push(addr.clone());
                        }
                    }
                }
            }

            for addr in stale_addresses {
                owners.remove(&addr);
            }

            connections.values().any(|c| c.is_connected())
        };

        self.connection_state_tx.send(any_connected).ok();
    }
}

/// Multi-client `/ble` WebSocket **BLE Proxy** v1 coordinator (`ADR-0004`).
#[derive(Clone)]
pub struct BleProxyHandler {
    inner: Arc<BleProxyHandlerInner>,
}

impl Default for BleProxyHandler {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for BleProxyHandler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let snap = self.diagnostic_snapshot();
        f.debug_struct("BleProxyHandler")
            .field("connected_proxy_count", &snap.connected_proxy_count)
            .field("scan_active", &snap.scan_active)
            .field("owned_peripherals_count", &snap.owned_peripherals_count)
            .field("active_btp_connections", &snap.active_btp_connections)
            .finish()
    }
}

impl BleProxyHandler {
    /// Construct a [`BleProxyHandler`] with default v1 protocol timeouts.
    #[must_use]
    pub fn new() -> Self {
        Self::with_config(BleProxyConfig::default())
    }

    /// Construct a [`BleProxyHandler`] with custom [`BleProxyConfig`] parameters.
    #[must_use]
    pub fn with_config(config: BleProxyConfig) -> Self {
        let (advertisement_tx, _) = broadcast::channel(128);
        let (connection_state_tx, _) = broadcast::channel(64);
        Self {
            inner: Arc::new(BleProxyHandlerInner {
                config,
                next_conn_id: AtomicU16::new(0),
                connections: Mutex::new(BTreeMap::new()),
                scan_state: Mutex::new(BleProxyScanState::default()),
                owners: Mutex::new(HashMap::new()),
                handshake_notify: Notify::new(),
                scan_stopped_notify: Notify::new(),
                advertisement_tx,
                connection_state_tx,
                active_btp_connections: AtomicUsize::new(0),
                handshake_timeouts: AtomicU64::new(0),
                liveness_drops: AtomicU64::new(0),
                failover_count: AtomicU64::new(0),
            }),
        }
    }

    /// Create a [`WebSocketBleProxy`] (`impl BleCentral`) backed by this [`BleProxyHandler`].
    #[must_use]
    pub fn proxy(&self) -> WebSocketBleProxy {
        WebSocketBleProxy::new(self.clone())
    }

    /// Subscribe to live `ble_proxy_connected` boolean transitions (`true` when `>= 1` proxy is connected).
    #[must_use]
    pub fn subscribe_connection_state(&self) -> broadcast::Receiver<bool> {
        self.inner.connection_state_tx.subscribe()
    }

    /// Subscribe to decoded Matter `0xFFF6` [`BleAdvertisement`]s reported by connected proxies.
    #[must_use]
    pub fn subscribe_advertisements(&self) -> broadcast::Receiver<BleAdvertisement> {
        self.inner.advertisement_tx.subscribe()
    }

    /// Return `true` if at least one `/ble` proxy client has completed its `hello` handshake.
    #[must_use]
    pub fn is_connected(&self) -> bool {
        self.connected_count() > 0
    }

    /// Return the number of currently connected (`handshake_complete`) `/ble` proxy clients.
    #[must_use]
    pub fn connected_count(&self) -> usize {
        self.inner
            .connections
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .filter(|c| c.is_connected())
            .count()
    }

    /// Register a new `/ble` WebSocket client session and arm its 10-second `HANDSHAKE_TIMEOUT`.
    #[must_use]
    pub fn register_connection(
        &self,
    ) -> (
        Arc<BleProxyConnection>,
        mpsc::UnboundedReceiver<BleWsOutboundFrame>,
    ) {
        let raw_num = loop {
            let current = self.inner.next_conn_id.load(Ordering::SeqCst);
            let next = current.wrapping_add(1);
            if self
                .inner
                .next_conn_id
                .compare_exchange(current, next, Ordering::SeqCst, Ordering::SeqCst)
                .is_ok()
            {
                break current;
            }
        };
        let conn_id = format!("ble{raw_num:x}");
        let (outbound_tx, outbound_rx) = mpsc::unbounded_channel();

        let conn = Arc::new(BleProxyConnection {
            id: conn_id.clone(),
            config: self.inner.config,
            outbound_tx,
            handshake_complete: AtomicBool::new(false),
            closed: AtomicBool::new(false),
            last_seen: Mutex::new(Instant::now()),
            next_command_id: AtomicU16::new(1),
            pending_commands: Mutex::new(BTreeMap::new()),
            gatt_observers: Mutex::new(HashMap::new()),
            handler_inner: Arc::clone(&self.inner),
        });

        {
            let mut connections = self
                .inner
                .connections
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            connections.insert(conn_id, Arc::clone(&conn));
        }

        // Spawn 10-second handshake deadline guard (`4001` `"Handshake timeout"`).
        let conn_for_timeout = Arc::clone(&conn);
        let handshake_timeout = self.inner.config.handshake_timeout;
        tokio::spawn(async move {
            tokio::time::sleep(handshake_timeout).await;
            if !conn_for_timeout.handshake_complete.load(Ordering::SeqCst)
                && !conn_for_timeout.is_closed()
            {
                conn_for_timeout
                    .handler_inner
                    .handshake_timeouts
                    .fetch_add(1, Ordering::SeqCst);
                conn_for_timeout
                    .close_with_code(CLOSE_CODE_HANDSHAKE_TIMEOUT, "Handshake timeout")
                    .await;
            }
        });

        (conn, outbound_rx)
    }

    /// Spawn a background task driving an inbound channel for a newly registered `/ble` connection.
    #[must_use]
    pub fn spawn_connection(
        &self,
        mut inbound_rx: mpsc::UnboundedReceiver<BleWsInboundFrame>,
    ) -> (
        Arc<BleProxyConnection>,
        mpsc::UnboundedReceiver<BleWsOutboundFrame>,
    ) {
        let (conn, outbound_rx) = self.register_connection();
        let conn_runner = Arc::clone(&conn);
        tokio::spawn(async move {
            while let Some(frame) = inbound_rx.recv().await {
                if matches!(frame, BleWsInboundFrame::Close) {
                    conn_runner.handle_disconnect().await;
                    break;
                }
                conn_runner.handle_frame(frame).await;
                if conn_runner.is_closed() {
                    break;
                }
            }
            conn_runner.handle_disconnect().await;
        });
        (conn, outbound_rx)
    }

    /// Purge peripheral owners whose `last_reported_at` exceeds `OWNER_MAX_AGE` (`15 minutes`).
    pub fn forget_unreported_owners(&self) {
        let now = Instant::now();
        let max_age = self.inner.config.owner_max_age;
        let should_purge_after_stop = {
            let scan = self
                .inner
                .scan_state
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            scan.scan_stopped_at
                .map(|stopped| now.duration_since(stopped) >= max_age)
                .unwrap_or(true)
        };
        if !should_purge_after_stop {
            return;
        }
        let mut owners = self.inner.owners.lock().unwrap_or_else(|e| e.into_inner());
        owners.retain(|_, entry| now.duration_since(entry.last_reported_at) < max_age);
    }

    /// Resolve the connected owning [`BleProxyConnection`] for `address` (performing lazy seer failover if needed).
    #[must_use]
    pub fn get_owner(&self, address: &str) -> Option<Arc<BleProxyConnection>> {
        let norm_addr = normalize_bt_address(address);
        let now = Instant::now();
        let max_age = self.inner.config.owner_max_age;

        let connections = self
            .inner
            .connections
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut owners = self.inner.owners.lock().unwrap_or_else(|e| e.into_inner());

        let entry = owners.get_mut(&norm_addr)?;
        if now.duration_since(entry.last_reported_at) >= max_age {
            owners.remove(&norm_addr);
            return None;
        }

        if let Some(conn) = connections.get(&entry.owner) {
            if conn.is_connected() {
                return Some(Arc::clone(conn));
            }
        }

        // Lazy failover to a remaining connected seer.
        entry
            .seers
            .retain(|s| BleProxyHandlerInner::is_conn_connected_locked(&connections, s));
        if let Some(next_seer_id) = entry.seers.iter().next().cloned() {
            if let Some(next_conn) = connections.get(&next_seer_id) {
                entry.owner = next_seer_id;
                self.inner.failover_count.fetch_add(1, Ordering::SeqCst);
                return Some(Arc::clone(next_conn));
            }
        }

        owners.remove(&norm_addr);
        None
    }

    /// Resolve the connected owning [`BleProxyConnection`] for `bt_addr`.
    #[must_use]
    pub fn get_owner_for_bt_addr(&self, bt_addr: BtAddr) -> Option<Arc<BleProxyConnection>> {
        self.get_owner(&format_bt_addr(bt_addr))
    }

    /// Broadcast `start_scan` across all currently connected proxy clients.
    pub async fn start_scan(&self, args: BleStartScanArgs) -> Result<(), BleProxyError> {
        let was_active = {
            let scan = self
                .inner
                .scan_state
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            scan.scan_active
        };
        if !was_active {
            self.forget_unreported_owners();
        }

        let connected_clients: Vec<Arc<BleProxyConnection>> = {
            let connections = self
                .inner
                .connections
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            connections
                .values()
                .filter(|c| c.is_connected())
                .cloned()
                .collect()
        };

        {
            let mut scan = self
                .inner
                .scan_state
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            scan.scan_active = true;
            scan.scan_args = args.clone();
            for client in &connected_clients {
                scan.scanning.insert(client.id().to_string());
            }
        }

        let args_val = serde_json::to_value(&args)
            .map_err(|e| BleProxyError::InvalidMessage(e.to_string()))?;

        let mut handles = Vec::with_capacity(connected_clients.len());
        for client in connected_clients {
            let payload = Some(args_val.clone());
            handles.push(tokio::spawn(async move {
                let res = client.send_command("start_scan", payload).await;
                (client, res)
            }));
        }

        for join_handle in handles {
            if let Ok((client, res)) = join_handle.await {
                match res {
                    Ok(_)
                    | Err(BleProxyError::CommandFailed {
                        code: BleProxyErrorCode::AlreadyScanning,
                        ..
                    }) => {}
                    Err(_) => {
                        self.inner.mark_not_scanning(client.id());
                    }
                }
            }
        }

        Ok(())
    }

    /// Broadcast `stop_scan` across all connected proxy clients.
    pub async fn stop_scan(&self) -> Result<(), BleProxyError> {
        {
            let mut scan = self
                .inner
                .scan_state
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            scan.scan_active = false;
            scan.scan_stopped_at = Some(Instant::now());
            scan.scanning.clear();
        }

        let connected_clients: Vec<Arc<BleProxyConnection>> = {
            let connections = self
                .inner
                .connections
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            connections
                .values()
                .filter(|c| c.is_connected())
                .cloned()
                .collect()
        };

        let mut handles = Vec::with_capacity(connected_clients.len());
        for client in connected_clients {
            handles.push(tokio::spawn(async move {
                client.send_command("stop_scan", None).await
            }));
        }

        for join_handle in handles {
            join_handle.await.ok();
        }

        Ok(())
    }

    /// Close all connected `/ble` proxy sessions cleanly during server shutdown.
    pub async fn close_all(&self) {
        let all_conns: Vec<Arc<BleProxyConnection>> = {
            let connections = self
                .inner
                .connections
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            connections.values().cloned().collect()
        };
        for conn in all_conns {
            conn.close_with_code(1001, "Server shutting down").await;
        }
    }

    /// Capture a deterministic point-in-time [`BleProxyHubSnapshot`] (`ADR-0004`, `CODING_STANDARDS.md`).
    #[must_use]
    pub fn diagnostic_snapshot(&self) -> BleProxyHubSnapshot {
        let connections = self
            .inner
            .connections
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let scan = self
            .inner
            .scan_state
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let owners = self.inner.owners.lock().unwrap_or_else(|e| e.into_inner());

        let connected_proxy_count = connections.values().filter(|c| c.is_connected()).count();
        let scanning_proxy_count = scan
            .scanning
            .iter()
            .filter(|id| BleProxyHandlerInner::is_conn_connected_locked(&connections, id))
            .count()
            .min(connected_proxy_count);

        let mut peripheral_owners: Vec<PeripheralOwnerSnapshot> = owners
            .values()
            .map(|entry| {
                let mut seers: Vec<String> = entry.seers.iter().cloned().collect();
                if !seers.iter().any(|s| s == &entry.owner) {
                    seers.push(entry.owner.clone());
                }
                seers.sort();
                PeripheralOwnerSnapshot {
                    address: entry.address.clone(),
                    owner: entry.owner.clone(),
                    seers,
                    discriminator: entry.advertisement.discriminator,
                    vendor_id: entry.advertisement.vendor_id,
                    product_id: entry.advertisement.product_id,
                }
            })
            .collect();
        peripheral_owners.sort_by(|a, b| a.address.cmp(&b.address));

        let mut in_flight_commands = Vec::new();
        for conn in connections.values() {
            let pending = conn
                .pending_commands
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            for (&cmd_id, entry) in pending.iter() {
                in_flight_commands.push(InFlightCommandSnapshot {
                    connection_id: conn.id().to_string(),
                    command_id: cmd_id,
                    command: entry.command_name.clone(),
                });
            }
        }
        in_flight_commands.sort_by(|a, b| {
            a.connection_id
                .cmp(&b.connection_id)
                .then_with(|| a.command_id.cmp(&b.command_id))
        });

        BleProxyHubSnapshot {
            connected_proxy_count,
            scanning_proxy_count,
            scan_active: scan.scan_active,
            owned_peripherals_count: peripheral_owners.len(),
            active_btp_connections: self.inner.active_btp_connections.load(Ordering::SeqCst),
            in_flight_gatt_commands: in_flight_commands.len(),
            handshake_timeouts: self.inner.handshake_timeouts.load(Ordering::SeqCst),
            liveness_drops: self.inner.liveness_drops.load(Ordering::SeqCst),
            failover_count: self.inner.failover_count.load(Ordering::SeqCst),
            peripheral_owners,
            in_flight_commands,
        }
    }
}

/// Active GATT connection over a `/ble` [`BleProxyConnection`] implementing [`BleGattConnection`].
pub struct WebSocketBleGattConnection {
    connection: Arc<BleProxyConnection>,
    connection_handle: u16,
    att_mtu: u16,
    c1_uuid: String,
    c2_uuid: String,
    c3_uuid: Option<String>,
    cached_c3: Mutex<Option<Vec<u8>>>,
    atomic_write_and_subscribe: AtomicBool,
    pending_atomic_subscribe: AtomicBool,
    c1_context_established: AtomicBool,
    disconnected: Arc<AtomicBool>,
    counted_active: Arc<AtomicBool>,
}

impl fmt::Debug for WebSocketBleGattConnection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WebSocketBleGattConnection")
            .field("connection_id", &self.connection.id())
            .field("connection_handle", &self.connection_handle)
            .field("att_mtu", &self.att_mtu)
            .field("c1_uuid", &self.c1_uuid)
            .field("c2_uuid", &self.c2_uuid)
            .field("c3_uuid", &self.c3_uuid)
            .finish()
    }
}

impl WebSocketBleGattConnection {
    #[must_use]
    pub const fn connection_handle(&self) -> u16 {
        self.connection_handle
    }

    #[must_use]
    pub fn c1_uuid(&self) -> &str {
        &self.c1_uuid
    }

    #[must_use]
    pub fn c2_uuid(&self) -> &str {
        &self.c2_uuid
    }

    #[must_use]
    pub fn c3_uuid(&self) -> Option<&str> {
        self.c3_uuid.as_deref()
    }

    /// Configure whether the initial `subscribe_c2` + `write_c1` pair uses atomic `write_and_subscribe` (default `true`).
    pub fn set_atomic_write_and_subscribe(&self, enabled: bool) {
        self.atomic_write_and_subscribe
            .store(enabled, Ordering::SeqCst);
    }

    /// Execute the `/ble` `write_and_subscribe` optimization directly, awaiting the 6-byte BTP handshake notification.
    pub async fn write_and_subscribe_handshake(
        &self,
        handshake_request: &[u8],
        handshake_timeout: Duration,
    ) -> Result<Vec<u8>, BleError> {
        let (hs_tx, hs_rx) = oneshot::channel();
        {
            let mut observers = self
                .connection
                .gatt_observers
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let obs = observers.get_mut(&self.connection_handle).ok_or_else(|| {
                BleError::ConnectionLost("GATT handle observer missing".to_string())
            })?;
            obs.handshake_waiter = Some(hs_tx);
        }

        let write_b64 = BASE64.encode(handshake_request);
        let args = serde_json::json!({
            "connection_handle": self.connection_handle,
            "write_uuid": self.c1_uuid,
            "write_value": write_b64,
            "write_response": true,
            "subscribe_uuid": self.c2_uuid,
        });

        self.connection
            .send_command("write_and_subscribe", Some(args))
            .await
            .map_err(BleError::from)?;
        self.c1_context_established.store(true, Ordering::SeqCst);
        self.pending_atomic_subscribe.store(false, Ordering::SeqCst);

        tokio::time::timeout(handshake_timeout, hs_rx)
            .await
            .map_err(|_| {
                BleError::HandshakeFailed(
                    "timed out waiting for BTP handshake response after write_and_subscribe"
                        .to_string(),
                )
            })?
            .map_err(|_| {
                BleError::HandshakeFailed(
                    "BLE proxy connection closed while awaiting BTP handshake response".to_string(),
                )
            })
    }
}

async fn read_characteristic_value(
    connection: &Arc<BleProxyConnection>,
    connection_handle: u16,
    characteristic_uuid: &str,
) -> Result<Vec<u8>, BleError> {
    let (bin_tx, bin_rx) = oneshot::channel();
    {
        let mut observers = connection
            .gatt_observers
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(obs) = observers.get_mut(&connection_handle) {
            obs.c3_read_waiter = Some(bin_tx);
        }
    }

    let args = serde_json::json!({
        "connection_handle": connection_handle,
        "characteristic_uuid": characteristic_uuid,
    });
    let result = connection
        .send_command("read_characteristic", Some(args))
        .await
        .map_err(BleError::from)?;

    if let Some(val_b64) = result.get("value").and_then(serde_json::Value::as_str) {
        if !val_b64.is_empty() {
            return BASE64.decode(val_b64.as_bytes()).map_err(|e| {
                BleError::Framing(format!("invalid base64 in read_characteristic result: {e}"))
            });
        }
    }

    match tokio::time::timeout(Duration::from_secs(5), bin_rx).await {
        Ok(Ok(bytes)) => Ok(bytes),
        _ => Err(BleError::Framing(
            "read_characteristic returned neither JSON base64 value nor binary 0x03 frame"
                .to_string(),
        )),
    }
}

impl BleGattConnection for WebSocketBleGattConnection {
    fn att_mtu(&self) -> u16 {
        self.att_mtu
    }

    fn write_c1<'a>(&'a self, data: &'a [u8]) -> BoxFuture<'a, Result<(), BleError>> {
        Box::pin(async move {
            if self.disconnected.load(Ordering::SeqCst) || !self.connection.is_connected() {
                return Err(BleError::ConnectionLost(
                    "BLE proxy GATT connection is disconnected".to_string(),
                ));
            }

            if self.pending_atomic_subscribe.swap(false, Ordering::SeqCst) {
                let write_b64 = BASE64.encode(data);
                let args = serde_json::json!({
                    "connection_handle": self.connection_handle,
                    "write_uuid": self.c1_uuid,
                    "write_value": write_b64,
                    "write_response": true,
                    "subscribe_uuid": self.c2_uuid,
                });
                self.connection
                    .send_command("write_and_subscribe", Some(args))
                    .await
                    .map_err(BleError::from)?;
                self.c1_context_established.store(true, Ordering::SeqCst);
                return Ok(());
            }

            if !self.c1_context_established.load(Ordering::SeqCst) {
                let write_b64 = BASE64.encode(data);
                let args = serde_json::json!({
                    "connection_handle": self.connection_handle,
                    "characteristic_uuid": self.c1_uuid,
                    "value": write_b64,
                    "response": true,
                });
                self.connection
                    .send_command("write_characteristic", Some(args))
                    .await
                    .map_err(BleError::from)?;
                self.c1_context_established.store(true, Ordering::SeqCst);
                return Ok(());
            }

            self.connection
                .send_binary_frame(BinaryFrameOpcode::WriteData, self.connection_handle, data)
                .map_err(BleError::from)
        })
    }

    fn subscribe_c2(&self) -> BoxFuture<'_, Result<mpsc::Receiver<Vec<u8>>, BleError>> {
        Box::pin(async move {
            if self.disconnected.load(Ordering::SeqCst) || !self.connection.is_connected() {
                return Err(BleError::ConnectionLost(
                    "BLE proxy GATT connection is disconnected".to_string(),
                ));
            }

            let rx = {
                let mut observers = self
                    .connection
                    .gatt_observers
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                let obs = observers.get_mut(&self.connection_handle).ok_or_else(|| {
                    BleError::ConnectionLost("GATT handle observer missing".to_string())
                })?;
                obs.attach_c2_receiver()
            };

            if self.atomic_write_and_subscribe.load(Ordering::SeqCst)
                && !self.c1_context_established.load(Ordering::SeqCst)
            {
                self.pending_atomic_subscribe.store(true, Ordering::SeqCst);
                return Ok(rx);
            }

            let args = serde_json::json!({
                "connection_handle": self.connection_handle,
                "characteristic_uuid": self.c2_uuid,
            });
            self.connection
                .send_command("subscribe_characteristic", Some(args))
                .await
                .map_err(BleError::from)?;
            Ok(rx)
        })
    }

    fn read_c3(&self) -> BoxFuture<'_, Result<Option<Vec<u8>>, BleError>> {
        Box::pin(async move {
            {
                let cached = self.cached_c3.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(ref bytes) = *cached {
                    return Ok(Some(bytes.clone()));
                }
            }
            let Some(ref c3_uuid) = self.c3_uuid else {
                return Ok(None);
            };
            let bytes =
                read_characteristic_value(&self.connection, self.connection_handle, c3_uuid)
                    .await?;
            {
                let mut cached = self.cached_c3.lock().unwrap_or_else(|e| e.into_inner());
                *cached = Some(bytes.clone());
            }
            Ok(Some(bytes))
        })
    }

    fn disconnect(&self) -> BoxFuture<'_, Result<(), BleError>> {
        Box::pin(async move {
            let was_disconnected = self.disconnected.swap(true, Ordering::SeqCst);
            if self.counted_active.swap(false, Ordering::SeqCst) {
                self.connection.handler_inner.decrement_active_btp();
            }
            {
                let mut observers = self
                    .connection
                    .gatt_observers
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                observers.remove(&self.connection_handle);
            }
            if !was_disconnected && self.connection.is_connected() {
                let args = serde_json::json!({
                    "connection_handle": self.connection_handle,
                });
                match self.connection.send_command("disconnect", Some(args)).await {
                    Ok(_)
                    | Err(BleProxyError::CommandFailed {
                        code: BleProxyErrorCode::NotConnected,
                        ..
                    })
                    | Err(BleProxyError::ClientDisconnected(_))
                    | Err(BleProxyError::NotConnected(_)) => {}
                    Err(other) => return Err(BleError::from(other)),
                }
            }
            Ok(())
        })
    }
}

impl Drop for WebSocketBleGattConnection {
    fn drop(&mut self) {
        let was_disconnected = self.disconnected.swap(true, Ordering::SeqCst);
        if self.counted_active.swap(false, Ordering::SeqCst) {
            self.connection.handler_inner.decrement_active_btp();
        }
        {
            let mut observers = self
                .connection
                .gatt_observers
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            observers.remove(&self.connection_handle);
        }
        if !was_disconnected && self.connection.is_connected() {
            let conn = Arc::clone(&self.connection);
            let handle = self.connection_handle;
            if let Ok(rt) = tokio::runtime::Handle::try_current() {
                rt.spawn(async move {
                    let args = serde_json::json!({
                        "connection_handle": handle,
                    });
                    conn.send_command("disconnect", Some(args)).await.ok();
                });
            }
        }
    }
}

/// `BleCentral` adapter driving remote `/ble` WebSocket proxy clients via [`BleProxyHandler`] (`ADR-0004`).
#[derive(Clone, Debug)]
pub struct WebSocketBleProxy {
    handler: BleProxyHandler,
}

impl WebSocketBleProxy {
    /// Construct a [`WebSocketBleProxy`] bound to `handler`.
    #[must_use]
    pub const fn new(handler: BleProxyHandler) -> Self {
        Self { handler }
    }

    /// Return a reference to the underlying [`BleProxyHandler`].
    #[must_use]
    pub const fn handler(&self) -> &BleProxyHandler {
        &self.handler
    }

    /// Establish a typed [`WebSocketBleGattConnection`] to `addr`.
    pub async fn connect_gatt(&self, addr: BtAddr) -> Result<WebSocketBleGattConnection, BleError> {
        let owner_conn = self.handler.get_owner_for_bt_addr(addr).ok_or_else(|| {
            BleError::ConnectionLost(format!(
                "no connected BLE proxy owner for peripheral {}",
                format_bt_addr(addr)
            ))
        })?;

        let has_additional_data = {
            let norm_addr = format_bt_addr(addr);
            let owners = self
                .handler
                .inner
                .owners
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            owners
                .get(&norm_addr)
                .map(|o| o.advertisement.additional_data_flag)
                .unwrap_or(false)
        };

        let connect_args = serde_json::json!({
            "address": format_bt_addr(addr),
            "timeout": self.handler.inner.config.connect_timeout_ms,
        });
        let connect_res = owner_conn
            .send_command("connect", Some(connect_args))
            .await
            .map_err(BleError::from)?;

        let handle_u64 = connect_res
            .get("connection_handle")
            .and_then(serde_json::Value::as_u64)
            .ok_or_else(|| {
                BleError::HandshakeFailed(
                    "connect result missing u16 `connection_handle`".to_string(),
                )
            })?;
        let connection_handle = u16::try_from(handle_u64).map_err(|_| {
            BleError::HandshakeFailed(format!(
                "connect `connection_handle` {handle_u64} overflows u16"
            ))
        })?;

        let raw_mtu = connect_res
            .get("mtu")
            .and_then(serde_json::Value::as_u64)
            .and_then(|v| u16::try_from(v).ok())
            .unwrap_or(MIN_ATT_MTU);
        let att_mtu = raw_mtu.max(MIN_ATT_MTU);

        let disconnected_flag = Arc::new(AtomicBool::new(false));
        let counted_active = Arc::new(AtomicBool::new(true));
        self.handler
            .inner
            .active_btp_connections
            .fetch_add(1, Ordering::SeqCst);

        // Pre-register the GATT observer on `connection_handle` before service/characteristic discovery
        {
            let mut observers = owner_conn
                .gatt_observers
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            observers.insert(
                connection_handle,
                GattHandleObserver {
                    c2_uuid_canonical: CANONICAL_MATTER_C2_UUID.to_string(),
                    early_c2_frames: VecDeque::new(),
                    c2_tx: None,
                    handshake_waiter: None,
                    c3_read_waiter: None,
                    disconnected_flag: Arc::clone(&disconnected_flag),
                    counted_active: Arc::clone(&counted_active),
                },
            );
        }

        type GattCharacteristicDiscovery = (String, String, Option<String>, Option<Vec<u8>>);

        let setup_res: Result<GattCharacteristicDiscovery, BleError> = async {
            let svc_args = serde_json::json!({
                "connection_handle": connection_handle,
            });
            let svc_res = owner_conn
                .send_command("discover_services", Some(svc_args))
                .await
                .map_err(BleError::from)?;

            let services: Vec<BleServiceInfo> = svc_res
                .get("services")
                .cloned()
                .map(serde_json::from_value)
                .transpose()
                .map_err(|e| {
                    BleError::HandshakeFailed(format!("invalid `discover_services` response: {e}"))
                })?
                .unwrap_or_default();

            let matter_service = services
                .into_iter()
                .find(|s| is_matter_service_uuid(&s.uuid))
                .ok_or_else(|| {
                    BleError::HandshakeFailed(
                        "Matter BLE service 0xFFF6 not found on peripheral".to_string(),
                    )
                })?;

            let char_args = serde_json::json!({
                "connection_handle": connection_handle,
                "service_uuid": matter_service.uuid,
            });
            let char_res = owner_conn
                .send_command("discover_characteristics", Some(char_args))
                .await
                .map_err(BleError::from)?;

            let characteristics: Vec<BleCharacteristicInfo> = char_res
                .get("characteristics")
                .cloned()
                .map(serde_json::from_value)
                .transpose()
                .map_err(|e| {
                    BleError::HandshakeFailed(format!(
                        "invalid `discover_characteristics` response: {e}"
                    ))
                })?
                .unwrap_or_default();

            let mut c1_uuid = None;
            let mut c2_uuid = None;
            let mut c3_uuid = None;

            for ch in characteristics {
                if is_matter_c1_uuid(&ch.uuid) {
                    c1_uuid = Some(ch.uuid);
                } else if is_matter_c2_uuid(&ch.uuid) {
                    c2_uuid = Some(ch.uuid);
                } else if is_matter_c3_uuid(&ch.uuid) {
                    c3_uuid = Some(ch.uuid);
                }
            }

            let c1 = c1_uuid.ok_or_else(|| {
                BleError::HandshakeFailed(
                    "Matter BTP C1 characteristic not found on peripheral".to_string(),
                )
            })?;
            let c2 = c2_uuid.ok_or_else(|| {
                BleError::HandshakeFailed(
                    "Matter BTP C2 characteristic not found on peripheral".to_string(),
                )
            })?;

            let c3_data = if has_additional_data {
                if let Some(ref c3_str) = c3_uuid {
                    Some(read_characteristic_value(&owner_conn, connection_handle, c3_str).await?)
                } else {
                    None
                }
            } else {
                None
            };

            Ok((c1, c2, c3_uuid, c3_data))
        }
        .await;

        match setup_res {
            Ok((c1_uuid, c2_uuid, c3_uuid, c3_data)) => Ok(WebSocketBleGattConnection {
                connection: owner_conn,
                connection_handle,
                att_mtu,
                c1_uuid,
                c2_uuid,
                c3_uuid,
                cached_c3: Mutex::new(c3_data),
                atomic_write_and_subscribe: AtomicBool::new(true),
                pending_atomic_subscribe: AtomicBool::new(false),
                c1_context_established: AtomicBool::new(false),
                disconnected: disconnected_flag,
                counted_active,
            }),
            Err(err) => {
                if counted_active.swap(false, Ordering::SeqCst) {
                    self.handler.inner.decrement_active_btp();
                }
                {
                    let mut observers = owner_conn
                        .gatt_observers
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    observers.remove(&connection_handle);
                }
                let disc_args = serde_json::json!({
                    "connection_handle": connection_handle,
                });
                owner_conn
                    .send_command("disconnect", Some(disc_args))
                    .await
                    .ok();
                Err(err)
            }
        }
    }
}

impl BleCentral for WebSocketBleProxy {
    fn scan(
        &self,
        filter: Option<Discriminator>,
        timeout: Duration,
    ) -> BoxFuture<'_, Result<Vec<BleAdvertisement>, BleError>> {
        Box::pin(async move {
            // Wait up to `SCAN_CONNECT_WAIT` (`30s`) for a proxy client to complete its handshake if none are connected.
            if !self.handler.is_connected() {
                let wait_budget = self.handler.inner.config.scan_connect_wait;
                let wait_res = tokio::time::timeout(wait_budget, async {
                    loop {
                        let notified = self.handler.inner.handshake_notify.notified();
                        if self.handler.is_connected() {
                            return;
                        }
                        notified.await;
                        if self.handler.is_connected() {
                            return;
                        }
                    }
                })
                .await;

                if wait_res.is_err() && !self.handler.is_connected() {
                    return Err(BleError::AdapterUnavailable(format!(
                        "BLE proxy client did not connect within {}ms - cannot start scan",
                        wait_budget.as_millis()
                    )));
                }
            }

            let mut adv_rx = self.handler.subscribe_advertisements();
            self.handler
                .start_scan(BleStartScanArgs::matter_default())
                .await
                .map_err(BleError::from)?;

            let mut collected: BTreeMap<BtAddr, BleAdvertisement> = BTreeMap::new();

            // Seed with any fresh advertisements whose owner is still connected.
            {
                let now = Instant::now();
                let max_age = self.handler.inner.config.owner_max_age;
                let connections = self
                    .handler
                    .inner
                    .connections
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                let owners = self
                    .handler
                    .inner
                    .owners
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                for entry in owners.values() {
                    if now.duration_since(entry.last_reported_at) < max_age
                        && (BleProxyHandlerInner::is_conn_connected_locked(
                            &connections,
                            &entry.owner,
                        ) || entry.seers.iter().any(|s| {
                            BleProxyHandlerInner::is_conn_connected_locked(&connections, s)
                        }))
                    {
                        let matches = filter
                            .map(|disc| disc.matches_long(entry.advertisement.discriminator))
                            .unwrap_or(true);
                        if matches {
                            collected.insert(entry.bt_addr, entry.advertisement.clone());
                        }
                    }
                }
            }

            if filter.is_some() && !collected.is_empty() {
                tokio::task::yield_now().await;
                self.handler.stop_scan().await.ok();
                return Ok(collected.into_values().collect());
            }

            let scan_deadline = tokio::time::sleep(timeout);
            tokio::pin!(scan_deadline);

            loop {
                let stopped_fut = self.handler.inner.scan_stopped_notify.notified();
                tokio::select! {
                    _ = &mut scan_deadline => {
                        break;
                    }
                    _ = stopped_fut => {
                        let still_scanning = {
                            let scan = self.handler.inner.scan_state.lock().unwrap_or_else(|e| e.into_inner());
                            !scan.scanning.is_empty()
                        };
                        if !still_scanning {
                            break;
                        }
                    }
                    maybe_adv = adv_rx.recv() => {
                        if let Ok(adv) = maybe_adv {
                            let matches = filter
                                .map(|disc| disc.matches_long(adv.discriminator))
                                .unwrap_or(true);
                            if matches {
                                collected.insert(adv.bt_addr, adv);
                                if filter.is_some() {
                                    tokio::task::yield_now().await;
                                    while let Ok(extra_adv) = adv_rx.try_recv() {
                                        let extra_matches = filter
                                            .map(|disc| disc.matches_long(extra_adv.discriminator))
                                            .unwrap_or(true);
                                        if extra_matches {
                                            collected.insert(extra_adv.bt_addr, extra_adv);
                                        }
                                    }
                                    break;
                                }
                            }
                        }
                    }
                }
            }

            self.handler.stop_scan().await.ok();
            Ok(collected.into_values().collect())
        })
    }

    fn connect(&self, addr: BtAddr) -> BoxFuture<'_, Result<Box<dyn BleGattConnection>, BleError>> {
        Box::pin(async move {
            let gatt = self.connect_gatt(addr).await?;
            Ok(Box::new(gatt) as Box<dyn BleGattConnection>)
        })
    }
}
