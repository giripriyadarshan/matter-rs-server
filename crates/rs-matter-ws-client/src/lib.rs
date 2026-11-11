//! Wire-protocol models and async WebSocket client for Matter Controller Server.

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::ops::Deref;
use std::path::Path;
use std::str::FromStr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use base64::Engine as _;
use serde::de::{self, DeserializeOwned, Deserializer, MapAccess, Visitor};
use serde::ser::Serializer;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
#[cfg(unix)]
use tokio::net::UnixStream;
use tokio::sync::{Mutex, broadcast, mpsc, oneshot};

/// Current Open Home Foundation / `matterjs-server` WebSocket schema version.
pub const SCHEMA_VERSION: u16 = 14;

/// Minimum supported WebSocket schema version.
pub const MIN_SUPPORTED_SCHEMA_VERSION: u16 = 11;

/// Default TCP port for the Matter Server HTTP and WebSocket listener.
pub const DEFAULT_MATTER_SERVER_PORT: u16 = 5580;

/// Node interview schema version that `/ws` serves on `MatterNodeData` after an interview
/// (python-matter-server's `DATA_MODEL_SCHEMA_VERSION`).
pub const INTERVIEW_VERSION: u16 = 6;

/// Highest `interview_version` that `MatterNodeData` accepts: `7`, the highest version that
/// python-matter-server wrote (5.4.0 and 5.4.1). A Commissioned Node migrated from the Legacy
/// Data Store is served its stored version, `0` to `7`, until its re-interview.
pub const MAX_INTERVIEW_VERSION: u16 = 7;

/// `interview_version` of a node whose interview version is unknown: `0`, which
/// python-matter-server serves for a stored node entry that it cannot load, until its
/// re-interview. The Matter Server serves it for a stored version above [`MAX_INTERVIEW_VERSION`].
pub const UNKNOWN_INTERVIEW_VERSION: u16 = 0;

/// Starting Node ID for synthetic Test Nodes imported via `import_test_node`.
pub const TEST_NODE_START: u64 = 0xffff_fffe_0000_0000;

/// Legacy Python Matter Server threshold for synthetic Test Nodes.
pub const LEGACY_TEST_NODE_START: u64 = 900_000;

/// Difference in seconds between Unix epoch (`1970-01-01T00:00:00Z`) and Matter epoch (`2000-01-01T00:00:00Z`).
pub const MATTER_EPOCH_OFFSET_S: i64 = 946_684_800;

/// Difference in microseconds between Unix epoch and Matter epoch.
pub const MATTER_EPOCH_OFFSET_US: i64 = 946_684_800_000_000;

/// Protocol version for the `/ble` WebSocket BLE Proxy endpoint.
pub const BLE_PROXY_PROTOCOL_VERSION: u16 = 1;

/// Canonical 128-bit UUID for the Matter BLE GATT Service (`0xFFF6`).
pub const MATTER_BLE_SERVICE_UUID: &str = "0000FFF6-0000-1000-8000-00805F9B34FB";

/// Short 16-bit hex UUID for the Matter BLE GATT Service.
pub const MATTER_BLE_SERVICE_SHORT_UUID: &str = "fff6";

/// Canonical 128-bit UUID for Matter BTP characteristic C1 (client write).
pub const MATTER_BLE_C1_UUID: &str = "18EE2EF5-263D-4559-959F-4F9C429F9D11";

/// Canonical 128-bit UUID for Matter BTP characteristic C2 (server indicate/notify).
pub const MATTER_BLE_C2_UUID: &str = "18EE2EF5-263D-4559-959F-4F9C429F9D12";

/// Canonical 128-bit UUID for Matter BTP characteristic C3 (additional commissioning data read).
pub const MATTER_BLE_C3_UUID: &str = "18EE2EF5-263D-4559-959F-4F9C429F9D13";

/// Errors produced by `rs-matter-ws-client` wire models and `MatterWsClient`.
#[derive(Debug, Error)]
pub enum WsClientError {
    /// Invalid Attribute Path syntax or segment bounds.
    #[error("invalid attribute path: {0}")]
    InvalidAttributePath(String),

    /// Invalid `ServerInfoMessage` field invariant.
    #[error("invalid server info message: {0}")]
    InvalidServerInfo(String),

    /// Invalid `CommandMessage` envelope or non-object `args`.
    #[error("invalid command message (code {error_code:?}): {details}")]
    InvalidCommandMessage {
        /// Optional caller message ID if already parsed.
        message_id: Option<String>,
        /// Mapped server error code (`InvalidArguments` or `InvalidCommand`).
        error_code: ServerErrorCode,
        /// Human-readable validation failure description.
        details: String,
    },

    /// Invalid result envelope (`SuccessResultMessage` or `ErrorResultMessage`).
    #[error("invalid result message: {0}")]
    InvalidResultMessage(String),

    /// Unrecognized numeric `ServerErrorCode`.
    #[error("unknown server error code: {0}")]
    InvalidErrorCode(u16),

    /// Unrecognized `CommissionFailureReason` string.
    #[error("unknown commission failure reason: {0}")]
    InvalidCommissionFailureReason(String),

    /// Invalid `MatterNodeData` field invariant.
    #[error("invalid matter node data: {0}")]
    InvalidNodeData(String),

    /// Invalid `EventMessage` or unknown event name.
    #[error("invalid event message: {0}")]
    InvalidEventMessage(String),

    /// Invalid command request arguments.
    #[error("invalid command arguments ({error_code:?}): {details}")]
    InvalidCommandArgs {
        /// Mapped server error code.
        error_code: ServerErrorCode,
        /// Validation error message.
        details: String,
    },

    /// Invalid `/ble` JSON message.
    #[error("invalid BLE proxy message: {0}")]
    InvalidBleMessage(String),

    /// Unsupported `/ble` protocol version in `hello`.
    #[error("unsupported BLE proxy protocol version: {0}")]
    UnsupportedBleProtocolVersion(u16),

    /// Invalid `/ble` 3-byte binary BTP frame.
    #[error("invalid BLE BTP binary frame: {0}")]
    InvalidBleBtpFrame(String),

    /// Invalid `OtaUploadReservationResult` / `OtaUploadTicket` field invariant.
    #[error("invalid OTA upload ticket: {0}")]
    InvalidOtaUploadTicket(String),

    /// Server returned an `ErrorResultMessage` for a command.
    #[error("server returned error {0:?}")]
    ServerError(ErrorResultMessage),

    /// JSON serialization or deserialization failure.
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),

    /// Underlying socket I/O error.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    /// WebSocket handshake or framing protocol error.
    #[error("WebSocket protocol error: {0}")]
    WebSocketProtocol(String),

    /// WebSocket connection closed before operation completed.
    #[error("WebSocket connection closed")]
    ConnectionClosed,
}

impl WsClientError {
    /// Returns the mapped `ServerErrorCode` when this error represents a command or argument validation error.
    #[must_use]
    pub const fn server_error_code(&self) -> ServerErrorCode {
        match self {
            Self::InvalidCommandMessage { error_code, .. }
            | Self::InvalidCommandArgs { error_code, .. } => *error_code,
            Self::ServerError(err) => err.error_code,
            Self::InvalidAttributePath(_) => ServerErrorCode::InvalidArguments,
            _ => ServerErrorCode::UnknownError,
        }
    }
}

// ============================================================================
// BigInt-Safe JSON Serialization Helpers
// ============================================================================

/// Wrapper for 64-bit unsigned integers that serializes as an unquoted JSON number
/// and deserializes from either an unquoted JSON integer or a numeric string.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct U64OrBigInt(pub u64);

impl U64OrBigInt {
    /// Creates a new `U64OrBigInt` wrapper.
    #[must_use]
    pub const fn new(value: u64) -> Self {
        Self(value)
    }

    /// Returns the inner `u64`.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }
}

impl From<u64> for U64OrBigInt {
    fn from(value: u64) -> Self {
        Self(value)
    }
}

impl From<U64OrBigInt> for u64 {
    fn from(value: U64OrBigInt) -> Self {
        value.0
    }
}

impl Deref for U64OrBigInt {
    type Target = u64;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl fmt::Display for U64OrBigInt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl FromStr for U64OrBigInt {
    type Err = std::num::ParseIntError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let trimmed = s.trim();
        if let Some(hex_part) = trimmed
            .strip_prefix("0x")
            .or_else(|| trimmed.strip_prefix("0X"))
        {
            u64::from_str_radix(hex_part, 16).map(Self)
        } else {
            trimmed.parse::<u64>().map(Self)
        }
    }
}

impl Serialize for U64OrBigInt {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u64(self.0)
    }
}

impl<'de> Deserialize<'de> for U64OrBigInt {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct U64Visitor;

        impl<'de> Visitor<'de> for U64Visitor {
            type Value = U64OrBigInt;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a 64-bit unsigned integer or numeric string")
            }

            fn visit_u64<E: de::Error>(self, value: u64) -> Result<Self::Value, E> {
                Ok(U64OrBigInt(value))
            }

            fn visit_u128<E: de::Error>(self, value: u128) -> Result<Self::Value, E> {
                u64::try_from(value)
                    .map(U64OrBigInt)
                    .map_err(|_| E::custom(format!("u128 value {value} out of u64 range")))
            }

            fn visit_i64<E: de::Error>(self, value: i64) -> Result<Self::Value, E> {
                u64::try_from(value)
                    .map(U64OrBigInt)
                    .map_err(|_| E::custom(format!("negative integer {value} invalid for u64")))
            }

            fn visit_str<E: de::Error>(self, value: &str) -> Result<Self::Value, E> {
                value
                    .parse::<U64OrBigInt>()
                    .map_err(|e| E::custom(format!("invalid u64 string `{value}`: {e}")))
            }

            fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Self::Value, M::Error> {
                if let Some(key) = map.next_key::<String>()?
                    && (key == "$serde_json::private::Number" || key == "$bigint")
                {
                    let raw: String = map.next_value()?;
                    return raw.parse::<U64OrBigInt>().map_err(|e| {
                        de::Error::custom(format!("invalid u64 number `{raw}`: {e}"))
                    });
                }
                Err(de::Error::custom("expected integer or numeric string"))
            }
        }

        deserializer.deserialize_any(U64Visitor)
    }
}

/// Wrapper for 128-bit unsigned integers that serializes as an unquoted JSON number
/// and deserializes from either an unquoted JSON integer or a numeric string.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct U128OrBigInt(pub u128);

impl U128OrBigInt {
    /// Creates a new `U128OrBigInt` wrapper.
    #[must_use]
    pub const fn new(value: u128) -> Self {
        Self(value)
    }

    /// Returns the inner `u128`.
    #[must_use]
    pub const fn get(self) -> u128 {
        self.0
    }
}

impl From<u128> for U128OrBigInt {
    fn from(value: u128) -> Self {
        Self(value)
    }
}

impl From<U128OrBigInt> for u128 {
    fn from(value: U128OrBigInt) -> Self {
        value.0
    }
}

impl Deref for U128OrBigInt {
    type Target = u128;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl fmt::Display for U128OrBigInt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl FromStr for U128OrBigInt {
    type Err = std::num::ParseIntError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let trimmed = s.trim();
        if let Some(hex_part) = trimmed
            .strip_prefix("0x")
            .or_else(|| trimmed.strip_prefix("0X"))
        {
            u128::from_str_radix(hex_part, 16).map(Self)
        } else {
            trimmed.parse::<u128>().map(Self)
        }
    }
}

impl Serialize for U128OrBigInt {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u128(self.0)
    }
}

impl<'de> Deserialize<'de> for U128OrBigInt {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct U128Visitor;

        impl<'de> Visitor<'de> for U128Visitor {
            type Value = U128OrBigInt;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a 128-bit unsigned integer or numeric string")
            }

            fn visit_u64<E: de::Error>(self, value: u64) -> Result<Self::Value, E> {
                Ok(U128OrBigInt(u128::from(value)))
            }

            fn visit_u128<E: de::Error>(self, value: u128) -> Result<Self::Value, E> {
                Ok(U128OrBigInt(value))
            }

            fn visit_i64<E: de::Error>(self, value: i64) -> Result<Self::Value, E> {
                u128::try_from(value)
                    .map(U128OrBigInt)
                    .map_err(|_| E::custom(format!("negative integer {value} invalid for u128")))
            }

            fn visit_i128<E: de::Error>(self, value: i128) -> Result<Self::Value, E> {
                u128::try_from(value)
                    .map(U128OrBigInt)
                    .map_err(|_| E::custom(format!("negative integer {value} invalid for u128")))
            }

            fn visit_str<E: de::Error>(self, value: &str) -> Result<Self::Value, E> {
                value
                    .parse::<U128OrBigInt>()
                    .map_err(|e| E::custom(format!("invalid u128 string `{value}`: {e}")))
            }

            fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Self::Value, M::Error> {
                if let Some(key) = map.next_key::<String>()?
                    && (key == "$serde_json::private::Number" || key == "$bigint")
                {
                    let raw: String = map.next_value()?;
                    return raw.parse::<U128OrBigInt>().map_err(|e| {
                        de::Error::custom(format!("invalid u128 number `{raw}`: {e}"))
                    });
                }
                Err(de::Error::custom(
                    "expected 128-bit integer or numeric string",
                ))
            }
        }

        deserializer.deserialize_any(U128Visitor)
    }
}

mod serde_u64_bigint {
    use super::U64OrBigInt;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S: Serializer>(value: &u64, serializer: S) -> Result<S::Ok, S::Error> {
        U64OrBigInt(*value).serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
        U64OrBigInt::deserialize(deserializer).map(|v| v.0)
    }
}

mod serde_opt_u64_bigint {
    use super::U64OrBigInt;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(value: &Option<u64>, serializer: S) -> Result<S::Ok, S::Error> {
        match value {
            Some(v) => serializer.serialize_some(&U64OrBigInt(*v)),
            None => serializer.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<u64>, D::Error> {
        Option::<U64OrBigInt>::deserialize(deserializer).map(|opt| opt.map(|v| v.0))
    }
}

/// Formats a serializable value as a JSON string where `> 53`-bit and `128`-bit integers
/// are emitted as unquoted JSON numbers.
pub fn format_json_unquoted_bigint<T: Serialize + ?Sized>(
    value: &T,
) -> Result<String, WsClientError> {
    Ok(serde_json::to_string(value)?)
}

/// Constructs a `serde_json::Value::Number` from an unsigned 128-bit integer so that
/// values exceeding `u64::MAX` serialize as unquoted JSON numbers under `arbitrary_precision`.
pub fn json_number_from_u128(value: u128) -> Result<serde_json::Value, WsClientError> {
    let raw = serde_json::to_string(&U128OrBigInt(value))?;
    Ok(serde_json::from_str(&raw)?)
}

/// Constructs a `serde_json::Value::Number` from a signed 128-bit integer so that
/// values outside `i64` range serialize as unquoted JSON numbers under `arbitrary_precision`.
pub fn json_number_from_i128(value: i128) -> Result<serde_json::Value, WsClientError> {
    let raw = value.to_string();
    Ok(serde_json::from_str(&raw)?)
}

// ============================================================================
// AttributePath and AttributesData
// ============================================================================

/// Raw string representation used for `AttributePath` serde boundary validation.
pub type RawAttributePath = String;

/// Map of slash-delimited Attribute Path strings (`"<endpoint_id>/<cluster_id>/<attribute_id>"`)
/// to tag-based JSON attribute values on a `MatterNodeData` instance.
pub type AttributesData = BTreeMap<String, serde_json::Value>;

/// Map of non-root endpoint ID strings to their parent endpoint ID.
pub type EndpointParentsData = BTreeMap<String, u16>;

/// Validated Matter Attribute Path coordinate `"<endpoint_id>/<cluster_id>/<attribute_id>"`.
///
/// Each segment is either a wildcard (`"*"` or `0xFFFF` for endpoint / `0xFFFF_FFFF` for
/// cluster and attribute) or a non-negative decimal integer within `u16` / `u32` bounds.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "RawAttributePath", into = "String")]
pub struct AttributePath {
    endpoint_id: Option<u16>,
    cluster_id: Option<u32>,
    attribute_id: Option<u32>,
    canonical: String,
}

impl AttributePath {
    /// Numeric wildcard sentinel for an endpoint ID (`0xFFFF` / `65535`).
    pub const WILDCARD_ENDPOINT: u16 = 0xFFFF;

    /// Numeric wildcard sentinel for a cluster, attribute, or event ID (`0xFFFF_FFFF` / `4294967295`).
    pub const WILDCARD_ID: u32 = 0xFFFF_FFFF;

    /// Constructs a concrete `AttributePath` from numeric endpoint, cluster, and attribute IDs.
    #[must_use]
    pub fn new(endpoint_id: u16, cluster_id: u32, attribute_id: u32) -> Self {
        let ep = (endpoint_id != Self::WILDCARD_ENDPOINT).then_some(endpoint_id);
        let cl = (cluster_id != Self::WILDCARD_ID).then_some(cluster_id);
        let at = (attribute_id != Self::WILDCARD_ID).then_some(attribute_id);
        let canonical = format!("{endpoint_id}/{cluster_id}/{attribute_id}");
        Self {
            endpoint_id: ep,
            cluster_id: cl,
            attribute_id: at,
            canonical,
        }
    }

    /// Parses and validates an `AttributePath` from a slash-delimited string.
    pub fn try_new(raw: impl AsRef<str>) -> Result<Self, WsClientError> {
        Self::parse(raw.as_ref())
    }

    /// Parses and validates an `AttributePath` from `"<endpoint_id>/<cluster_id>/<attribute_id>"`.
    pub fn parse(raw: &str) -> Result<Self, WsClientError> {
        let mut parts = raw.split('/');
        let Some(ep_str) = parts.next() else {
            return Err(WsClientError::InvalidAttributePath(raw.to_string()));
        };
        let Some(cluster_str) = parts.next() else {
            return Err(WsClientError::InvalidAttributePath(raw.to_string()));
        };
        let Some(attr_str) = parts.next() else {
            return Err(WsClientError::InvalidAttributePath(raw.to_string()));
        };
        if parts.next().is_some() {
            return Err(WsClientError::InvalidAttributePath(format!(
                "expected exactly 3 slash-delimited segments in `{raw}`"
            )));
        }

        let endpoint_id = Self::parse_u16_segment(ep_str, raw)?;
        let cluster_id = Self::parse_u32_segment(cluster_str, raw)?;
        let attribute_id = Self::parse_u32_segment(attr_str, raw)?;

        let ep_fmt = match endpoint_id {
            Some(v) => v.to_string(),
            None => "*".to_string(),
        };
        let cl_fmt = match cluster_id {
            Some(v) => v.to_string(),
            None => "*".to_string(),
        };
        let at_fmt = match attribute_id {
            Some(v) => v.to_string(),
            None => "*".to_string(),
        };

        Ok(Self {
            endpoint_id,
            cluster_id,
            attribute_id,
            canonical: format!("{ep_fmt}/{cl_fmt}/{at_fmt}"),
        })
    }

    /// Parses an `AttributePath` and rejects any wildcard segments.
    pub fn parse_concrete(raw: &str) -> Result<Self, WsClientError> {
        let path = Self::parse(raw)?;
        path.validate_concrete()?;
        Ok(path)
    }

    /// Validates that this `AttributePath` is well-formed.
    pub fn validate(&self) -> Result<(), WsClientError> {
        let reparsed = Self::parse(&self.canonical)?;
        if reparsed.endpoint_id != self.endpoint_id
            || reparsed.cluster_id != self.cluster_id
            || reparsed.attribute_id != self.attribute_id
        {
            return Err(WsClientError::InvalidAttributePath(self.canonical.clone()));
        }
        Ok(())
    }

    /// Validates that this `AttributePath` contains no wildcard segments.
    pub fn validate_concrete(&self) -> Result<(), WsClientError> {
        if self.is_wildcard() {
            return Err(WsClientError::InvalidAttributePath(format!(
                "concrete attribute path cannot contain wildcards: `{}`",
                self.canonical
            )));
        }
        Ok(())
    }

    /// Validates a 2-segment `"<endpoint_id>/<cluster_id>"` path (used in `data_version_filters`),
    /// rejecting wildcards and extra or missing segments.
    pub fn validate_two_segment_cluster_path(raw: &str) -> Result<(u16, u32), WsClientError> {
        let mut parts = raw.split('/');
        let Some(ep_str) = parts.next() else {
            return Err(WsClientError::InvalidAttributePath(raw.to_string()));
        };
        let Some(cluster_str) = parts.next() else {
            return Err(WsClientError::InvalidAttributePath(raw.to_string()));
        };
        if parts.next().is_some() {
            return Err(WsClientError::InvalidAttributePath(format!(
                "expected 2-segment `<endpoint_id>/<cluster_id>` path in `{raw}`"
            )));
        }
        let Some(ep) = Self::parse_u16_segment(ep_str, raw)? else {
            return Err(WsClientError::InvalidAttributePath(format!(
                "wildcard endpoint not allowed in 2-segment path `{raw}`"
            )));
        };
        let Some(cluster) = Self::parse_u32_segment(cluster_str, raw)? else {
            return Err(WsClientError::InvalidAttributePath(format!(
                "wildcard cluster not allowed in 2-segment path `{raw}`"
            )));
        };
        Ok((ep, cluster))
    }

    /// Returns the concrete endpoint ID, or `None` if the endpoint segment is a wildcard.
    #[must_use]
    pub const fn endpoint_id(&self) -> Option<u16> {
        self.endpoint_id
    }

    /// Returns the concrete cluster ID, or `None` if the cluster segment is a wildcard.
    #[must_use]
    pub const fn cluster_id(&self) -> Option<u32> {
        self.cluster_id
    }

    /// Returns the concrete attribute ID, or `None` if the attribute segment is a wildcard.
    #[must_use]
    pub const fn attribute_id(&self) -> Option<u32> {
        self.attribute_id
    }

    /// Returns `true` if any segment of this path is a wildcard (`"*"` or `0xFFFF`/`0xFFFF_FFFF`).
    #[must_use]
    pub const fn is_wildcard(&self) -> bool {
        self.endpoint_id.is_none() || self.cluster_id.is_none() || self.attribute_id.is_none()
    }

    /// Returns `true` if all three segments of this path are concrete IDs.
    #[must_use]
    pub const fn is_concrete(&self) -> bool {
        !self.is_wildcard()
    }

    /// Returns `true` if this path (including any wildcard segments) matches the given
    /// concrete `(endpoint_id, cluster_id, attribute_id)` triple.
    #[must_use]
    pub const fn matches(&self, endpoint_id: u16, cluster_id: u32, attribute_id: u32) -> bool {
        let ep_ok = match self.endpoint_id {
            Some(ep) => ep == endpoint_id,
            None => true,
        };
        let cl_ok = match self.cluster_id {
            Some(cl) => cl == cluster_id,
            None => true,
        };
        let at_ok = match self.attribute_id {
            Some(at) => at == attribute_id,
            None => true,
        };
        ep_ok && cl_ok && at_ok
    }

    /// Returns the canonical slash-delimited string representation.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.canonical
    }

    fn parse_u16_segment(segment: &str, full_path: &str) -> Result<Option<u16>, WsClientError> {
        if segment == "*" {
            return Ok(None);
        }
        if segment.is_empty() || !segment.bytes().all(|b| b.is_ascii_digit()) {
            return Err(WsClientError::InvalidAttributePath(format!(
                "invalid endpoint segment `{segment}` in `{full_path}`"
            )));
        }
        let val = segment.parse::<u16>().map_err(|_| {
            WsClientError::InvalidAttributePath(format!(
                "endpoint segment `{segment}` out of u16 range in `{full_path}`"
            ))
        })?;
        if val == Self::WILDCARD_ENDPOINT {
            Ok(None)
        } else {
            Ok(Some(val))
        }
    }

    fn parse_u32_segment(segment: &str, full_path: &str) -> Result<Option<u32>, WsClientError> {
        if segment == "*" {
            return Ok(None);
        }
        if segment.is_empty() || !segment.bytes().all(|b| b.is_ascii_digit()) {
            return Err(WsClientError::InvalidAttributePath(format!(
                "invalid numeric segment `{segment}` in `{full_path}`"
            )));
        }
        let val = segment.parse::<u32>().map_err(|_| {
            WsClientError::InvalidAttributePath(format!(
                "segment `{segment}` out of u32 range in `{full_path}`"
            ))
        })?;
        if val == Self::WILDCARD_ID {
            Ok(None)
        } else {
            Ok(Some(val))
        }
    }
}

impl fmt::Display for AttributePath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.canonical)
    }
}

impl FromStr for AttributePath {
    type Err = WsClientError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse(s)
    }
}

impl TryFrom<String> for AttributePath {
    type Error = WsClientError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(&value)
    }
}

impl TryFrom<&str> for AttributePath {
    type Error = WsClientError;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        Self::parse(value)
    }
}

impl From<AttributePath> for String {
    fn from(value: AttributePath) -> Self {
        value.canonical
    }
}

impl AsRef<str> for AttributePath {
    fn as_ref(&self) -> &str {
        &self.canonical
    }
}

// ============================================================================
// ServerErrorCode, CommissionFailureReason, and Structured Error Payloads
// ============================================================================

/// Wire error code returned in `ErrorResultMessage` (`0..=11` and Open Home Foundation `100..=106`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "u16", into = "u16")]
#[repr(u16)]
pub enum ServerErrorCode {
    /// Catch-all unknown or unmapped error (`0`).
    UnknownError = 0,
    /// Node commissioning failed (`1`).
    NodeCommissionFailed = 1,
    /// Node interview failed (`2`).
    NodeInterviewFailed = 2,
    /// Node is not ready or connection timed out (`3`).
    NodeNotReady = 3,
    /// Node failed operational mDNS / CASE resolution (`4`).
    NodeNotResolving = 4,
    /// Specified `node_id` does not exist (`5`).
    NodeNotExists = 5,
    /// SDK or schema version mismatch (`6`).
    VersionMismatch = 6,
    /// Underlying Matter stack error (`7`).
    SdkStackError = 7,
    /// Invalid command arguments or payload (`8`).
    InvalidArguments = 8,
    /// Unknown or unsupported command (`9`).
    InvalidCommand = 9,
    /// OTA update check failed (`10`).
    UpdateCheckError = 10,
    /// OTA update application failed (`11`).
    UpdateError = 11,
    /// Peer has administrators from other vendors that may not support LIT ICD (`100`).
    IcdMultiAdmin = 100,
    /// OTA upload reservation or HTTP upload failed (`101`).
    OtaUploadError = 101,
    /// Requested camera stream parameters are incompatible with device capabilities (`102`).
    CameraStreamIncompatible = 102,
    /// Camera has no remaining stream / encoder capacity (`103`).
    CameraResourceExhausted = 103,
    /// Camera stream is currently in use and cannot be released (`104`).
    CameraStreamInUse = 104,
    /// Target endpoint does not support Matter Camera AV Stream Management (`105`).
    CameraNotSupported = 105,
    /// Camera privacy mode prevents starting stream or capturing snapshot (`106`).
    CameraPrivacyMode = 106,
}

#[allow(non_upper_case_globals)]
impl ServerErrorCode {
    /// Alias matching the uppercase `SDKStackError` spelling in `matterjs-server`.
    pub const SDKStackError: Self = Self::SdkStackError;
    /// Alias for legacy survey error code reference.
    pub const InvalidSurvey: Self = Self::VersionMismatch;
    /// Alias for uninitialized feature / update check error reference.
    pub const FeatureNotInitialized: Self = Self::UpdateCheckError;
    /// Alias for `UpdateCheckError` / `UpdateError`.
    pub const UpdateCheckFailed: Self = Self::UpdateError;

    /// Returns the numeric `u16` wire code.
    #[must_use]
    pub const fn code(self) -> u16 {
        self as u16
    }

    /// Converts a numeric `u16` wire code into a `ServerErrorCode`.
    #[must_use]
    pub const fn from_code(code: u16) -> Option<Self> {
        match code {
            0 => Some(Self::UnknownError),
            1 => Some(Self::NodeCommissionFailed),
            2 => Some(Self::NodeInterviewFailed),
            3 => Some(Self::NodeNotReady),
            4 => Some(Self::NodeNotResolving),
            5 => Some(Self::NodeNotExists),
            6 => Some(Self::VersionMismatch),
            7 => Some(Self::SdkStackError),
            8 => Some(Self::InvalidArguments),
            9 => Some(Self::InvalidCommand),
            10 => Some(Self::UpdateCheckError),
            11 => Some(Self::UpdateError),
            100 => Some(Self::IcdMultiAdmin),
            101 => Some(Self::OtaUploadError),
            102 => Some(Self::CameraStreamIncompatible),
            103 => Some(Self::CameraResourceExhausted),
            104 => Some(Self::CameraStreamInUse),
            105 => Some(Self::CameraNotSupported),
            106 => Some(Self::CameraPrivacyMode),
            _ => None,
        }
    }
}

impl TryFrom<u16> for ServerErrorCode {
    type Error = WsClientError;

    fn try_from(value: u16) -> Result<Self, Self::Error> {
        Self::from_code(value).ok_or(WsClientError::InvalidErrorCode(value))
    }
}

impl From<ServerErrorCode> for u16 {
    fn from(value: ServerErrorCode) -> Self {
        value.code()
    }
}

/// Structured commissioning failure classification attached to `ErrorResultMessage.reason` (schema 14+).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum CommissionFailureReason {
    /// Target device was not discovered over BLE or mDNS.
    NotDiscovered,
    /// PASE passcode verification failed.
    PasscodeMismatch,
    /// Onboarding QR or manual pairing code is malformed.
    InvalidPayload,
    /// Device attestation verification failed.
    AttestationRejected,
    /// Commissioning timed out.
    Timeout,
    /// Unclassified commissioning failure.
    Other,
}

impl CommissionFailureReason {
    /// Returns the wire string representation.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::NotDiscovered => "not-discovered",
            Self::PasscodeMismatch => "passcode-mismatch",
            Self::InvalidPayload => "invalid-payload",
            Self::AttestationRejected => "attestation-rejected",
            Self::Timeout => "timeout",
            Self::Other => "other",
        }
    }
}

impl fmt::Display for CommissionFailureReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for CommissionFailureReason {
    type Err = WsClientError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "not-discovered" => Ok(Self::NotDiscovered),
            "passcode-mismatch" => Ok(Self::PasscodeMismatch),
            "invalid-payload" => Ok(Self::InvalidPayload),
            "attestation-rejected" => Ok(Self::AttestationRejected),
            "timeout" => Ok(Self::Timeout),
            "other" => Ok(Self::Other),
            _ => Err(WsClientError::InvalidCommissionFailureReason(s.to_string())),
        }
    }
}

impl TryFrom<String> for CommissionFailureReason {
    type Error = WsClientError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        value.parse()
    }
}

impl TryFrom<&str> for CommissionFailureReason {
    type Error = WsClientError;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        value.parse()
    }
}

impl From<CommissionFailureReason> for String {
    fn from(value: CommissionFailureReason) -> Self {
        value.as_str().to_string()
    }
}

/// Structured error details serialized into `ErrorResultMessage.details` for `ServerErrorCode::IcdMultiAdmin` (`100`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IcdMultiAdminErrorDetails {
    /// Human-readable error message.
    pub message: String,
    /// Other fabric administrator vendor IDs present on the node.
    pub admin_vendor_ids: Vec<u16>,
}

/// Reason classification for `CameraStreamIncompatibleErrorDetails` (`102`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CameraStreamIncompatibleReason {
    /// No common video/audio codec.
    Codec,
    /// Requested resolution, framerate, bitrate, sample rate, or channel count violates device bounds.
    Bounds,
    /// Required cluster feature flag is missing.
    Feature,
    /// Required capability list is empty or unsupported.
    Capability,
    /// SDP offer is invalid or rejected.
    Offer,
    /// Neither video nor audio media was enabled.
    NoMedia,
    /// H.264/HEVC codec level exceeds device limit.
    Level,
}

/// Media track kind for camera errors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CameraTrackKind {
    /// Video track.
    Video,
    /// Audio track.
    Audio,
}

/// Stream kind for camera stream allocation and release.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CameraStreamKind {
    /// Video stream.
    Video,
    /// Audio stream.
    Audio,
    /// Snapshot stream.
    Snapshot,
}

/// Bound field identifier for `CameraStreamIncompatibleErrorDetails`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CameraStreamBoundField {
    /// Minimum resolution bound.
    MinResolution,
    /// Minimum frame rate bound.
    MinFrameRate,
    /// Minimum bit rate bound.
    MinBitRate,
    /// Audio sample rate bound.
    SampleRate,
    /// Audio channel count bound.
    ChannelCount,
}

/// Bound mismatch description for `CameraStreamIncompatibleErrorDetails`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CameraStreamBoundMismatch {
    /// Constrained parameter field.
    pub field: CameraStreamBoundField,
    /// Requested value.
    pub requested: String,
    /// Device limit value.
    pub limit: String,
}

/// Structured error details for `ServerErrorCode::CameraStreamIncompatible` (`102`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CameraStreamIncompatibleErrorDetails {
    /// Human-readable summary.
    pub message: String,
    /// Incompatibility category.
    pub reason: CameraStreamIncompatibleReason,
    /// Affected media track.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track: Option<CameraTrackKind>,
    /// Missing feature name when `reason == Feature`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feature: Option<String>,
    /// Supported values reported by the device.
    #[serde(default)]
    pub device: Vec<String>,
    /// Values requested by the caller.
    #[serde(default)]
    pub requested: Vec<String>,
    /// Specific bound violation details.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bound: Option<CameraStreamBoundMismatch>,
    /// Optional numeric Matter status code from the camera.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_status: Option<u8>,
}

/// Allocated stream summary entry in `CameraResourceExhaustedErrorDetails`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CameraAllocatedStreamSummary {
    /// Stream kind (`video`, `audio`, `snapshot`).
    pub kind: CameraStreamKind,
    /// Allocated stream ID.
    pub stream_id: u16,
    /// Active reference count on the camera.
    pub reference_count: u16,
}

/// Structured error details for `ServerErrorCode::CameraResourceExhausted` (`103`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CameraResourceExhaustedErrorDetails {
    /// Human-readable message.
    pub message: String,
    /// Currently allocated streams on the camera.
    pub allocated: Vec<CameraAllocatedStreamSummary>,
    /// Maximum concurrent encoders supported by the camera.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_concurrent_encoders: Option<u16>,
    /// Maximum encoded pixel rate supported by the camera.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_encoded_pixel_rate: Option<u64>,
}

/// Structured error details for `ServerErrorCode::CameraStreamInUse` (`104`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CameraStreamInUseErrorDetails {
    /// Human-readable message.
    pub message: String,
    /// Stream ID that could not be deallocated.
    pub stream_id: u16,
    /// Active reference count if known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference_count: Option<u16>,
}

/// Structured error details for `ServerErrorCode::CameraNotSupported` (`105`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CameraNotSupportedErrorDetails {
    /// Human-readable message.
    pub message: String,
    /// Missing Matter cluster IDs (e.g. `[0x0551]`).
    pub missing_clusters: Vec<u32>,
}

/// Active privacy mode flag in `CameraPrivacyModeErrorDetails`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CameraPrivacyModeKind {
    /// Soft recording privacy mode is enabled.
    SoftRecordingModeEnabled,
    /// Soft livestream privacy mode is enabled.
    SoftLivestreamModeEnabled,
    /// Hardware privacy switch is on.
    HardModeOn,
}

/// Structured error details for `ServerErrorCode::CameraPrivacyMode` (`106`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CameraPrivacyModeErrorDetails {
    /// Human-readable message.
    pub message: String,
    /// Active privacy modes blocking the operation.
    pub modes: Vec<CameraPrivacyModeKind>,
    /// Matter status code or synthesized status (`0`).
    pub device_status: u8,
}

// ============================================================================
// ServerInfoMessage
// ============================================================================

/// Raw serde representation for `ServerInfoMessage` boundary validation.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RawServerInfoMessage {
    #[serde(with = "serde_u64_bigint")]
    pub fabric_id: u64,
    #[serde(with = "serde_u64_bigint")]
    pub compressed_fabric_id: u64,
    #[serde(default = "default_fabric_index")]
    pub fabric_index: u8,
    pub schema_version: u16,
    pub min_supported_schema_version: u16,
    pub sdk_version: String,
    pub wifi_credentials_set: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wifi_ssid: Option<String>,
    pub thread_credentials_set: bool,
    pub bluetooth_enabled: bool,
    #[serde(default)]
    pub ble_proxy_enabled: bool,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "serde_opt_u64_bigint"
    )]
    pub controller_node_id: Option<u64>,
}

const fn default_fabric_index() -> u8 {
    1
}

/// Initial Server Info greeting sent upon `/ws` connection establishment and returned by `server_info`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "RawServerInfoMessage", into = "RawServerInfoMessage")]
pub struct ServerInfoMessage {
    /// 64-bit Matter Fabric ID.
    pub fabric_id: u64,
    /// 64-bit compressed Fabric identifier derived from Root CA public key and Fabric ID.
    pub compressed_fabric_id: u64,
    /// Operational fabric index on the controller (`1..=254`).
    pub fabric_index: u8,
    /// Advertised WebSocket schema version (`14`).
    pub schema_version: u16,
    /// Minimum supported WebSocket schema version (`11`).
    pub min_supported_schema_version: u16,
    /// Server and controller version banner.
    pub sdk_version: String,
    /// Whether default Wi-Fi credentials are configured.
    pub wifi_credentials_set: bool,
    /// Configured default Wi-Fi SSID when `wifi_credentials_set` is `true`.
    pub wifi_ssid: Option<String>,
    /// Whether default Thread operational dataset credentials are configured.
    pub thread_credentials_set: bool,
    /// Whether local BLE adapter or `/ble` BLE Proxy is enabled.
    pub bluetooth_enabled: bool,
    /// Whether `/ble` WebSocket BLE Proxy mode is enabled.
    pub ble_proxy_enabled: bool,
    /// Controller's own operational Node ID.
    pub controller_node_id: Option<u64>,
}

impl ServerInfoMessage {
    /// Validates all domain invariants on `ServerInfoMessage` and returns the validated instance.
    pub fn try_new(candidate: Self) -> Result<Self, WsClientError> {
        candidate.validate()?;
        Ok(candidate)
    }

    /// Validates `ServerInfoMessage` invariants (`fabric_id != 0`, `compressed_fabric_id != 0`,
    /// `fabric_index` in `1..=254`, `schema_version >= min_supported_schema_version`,
    /// `min_supported_schema_version >= 11`, non-empty `sdk_version`, and non-zero `controller_node_id`).
    pub fn validate(&self) -> Result<(), WsClientError> {
        if self.fabric_id == 0 {
            return Err(WsClientError::InvalidServerInfo(
                "fabric_id must be non-zero".to_string(),
            ));
        }
        if self.compressed_fabric_id == 0 {
            return Err(WsClientError::InvalidServerInfo(
                "compressed_fabric_id must be non-zero".to_string(),
            ));
        }
        if !(1..=254).contains(&self.fabric_index) {
            return Err(WsClientError::InvalidServerInfo(format!(
                "fabric_index {} must be in 1..=254",
                self.fabric_index
            )));
        }
        if self.min_supported_schema_version < MIN_SUPPORTED_SCHEMA_VERSION {
            return Err(WsClientError::InvalidServerInfo(format!(
                "min_supported_schema_version {} must be >= {}",
                self.min_supported_schema_version, MIN_SUPPORTED_SCHEMA_VERSION
            )));
        }
        if self.schema_version < self.min_supported_schema_version {
            return Err(WsClientError::InvalidServerInfo(format!(
                "schema_version {} must be >= min_supported_schema_version {}",
                self.schema_version, self.min_supported_schema_version
            )));
        }
        if self.sdk_version.trim().is_empty() {
            return Err(WsClientError::InvalidServerInfo(
                "sdk_version must not be empty".to_string(),
            ));
        }
        if let Some(0) = self.controller_node_id {
            return Err(WsClientError::InvalidServerInfo(
                "controller_node_id must be non-zero when present".to_string(),
            ));
        }
        Ok(())
    }
}

impl TryFrom<RawServerInfoMessage> for ServerInfoMessage {
    type Error = WsClientError;

    fn try_from(raw: RawServerInfoMessage) -> Result<Self, Self::Error> {
        let msg = Self {
            fabric_id: raw.fabric_id,
            compressed_fabric_id: raw.compressed_fabric_id,
            fabric_index: raw.fabric_index,
            schema_version: raw.schema_version,
            min_supported_schema_version: raw.min_supported_schema_version,
            sdk_version: raw.sdk_version,
            wifi_credentials_set: raw.wifi_credentials_set,
            wifi_ssid: raw.wifi_ssid,
            thread_credentials_set: raw.thread_credentials_set,
            bluetooth_enabled: raw.bluetooth_enabled,
            ble_proxy_enabled: raw.ble_proxy_enabled,
            controller_node_id: raw.controller_node_id,
        };
        msg.validate()?;
        Ok(msg)
    }
}

impl From<ServerInfoMessage> for RawServerInfoMessage {
    fn from(msg: ServerInfoMessage) -> Self {
        Self {
            fabric_id: msg.fabric_id,
            compressed_fabric_id: msg.compressed_fabric_id,
            fabric_index: msg.fabric_index,
            schema_version: msg.schema_version,
            min_supported_schema_version: msg.min_supported_schema_version,
            sdk_version: msg.sdk_version,
            wifi_credentials_set: msg.wifi_credentials_set,
            wifi_ssid: msg.wifi_ssid,
            thread_credentials_set: msg.thread_credentials_set,
            bluetooth_enabled: msg.bluetooth_enabled,
            ble_proxy_enabled: msg.ble_proxy_enabled,
            controller_node_id: msg.controller_node_id,
        }
    }
}

// ============================================================================
// ApiCommand & CommandMessage
// ============================================================================

/// Alias matching the `APICommands` terminology in `GLOSSARY.md` and `spec.md`.
pub type APICommands = ApiCommand;

/// All supported WebSocket API command identifiers on `/ws`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum ApiCommand {
    /// Start receiving node and attribute event notifications and return initial `MatterNodeData[]`.
    StartListening,
    /// Return diagnostic snapshot (`info`, `nodes`, `events`).
    Diagnostics,
    /// Return current `ServerInfoMessage`.
    ServerInfo,
    /// Return all commissioned and test nodes.
    GetNodes,
    /// Return a single node by `node_id`.
    GetNode,
    /// Commission a node using a QR or manual pairing code.
    CommissionWithCode,
    /// Commission an already-on-network node using a setup PIN code.
    CommissionOnNetwork,
    /// Configure default or named Wi-Fi credentials.
    SetWifiCredentials,
    /// Configure default or named Thread operational dataset.
    SetThreadDataset,
    /// Open an Enhanced Commissioning Window on a commissioned node.
    OpenCommissioningWindow,
    /// Alias for `discover_commissionable_nodes`.
    Discover,
    /// Run a 3-second mDNS commissionable node scan.
    DiscoverCommissionableNodes,
    /// Trigger a full wildcard attribute read / re-interview of a node.
    InterviewNode,
    /// Invoke a single cluster command on a node or group.
    DeviceCommand,
    /// Invoke a batch of cluster commands in a single `InvokeRequest`.
    BatchedDeviceCommands,
    /// Decommission and remove a node.
    RemoveNode,
    /// Return vendor ID to vendor name mapping.
    GetVendorNames,
    /// Read one or more Attribute Paths (batched in groups of 9).
    ReadAttribute,
    /// Write an Attribute Path on a node or group.
    WriteAttribute,
    /// Ping all known IP addresses of a node.
    PingNode,
    /// Return known IP addresses of a node.
    GetNodeIpAddresses,
    /// Import synthetic Test Nodes from a diagnostic JSON dump.
    ImportTestNode,
    /// Set the default Matter Fabric label.
    SetDefaultFabricLabel,
    /// Return the current Matter Fabric label.
    GetFabricLabel,
    /// Get current console and file log levels.
    GetLoglevel,
    /// Dynamically update console and/or file log levels.
    SetLoglevel,
    /// Check DCL and local OTA store for available firmware updates for a node.
    CheckNodeUpdate,
    /// Start an OTA firmware update on a node.
    UpdateNode,
    /// Reserve a single-use HTTP OTA Upload Ticket (`initiate_ota_upload` / `reserve_ota_upload`).
    InitiateOtaUpload,
    /// Cancel a pending HTTP OTA Upload Ticket (`cancel_ota_upload`).
    CancelOtaUpload,
    /// Read the `OperationalCredentials.Fabrics` list on a node.
    GetMatterFabrics,
    /// Remove a specific fabric index from a node.
    RemoveMatterFabric,
    /// Write the `AccessControl.acl` list on a node.
    SetAclEntry,
    /// Write the `Binding.binding` list on a node endpoint.
    SetNodeBinding,
    /// Parse a QR or manual onboarding payload without contacting a device.
    ParseOnboardingPayload,
    /// Verify device attestation certificates offline.
    VerifyAttestation,
    /// Execute a raw unbatched Matter `Read` interaction.
    Read,
    /// Create a raw per-connection Matter `Subscribe` interaction (`--disable-auto-subscription`).
    Subscribe,
    /// Cancel a raw per-connection subscription (`--disable-auto-subscription`).
    Unsubscribe,
    /// Enable automatic server subscription for a node (`--disable-auto-subscription`).
    EnableAutoSubscription,
    /// Disable automatic server subscription for a node (`--disable-auto-subscription`).
    DisableAutoSubscription,
    /// Return summary of all stored Wi-Fi and Thread credential profiles.
    GetAllCredentials,
    /// Remove default or named Wi-Fi credentials.
    RemoveWifiCredentials,
    /// Remove default or named Thread operational dataset.
    RemoveThreadDataset,
    /// Read ICD management state for a node.
    GetIcdState,
    /// Register controller as an ICD check-in client on a node.
    RegisterIcd,
    /// Unregister controller from ICD check-in on a node.
    UnregisterIcd,
    /// Force ICD check-in resynchronization on a node.
    ResyncIcd,
    /// Return discovered Thread Border Routers and opt into `thread_diagnostics_updated`.
    GetThreadBorderRouters,
    /// Collect or return cached Thread network diagnostics.
    GetThreadDiagnostics,
    /// Return the Matter and Thread/Wi-Fi network topology graph.
    GetNetworkTopology,
    /// Read Matter 1.6 Camera AV Stream Management capabilities and active sessions.
    CameraGetCapabilities,
    /// Allocate/reuse camera streams and start a WebRTC camera session.
    CameraStartStream,
    /// End an active WebRTC camera session.
    CameraStopStream,
    /// Provide the SDP answer for a `solicit_offer` camera session.
    CameraProvideAnswer,
    /// Provide trickle ICE candidates for an active or starting camera session.
    CameraProvideIceCandidates,
    /// Capture a still image from a camera snapshot stream.
    CameraSnapshot,
    /// Deallocate a video, audio, or snapshot stream on a camera.
    CameraReleaseStream,
    /// Send a raw command to the `WebRTCTransportProvider` (`0x0553`) cluster.
    SendWebrtcProviderCommand,
}

#[allow(non_upper_case_globals)]
impl ApiCommand {
    /// Alias for `InitiateOtaUpload` (`"reserve_ota_upload"`).
    pub const ReserveOtaUpload: Self = Self::InitiateOtaUpload;
    /// Alias for `GetLoglevel` (`"get_log_level"`).
    pub const GetLogLevel: Self = Self::GetLoglevel;
    /// Alias for `SetLoglevel` (`"set_log_level"`).
    pub const SetLogLevel: Self = Self::SetLoglevel;
    /// Alias for `BatchedDeviceCommands` (`"batched_device_command"`).
    pub const BatchedDeviceCommand: Self = Self::BatchedDeviceCommands;
    /// Alias for `SendWebrtcProviderCommand`.
    pub const SendWebRtcProviderCommand: Self = Self::SendWebrtcProviderCommand;

    /// Canonical wire string for this command.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::StartListening => "start_listening",
            Self::Diagnostics => "diagnostics",
            Self::ServerInfo => "server_info",
            Self::GetNodes => "get_nodes",
            Self::GetNode => "get_node",
            Self::CommissionWithCode => "commission_with_code",
            Self::CommissionOnNetwork => "commission_on_network",
            Self::SetWifiCredentials => "set_wifi_credentials",
            Self::SetThreadDataset => "set_thread_dataset",
            Self::OpenCommissioningWindow => "open_commissioning_window",
            Self::Discover => "discover",
            Self::DiscoverCommissionableNodes => "discover_commissionable_nodes",
            Self::InterviewNode => "interview_node",
            Self::DeviceCommand => "device_command",
            Self::BatchedDeviceCommands => "batched_device_commands",
            Self::RemoveNode => "remove_node",
            Self::GetVendorNames => "get_vendor_names",
            Self::ReadAttribute => "read_attribute",
            Self::WriteAttribute => "write_attribute",
            Self::PingNode => "ping_node",
            Self::GetNodeIpAddresses => "get_node_ip_addresses",
            Self::ImportTestNode => "import_test_node",
            Self::SetDefaultFabricLabel => "set_default_fabric_label",
            Self::GetFabricLabel => "get_fabric_label",
            Self::GetLoglevel => "get_loglevel",
            Self::SetLoglevel => "set_loglevel",
            Self::CheckNodeUpdate => "check_node_update",
            Self::UpdateNode => "update_node",
            Self::InitiateOtaUpload => "initiate_ota_upload",
            Self::CancelOtaUpload => "cancel_ota_upload",
            Self::GetMatterFabrics => "get_matter_fabrics",
            Self::RemoveMatterFabric => "remove_matter_fabric",
            Self::SetAclEntry => "set_acl_entry",
            Self::SetNodeBinding => "set_node_binding",
            Self::ParseOnboardingPayload => "parse_onboarding_payload",
            Self::VerifyAttestation => "verify_attestation",
            Self::Read => "read",
            Self::Subscribe => "subscribe",
            Self::Unsubscribe => "unsubscribe",
            Self::EnableAutoSubscription => "enable_auto_subscription",
            Self::DisableAutoSubscription => "disable_auto_subscription",
            Self::GetAllCredentials => "get_all_credentials",
            Self::RemoveWifiCredentials => "remove_wifi_credentials",
            Self::RemoveThreadDataset => "remove_thread_dataset",
            Self::GetIcdState => "get_icd_state",
            Self::RegisterIcd => "register_icd",
            Self::UnregisterIcd => "unregister_icd",
            Self::ResyncIcd => "resync_icd",
            Self::GetThreadBorderRouters => "get_thread_border_routers",
            Self::GetThreadDiagnostics => "get_thread_diagnostics",
            Self::GetNetworkTopology => "get_network_topology",
            Self::CameraGetCapabilities => "camera_get_capabilities",
            Self::CameraStartStream => "camera_start_stream",
            Self::CameraStopStream => "camera_stop_stream",
            Self::CameraProvideAnswer => "camera_provide_answer",
            Self::CameraProvideIceCandidates => "camera_provide_ice_candidates",
            Self::CameraSnapshot => "camera_snapshot",
            Self::CameraReleaseStream => "camera_release_stream",
            Self::SendWebrtcProviderCommand => "send_webrtc_provider_command",
        }
    }
}

impl fmt::Display for ApiCommand {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for ApiCommand {
    type Err = WsClientError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "start_listening" => Ok(Self::StartListening),
            "diagnostics" => Ok(Self::Diagnostics),
            "server_info" => Ok(Self::ServerInfo),
            "get_nodes" => Ok(Self::GetNodes),
            "get_node" => Ok(Self::GetNode),
            "commission_with_code" => Ok(Self::CommissionWithCode),
            "commission_on_network" => Ok(Self::CommissionOnNetwork),
            "set_wifi_credentials" => Ok(Self::SetWifiCredentials),
            "set_thread_dataset" => Ok(Self::SetThreadDataset),
            "open_commissioning_window" => Ok(Self::OpenCommissioningWindow),
            "discover" => Ok(Self::Discover),
            "discover_commissionable_nodes" => Ok(Self::DiscoverCommissionableNodes),
            "interview_node" => Ok(Self::InterviewNode),
            "device_command" => Ok(Self::DeviceCommand),
            "batched_device_commands" | "batched_device_command" => Ok(Self::BatchedDeviceCommands),
            "remove_node" => Ok(Self::RemoveNode),
            "get_vendor_names" => Ok(Self::GetVendorNames),
            "read_attribute" => Ok(Self::ReadAttribute),
            "write_attribute" => Ok(Self::WriteAttribute),
            "ping_node" => Ok(Self::PingNode),
            "get_node_ip_addresses" => Ok(Self::GetNodeIpAddresses),
            "import_test_node" => Ok(Self::ImportTestNode),
            "set_default_fabric_label" => Ok(Self::SetDefaultFabricLabel),
            "get_fabric_label" => Ok(Self::GetFabricLabel),
            "get_loglevel" | "get_log_level" => Ok(Self::GetLoglevel),
            "set_loglevel" | "set_log_level" => Ok(Self::SetLoglevel),
            "check_node_update" => Ok(Self::CheckNodeUpdate),
            "update_node" => Ok(Self::UpdateNode),
            "initiate_ota_upload" | "reserve_ota_upload" => Ok(Self::InitiateOtaUpload),
            "cancel_ota_upload" => Ok(Self::CancelOtaUpload),
            "get_matter_fabrics" => Ok(Self::GetMatterFabrics),
            "remove_matter_fabric" => Ok(Self::RemoveMatterFabric),
            "set_acl_entry" => Ok(Self::SetAclEntry),
            "set_node_binding" => Ok(Self::SetNodeBinding),
            "parse_onboarding_payload" => Ok(Self::ParseOnboardingPayload),
            "verify_attestation" => Ok(Self::VerifyAttestation),
            "read" => Ok(Self::Read),
            "subscribe" => Ok(Self::Subscribe),
            "unsubscribe" => Ok(Self::Unsubscribe),
            "enable_auto_subscription" => Ok(Self::EnableAutoSubscription),
            "disable_auto_subscription" => Ok(Self::DisableAutoSubscription),
            "get_all_credentials" => Ok(Self::GetAllCredentials),
            "remove_wifi_credentials" => Ok(Self::RemoveWifiCredentials),
            "remove_thread_dataset" => Ok(Self::RemoveThreadDataset),
            "get_icd_state" => Ok(Self::GetIcdState),
            "register_icd" => Ok(Self::RegisterIcd),
            "unregister_icd" => Ok(Self::UnregisterIcd),
            "resync_icd" => Ok(Self::ResyncIcd),
            "get_thread_border_routers" => Ok(Self::GetThreadBorderRouters),
            "get_thread_diagnostics" => Ok(Self::GetThreadDiagnostics),
            "get_network_topology" => Ok(Self::GetNetworkTopology),
            "camera_get_capabilities" => Ok(Self::CameraGetCapabilities),
            "camera_start_stream" => Ok(Self::CameraStartStream),
            "camera_stop_stream" => Ok(Self::CameraStopStream),
            "camera_provide_answer" => Ok(Self::CameraProvideAnswer),
            "camera_provide_ice_candidates" => Ok(Self::CameraProvideIceCandidates),
            "camera_snapshot" => Ok(Self::CameraSnapshot),
            "camera_release_stream" => Ok(Self::CameraReleaseStream),
            "send_webrtc_provider_command" => Ok(Self::SendWebrtcProviderCommand),
            _ => Err(WsClientError::InvalidCommandMessage {
                message_id: None,
                error_code: ServerErrorCode::InvalidCommand,
                details: format!("Unknown command: {s}"),
            }),
        }
    }
}

impl TryFrom<String> for ApiCommand {
    type Error = WsClientError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        value.parse()
    }
}

impl TryFrom<&str> for ApiCommand {
    type Error = WsClientError;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        value.parse()
    }
}

impl From<ApiCommand> for String {
    fn from(value: ApiCommand) -> Self {
        value.as_str().to_string()
    }
}

/// Raw serde representation for `CommandMessage` boundary validation.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RawCommandMessage {
    pub message_id: String,
    pub command: String,
    #[serde(default)]
    pub args: Option<serde_json::Value>,
}

/// Client-to-server WebSocket Command Message envelope (`{ message_id, command, args }`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "RawCommandMessage", into = "RawCommandMessage")]
pub struct CommandMessage {
    /// Non-empty caller-assigned message identifier used to correlate the response.
    pub message_id: String,
    /// Validated API command identifier.
    pub command: ApiCommand,
    /// Normalized JSON argument object (omitted or `null` normalizes to `{}`).
    pub args: serde_json::Value,
}

impl CommandMessage {
    /// Constructs and validates a `CommandMessage`, normalizing `None` or `null` `args` to `{}`
    /// and rejecting non-object `args` with `ServerErrorCode::InvalidArguments`.
    pub fn try_new(
        message_id: impl Into<String>,
        command: ApiCommand,
        args: Option<serde_json::Value>,
    ) -> Result<Self, WsClientError> {
        let message_id = message_id.into();
        let normalized_args = Self::normalize_args(&message_id, args)?;
        let msg = Self {
            message_id,
            command,
            args: normalized_args,
        };
        msg.validate()?;
        Ok(msg)
    }

    /// Validates that `message_id` is non-empty and `args` is a JSON object.
    pub fn validate(&self) -> Result<(), WsClientError> {
        if self.message_id.trim().is_empty() {
            return Err(WsClientError::InvalidCommandMessage {
                message_id: None,
                error_code: ServerErrorCode::InvalidArguments,
                details: "message_id must not be empty".to_string(),
            });
        }
        if !self.args.is_object() {
            return Err(WsClientError::InvalidCommandMessage {
                message_id: Some(self.message_id.clone()),
                error_code: ServerErrorCode::InvalidArguments,
                details: "command args must be a JSON object".to_string(),
            });
        }
        Ok(())
    }

    /// Deserializes typed command arguments `T` from `self.args`, mapping failures to
    /// `ServerErrorCode::InvalidArguments`.
    pub fn parse_args<T: DeserializeOwned>(&self) -> Result<T, WsClientError> {
        serde_json::from_value(self.args.clone()).map_err(|e| WsClientError::InvalidCommandArgs {
            error_code: ServerErrorCode::InvalidArguments,
            details: e.to_string(),
        })
    }

    fn normalize_args(
        message_id: &str,
        args: Option<serde_json::Value>,
    ) -> Result<serde_json::Value, WsClientError> {
        match args {
            None | Some(serde_json::Value::Null) => {
                Ok(serde_json::Value::Object(serde_json::Map::new()))
            }
            Some(serde_json::Value::Object(map)) => Ok(serde_json::Value::Object(map)),
            Some(_) => Err(WsClientError::InvalidCommandMessage {
                message_id: (!message_id.trim().is_empty()).then(|| message_id.to_string()),
                error_code: ServerErrorCode::InvalidArguments,
                details: "Command arguments must be a JSON object".to_string(),
            }),
        }
    }
}

impl TryFrom<RawCommandMessage> for CommandMessage {
    type Error = WsClientError;

    fn try_from(raw: RawCommandMessage) -> Result<Self, Self::Error> {
        if raw.message_id.trim().is_empty() {
            return Err(WsClientError::InvalidCommandMessage {
                message_id: None,
                error_code: ServerErrorCode::InvalidArguments,
                details: "message_id must not be empty".to_string(),
            });
        }
        let command = raw.command.parse::<ApiCommand>().map_err(|_| {
            WsClientError::InvalidCommandMessage {
                message_id: Some(raw.message_id.clone()),
                error_code: ServerErrorCode::InvalidCommand,
                details: format!("Unknown command: {}", raw.command),
            }
        })?;
        Self::try_new(raw.message_id, command, raw.args)
    }
}

impl From<CommandMessage> for RawCommandMessage {
    fn from(msg: CommandMessage) -> Self {
        Self {
            message_id: msg.message_id,
            command: msg.command.as_str().to_string(),
            args: Some(msg.args),
        }
    }
}

// ============================================================================
// SuccessResultMessage, ErrorResultMessage, and WsResultMessage
// ============================================================================

fn deserialize_required_json_value<'de, D>(deserializer: D) -> Result<serde_json::Value, D::Error>
where
    D: Deserializer<'de>,
{
    serde_json::Value::deserialize(deserializer)
}

/// Raw serde representation for `SuccessResultMessage`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RawSuccessResultMessage {
    pub message_id: String,
    #[serde(deserialize_with = "deserialize_required_json_value")]
    pub result: serde_json::Value,
}

/// Server-to-client successful command result envelope (`{ message_id, result }`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "RawSuccessResultMessage", into = "RawSuccessResultMessage")]
pub struct SuccessResultMessage {
    /// Correlated command `message_id`.
    pub message_id: String,
    /// Command result payload.
    pub result: serde_json::Value,
}

impl SuccessResultMessage {
    /// Constructs and validates a `SuccessResultMessage`.
    pub fn try_new(
        message_id: impl Into<String>,
        result: serde_json::Value,
    ) -> Result<Self, WsClientError> {
        let msg = Self {
            message_id: message_id.into(),
            result,
        };
        msg.validate()?;
        Ok(msg)
    }

    /// Validates that `message_id` is non-empty.
    pub fn validate(&self) -> Result<(), WsClientError> {
        if self.message_id.trim().is_empty() {
            return Err(WsClientError::InvalidResultMessage(
                "SuccessResultMessage.message_id must not be empty".to_string(),
            ));
        }
        Ok(())
    }
}

impl TryFrom<RawSuccessResultMessage> for SuccessResultMessage {
    type Error = WsClientError;

    fn try_from(raw: RawSuccessResultMessage) -> Result<Self, Self::Error> {
        Self::try_new(raw.message_id, raw.result)
    }
}

impl From<SuccessResultMessage> for RawSuccessResultMessage {
    fn from(msg: SuccessResultMessage) -> Self {
        Self {
            message_id: msg.message_id,
            result: msg.result,
        }
    }
}

/// Raw serde representation for `ErrorResultMessage`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RawErrorResultMessage {
    pub message_id: String,
    pub error_code: ServerErrorCode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cluster_status: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<CommissionFailureReason>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub admin_vendor_ids: Option<Vec<u16>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub missing_clusters: Option<Vec<u32>>,
}

/// Server-to-client error result envelope (`{ message_id, error_code, details, ... }`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "RawErrorResultMessage", into = "RawErrorResultMessage")]
pub struct ErrorResultMessage {
    /// Correlated command `message_id`.
    pub message_id: String,
    /// Structured server error code (`0..=11` or `100..=106`).
    pub error_code: ServerErrorCode,
    /// Human-readable error details or JSON-encoded structured details.
    pub details: Option<String>,
    /// Optional Matter Interaction Model status code returned by the device.
    pub status: Option<u8>,
    /// Optional cluster-specific status code returned by the device.
    pub cluster_status: Option<u8>,
    /// Optional commissioning failure classification (`schema 14+`).
    pub reason: Option<CommissionFailureReason>,
    /// Optional conflicting administrator vendor IDs for `ServerErrorCode::IcdMultiAdmin` (`100`).
    pub admin_vendor_ids: Option<Vec<u16>>,
    /// Optional missing cluster IDs for `ServerErrorCode::CameraNotSupported` (`105`).
    pub missing_clusters: Option<Vec<u32>>,
}

impl ErrorResultMessage {
    /// Constructs and validates an `ErrorResultMessage`.
    pub fn try_new(
        message_id: impl Into<String>,
        error_code: ServerErrorCode,
        details: Option<String>,
    ) -> Result<Self, WsClientError> {
        let msg = Self {
            message_id: message_id.into(),
            error_code,
            details,
            status: None,
            cluster_status: None,
            reason: None,
            admin_vendor_ids: None,
            missing_clusters: None,
        };
        msg.validate()?;
        Ok(msg)
    }

    /// Validates that `message_id` is non-empty.
    pub fn validate(&self) -> Result<(), WsClientError> {
        if self.message_id.trim().is_empty() {
            return Err(WsClientError::InvalidResultMessage(
                "ErrorResultMessage.message_id must not be empty".to_string(),
            ));
        }
        Ok(())
    }
}

impl TryFrom<RawErrorResultMessage> for ErrorResultMessage {
    type Error = WsClientError;

    fn try_from(raw: RawErrorResultMessage) -> Result<Self, Self::Error> {
        let msg = Self {
            message_id: raw.message_id,
            error_code: raw.error_code,
            details: raw.details,
            status: raw.status,
            cluster_status: raw.cluster_status,
            reason: raw.reason,
            admin_vendor_ids: raw.admin_vendor_ids,
            missing_clusters: raw.missing_clusters,
        };
        msg.validate()?;
        Ok(msg)
    }
}

impl From<ErrorResultMessage> for RawErrorResultMessage {
    fn from(msg: ErrorResultMessage) -> Self {
        Self {
            message_id: msg.message_id,
            error_code: msg.error_code,
            details: msg.details,
            status: msg.status,
            cluster_status: msg.cluster_status,
            reason: msg.reason,
            admin_vendor_ids: msg.admin_vendor_ids,
            missing_clusters: msg.missing_clusters,
        }
    }
}

/// Discriminated union of `SuccessResultMessage` and `ErrorResultMessage`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum WsResultMessage {
    /// Command failed with a `ServerErrorCode`.
    Error(ErrorResultMessage),
    /// Command succeeded with a JSON result value.
    Success(SuccessResultMessage),
}

impl WsResultMessage {
    /// Returns the correlated `message_id` for either result variant.
    #[must_use]
    pub fn message_id(&self) -> &str {
        match self {
            Self::Success(s) => &s.message_id,
            Self::Error(e) => &e.message_id,
        }
    }
}

// ============================================================================
// MatterNodeData & Event Notifications (EventName, EventMessage)
// ============================================================================

/// Raw serde representation for `MatterNodeData` boundary validation.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RawMatterNodeData {
    #[serde(with = "serde_u64_bigint")]
    pub node_id: u64,
    pub date_commissioned: String,
    pub last_interview: String,
    pub interview_version: u16,
    pub available: bool,
    #[serde(default)]
    pub is_bridge: bool,
    pub attributes: AttributesData,
    #[serde(default)]
    pub attribute_subscriptions: Vec<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matter_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub endpoint_parents: Option<EndpointParentsData>,
}

/// Wire representation of a Commissioned Node or imported Test Node.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "RawMatterNodeData", into = "RawMatterNodeData")]
pub struct MatterNodeData {
    /// Operational Node ID (or Test Node ID `>= 900_000`).
    pub node_id: u64,
    /// Timestamp when the node was commissioned (`"YYYY-MM-DDTHH:MM:SS.mmm000"`).
    pub date_commissioned: String,
    /// Timestamp when the node was last interviewed (`"YYYY-MM-DDTHH:MM:SS.mmm000"`).
    pub last_interview: String,
    /// Interview schema version, `0..=MAX_INTERVIEW_VERSION`: [`INTERVIEW_VERSION`] after an
    /// interview, or a migrated node's stored version until its re-interview.
    pub interview_version: u16,
    /// Whether the node is currently reachable and subscribed.
    pub available: bool,
    /// Whether any endpoint exposes Aggregator (`0x000e`) or BridgedNode (`0x0013`) device types.
    pub is_bridge: bool,
    /// Cached node attributes keyed by concrete `AttributePath` (`"<endpoint_id>/<cluster_id>/<attribute_id>"`).
    pub attributes: AttributesData,
    /// Always serialized as `[]` for wire compatibility with Python Matter Server.
    pub attribute_subscriptions: Vec<()>,
    /// Optional decoded Matter specification version string (e.g. `"1.3.0"`).
    pub matter_version: Option<String>,
    /// Optional map of non-root endpoint ID strings to their parent endpoint ID.
    pub endpoint_parents: Option<EndpointParentsData>,
}

impl MatterNodeData {
    /// Validates all domain invariants on `MatterNodeData` and returns the validated instance.
    pub fn try_new(candidate: Self) -> Result<Self, WsClientError> {
        candidate.validate()?;
        Ok(candidate)
    }

    /// Validates `MatterNodeData` invariants: `node_id != 0`,
    /// `interview_version <= MAX_INTERVIEW_VERSION`, non-empty dates, and every key in
    /// `attributes` is a valid concrete `AttributePath`.
    pub fn validate(&self) -> Result<(), WsClientError> {
        if self.node_id == 0 {
            return Err(WsClientError::InvalidNodeData(
                "node_id must be non-zero".to_string(),
            ));
        }
        if self.date_commissioned.trim().is_empty() {
            return Err(WsClientError::InvalidNodeData(
                "date_commissioned must not be empty".to_string(),
            ));
        }
        if self.last_interview.trim().is_empty() {
            return Err(WsClientError::InvalidNodeData(
                "last_interview must not be empty".to_string(),
            ));
        }
        if self.interview_version > MAX_INTERVIEW_VERSION {
            return Err(WsClientError::InvalidNodeData(format!(
                "interview_version {} must be at most {}",
                self.interview_version, MAX_INTERVIEW_VERSION
            )));
        }
        for key in self.attributes.keys() {
            AttributePath::parse_concrete(key).map_err(|e| {
                WsClientError::InvalidNodeData(format!("invalid attribute key `{key}`: {e}"))
            })?;
        }
        Ok(())
    }
}

impl TryFrom<RawMatterNodeData> for MatterNodeData {
    type Error = WsClientError;

    fn try_from(raw: RawMatterNodeData) -> Result<Self, Self::Error> {
        if !raw.attribute_subscriptions.is_empty() {
            return Err(WsClientError::InvalidNodeData(
                "attribute_subscriptions must be empty".to_string(),
            ));
        }
        let node = Self {
            node_id: raw.node_id,
            date_commissioned: raw.date_commissioned,
            last_interview: raw.last_interview,
            interview_version: raw.interview_version,
            available: raw.available,
            is_bridge: raw.is_bridge,
            attributes: raw.attributes,
            attribute_subscriptions: Vec::new(),
            matter_version: raw.matter_version,
            endpoint_parents: raw.endpoint_parents,
        };
        node.validate()?;
        Ok(node)
    }
}

impl From<MatterNodeData> for RawMatterNodeData {
    fn from(node: MatterNodeData) -> Self {
        Self {
            node_id: node.node_id,
            date_commissioned: node.date_commissioned,
            last_interview: node.last_interview,
            interview_version: node.interview_version,
            available: node.available,
            is_bridge: node.is_bridge,
            attributes: node.attributes,
            attribute_subscriptions: Vec::new(),
            matter_version: node.matter_version,
            endpoint_parents: node.endpoint_parents,
        }
    }
}

/// Alias matching `EventTypes` in `spec.md`.
pub type EventTypes = EventName;

/// Canonical `/ws` Event Notification names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum EventName {
    /// A newly commissioned or imported node was added (`MatterNodeData`).
    NodeAdded,
    /// A node's structure, availability, or metadata changed (`MatterNodeData`).
    NodeUpdated,
    /// A node was decommissioned or removed (`u64` node ID).
    NodeRemoved,
    /// A single cached attribute value changed (`[node_id, attribute_path, value]`).
    AttributeUpdated,
    /// A Matter cluster event was emitted by a node (`MatterNodeEvent`).
    NodeEvent,
    /// A dynamic endpoint was added to a node (`{ node_id, endpoint_id }`).
    EndpointAdded,
    /// A dynamic endpoint was removed from a node (`{ node_id, endpoint_id }`).
    EndpointRemoved,
    /// Server info / credential readiness changed (`ServerInfoMessage`).
    ServerInfoUpdated,
    /// Server is shutting down (`{}`).
    ServerShutdown,
    /// OTA firmware update progress notification.
    OtaUpdateProgress,
    /// Thread Border Router diagnostics batch updated (`ThreadDiagnosticsBatch`).
    ThreadDiagnosticsUpdated,
    /// Matter / Thread / Wi-Fi network topology updated (`NetworkTopology`).
    NetworkTopologyUpdated,
    /// Raw per-connection subscription report (`SubscriptionReportData`).
    SubscriptionReport,
    /// Raw per-connection subscription ended (`SubscriptionEndedData`).
    SubscriptionEnded,
    /// WebRTC Transport Requestor callback (`WebRtcCallbackData`).
    WebrtcCallback,
    /// Camera WebRTC session ended (`CameraSessionEndedData`).
    CameraSessionEnded,
    /// Camera video or snapshot stream was evicted (`CameraStreamEvictedData`).
    CameraStreamEvicted,
}

#[allow(non_upper_case_globals)]
impl EventName {
    /// Alias for `WebrtcCallback`.
    pub const WebRtcCallback: Self = Self::WebrtcCallback;

    /// Returns the wire string for this event name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::NodeAdded => "node_added",
            Self::NodeUpdated => "node_updated",
            Self::NodeRemoved => "node_removed",
            Self::AttributeUpdated => "attribute_updated",
            Self::NodeEvent => "node_event",
            Self::EndpointAdded => "endpoint_added",
            Self::EndpointRemoved => "endpoint_removed",
            Self::ServerInfoUpdated => "server_info_updated",
            Self::ServerShutdown => "server_shutdown",
            Self::OtaUpdateProgress => "ota_update_progress",
            Self::ThreadDiagnosticsUpdated => "thread_diagnostics_updated",
            Self::NetworkTopologyUpdated => "network_topology_updated",
            Self::SubscriptionReport => "subscription_report",
            Self::SubscriptionEnded => "subscription_ended",
            Self::WebrtcCallback => "webrtc_callback",
            Self::CameraSessionEnded => "camera_session_ended",
            Self::CameraStreamEvicted => "camera_stream_evicted",
        }
    }
}

impl fmt::Display for EventName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for EventName {
    type Err = WsClientError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "node_added" => Ok(Self::NodeAdded),
            "node_updated" => Ok(Self::NodeUpdated),
            "node_removed" => Ok(Self::NodeRemoved),
            "attribute_updated" => Ok(Self::AttributeUpdated),
            "node_event" => Ok(Self::NodeEvent),
            "endpoint_added" => Ok(Self::EndpointAdded),
            "endpoint_removed" => Ok(Self::EndpointRemoved),
            "server_info_updated" => Ok(Self::ServerInfoUpdated),
            "server_shutdown" => Ok(Self::ServerShutdown),
            "ota_update_progress" => Ok(Self::OtaUpdateProgress),
            "thread_diagnostics_updated" => Ok(Self::ThreadDiagnosticsUpdated),
            "network_topology_updated" => Ok(Self::NetworkTopologyUpdated),
            "subscription_report" => Ok(Self::SubscriptionReport),
            "subscription_ended" => Ok(Self::SubscriptionEnded),
            "webrtc_callback" => Ok(Self::WebrtcCallback),
            "camera_session_ended" => Ok(Self::CameraSessionEnded),
            "camera_stream_evicted" => Ok(Self::CameraStreamEvicted),
            _ => Err(WsClientError::InvalidEventMessage(format!(
                "unknown event name: `{s}`"
            ))),
        }
    }
}

impl TryFrom<String> for EventName {
    type Error = WsClientError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        value.parse()
    }
}

impl TryFrom<&str> for EventName {
    type Error = WsClientError;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        value.parse()
    }
}

impl From<EventName> for String {
    fn from(value: EventName) -> Self {
        value.as_str().to_string()
    }
}

/// Raw serde representation for `EventMessage`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RawEventMessage {
    pub event: EventName,
    #[serde(deserialize_with = "deserialize_required_json_value")]
    pub data: serde_json::Value,
}

/// Server-to-client asynchronous Event Notification envelope (`{ event, data }`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "RawEventMessage", into = "RawEventMessage")]
pub struct EventMessage {
    /// Event notification type.
    pub event: EventName,
    /// Event payload data.
    pub data: serde_json::Value,
}

impl EventMessage {
    /// Constructs and validates an `EventMessage`.
    pub fn try_new(event: EventName, data: serde_json::Value) -> Result<Self, WsClientError> {
        let msg = Self { event, data };
        msg.validate()?;
        Ok(msg)
    }

    /// Validates event-specific payload invariants (such as `[node_id, attribute_path, value]`
    /// tuple format for `attribute_updated`).
    pub fn validate(&self) -> Result<(), WsClientError> {
        if self.event == EventName::AttributeUpdated
            && let Some(arr) = self.data.as_array()
        {
            if arr.len() != 3 {
                return Err(WsClientError::InvalidEventMessage(
                    "attribute_updated tuple must have 3 elements [node_id, path, value]"
                        .to_string(),
                ));
            }
            let Some(path_str) = arr[1].as_str() else {
                return Err(WsClientError::InvalidEventMessage(
                    "attribute_updated element 1 must be an AttributePath string".to_string(),
                ));
            };
            AttributePath::parse_concrete(path_str).map_err(|e| {
                WsClientError::InvalidEventMessage(format!(
                    "invalid attribute_updated path `{path_str}`: {e}"
                ))
            })?;
        }
        Ok(())
    }

    /// Constructs a `node_added` `EventMessage`.
    pub fn node_added(node: &MatterNodeData) -> Result<Self, WsClientError> {
        Self::try_new(EventName::NodeAdded, serde_json::to_value(node)?)
    }

    /// Constructs a `node_updated` `EventMessage`.
    pub fn node_updated(node: &MatterNodeData) -> Result<Self, WsClientError> {
        Self::try_new(EventName::NodeUpdated, serde_json::to_value(node)?)
    }

    /// Constructs a `node_removed` `EventMessage`.
    #[must_use]
    pub fn node_removed(node_id: u64) -> Self {
        Self {
            event: EventName::NodeRemoved,
            data: serde_json::Value::from(node_id),
        }
    }

    /// Constructs an `attribute_updated` `[node_id, attribute_path, value]` `EventMessage`.
    pub fn attribute_updated(
        node_id: u64,
        attribute_path: &AttributePath,
        value: serde_json::Value,
    ) -> Result<Self, WsClientError> {
        attribute_path.validate_concrete()?;
        Ok(Self {
            event: EventName::AttributeUpdated,
            data: serde_json::json!([node_id, attribute_path.as_str(), value]),
        })
    }

    /// Constructs a `server_shutdown` `EventMessage`.
    #[must_use]
    pub fn server_shutdown() -> Self {
        Self {
            event: EventName::ServerShutdown,
            data: serde_json::Value::Object(serde_json::Map::new()),
        }
    }

    /// Constructs a `server_info_updated` `EventMessage`.
    pub fn server_info_updated(info: &ServerInfoMessage) -> Result<Self, WsClientError> {
        Self::try_new(EventName::ServerInfoUpdated, serde_json::to_value(info)?)
    }
}

impl TryFrom<RawEventMessage> for EventMessage {
    type Error = WsClientError;

    fn try_from(raw: RawEventMessage) -> Result<Self, Self::Error> {
        Self::try_new(raw.event, raw.data)
    }
}

impl From<EventMessage> for RawEventMessage {
    fn from(msg: EventMessage) -> Self {
        Self {
            event: msg.event,
            data: msg.data,
        }
    }
}

/// Matter cluster event payload carried by `EventName::NodeEvent`, `diagnostics.events`, and `subscription_report.events`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MatterNodeEvent {
    /// Source Node ID.
    #[serde(with = "serde_u64_bigint")]
    pub node_id: u64,
    /// Source Endpoint ID.
    pub endpoint_id: u16,
    /// Source Cluster ID.
    pub cluster_id: u32,
    /// Matter Event ID.
    pub event_id: u32,
    /// Monotonic Matter event number.
    #[serde(with = "serde_u64_bigint")]
    pub event_number: u64,
    /// Matter event priority (`0` = Debug, `1` = Info, `2` = Critical).
    pub priority: u8,
    /// Event timestamp value.
    #[serde(with = "serde_u64_bigint")]
    pub timestamp: u64,
    /// Event timestamp type (`0` = System, `1` = Epoch, `2` = POSIX).
    pub timestamp_type: u8,
    /// Decoded name-based event payload or `null`.
    #[serde(default)]
    pub data: serde_json::Value,
}

/// Payload for `endpoint_added` and `endpoint_removed` events.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EndpointEventData {
    /// Node ID.
    #[serde(with = "serde_u64_bigint")]
    pub node_id: u64,
    /// Endpoint ID.
    pub endpoint_id: u16,
}

/// Per-path status entry in `InteractionReportData` and `SubscriptionReportData`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PathStatus {
    /// Numeric Matter Interaction Model status code.
    pub status: u8,
    /// Optional cluster-specific status code.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cluster_status: Option<u8>,
}

/// Payload for `subscription_report` events.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubscriptionReportData {
    /// Subscribed Node ID.
    #[serde(with = "serde_u64_bigint")]
    pub node_id: u64,
    /// Active subscription ID.
    pub subscription_id: u32,
    /// Updated attribute values keyed by Attribute Path.
    #[serde(default)]
    pub attributes: AttributesData,
    /// Received cluster events.
    #[serde(default)]
    pub events: Vec<MatterNodeEvent>,
    /// Optional attribute path error statuses.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attribute_status: Option<BTreeMap<String, PathStatus>>,
    /// Optional event path error statuses.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_status: Option<BTreeMap<String, PathStatus>>,
    /// Optional cluster data versions keyed by `"<endpoint_id>/<cluster_id>"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data_versions: Option<BTreeMap<String, u32>>,
}

/// Payload for `subscription_ended` events.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubscriptionEndedData {
    /// Node ID whose subscription ended.
    #[serde(with = "serde_u64_bigint")]
    pub node_id: u64,
    /// Ended subscription ID.
    pub subscription_id: u32,
}

/// Payload for `camera_session_ended` events.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CameraSessionEndedData {
    /// Camera Node ID.
    #[serde(with = "serde_u64_bigint")]
    pub node_id: u64,
    /// Camera Endpoint ID.
    pub endpoint_id: u16,
    /// WebRTC session ID.
    pub webrtc_session_id: u16,
    /// Termination cause (`"peer" | "other_connection" | "camera_restarted" | "camera_dropped" | "node_removed"`).
    pub cause: String,
    /// Optional numeric Matter WebRTC end reason.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<u8>,
    /// Optional caller-assigned `client_session_key`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_session_key: Option<String>,
}

/// Payload for `camera_stream_evicted` events.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CameraStreamEvictedData {
    /// Camera Node ID.
    #[serde(with = "serde_u64_bigint")]
    pub node_id: u64,
    /// Camera Endpoint ID.
    pub endpoint_id: u16,
    /// Evicted stream kind (`video` or `snapshot`).
    pub kind: CameraStreamKind,
    /// Evicted stream ID.
    pub stream_id: u16,
}

/// Payload for `webrtc_callback` events.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebRtcCallbackData {
    /// WebRTC session ID.
    pub webrtc_session_id: u16,
    /// Camera Node ID.
    #[serde(with = "serde_u64_bigint")]
    pub node_id: u64,
    /// Camera Endpoint ID.
    pub endpoint_id: u16,
    /// Fabric index.
    pub fabric_index: u8,
    /// Optional caller-supplied `client_session_key`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_session_key: Option<String>,
    /// Callback event type (`"offer" | "answer" | "ice_candidates" | "end"`).
    pub event_type: String,
    /// Callback event payload.
    #[serde(default)]
    pub data: serde_json::Value,
}

// ============================================================================
// Command Result Models & Request Validation Models
// ============================================================================

/// Update origin for `MatterSoftwareVersion`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum UpdateSource {
    /// Main-net Distributed Compliance Ledger (DCL).
    #[serde(rename = "main-net-dcl")]
    MainNetDcl,
    /// Test-net Distributed Compliance Ledger (DCL).
    #[serde(rename = "test-net-dcl")]
    TestNetDcl,
    /// Local `.ota` image imported via `--ota-provider-dir` or `/ota-upload/:ticket_id`.
    #[serde(rename = "local")]
    Local,
}

/// Firmware update metadata returned by `check_node_update`, `update_node`, and `POST /ota-upload/:ticket_id`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MatterSoftwareVersion {
    /// Vendor ID.
    pub vid: u16,
    /// Product ID.
    pub pid: u16,
    /// Numeric software version.
    pub software_version: u32,
    /// Human-readable software version string.
    pub software_version_string: String,
    /// Optional firmware information string.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub firmware_information: Option<String>,
    /// Minimum applicable software version.
    pub min_applicable_software_version: u32,
    /// Maximum applicable software version.
    pub max_applicable_software_version: u32,
    /// Optional release notes URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release_notes_url: Option<String>,
    /// Source of the software update record (`"main-net-dcl" | "test-net-dcl" | "local"`).
    pub update_source: UpdateSource,
}

/// Decoded QR payload item inside `OnboardingPayloadResult`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OnboardingQrPayloadEntry {
    /// Payload format version.
    pub version: u8,
    /// Vendor ID (omitted when 0).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vendor_id: Option<u16>,
    /// Product ID (omitted when 0).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub product_id: Option<u16>,
    /// Commissioning flow type (`0` = Standard, `1` = UserIntent, `2` = Custom).
    pub flow_type: u8,
    /// Discovery capabilities bitmask.
    pub discovery_capabilities: u8,
    /// 12-bit long discriminator.
    pub discriminator: u16,
    /// 27-bit setup PIN code.
    pub setup_pin_code: u32,
}

/// Result of `parse_onboarding_payload`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OnboardingPayloadResult {
    /// Payload kind (`"qr"` or `"manual"`).
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub payload_type: Option<String>,
    /// Decoded QR code entries when `payload_type == Some("qr")`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payloads: Option<Vec<OnboardingQrPayloadEntry>>,
    /// Vendor ID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vendor_id: Option<u16>,
    /// Product ID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub product_id: Option<u16>,
    /// 12-bit long discriminator.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discriminator: Option<u16>,
    /// 4-bit short discriminator for manual pairing codes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub short_discriminator: Option<u8>,
    /// Setup PIN code.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setup_pin_code: Option<u32>,
    /// Commissioning flow type.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flow_type: Option<u8>,
    /// Discovery capabilities bitmask.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discovery_capabilities: Option<u8>,
}

impl OnboardingPayloadResult {
    /// Creates a QR `OnboardingPayloadResult`.
    #[must_use]
    pub fn qr(payloads: Vec<OnboardingQrPayloadEntry>) -> Self {
        let first = payloads.first();
        Self {
            payload_type: Some("qr".to_string()),
            vendor_id: first.and_then(|p| p.vendor_id),
            product_id: first.and_then(|p| p.product_id),
            discriminator: first.map(|p| p.discriminator),
            short_discriminator: None,
            setup_pin_code: first.map(|p| p.setup_pin_code),
            flow_type: first.map(|p| p.flow_type),
            discovery_capabilities: first.map(|p| p.discovery_capabilities),
            payloads: Some(payloads),
        }
    }

    /// Creates a manual pairing code `OnboardingPayloadResult`.
    #[must_use]
    pub fn manual(
        short_discriminator: u8,
        setup_pin_code: u32,
        vendor_id: Option<u16>,
        product_id: Option<u16>,
    ) -> Self {
        Self {
            payload_type: Some("manual".to_string()),
            payloads: None,
            vendor_id,
            product_id,
            discriminator: None,
            short_discriminator: Some(short_discriminator),
            setup_pin_code: Some(setup_pin_code),
            flow_type: None,
            discovery_capabilities: None,
        }
    }
}

/// Result of `ping_node`: map of IP address string to reachability boolean.
pub type PingResult = BTreeMap<String, bool>;

/// Alias for `PingResult`.
pub type NodePingResult = PingResult;

/// Result of `open_commissioning_window`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommissioningWindowResult {
    /// Setup PIN code.
    pub setup_pin_code: u32,
    /// 11-digit manual pairing code.
    pub setup_manual_code: String,
    /// QR code payload string (`MT:...`).
    pub setup_qr_code: String,
    /// Optional 12-bit discriminator.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discriminator: Option<u16>,
    /// Optional Vendor ID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vendor_id: Option<u16>,
    /// Optional Product ID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub product_id: Option<u16>,
    /// Optional commissioning timeout in seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commissioning_timeout: Option<u16>,
}

/// Alias for `CommissioningWindowResult`.
pub type CommissioningParameters = CommissioningWindowResult;

/// Raw serde representation for `OtaUploadReservationResult`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RawOtaUploadReservationResult {
    pub upload_id: String,
    pub expires_in: u64,
    pub max_size: u64,
}

/// Result of `initiate_ota_upload` / `reserve_ota_upload`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    try_from = "RawOtaUploadReservationResult",
    into = "RawOtaUploadReservationResult"
)]
pub struct OtaUploadReservationResult {
    /// 32-character lowercase hexadecimal upload ticket ID.
    pub upload_id: String,
    /// Ticket validity duration in seconds (`60`).
    pub expires_in: u64,
    /// Maximum allowed upload body size in bytes.
    pub max_size: u64,
}

/// Alias matching `OtaUploadTicket` in `GLOSSARY.md`.
pub type OtaUploadTicket = OtaUploadReservationResult;

/// Maximum allowed `discovery_timeout_s` (`172800` seconds = 48 hours).
pub const MAX_DISCOVERY_TIMEOUT_S: f64 = 172_800.0;

/// Response for `diagnostics`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiagnosticsResult {
    /// Current Server Info.
    pub info: ServerInfoMessage,
    /// All Commissioned Nodes and Test Nodes.
    pub nodes: Vec<MatterNodeData>,
    /// Recent node events (up to 25).
    pub events: Vec<MatterNodeEvent>,
}

/// Response for `get_loglevel` and `set_loglevel`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LogLevelResponse {
    /// Active console log level string.
    pub console_loglevel: String,
    /// Active file log level string, or `None` if file logging is disabled.
    pub file_loglevel: Option<String>,
}

/// Summary of a stored Wi-Fi credential profile returned by `get_all_credentials`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WifiCredentialSummary {
    /// Credential profile ID (`"default"` or named profile).
    pub id: String,
    /// Configured Wi-Fi SSID.
    pub ssid: String,
}

/// Summary of a stored Thread dataset profile returned by `get_all_credentials`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThreadCredentialSummary {
    /// Credential profile ID (`"default"` or named profile).
    pub id: String,
    /// Optional decoded Thread network name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network_name: Option<String>,
    /// Optional decoded 16-hex extended PAN ID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ext_pan_id: Option<String>,
}

/// Response for `get_all_credentials`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AllCredentialsSummary {
    /// Stored Wi-Fi credential profiles.
    pub wifi: Vec<WifiCredentialSummary>,
    /// Stored Thread dataset profiles.
    pub thread: Vec<ThreadCredentialSummary>,
}

/// Raw serde representation for `CommissionWithCodeArgs`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RawCommissionWithCodeArgs {
    pub code: String,
    #[serde(default)]
    pub network_only: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wifi_credentials_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_dataset_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discovery_timeout_s: Option<f64>,
}

/// Validated arguments for `commission_with_code`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    try_from = "RawCommissionWithCodeArgs",
    into = "RawCommissionWithCodeArgs"
)]
pub struct CommissionWithCodeArgs {
    /// QR code or manual pairing code.
    pub code: String,
    /// Whether to restrict discovery to IP network only.
    pub network_only: bool,
    /// Optional named Wi-Fi credential ID.
    pub wifi_credentials_id: Option<String>,
    /// Optional named Thread dataset ID.
    pub thread_dataset_id: Option<String>,
    /// Optional discovery + PASE timeout in `(0, 172800]` seconds.
    pub discovery_timeout_s: Option<f64>,
}

impl CommissionWithCodeArgs {
    /// Validates `CommissionWithCodeArgs`.
    pub fn validate(&self) -> Result<(), WsClientError> {
        if self.code.trim().is_empty() {
            return Err(WsClientError::InvalidCommandArgs {
                error_code: ServerErrorCode::InvalidArguments,
                details: "code must not be empty".to_string(),
            });
        }
        if let Some(timeout) = self.discovery_timeout_s
            && (!timeout.is_finite() || timeout <= 0.0 || timeout > MAX_DISCOVERY_TIMEOUT_S)
        {
            return Err(WsClientError::InvalidCommandArgs {
                error_code: ServerErrorCode::InvalidArguments,
                details: format!("discovery_timeout_s must be in (0, {MAX_DISCOVERY_TIMEOUT_S}]"),
            });
        }
        Ok(())
    }
}

impl TryFrom<RawCommissionWithCodeArgs> for CommissionWithCodeArgs {
    type Error = WsClientError;

    fn try_from(raw: RawCommissionWithCodeArgs) -> Result<Self, Self::Error> {
        let args = Self {
            code: raw.code,
            network_only: raw.network_only,
            wifi_credentials_id: raw.wifi_credentials_id,
            thread_dataset_id: raw.thread_dataset_id,
            discovery_timeout_s: raw.discovery_timeout_s,
        };
        args.validate()?;
        Ok(args)
    }
}

impl From<CommissionWithCodeArgs> for RawCommissionWithCodeArgs {
    fn from(args: CommissionWithCodeArgs) -> Self {
        Self {
            code: args.code,
            network_only: args.network_only,
            wifi_credentials_id: args.wifi_credentials_id,
            thread_dataset_id: args.thread_dataset_id,
            discovery_timeout_s: args.discovery_timeout_s,
        }
    }
}

/// Raw serde representation for `CommissionOnNetworkArgs`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RawCommissionOnNetworkArgs {
    pub setup_pin_code: u32,
    #[serde(default)]
    pub filter_type: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ip_addr: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discovery_timeout_s: Option<f64>,
}

/// Validated arguments for `commission_on_network`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    try_from = "RawCommissionOnNetworkArgs",
    into = "RawCommissionOnNetworkArgs"
)]
pub struct CommissionOnNetworkArgs {
    /// 27-bit setup PIN code (`1..=99_999_998`).
    pub setup_pin_code: u32,
    /// Discovery filter type (`0` = None, `1` = ShortDiscriminator, `2` = LongDiscriminator, `3` = VendorId, `4` = DeviceType).
    pub filter_type: u8,
    /// Filter value (required when `filter_type` is in `1..=4`).
    pub filter: Option<u32>,
    /// Optional direct IP address to probe on port 5540 before mDNS fallback.
    pub ip_addr: Option<String>,
    /// Optional discovery timeout in `(0, 172800]` seconds.
    pub discovery_timeout_s: Option<f64>,
}

impl CommissionOnNetworkArgs {
    /// Validates `CommissionOnNetworkArgs` filter and timeout bounds.
    pub fn validate(&self) -> Result<(), WsClientError> {
        if self.setup_pin_code == 0 || self.setup_pin_code > 99_999_998 {
            return Err(WsClientError::InvalidCommandArgs {
                error_code: ServerErrorCode::InvalidArguments,
                details: "setup_pin_code out of range".to_string(),
            });
        }
        if self.filter_type > 4 {
            return Err(WsClientError::InvalidCommandArgs {
                error_code: ServerErrorCode::InvalidArguments,
                details: format!("invalid filter_type {}", self.filter_type),
            });
        }
        if (1..=4).contains(&self.filter_type) && self.filter.is_none() {
            return Err(WsClientError::InvalidCommandArgs {
                error_code: ServerErrorCode::InvalidArguments,
                details: "filter is required when filter_type is 1..=4".to_string(),
            });
        }
        if let Some(timeout) = self.discovery_timeout_s
            && (!timeout.is_finite() || timeout <= 0.0 || timeout > MAX_DISCOVERY_TIMEOUT_S)
        {
            return Err(WsClientError::InvalidCommandArgs {
                error_code: ServerErrorCode::InvalidArguments,
                details: format!("discovery_timeout_s must be in (0, {MAX_DISCOVERY_TIMEOUT_S}]"),
            });
        }
        Ok(())
    }
}

impl TryFrom<RawCommissionOnNetworkArgs> for CommissionOnNetworkArgs {
    type Error = WsClientError;

    fn try_from(raw: RawCommissionOnNetworkArgs) -> Result<Self, Self::Error> {
        let args = Self {
            setup_pin_code: raw.setup_pin_code,
            filter_type: raw.filter_type,
            filter: raw.filter,
            ip_addr: raw.ip_addr,
            discovery_timeout_s: raw.discovery_timeout_s,
        };
        args.validate()?;
        Ok(args)
    }
}

impl From<CommissionOnNetworkArgs> for RawCommissionOnNetworkArgs {
    fn from(args: CommissionOnNetworkArgs) -> Self {
        Self {
            setup_pin_code: args.setup_pin_code,
            filter_type: args.filter_type,
            filter: args.filter,
            ip_addr: args.ip_addr,
            discovery_timeout_s: args.discovery_timeout_s,
        }
    }
}

/// Discovered commissionable node entry returned by `discover` and `discover_commissionable_nodes`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommissionableNodeData {
    /// mDNS service instance name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance_name: Option<String>,
    /// mDNS target host name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_name: Option<String>,
    /// Advertised UDP/TCP port.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    /// 12-bit long discriminator.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub long_discriminator: Option<u16>,
    /// Vendor ID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vendor_id: Option<u16>,
    /// Product ID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub product_id: Option<u16>,
    /// Commissioning mode (`CM` TXT key).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commissioning_mode: Option<u8>,
    /// Primary device type (`DT` TXT key).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_type: Option<u32>,
    /// User-facing device name (`DN` TXT key).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_name: Option<String>,
    /// Pairing instruction (`PI` TXT key).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pairing_instruction: Option<String>,
    /// Pairing hint bitmask (`PH` TXT key).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pairing_hint: Option<u16>,
    /// MRP idle retry interval in milliseconds (`SII` TXT key).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mrp_retry_interval_idle: Option<u32>,
    /// MRP active retry interval in milliseconds (`SAI` TXT key).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mrp_retry_interval_active: Option<u32>,
    /// Whether TCP is supported (`T` TXT key).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supports_tcp: Option<bool>,
    /// Discovered IP addresses.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub addresses: Option<Vec<String>>,
    /// Rotating identifier (`RI` TXT key).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rotating_id: Option<String>,
}

/// Fabric entry returned by `get_matter_fabrics`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MatterFabricData {
    /// 64-bit Fabric ID.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "serde_opt_u64_bigint"
    )]
    pub fabric_id: Option<u64>,
    /// Administrator Vendor ID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vendor_id: Option<u16>,
    /// Fabric index (`1..=254`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fabric_index: Option<u8>,
    /// Fabric label string.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fabric_label: Option<String>,
    /// Resolved vendor name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vendor_name: Option<String>,
}

/// Command item in `batched_device_commands`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BatchedCommandItem {
    /// Target Endpoint ID.
    pub endpoint_id: u16,
    /// Target Cluster ID.
    pub cluster_id: u32,
    /// Command name.
    pub command_name: String,
    /// Optional command payload.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload: Option<serde_json::Value>,
}

/// Per-command outcome returned by `batched_device_commands`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BatchedCommandResult {
    /// Matter status code (`0` on success, `0xCC` if response was omitted).
    pub status: u8,
    /// Optional cluster-specific status code.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cluster_status: Option<u8>,
    /// Optional decoded command response payload.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response: Option<serde_json::Value>,
}

/// Event path selector in `read` and `subscribe`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EventPathArg {
    /// 3-segment `"<endpoint>/<cluster>/<event>"` path.
    pub path: String,
    /// Whether the event is urgent (used in `subscribe`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_urgent: Option<bool>,
}

/// Data version filter entry in `read` and `subscribe`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DataVersionFilterArg {
    /// Concrete 2-segment `"<endpoint_id>/<cluster_id>"` path.
    pub path: String,
    /// Known cluster data version.
    pub data_version: u32,
}

/// Raw serde representation for `SubscribeCommandArgs`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RawSubscribeCommandArgs {
    #[serde(with = "serde_u64_bigint")]
    pub node_id: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attribute_paths: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_paths: Option<Vec<EventPathArg>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "serde_opt_u64_bigint"
    )]
    pub event_min: Option<u64>,
    #[serde(default = "default_true")]
    pub fabric_filtered: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data_version_filters: Option<Vec<DataVersionFilterArg>>,
    pub min_interval: u32,
    pub max_interval: u32,
    #[serde(default)]
    pub keep_subscriptions: bool,
}

/// Validated arguments for `subscribe` (`min_interval` and `max_interval` in `0..=65535` with `max_interval >= min_interval`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "RawSubscribeCommandArgs", into = "RawSubscribeCommandArgs")]
pub struct SubscribeCommandArgs {
    /// Target Node ID.
    pub node_id: u64,
    /// Requested Attribute Paths.
    pub attribute_paths: Option<Vec<String>>,
    /// Requested Event Paths.
    pub event_paths: Option<Vec<EventPathArg>>,
    /// Minimum event number filter.
    pub event_min: Option<u64>,
    /// Whether read is fabric-filtered (defaults to `true`).
    pub fabric_filtered: bool,
    /// Optional cluster data version filters.
    pub data_version_filters: Option<Vec<DataVersionFilterArg>>,
    /// Minimum reporting interval in seconds (`0..=65535`).
    pub min_interval: u16,
    /// Maximum reporting interval in seconds (`min_interval..=65535`).
    pub max_interval: u16,
    /// Whether existing subscriptions on the peer should be retained.
    pub keep_subscriptions: bool,
}

impl SubscribeCommandArgs {
    /// Validates `SubscribeCommandArgs` path and interval invariants.
    pub fn validate(&self) -> Result<(), WsClientError> {
        if self.node_id == 0 {
            return Err(WsClientError::InvalidCommandArgs {
                error_code: ServerErrorCode::InvalidArguments,
                details: "node_id must be non-zero".to_string(),
            });
        }
        if self.max_interval < self.min_interval {
            return Err(WsClientError::InvalidCommandArgs {
                error_code: ServerErrorCode::InvalidArguments,
                details: format!(
                    "max_interval ({}) must be >= min_interval ({})",
                    self.max_interval, self.min_interval
                ),
            });
        }
        let has_attrs = self
            .attribute_paths
            .as_ref()
            .is_some_and(|paths| !paths.is_empty());
        let has_events = self
            .event_paths
            .as_ref()
            .is_some_and(|paths| !paths.is_empty());
        if !has_attrs && !has_events {
            return Err(WsClientError::InvalidCommandArgs {
                error_code: ServerErrorCode::InvalidArguments,
                details: "subscribe requires at least one attribute_paths or event_paths entry"
                    .to_string(),
            });
        }
        if let Some(paths) = &self.attribute_paths {
            for p in paths {
                AttributePath::parse(p).map_err(|e| WsClientError::InvalidCommandArgs {
                    error_code: ServerErrorCode::InvalidArguments,
                    details: e.to_string(),
                })?;
            }
        }
        if let Some(paths) = &self.event_paths {
            for ep in paths {
                AttributePath::parse(&ep.path).map_err(|e| WsClientError::InvalidCommandArgs {
                    error_code: ServerErrorCode::InvalidArguments,
                    details: e.to_string(),
                })?;
            }
        }
        if let Some(filters) = &self.data_version_filters {
            for f in filters {
                AttributePath::validate_two_segment_cluster_path(&f.path).map_err(|e| {
                    WsClientError::InvalidCommandArgs {
                        error_code: ServerErrorCode::InvalidArguments,
                        details: e.to_string(),
                    }
                })?;
            }
        }
        Ok(())
    }
}

impl TryFrom<RawSubscribeCommandArgs> for SubscribeCommandArgs {
    type Error = WsClientError;

    fn try_from(raw: RawSubscribeCommandArgs) -> Result<Self, Self::Error> {
        let min_interval =
            u16::try_from(raw.min_interval).map_err(|_| WsClientError::InvalidCommandArgs {
                error_code: ServerErrorCode::InvalidArguments,
                details: format!("min_interval {} exceeds 65535", raw.min_interval),
            })?;
        let max_interval =
            u16::try_from(raw.max_interval).map_err(|_| WsClientError::InvalidCommandArgs {
                error_code: ServerErrorCode::InvalidArguments,
                details: format!("max_interval {} exceeds 65535", raw.max_interval),
            })?;
        let args = Self {
            node_id: raw.node_id,
            attribute_paths: raw.attribute_paths,
            event_paths: raw.event_paths,
            event_min: raw.event_min,
            fabric_filtered: raw.fabric_filtered,
            data_version_filters: raw.data_version_filters,
            min_interval,
            max_interval,
            keep_subscriptions: raw.keep_subscriptions,
        };
        args.validate()?;
        Ok(args)
    }
}

impl From<SubscribeCommandArgs> for RawSubscribeCommandArgs {
    fn from(args: SubscribeCommandArgs) -> Self {
        Self {
            node_id: args.node_id,
            attribute_paths: args.attribute_paths,
            event_paths: args.event_paths,
            event_min: args.event_min,
            fabric_filtered: args.fabric_filtered,
            data_version_filters: args.data_version_filters,
            min_interval: u32::from(args.min_interval),
            max_interval: u32::from(args.max_interval),
            keep_subscriptions: args.keep_subscriptions,
        }
    }
}

/// ICD state returned by `get_icd_state`, `register_icd`, and `unregister_icd`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IcdStateData {
    /// Whether the node supports the ICD Management cluster (`0x0046`).
    pub supported: bool,
    /// Whether the node supports Long Idle Time (LIT) mode.
    pub lit_supported: bool,
    /// Whether the controller is registered as an ICD check-in client.
    pub registered: bool,
    /// Current ICD operating mode (`"SIT"`, `"LIT"`, or `None`).
    pub operating_mode: Option<String>,
    /// Whether the sleepy device is currently awake.
    pub awake: Option<bool>,
    /// Whether the node is available.
    pub available: Option<bool>,
    /// Next expected check-in Unix timestamp in milliseconds, if known.
    pub next_expected_checkin: Option<u64>,
}

/// Strict arguments for `camera_get_capabilities`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CameraGetCapabilitiesArgs {
    /// Target camera Node ID.
    #[serde(with = "serde_u64_bigint")]
    pub node_id: u64,
    /// Target camera Endpoint ID.
    pub endpoint_id: u16,
}

/// Strict arguments for `camera_provide_answer`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CameraProvideAnswerArgs {
    /// Target camera Node ID.
    #[serde(with = "serde_u64_bigint")]
    pub node_id: u64,
    /// Target camera Endpoint ID.
    pub endpoint_id: u16,
    /// Active WebRTC session ID.
    pub webrtc_session_id: u16,
    /// SDP answer string.
    pub sdp: String,
}

/// Strict arguments for `camera_release_stream`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CameraReleaseStreamArgs {
    /// Target camera Node ID.
    #[serde(with = "serde_u64_bigint")]
    pub node_id: u64,
    /// Target camera Endpoint ID.
    pub endpoint_id: u16,
    /// Stream kind (`video`, `audio`, or `snapshot`).
    pub kind: CameraStreamKind,
    /// Allocated stream ID to release.
    pub stream_id: u16,
}

impl OtaUploadReservationResult {
    /// Validates and constructs an `OtaUploadReservationResult`.
    pub fn try_new(
        upload_id: impl Into<String>,
        expires_in: u64,
        max_size: u64,
    ) -> Result<Self, WsClientError> {
        let res = Self {
            upload_id: upload_id.into(),
            expires_in,
            max_size,
        };
        res.validate()?;
        Ok(res)
    }

    /// Validates that `upload_id` is a 32-character lowercase hex string and `expires_in > 0` and `max_size > 0`.
    pub fn validate(&self) -> Result<(), WsClientError> {
        if self.upload_id.len() != 32
            || !self
                .upload_id
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(WsClientError::InvalidOtaUploadTicket(format!(
                "upload_id `{}` must be 32 lowercase hex characters",
                self.upload_id
            )));
        }
        if self.expires_in == 0 {
            return Err(WsClientError::InvalidOtaUploadTicket(
                "expires_in must be > 0".to_string(),
            ));
        }
        if self.max_size == 0 {
            return Err(WsClientError::InvalidOtaUploadTicket(
                "max_size must be > 0".to_string(),
            ));
        }
        Ok(())
    }
}

impl TryFrom<RawOtaUploadReservationResult> for OtaUploadReservationResult {
    type Error = WsClientError;

    fn try_from(raw: RawOtaUploadReservationResult) -> Result<Self, Self::Error> {
        Self::try_new(raw.upload_id, raw.expires_in, raw.max_size)
    }
}

impl From<OtaUploadReservationResult> for RawOtaUploadReservationResult {
    fn from(value: OtaUploadReservationResult) -> Self {
        Self {
            upload_id: value.upload_id,
            expires_in: value.expires_in,
            max_size: value.max_size,
        }
    }
}

// ============================================================================
// `/ble` BLE Proxy v1 Wire Protocol Models & 3-Byte Binary Frame Codec
// ============================================================================

/// Normalizes a BLE service or characteristic UUID to uppercase dashed `8-4-4-4-12` form
/// (expanding 4-char 16-bit UUIDs like `"fff6"` to `0000XXXX-0000-1000-8000-00805F9B34FB`
/// and inserting dashes into 32-hex compact UUIDs).
#[must_use]
pub fn normalize_ble_uuid(uuid: &str) -> String {
    let trimmed = uuid.trim();
    if trimmed.len() == 4 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        return format!(
            "0000{}-0000-1000-8000-00805F9B34FB",
            trimmed.to_ascii_uppercase()
        );
    }
    let hex_only: String = trimmed
        .chars()
        .filter(|c| *c != '-')
        .map(|c| c.to_ascii_uppercase())
        .collect();
    if hex_only.len() == 32 && hex_only.bytes().all(|b| b.is_ascii_hexdigit()) {
        return format!(
            "{}-{}-{}-{}-{}",
            &hex_only[0..8],
            &hex_only[8..12],
            &hex_only[12..16],
            &hex_only[16..20],
            &hex_only[20..32]
        );
    }
    trimmed.to_ascii_uppercase()
}

/// Returns `true` if `uuid` matches the Matter BLE Service UUID (`0xFFF6`).
#[must_use]
pub fn is_matter_ble_service_uuid(uuid: &str) -> bool {
    normalize_ble_uuid(uuid) == MATTER_BLE_SERVICE_UUID
}

/// Raw serde representation for `BleHelloMessage`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RawBleHelloMessage {
    #[serde(rename = "type")]
    pub message_type: String,
    pub version: u16,
}

/// Initial client-to-server handshake frame on `/ble`: `{"type": "hello", "version": 1}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "RawBleHelloMessage", into = "RawBleHelloMessage")]
pub struct BleHelloMessage {
    /// Always `"hello"`.
    pub message_type: String,
    /// Protocol version (`1`).
    pub version: u16,
}

impl Default for BleHelloMessage {
    fn default() -> Self {
        Self::new()
    }
}

impl BleHelloMessage {
    /// Creates a valid v1 `BleHelloMessage`.
    #[must_use]
    pub fn new() -> Self {
        Self {
            message_type: "hello".to_string(),
            version: BLE_PROXY_PROTOCOL_VERSION,
        }
    }

    /// Validates a `BleHelloMessage` for `type == "hello"` and `version == 1`.
    pub fn try_new(version: u16) -> Result<Self, WsClientError> {
        let msg = Self {
            message_type: "hello".to_string(),
            version,
        };
        msg.validate()?;
        Ok(msg)
    }

    /// Validates `message_type == "hello"` and `version == 1`.
    pub fn validate(&self) -> Result<(), WsClientError> {
        if self.message_type != "hello" {
            return Err(WsClientError::InvalidBleMessage(format!(
                "expected hello message, got type `{}`",
                self.message_type
            )));
        }
        if self.version != BLE_PROXY_PROTOCOL_VERSION {
            return Err(WsClientError::UnsupportedBleProtocolVersion(self.version));
        }
        Ok(())
    }
}

impl TryFrom<RawBleHelloMessage> for BleHelloMessage {
    type Error = WsClientError;

    fn try_from(raw: RawBleHelloMessage) -> Result<Self, Self::Error> {
        let msg = Self {
            message_type: raw.message_type,
            version: raw.version,
        };
        msg.validate()?;
        Ok(msg)
    }
}

impl From<BleHelloMessage> for RawBleHelloMessage {
    fn from(msg: BleHelloMessage) -> Self {
        Self {
            message_type: msg.message_type,
            version: msg.version,
        }
    }
}

/// Raw serde representation for `BleHelloResponseMessage`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RawBleHelloResponseMessage {
    #[serde(rename = "type")]
    pub message_type: String,
    pub version: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// Server-to-client handshake reply on `/ble`: `{"type": "hello_response", "version": 1, ...}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    try_from = "RawBleHelloResponseMessage",
    into = "RawBleHelloResponseMessage"
)]
pub struct BleHelloResponseMessage {
    /// Always `"hello_response"`.
    pub message_type: String,
    /// Server protocol version (`1`).
    pub version: u16,
    /// Optional error code (`"unsupported_version"`).
    pub error: Option<String>,
    /// Optional human-readable error message.
    pub message: Option<String>,
}

impl BleHelloResponseMessage {
    /// Creates a successful v1 `hello_response`.
    #[must_use]
    pub fn ok() -> Self {
        Self {
            message_type: "hello_response".to_string(),
            version: BLE_PROXY_PROTOCOL_VERSION,
            error: None,
            message: None,
        }
    }

    /// Creates an `"unsupported_version"` `hello_response` error frame.
    #[must_use]
    pub fn unsupported_version(client_version: u16) -> Self {
        Self {
            message_type: "hello_response".to_string(),
            version: BLE_PROXY_PROTOCOL_VERSION,
            error: Some("unsupported_version".to_string()),
            message: Some(format!(
                "Server supports protocol version {BLE_PROXY_PROTOCOL_VERSION}, client sent version {client_version}"
            )),
        }
    }

    /// Validates `message_type == "hello_response"` and `version == 1`.
    pub fn validate(&self) -> Result<(), WsClientError> {
        if self.message_type != "hello_response" {
            return Err(WsClientError::InvalidBleMessage(format!(
                "expected hello_response, got `{}`",
                self.message_type
            )));
        }
        if self.version != BLE_PROXY_PROTOCOL_VERSION {
            return Err(WsClientError::UnsupportedBleProtocolVersion(self.version));
        }
        Ok(())
    }
}

impl TryFrom<RawBleHelloResponseMessage> for BleHelloResponseMessage {
    type Error = WsClientError;

    fn try_from(raw: RawBleHelloResponseMessage) -> Result<Self, Self::Error> {
        let msg = Self {
            message_type: raw.message_type,
            version: raw.version,
            error: raw.error,
            message: raw.message,
        };
        msg.validate()?;
        Ok(msg)
    }
}

impl From<BleHelloResponseMessage> for RawBleHelloResponseMessage {
    fn from(msg: BleHelloResponseMessage) -> Self {
        Self {
            message_type: msg.message_type,
            version: msg.version,
            error: msg.error,
            message: msg.message,
        }
    }
}

/// All 18 error codes defined by the `/ble` BLE Proxy v1 protocol.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BleProxyErrorCode {
    /// Local Bluetooth adapter is unavailable or powered off.
    BluetoothUnavailable,
    /// A scan is already active on this proxy client.
    AlreadyScanning,
    /// No scan is currently active.
    NotScanning,
    /// Target peripheral address was not found.
    DeviceNotFound,
    /// GATT connection establishment failed.
    ConnectionFailed,
    /// Peripheral is already connected.
    AlreadyConnected,
    /// `connection_handle` does not refer to an active connection.
    NotConnected,
    /// Operation timed out.
    Timeout,
    /// Requested GATT service UUID was not found.
    ServiceNotFound,
    /// Requested GATT characteristic UUID was not found.
    CharacteristicNotFound,
    /// GATT characteristic read failed.
    ReadFailed,
    /// GATT characteristic write failed.
    WriteFailed,
    /// Enabling CCCD notifications/indications failed.
    SubscribeFailed,
    /// Characteristic was not subscribed.
    NotSubscribed,
    /// Characteristic does not support notifications or indications.
    NotifyNotSupported,
    /// ATT MTU exchange failed.
    MtuRequestFailed,
    /// GATT service or characteristic discovery failed.
    DiscoveryFailed,
    /// Internal proxy error.
    InternalError,
}

/// Server-to-client `/ble` JSON GATT command variants.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "command", content = "args", rename_all = "snake_case")]
pub enum BleProxyCommand {
    /// Start BLE peripheral scanning (`start_scan`).
    StartScan {
        /// Optional list of service UUID strings (e.g. `["fff6"]`).
        #[serde(default)]
        service_uuids: Vec<String>,
        /// Whether duplicate advertisements are reported.
        #[serde(default)]
        allow_duplicates: bool,
    },
    /// Stop BLE peripheral scanning (`stop_scan`).
    StopScan,
    /// Connect to a BLE peripheral by MAC address (`connect`).
    Connect {
        /// Peripheral address (e.g. `"AA:BB:CC:DD:EE:FF"`).
        address: String,
        /// Optional connection timeout in milliseconds.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        timeout: Option<u64>,
    },
    /// Disconnect an active peripheral connection (`disconnect`).
    Disconnect {
        /// Client-scoped connection handle.
        connection_handle: u16,
    },
    /// Discover primary GATT services (`discover_services`).
    DiscoverServices {
        /// Client-scoped connection handle.
        connection_handle: u16,
    },
    /// Discover characteristics of a GATT service (`discover_characteristics`).
    DiscoverCharacteristics {
        /// Client-scoped connection handle.
        connection_handle: u16,
        /// Service UUID string.
        service_uuid: String,
    },
    /// Read a GATT characteristic value (`read_characteristic`).
    ReadCharacteristic {
        /// Client-scoped connection handle.
        connection_handle: u16,
        /// Characteristic UUID string.
        characteristic_uuid: String,
    },
    /// Write a base64 payload to a GATT characteristic (`write_characteristic`).
    WriteCharacteristic {
        /// Client-scoped connection handle.
        connection_handle: u16,
        /// Characteristic UUID string.
        characteristic_uuid: String,
        /// Base64-encoded value.
        value: String,
        /// Whether to use Write With Response.
        #[serde(default)]
        response: bool,
    },
    /// Subscribe to notifications/indications on a GATT characteristic (`subscribe_characteristic`).
    SubscribeCharacteristic {
        /// Client-scoped connection handle.
        connection_handle: u16,
        /// Characteristic UUID string.
        characteristic_uuid: String,
    },
    /// Unsubscribe from notifications/indications on a GATT characteristic (`unsubscribe_characteristic`).
    UnsubscribeCharacteristic {
        /// Client-scoped connection handle.
        connection_handle: u16,
        /// Characteristic UUID string.
        characteristic_uuid: String,
    },
    /// Atomically write to `write_uuid` (C1) and subscribe to `subscribe_uuid` (C2) (`write_and_subscribe`).
    WriteAndSubscribe {
        /// Client-scoped connection handle.
        connection_handle: u16,
        /// Write characteristic UUID (C1).
        write_uuid: String,
        /// Base64-encoded BTP handshake request bytes.
        write_value: String,
        /// Whether to await ATT Write Response on C1.
        #[serde(default = "default_true")]
        write_response: bool,
        /// Subscribe characteristic UUID (C2).
        subscribe_uuid: String,
    },
    /// Request ATT MTU negotiation (`request_mtu`).
    RequestMtu {
        /// Client-scoped connection handle.
        connection_handle: u16,
        /// Requested ATT MTU.
        mtu: u16,
    },
    /// Application-level keepalive ping command (`ping`).
    Ping,
}

const fn default_true() -> bool {
    true
}

impl BleProxyCommand {
    /// Returns the wire command name string.
    #[must_use]
    pub const fn command_name(&self) -> &'static str {
        match self {
            Self::StartScan { .. } => "start_scan",
            Self::StopScan => "stop_scan",
            Self::Connect { .. } => "connect",
            Self::Disconnect { .. } => "disconnect",
            Self::DiscoverServices { .. } => "discover_services",
            Self::DiscoverCharacteristics { .. } => "discover_characteristics",
            Self::ReadCharacteristic { .. } => "read_characteristic",
            Self::WriteCharacteristic { .. } => "write_characteristic",
            Self::SubscribeCharacteristic { .. } => "subscribe_characteristic",
            Self::UnsubscribeCharacteristic { .. } => "unsubscribe_characteristic",
            Self::WriteAndSubscribe { .. } => "write_and_subscribe",
            Self::RequestMtu { .. } => "request_mtu",
            Self::Ping => "ping",
        }
    }
}

/// Server-to-client `/ble` JSON command envelope carrying a rolling 16-bit `id`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BleProxyCommandEnvelope {
    /// Rolling 16-bit command identifier (`0..=65535`).
    pub id: u16,
    /// Command and arguments.
    #[serde(flatten)]
    pub command: BleProxyCommand,
}

/// Discovered peripheral advertisement data in `BleProxyEvent::DeviceDiscovered`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BleDeviceDiscoveredData {
    /// Peripheral MAC address.
    pub address: String,
    /// Optional advertised local name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Optional RSSI in dBm.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rssi: Option<i16>,
    /// Whether the advertisement is connectable.
    pub connectable: bool,
    /// Map of service UUID string to base64-encoded service data.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_data: Option<BTreeMap<String, String>>,
    /// Map of manufacturer ID string to base64-encoded manufacturer data.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manufacturer_data: Option<BTreeMap<String, String>>,
    /// Advertised service UUID strings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_uuids: Option<Vec<String>>,
}

/// Client-to-server `/ble` command response payload (`{ id, success, result, error, message }`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BleProxyCommandResult {
    /// Correlated rolling 16-bit command ID.
    pub id: u16,
    /// Whether the command succeeded.
    pub success: bool,
    /// Optional result object on success.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<serde_json::Value>,
    /// Optional error code on failure.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<BleProxyErrorCode>,
    /// Optional human-readable error message on failure.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// Client-to-server `/ble` asynchronous event notifications and responses.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", content = "data", rename_all = "snake_case")]
pub enum BleProxyEvent {
    /// Peripheral advertisement received (`device_discovered`).
    DeviceDiscovered(BleDeviceDiscoveredData),
    /// Peripheral connection closed (`disconnected`).
    Disconnected {
        /// Client-scoped connection handle.
        connection_handle: u16,
        /// Optional disconnect reason string.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    /// BLE scan stopped unexpectedly on the proxy (`scan_stopped`).
    ScanStopped {
        /// Reason scan stopped.
        reason: String,
    },
    /// JSON fallback characteristic notification (`characteristic_notification`).
    CharacteristicNotification {
        /// Client-scoped connection handle.
        connection_handle: u16,
        /// Characteristic UUID string.
        characteristic_uuid: String,
        /// Base64-encoded notification value.
        value: String,
    },
    /// Command result response (`command_result`).
    CommandResult(BleProxyCommandResult),
    /// Application-level pong event (`pong`).
    Pong,
}

/// Opcode byte (byte `0`) in a `/ble` 3-byte binary BTP frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum BleBtpOpcode {
    /// `0x01`: Server -> Client write to active C1 characteristic.
    WriteData = 0x01,
    /// `0x02`: Client -> Server notification/indication from active C2 characteristic.
    Notification = 0x02,
    /// `0x03`: Client -> Server binary response for `read_characteristic` (C3).
    ReadResponse = 0x03,
}

impl BleBtpOpcode {
    /// Returns the raw `u8` opcode byte.
    #[must_use]
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    /// Parses a `u8` byte into a `BleBtpOpcode`.
    #[must_use]
    pub const fn from_u8(byte: u8) -> Option<Self> {
        match byte {
            0x01 => Some(Self::WriteData),
            0x02 => Some(Self::Notification),
            0x03 => Some(Self::ReadResponse),
            _ => None,
        }
    }
}

impl TryFrom<u8> for BleBtpOpcode {
    type Error = WsClientError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        Self::from_u8(value).ok_or_else(|| {
            WsClientError::InvalidBleBtpFrame(format!("unknown BLE BTP opcode: 0x{value:02x}"))
        })
    }
}

impl From<BleBtpOpcode> for u8 {
    fn from(value: BleBtpOpcode) -> Self {
        value.as_u8()
    }
}

impl PartialEq<u8> for BleBtpOpcode {
    fn eq(&self, other: &u8) -> bool {
        self.as_u8() == *other
    }
}

/// 3-byte binary BTP frame exchanged over `/ble` (`[opcode: u8, connection_handle: u16 BE, payload..]`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BleBtpFrame {
    /// Binary frame opcode (`0x01` WriteData, `0x02` Notification, `0x03` ReadResponse).
    pub opcode: BleBtpOpcode,
    /// Client-scoped connection handle (encoded big-endian in bytes `1..=2`).
    pub connection_handle: u16,
    /// Raw BTP segment or characteristic value bytes (must be non-empty).
    pub payload: Vec<u8>,
}

impl BleBtpFrame {
    /// Minimum binary frame size in bytes (3-byte header + at least 1 payload byte).
    pub const HEADER_LEN: usize = 3;

    /// Constructs and validates a `BleBtpFrame`.
    pub fn try_new(
        opcode: BleBtpOpcode,
        connection_handle: u16,
        payload: Vec<u8>,
    ) -> Result<Self, WsClientError> {
        let frame = Self {
            opcode,
            connection_handle,
            payload,
        };
        frame.validate()?;
        Ok(frame)
    }

    /// Validates that `payload` is non-empty.
    pub fn validate(&self) -> Result<(), WsClientError> {
        if self.payload.is_empty() {
            return Err(WsClientError::InvalidBleBtpFrame(
                "BLE BTP binary frame payload must not be empty".to_string(),
            ));
        }
        Ok(())
    }

    /// Encodes this frame into its wire binary format: `[opcode, handle_hi, handle_lo, payload..]`.
    #[must_use]
    pub fn encode_binary(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(Self::HEADER_LEN + self.payload.len());
        out.push(self.opcode.as_u8());
        out.extend_from_slice(&self.connection_handle.to_be_bytes());
        out.extend_from_slice(&self.payload);
        out
    }

    /// Alias for `encode_binary`.
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        self.encode_binary()
    }

    /// Decodes and validates a `BleBtpFrame` from raw WebSocket binary frame bytes.
    pub fn decode_binary(bytes: &[u8]) -> Result<Self, WsClientError> {
        if bytes.len() <= Self::HEADER_LEN {
            return Err(WsClientError::InvalidBleBtpFrame(format!(
                "binary frame length {} must be > {} bytes",
                bytes.len(),
                Self::HEADER_LEN
            )));
        }
        let opcode = BleBtpOpcode::try_from(bytes[0])?;
        let connection_handle = u16::from_be_bytes([bytes[1], bytes[2]]);
        let payload = bytes[Self::HEADER_LEN..].to_vec();
        Self::try_new(opcode, connection_handle, payload)
    }

    /// Alias for `decode_binary`.
    pub fn decode(bytes: &[u8]) -> Result<Self, WsClientError> {
        Self::decode_binary(bytes)
    }
}

// ============================================================================
// Async MatterWsClient & WsClientTransport
// ============================================================================

/// Server-side handle for an in-memory `WsClientTransport::channel` pair, useful for
/// fast deterministic testing without binding a TCP port.
pub struct WsServerChannelEndpoint {
    inbound_rx: mpsc::Receiver<String>,
    outbound_tx: mpsc::Sender<String>,
}

impl WsServerChannelEndpoint {
    /// Sends a raw JSON text frame to the connected `MatterWsClient`.
    pub async fn send_text(&self, text: impl Into<String>) -> Result<(), WsClientError> {
        self.outbound_tx
            .send(text.into())
            .await
            .map_err(|_| WsClientError::ConnectionClosed)
    }

    /// Sends a `ServerInfoMessage` frame to the connected `MatterWsClient`.
    pub async fn send_server_info(&self, info: &ServerInfoMessage) -> Result<(), WsClientError> {
        self.send_text(serde_json::to_string(info)?).await
    }

    /// Sends a `SuccessResultMessage` frame to the connected `MatterWsClient`.
    pub async fn send_success(
        &self,
        message_id: impl Into<String>,
        result: serde_json::Value,
    ) -> Result<(), WsClientError> {
        let msg = SuccessResultMessage::try_new(message_id, result)?;
        self.send_text(serde_json::to_string(&msg)?).await
    }

    /// Sends an `ErrorResultMessage` frame to the connected `MatterWsClient`.
    pub async fn send_error(&self, err: &ErrorResultMessage) -> Result<(), WsClientError> {
        self.send_text(serde_json::to_string(err)?).await
    }

    /// Sends an `EventMessage` frame to the connected `MatterWsClient`.
    pub async fn send_event(&self, event: &EventMessage) -> Result<(), WsClientError> {
        self.send_text(serde_json::to_string(event)?).await
    }

    /// Receives the next raw JSON text frame sent by `MatterWsClient`.
    pub async fn recv_text(&mut self) -> Option<String> {
        self.inbound_rx.recv().await
    }

    /// Receives and parses the next `CommandMessage` sent by `MatterWsClient`.
    pub async fn recv_command(&mut self) -> Result<CommandMessage, WsClientError> {
        let raw = self
            .inbound_rx
            .recv()
            .await
            .ok_or(WsClientError::ConnectionClosed)?;
        Ok(serde_json::from_str(&raw)?)
    }
}

/// Transport abstraction for `MatterWsClient`, supporting RFC 6455 HTTP/1.1 WebSocket
/// streams (over TCP or Unix domain sockets) as well as in-memory channels.
pub struct WsClientTransport {
    outbound_tx: mpsc::Sender<String>,
    inbound_rx: mpsc::Receiver<String>,
}

impl WsClientTransport {
    /// Creates an in-memory channel transport pair `(WsClientTransport, WsServerChannelEndpoint)`.
    #[must_use]
    pub fn channel(buffer: usize) -> (Self, WsServerChannelEndpoint) {
        let cap = buffer.max(1);
        let (client_to_server_tx, client_to_server_rx) = mpsc::channel(cap);
        let (server_to_client_tx, server_to_client_rx) = mpsc::channel(cap);
        (
            Self {
                outbound_tx: client_to_server_tx,
                inbound_rx: server_to_client_rx,
            },
            WsServerChannelEndpoint {
                inbound_rx: client_to_server_rx,
                outbound_tx: server_to_client_tx,
            },
        )
    }

    /// Connects to a `ws://host:port/path` TCP WebSocket endpoint and performs the RFC 6455 upgrade handshake.
    pub async fn connect_tcp(url: &str) -> Result<Self, WsClientError> {
        let (host_port, path) = parse_ws_url(url)?;
        let stream = TcpStream::connect(&host_port).await?;
        stream.set_nodelay(true).ok();
        Self::from_stream(stream, &host_port, &path).await
    }

    /// Connects to a Unix domain socket and performs the RFC 6455 HTTP/1.1 upgrade handshake for `ws_path`.
    #[cfg(unix)]
    pub async fn connect_unix(
        socket_path: impl AsRef<Path>,
        ws_path: &str,
    ) -> Result<Self, WsClientError> {
        let stream = UnixStream::connect(socket_path).await?;
        Self::from_stream(stream, "localhost", ws_path).await
    }

    /// Performs an RFC 6455 client upgrade handshake over an arbitrary async byte stream
    /// and spawns frame reader/writer tasks.
    pub async fn from_stream<S>(
        mut stream: S,
        host: &str,
        ws_path: &str,
    ) -> Result<Self, WsClientError>
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        let key_seed = Sha256::digest(format!("{host}:{ws_path}:matter-ws-client").as_bytes());
        let sec_key = base64::engine::general_purpose::STANDARD.encode(&key_seed[..16]);
        let expected_accept = rfc6455_sec_websocket_accept(&sec_key);
        let request = format!(
            "GET {ws_path} HTTP/1.1\r\n\
             Host: {host}\r\n\
             Upgrade: websocket\r\n\
             Connection: Upgrade\r\n\
             Sec-WebSocket-Key: {sec_key}\r\n\
             Sec-WebSocket-Version: 13\r\n\r\n"
        );
        stream.write_all(request.as_bytes()).await?;
        stream.flush().await?;

        // Read HTTP response header until \r\n\r\n
        let mut header_buf = Vec::with_capacity(512);
        let mut byte = [0u8; 1];
        while !header_buf.ends_with(b"\r\n\r\n") {
            let n = stream.read(&mut byte).await?;
            if n == 0 {
                return Err(WsClientError::ConnectionClosed);
            }
            header_buf.push(byte[0]);
            if header_buf.len() > 16 * 1024 {
                return Err(WsClientError::WebSocketProtocol(
                    "HTTP upgrade response header exceeded 16 KiB".to_string(),
                ));
            }
        }
        let header_str = String::from_utf8_lossy(&header_buf);
        let status_line = header_str.lines().next().unwrap_or_default();
        if !status_line.contains(" 101 ") {
            return Err(WsClientError::WebSocketProtocol(format!(
                "expected HTTP 101 Switching Protocols, got `{status_line}`"
            )));
        }
        for line in header_str.lines().skip(1) {
            if let Some((k, v)) = line.split_once(':')
                && k.trim().eq_ignore_ascii_case("sec-websocket-accept")
                && v.trim() != expected_accept
            {
                return Err(WsClientError::WebSocketProtocol(format!(
                    "Sec-WebSocket-Accept mismatch: expected `{expected_accept}`, got `{}`",
                    v.trim()
                )));
            }
        }

        let (mut reader, writer) = tokio::io::split(stream);
        let writer = Arc::new(Mutex::new(writer));
        let (outbound_tx, mut outbound_rx) = mpsc::channel::<String>(256);
        let (inbound_tx, inbound_rx) = mpsc::channel::<String>(256);

        let writer_for_out = Arc::clone(&writer);
        tokio::spawn(async move {
            while let Some(text) = outbound_rx.recv().await {
                let frame = encode_rfc6455_frame(0x01, text.as_bytes(), true);
                let mut guard = writer_for_out.lock().await;
                if guard.write_all(&frame).await.is_err() || guard.flush().await.is_err() {
                    break;
                }
            }
        });

        let writer_for_ping = Arc::clone(&writer);
        tokio::spawn(async move {
            let mut fragmented_buf: Vec<u8> = Vec::new();
            while let Ok((fin, opcode, payload)) = read_rfc6455_frame(&mut reader).await {
                match opcode {
                    0x01 => {
                        if fin && fragmented_buf.is_empty() {
                            if let Ok(text) = String::from_utf8(payload)
                                && inbound_tx.send(text).await.is_err()
                            {
                                break;
                            }
                        } else {
                            fragmented_buf.extend_from_slice(&payload);
                            if fin {
                                let bytes = std::mem::take(&mut fragmented_buf);
                                if let Ok(text) = String::from_utf8(bytes)
                                    && inbound_tx.send(text).await.is_err()
                                {
                                    break;
                                }
                            }
                        }
                    }
                    0x00 => {
                        fragmented_buf.extend_from_slice(&payload);
                        if fin {
                            let bytes = std::mem::take(&mut fragmented_buf);
                            if let Ok(text) = String::from_utf8(bytes)
                                && inbound_tx.send(text).await.is_err()
                            {
                                break;
                            }
                        }
                    }
                    0x09 => {
                        // Reply to Ping with masked Pong
                        let pong = encode_rfc6455_frame(0x0A, &payload, true);
                        let mut guard = writer_for_ping.lock().await;
                        if guard.write_all(&pong).await.is_err() || guard.flush().await.is_err() {
                            break;
                        }
                    }
                    0x08 => break,
                    _ => {}
                }
            }
        });

        Ok(Self {
            outbound_tx,
            inbound_rx,
        })
    }

    /// Accepts an incoming RFC 6455 HTTP/1.1 WebSocket upgrade on a server stream
    /// and returns a `WsServerChannelEndpoint` for exchanging frames with the client.
    pub async fn accept_server_stream<S>(
        mut stream: S,
    ) -> Result<WsServerChannelEndpoint, WsClientError>
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        let mut header_buf = Vec::with_capacity(512);
        let mut byte = [0u8; 1];
        while !header_buf.ends_with(b"\r\n\r\n") {
            let n = stream.read(&mut byte).await?;
            if n == 0 {
                return Err(WsClientError::ConnectionClosed);
            }
            header_buf.push(byte[0]);
            if header_buf.len() > 16 * 1024 {
                return Err(WsClientError::WebSocketProtocol(
                    "HTTP upgrade request header exceeded 16 KiB".to_string(),
                ));
            }
        }
        let header_str = String::from_utf8_lossy(&header_buf);
        let mut sec_key: Option<String> = None;
        for line in header_str.lines().skip(1) {
            if let Some((k, v)) = line.split_once(':')
                && k.trim().eq_ignore_ascii_case("sec-websocket-key")
            {
                sec_key = Some(v.trim().to_string());
            }
        }
        let sec_key = sec_key.ok_or_else(|| {
            WsClientError::WebSocketProtocol("missing Sec-WebSocket-Key header".to_string())
        })?;
        let accept_val = rfc6455_sec_websocket_accept(&sec_key);
        let response = format!(
            "HTTP/1.1 101 Switching Protocols\r\n\
             Upgrade: websocket\r\n\
             Connection: Upgrade\r\n\
             Sec-WebSocket-Accept: {accept_val}\r\n\r\n"
        );
        stream.write_all(response.as_bytes()).await?;
        stream.flush().await?;

        let (mut reader, writer) = tokio::io::split(stream);
        let writer = Arc::new(Mutex::new(writer));
        let (outbound_tx, mut outbound_rx) = mpsc::channel::<String>(256);
        let (inbound_tx, inbound_rx) = mpsc::channel::<String>(256);

        let writer_for_out = Arc::clone(&writer);
        tokio::spawn(async move {
            while let Some(text) = outbound_rx.recv().await {
                let frame = encode_rfc6455_frame(0x01, text.as_bytes(), false);
                let mut guard = writer_for_out.lock().await;
                if guard.write_all(&frame).await.is_err() || guard.flush().await.is_err() {
                    break;
                }
            }
        });

        tokio::spawn(async move {
            while let Ok((fin, opcode, payload)) = read_rfc6455_frame(&mut reader).await {
                if opcode == 0x01 && fin {
                    if let Ok(text) = String::from_utf8(payload)
                        && inbound_tx.send(text).await.is_err()
                    {
                        break;
                    }
                } else if opcode == 0x08 {
                    break;
                }
            }
        });

        Ok(WsServerChannelEndpoint {
            inbound_rx,
            outbound_tx,
        })
    }
}

/// Computes the RFC 6455 `Sec-WebSocket-Accept` header value for a given `Sec-WebSocket-Key`.
#[must_use]
pub fn rfc6455_sec_websocket_accept(sec_websocket_key: &str) -> String {
    const GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
    let mut input = Vec::with_capacity(sec_websocket_key.len() + GUID.len());
    input.extend_from_slice(sec_websocket_key.trim().as_bytes());
    input.extend_from_slice(GUID.as_bytes());
    let digest = sha1_digest(&input);
    base64::engine::general_purpose::STANDARD.encode(digest)
}

fn sha1_digest(data: &[u8]) -> [u8; 20] {
    let mut h0: u32 = 0x6745_2301;
    let mut h1: u32 = 0xEFCD_AB89;
    let mut h2: u32 = 0x98BA_DCFE;
    let mut h3: u32 = 0x1032_5476;
    let mut h4: u32 = 0xC3D2_E1F0;

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity(data.len() + 72);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in padded.as_chunks::<64>().0 {
        let mut w = [0u32; 80];
        for (i, word) in chunk.as_chunks::<4>().0.iter().enumerate() {
            w[i] = u32::from_be_bytes(*word);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }

        let mut a = h0;
        let mut b = h1;
        let mut c = h2;
        let mut d = h3;
        let mut e = h4;

        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = if i < 20 {
                ((b & c) | ((!b) & d), 0x5A82_7999)
            } else if i < 40 {
                (b ^ c ^ d, 0x6ED9_EBA1)
            } else if i < 60 {
                ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC)
            } else {
                (b ^ c ^ d, 0xCA62_C1D6)
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }

        h0 = h0.wrapping_add(a);
        h1 = h1.wrapping_add(b);
        h2 = h2.wrapping_add(c);
        h3 = h3.wrapping_add(d);
        h4 = h4.wrapping_add(e);
    }

    let mut out = [0u8; 20];
    out[0..4].copy_from_slice(&h0.to_be_bytes());
    out[4..8].copy_from_slice(&h1.to_be_bytes());
    out[8..12].copy_from_slice(&h2.to_be_bytes());
    out[12..16].copy_from_slice(&h3.to_be_bytes());
    out[16..20].copy_from_slice(&h4.to_be_bytes());
    out
}

fn parse_ws_url(url: &str) -> Result<(String, String), WsClientError> {
    let stripped = url
        .strip_prefix("ws://")
        .or_else(|| url.strip_prefix("wss://"))
        .unwrap_or(url);
    if stripped.is_empty() {
        return Err(WsClientError::WebSocketProtocol(
            "empty WebSocket URL".to_string(),
        ));
    }
    let (host_port, path) = match stripped.find('/') {
        Some(idx) => (&stripped[..idx], &stripped[idx..]),
        None => (stripped, "/ws"),
    };
    let host_port = if host_port.contains(':') {
        host_port.to_string()
    } else {
        format!("{host_port}:{DEFAULT_MATTER_SERVER_PORT}")
    };
    Ok((host_port, path.to_string()))
}

fn encode_rfc6455_frame(opcode: u8, payload: &[u8], masked: bool) -> Vec<u8> {
    let mask_key: [u8; 4] = [0x37, 0xfa, 0x21, 0x3d];
    let mask_bit = if masked { 0x80 } else { 0x00 };
    let len = payload.len();
    let mut frame = Vec::with_capacity(14 + len);
    frame.push(0x80 | (opcode & 0x0f));
    if len < 126 {
        frame.push(mask_bit | (len as u8));
    } else if len <= usize::from(u16::MAX) {
        frame.push(mask_bit | 126);
        frame.extend_from_slice(&(len as u16).to_be_bytes());
    } else {
        frame.push(mask_bit | 127);
        frame.extend_from_slice(&(len as u64).to_be_bytes());
    }
    if masked {
        frame.extend_from_slice(&mask_key);
        for (i, &b) in payload.iter().enumerate() {
            frame.push(b ^ mask_key[i & 3]);
        }
    } else {
        frame.extend_from_slice(payload);
    }
    frame
}

async fn read_rfc6455_frame<R: AsyncRead + Unpin>(
    reader: &mut R,
) -> Result<(bool, u8, Vec<u8>), WsClientError> {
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
            WsClientError::WebSocketProtocol("WebSocket frame length overflow".to_string())
        })?;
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

type PendingMap = HashMap<String, oneshot::Sender<Result<serde_json::Value, ErrorResultMessage>>>;

/// Async WebSocket client for the Matter Controller Server (`/ws`).
#[derive(Clone)]
pub struct MatterWsClient {
    server_info: Arc<std::sync::RwLock<ServerInfoMessage>>,
    outbound_tx: mpsc::Sender<String>,
    pending: Arc<Mutex<PendingMap>>,
    event_tx: broadcast::Sender<EventMessage>,
    next_message_id: Arc<AtomicU64>,
}

impl MatterWsClient {
    /// Connects to a `ws://host:port/ws` (or `unix:///path/to/socket`) endpoint and awaits
    /// the initial `ServerInfoMessage` greeting.
    pub async fn connect(url: &str) -> Result<Self, WsClientError> {
        #[cfg(unix)]
        if let Some(unix_path) = url.strip_prefix("unix://") {
            return Self::connect_unix(unix_path).await;
        }
        let transport = WsClientTransport::connect_tcp(url).await?;
        Self::connect_with_transport(transport).await
    }

    /// Connects to a Unix domain socket at `socket_path` (requesting `/ws`) and awaits
    /// the initial `ServerInfoMessage` greeting.
    #[cfg(unix)]
    pub async fn connect_unix(socket_path: impl AsRef<Path>) -> Result<Self, WsClientError> {
        let transport = WsClientTransport::connect_unix(socket_path, "/ws").await?;
        Self::connect_with_transport(transport).await
    }

    /// Initializes a `MatterWsClient` over a connected `WsClientTransport`, reading and
    /// validating the initial `ServerInfoMessage` greeting before spawning the demux loop.
    pub async fn connect_with_transport(
        mut transport: WsClientTransport,
    ) -> Result<Self, WsClientError> {
        let first_frame = transport
            .inbound_rx
            .recv()
            .await
            .ok_or(WsClientError::ConnectionClosed)?;
        let initial_info: ServerInfoMessage = serde_json::from_str(&first_frame)?;

        let server_info = Arc::new(std::sync::RwLock::new(initial_info));
        let pending: Arc<Mutex<PendingMap>> = Arc::new(Mutex::new(HashMap::new()));
        let (event_tx, _) = broadcast::channel(512);

        let info_clone = Arc::clone(&server_info);
        let pending_clone = Arc::clone(&pending);
        let event_tx_clone = event_tx.clone();
        let mut inbound_rx = transport.inbound_rx;

        tokio::spawn(async move {
            while let Some(raw_frame) = inbound_rx.recv().await {
                if let Ok(event_msg) = serde_json::from_str::<EventMessage>(&raw_frame) {
                    if event_msg.event == EventName::ServerInfoUpdated
                        && let Ok(updated_info) =
                            serde_json::from_value::<ServerInfoMessage>(event_msg.data.clone())
                    {
                        let mut guard = info_clone
                            .write()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        *guard = updated_info;
                    }
                    event_tx_clone.send(event_msg).ok();
                    continue;
                }

                if let Ok(result_msg) = serde_json::from_str::<WsResultMessage>(&raw_frame) {
                    let mut map = pending_clone.lock().await;
                    match result_msg {
                        WsResultMessage::Success(success) => {
                            if let Some(tx) = map.remove(&success.message_id) {
                                tx.send(Ok(success.result)).ok();
                            }
                        }
                        WsResultMessage::Error(err) => {
                            if let Some(tx) = map.remove(&err.message_id) {
                                tx.send(Err(err)).ok();
                            }
                        }
                    }
                }
            }
            let mut map = pending_clone.lock().await;
            map.clear();
        });

        Ok(Self {
            server_info,
            outbound_tx: transport.outbound_tx,
            pending,
            event_tx,
            next_message_id: Arc::new(AtomicU64::new(1)),
        })
    }

    /// Returns the most recently received `ServerInfoMessage` (initial greeting or latest `server_info_updated`).
    #[must_use]
    pub fn server_info(&self) -> ServerInfoMessage {
        self.server_info
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// Subscribes to asynchronous `EventMessage` notifications from the server.
    #[must_use]
    pub fn subscribe_events(&self) -> broadcast::Receiver<EventMessage> {
        self.event_tx.subscribe()
    }

    /// Sends a command with an auto-generated `message_id` and awaits the correlated response.
    pub async fn send_command(
        &self,
        command: ApiCommand,
        args: Option<serde_json::Value>,
    ) -> Result<serde_json::Value, WsClientError> {
        let id = self.next_message_id.fetch_add(1, Ordering::Relaxed);
        self.send_command_with_id(id.to_string(), command, args)
            .await
    }

    /// Sends a command with an explicit `message_id` and awaits the correlated response.
    pub async fn send_command_with_id(
        &self,
        message_id: impl Into<String>,
        command: ApiCommand,
        args: Option<serde_json::Value>,
    ) -> Result<serde_json::Value, WsClientError> {
        let cmd_msg = CommandMessage::try_new(message_id, command, args)?;
        let msg_id = cmd_msg.message_id.clone();
        let payload = serde_json::to_string(&cmd_msg)?;

        let (tx, rx) = oneshot::channel();
        {
            let mut map = self.pending.lock().await;
            map.insert(msg_id.clone(), tx);
        }

        if self.outbound_tx.send(payload).await.is_err() {
            let mut map = self.pending.lock().await;
            map.remove(&msg_id);
            return Err(WsClientError::ConnectionClosed);
        }

        match rx.await {
            Ok(Ok(val)) => Ok(val),
            Ok(Err(err_msg)) => Err(WsClientError::ServerError(err_msg)),
            Err(_) => Err(WsClientError::ConnectionClosed),
        }
    }

    /// Invokes `start_listening` and returns the initial `Vec<MatterNodeData>` snapshot.
    pub async fn start_listening(&self) -> Result<Vec<MatterNodeData>, WsClientError> {
        let val = self.send_command(ApiCommand::StartListening, None).await?;
        Ok(serde_json::from_value(val)?)
    }

    /// Invokes `server_info` and returns the refreshed `ServerInfoMessage`.
    pub async fn fetch_server_info(&self) -> Result<ServerInfoMessage, WsClientError> {
        let val = self.send_command(ApiCommand::ServerInfo, None).await?;
        let info: ServerInfoMessage = serde_json::from_value(val)?;
        {
            let mut guard = self
                .server_info
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            *guard = info.clone();
        }
        Ok(info)
    }

    /// Invokes `get_nodes` and returns the node list.
    pub async fn get_nodes(
        &self,
        only_available: Option<bool>,
    ) -> Result<Vec<MatterNodeData>, WsClientError> {
        let args = only_available.map(|flag| serde_json::json!({ "only_available": flag }));
        let val = self.send_command(ApiCommand::GetNodes, args).await?;
        Ok(serde_json::from_value(val)?)
    }

    /// Invokes `get_node` for `node_id`.
    pub async fn get_node(&self, node_id: u64) -> Result<MatterNodeData, WsClientError> {
        let val = self
            .send_command(
                ApiCommand::GetNode,
                Some(serde_json::json!({ "node_id": node_id })),
            )
            .await?;
        Ok(serde_json::from_value(val)?)
    }
}
