//! Bidirectional Matter 1.6 TLV and JSON codec registry (`ClusterCodecRegistry`).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::time::{SystemTime, UNIX_EPOCH};

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use rs_matter_controller::clusters::EndpointTree;
use rs_matter_controller::rs_matter::tlv::TlvValue;
use rs_matter_controller::subscription::OwnedTlv;
use rs_matter_ws_client::{AttributePath, AttributesData, EndpointParentsData, ServerErrorCode};

use crate::custom_clusters::{
    ClusterFieldSchema, ClusterFieldType, CustomAttributeDef, CustomClusterSchema,
    CustomCommandDef, CustomEventDef, all_custom_cluster_schemas,
    camera_av_stream_management_cluster, chime_cluster, custom_cluster_extensions,
    normalize_cluster_identifier, webrtc_transport_provider_cluster,
    webrtc_transport_requestor_cluster,
};

mod float;

use float::FloatWidth;
pub(crate) use float::tlv_float_element_to_tlv_value;

/// Seconds between the Unix epoch (`1970-01-01T00:00:00Z`) and the Matter epoch
/// (`2000-01-01T00:00:00Z`): add it to a served `epoch-s` value to get Unix time. The
/// [`ClusterCodecRegistry`] serves and accepts `epoch-s` values as raw Matter epoch and never
/// applies it.
pub const MATTER_EPOCH_OFFSET_S: i64 = 946_684_800;

/// Microseconds between the Unix epoch (`1970-01-01T00:00:00Z`) and the Matter epoch
/// (`2000-01-01T00:00:00Z`): add it to a served `epoch-us` value to get Unix time. The
/// [`ClusterCodecRegistry`] serves and accepts `epoch-us` values as raw Matter epoch and never
/// applies it.
pub const MATTER_EPOCH_OFFSET_US: i64 = 946_684_800_000_000;

/// Global Matter attribute ID for `GeneratedCommandList` (`0xFFF8` = `65528`).
pub const GLOBAL_ATTR_GENERATED_COMMAND_LIST: u32 = 0xFFF8;
/// Global Matter attribute ID for `AcceptedCommandList` (`0xFFF9` = `65529`).
pub const GLOBAL_ATTR_ACCEPTED_COMMAND_LIST: u32 = 0xFFF9;
/// Global Matter attribute ID for `EventList` (`0xFFFA` = `65530`).
pub const GLOBAL_ATTR_EVENT_LIST: u32 = 0xFFFA;
/// Global Matter attribute ID for `AttributeList` (`0xFFFB` = `65531`).
pub const GLOBAL_ATTR_ATTRIBUTE_LIST: u32 = 0xFFFB;
/// Global Matter attribute ID for `FeatureMap` (`0xFFFC` = `65532`).
pub const GLOBAL_ATTR_FEATURE_MAP: u32 = 0xFFFC;
/// Global Matter attribute ID for `ClusterRevision` (`0xFFFD` = `65533`).
pub const GLOBAL_ATTR_CLUSTER_REVISION: u32 = 0xFFFD;

/// Explicit `(cluster_name_or_wildcard, property_name, wire_name)` overrides matching
/// `@matter-server/ws-client` `FIELD_NAME_OVERRIDES` (`wire-naming.ts`).
///
/// When `wire_name != property_name`, outgoing name-based JSON objects emit both keys so
/// Python CHIP clients and `matter.js` camelCase clients both find their expected field key.
pub const FIELD_NAME_OVERRIDES: &[(&str, &str, &str)] = &[
    ("*", "vendorId", "vendorID"),
    ("*", "productId", "productID"),
    ("*", "nodeId", "nodeID"),
    ("*", "fabricId", "fabricID"),
    ("*", "endpointId", "endpointID"),
    ("*", "clusterId", "clusterID"),
    ("*", "attributeId", "attributeID"),
    ("*", "eventId", "eventID"),
    ("*", "commandId", "commandID"),
    ("*", "groupId", "groupID"),
    ("*", "sceneId", "sceneID"),
    ("*", "deviceTypeId", "deviceTypeID"),
    ("*", "networkId", "networkID"),
    ("*", "groupKeySetId", "groupKeySetID"),
    ("*", "checkInNodeId", "checkInNodeID"),
    ("*", "providerNodeId", "providerNodeID"),
    ("*", "peerNodeId", "peerNodeID"),
    ("*", "peerEndpointId", "peerEndpointID"),
    ("*", "originatingEndpointId", "originatingEndpointID"),
    ("*", "webRtcSessionId", "webRTCSessionID"),
    ("*", "videoStreamId", "videoStreamID"),
    ("*", "audioStreamId", "audioStreamID"),
    ("*", "snapshotStreamId", "snapshotStreamID"),
    ("*", "zoneId", "zoneID"),
    ("*", "targetId", "targetID"),
    ("*", "effectId", "effectID"),
    ("*", "customId", "customID"),
    ("*", "presetId", "presetID"),
    ("*", "chimeId", "chimeID"),
    ("*", "partitionId", "partitionID"),
    ("*", "panId", "panID"),
    ("*", "extendedPanId", "extendedPanID"),
    ("*", "routerId", "routerID"),
    ("*", "uniqueId", "uniqueID"),
    ("*", "adminVendorId", "adminVendorID"),
    ("*", "utcTime", "UTCTime"),
    ("*", "dstOffset", "DSTOffset"),
    ("*", "dstOffsetRequired", "DSTOffsetRequired"),
    ("*", "dstOffsetActive", "DSTOffsetActive"),
    ("*", "dstOffsetListMaxSize", "DSTOffsetListMaxSize"),
    ("*", "defaultNtp", "defaultNTP"),
    ("*", "ntpServerAvailable", "NTPServerAvailable"),
    ("*", "supportsDnsResolve", "supportsDNSResolve"),
    ("*", "iceServers", "ICEServers"),
    ("*", "iceCandidates", "ICECandidates"),
    ("*", "iceTransportPolicy", "ICETransportPolicy"),
    ("*", "sdpMid", "SDPMid"),
    ("*", "sdpMLineIndex", "SDPMLineIndex"),
    ("*", "caid", "CAID"),
    ("*", "osdEnabled", "OSDEnabled"),
    ("*", "hdrModeEnabled", "HDRModeEnabled"),
    ("*", "pinCode", "PINCode"),
    ("*", "rfidCode", "RFIDCode"),
    ("*", "csrNonce", "CSRNonce"),
    ("*", "nocsrElements", "NOCSRElements"),
    ("*", "nocValue", "NOCValue"),
    ("*", "icacValue", "ICACValue"),
    ("*", "ipkValue", "IPKValue"),
    ("*", "icdCounter", "ICDCounter"),
    ("*", "productUrl", "productURL"),
    ("*", "releaseNotesUrl", "releaseNotesURL"),
    ("*", "hardwareAddress", "hardwareAddress"),
    ("*", "iPv4Addresses", "IPv4Addresses"),
    ("*", "iPv6Addresses", "IPv6Addresses"),
    (
        "*",
        "offPremiseServicesReachableIPv4",
        "offPremiseServicesReachableIPv4",
    ),
    (
        "*",
        "offPremiseServicesReachableIPv6",
        "offPremiseServicesReachableIPv6",
    ),
    ("*", "rloc16", "rloc16"),
    ("*", "bssid", "bssid"),
    ("*", "rssi", "rssi"),
    ("OperationalCredentials", "noc", "noc"),
    ("OperationalCredentials", "icac", "icac"),
    ("OperationalCredentials", "adminVendorId", "adminVendorId"),
    ("TimeSynchronization", "utcTime", "UTCTime"),
    ("TimeSynchronization", "dstOffset", "DSTOffset"),
    (
        "TimeSynchronization",
        "dstOffsetRequired",
        "DSTOffsetRequired",
    ),
    ("DoorLock", "pinCode", "PINCode"),
    (
        "WebRTCTransportProvider",
        "webRtcSessionId",
        "webRTCSessionID",
    ),
    ("WebRTCTransportProvider", "videoStreamId", "videoStreamID"),
    ("WebRTCTransportProvider", "audioStreamId", "audioStreamID"),
    (
        "WebRTCTransportProvider",
        "originatingEndpointId",
        "originatingEndpointID",
    ),
    ("WebRTCTransportProvider", "iceServers", "ICEServers"),
    ("WebRTCTransportProvider", "iceCandidates", "ICECandidates"),
    (
        "WebRTCTransportProvider",
        "iceTransportPolicy",
        "ICETransportPolicy",
    ),
    ("CameraAVStreamManagement", "videoStreamId", "videoStreamID"),
    ("CameraAVStreamManagement", "audioStreamId", "audioStreamID"),
    (
        "CameraAVStreamManagement",
        "snapshotStreamId",
        "snapshotStreamID",
    ),
    ("CameraAVStreamManagement", "osdEnabled", "OSDEnabled"),
];

/// Errors produced by [`ClusterCodecRegistry`] and attribute path helpers (`CODING_STANDARDS.md`).
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum CodecError {
    /// Cluster ID is not registered in [`ClusterCodecRegistry`].
    #[error("unknown cluster ID: {cluster_id} (0x{cluster_id:08x})")]
    UnknownCluster { cluster_id: u32 },

    /// Cluster name is not registered in [`ClusterCodecRegistry`].
    #[error("unknown cluster name: `{cluster_name}`")]
    UnknownClusterName { cluster_name: String },

    /// Attribute ID is not registered on the given cluster.
    #[error(
        "unknown attribute {attribute_id} (0x{attribute_id:08x}) on cluster {cluster_id} (0x{cluster_id:08x})"
    )]
    UnknownAttribute { cluster_id: u32, attribute_id: u32 },

    /// Command name is not registered on the given cluster.
    #[error("unknown command `{command_name}` on cluster {cluster_id} (0x{cluster_id:08x})")]
    UnknownCommand {
        cluster_id: u32,
        command_name: String,
    },

    /// Command ID is not registered on the given cluster.
    #[error(
        "unknown command ID {command_id} (0x{command_id:08x}) on cluster {cluster_id} (0x{cluster_id:08x})"
    )]
    UnknownCommandId { cluster_id: u32, command_id: u32 },

    /// Event ID is not registered on the given cluster.
    #[error(
        "unknown event ID {event_id} (0x{event_id:08x}) on cluster {cluster_id} (0x{cluster_id:08x})"
    )]
    UnknownEvent { cluster_id: u32, event_id: u32 },

    /// Attribute is read-only and cannot be written.
    #[error("attribute {attribute_id} on cluster {cluster_id} is read-only")]
    ReadOnlyAttribute { cluster_id: u32, attribute_id: u32 },

    /// Malformed or invalid Attribute Path string.
    #[error("invalid attribute path: {0}")]
    InvalidAttributePath(String),

    /// JSON value type does not match the expected Matter field type.
    #[error("type mismatch: expected {expected}, got {actual}")]
    TypeMismatch { expected: String, actual: String },

    /// Numeric or length value is outside the allowed Matter bounds.
    #[error("value out of range for `{field}`: {details}")]
    OutOfRange { field: String, details: String },

    /// Invalid base64 or `"hex:<hex>"` byte string.
    #[error("invalid byte string encoding: {0}")]
    InvalidByteEncoding(String),

    /// Object key of a value without a schema that is not the decimal text of a context tag
    /// (`"0"` to `"255"`, without sign or leading zero), so no struct member can carry it.
    #[error(
        "struct key `{key}` is not a context tag: a value without a schema takes only the decimal text of a tag, from `0` to `255`"
    )]
    InvalidStructKey { key: String },

    /// Missing required struct or command payload field.
    #[error("missing required field `{field}` (tag {tag})")]
    MissingRequiredField { field: String, tag: u8 },

    /// Matter TLV encoding failure.
    #[error("TLV encode error: {0}")]
    TlvEncode(String),

    /// Matter TLV decoding failure.
    #[error("TLV decode error: {0}")]
    TlvDecode(String),

    /// Invalid [`ClusterCodecRegistrySnapshot`] invariant.
    #[error("invalid ClusterCodecRegistrySnapshot: {0}")]
    InvalidSnapshot(String),
}

impl CodecError {
    /// Return the corresponding WebSocket [`ServerErrorCode`].
    #[must_use]
    pub const fn server_error_code(&self) -> ServerErrorCode {
        match self {
            Self::UnknownCommand { .. } | Self::UnknownCommandId { .. } => {
                ServerErrorCode::InvalidCommand
            }
            Self::UnknownCluster { .. }
            | Self::UnknownClusterName { .. }
            | Self::UnknownAttribute { .. }
            | Self::UnknownEvent { .. }
            | Self::ReadOnlyAttribute { .. }
            | Self::InvalidAttributePath(_)
            | Self::TypeMismatch { .. }
            | Self::OutOfRange { .. }
            | Self::InvalidByteEncoding(_)
            | Self::InvalidStructKey { .. }
            | Self::MissingRequiredField { .. }
            | Self::InvalidSnapshot(_) => ServerErrorCode::InvalidArguments,
            Self::TlvEncode(_) | Self::TlvDecode(_) => ServerErrorCode::SDKStackError,
        }
    }
}

/// Normalize a field, command, or cluster name for case- and separator-insensitive matching.
#[must_use]
pub fn canonical_key(raw: &str) -> String {
    normalize_cluster_identifier(raw)
}

/// Convert a raw Matter field name (`snake_case`, `PascalCase`, or acronym-heavy name) into
/// standard `matter.js` lowerCamelCase `property_name` (e.g. `"VendorID"` -> `"vendorId"`,
/// `"WebRTCSessionID"` -> `"webRtcSessionId"`, `"UTCTime"` -> `"utcTime"`).
#[must_use]
pub fn matter_name_to_property_field(raw_name: &str) -> String {
    let trimmed = raw_name.trim();
    if trimmed.is_empty() {
        return String::new();
    }

    let words = split_identifier_words(trimmed);
    if words.is_empty() {
        return trimmed.to_ascii_lowercase();
    }

    let mut out = String::with_capacity(trimmed.len());
    for (idx, word) in words.iter().enumerate() {
        let lower = word.to_ascii_lowercase();
        if idx == 0 {
            out.push_str(&lower);
        } else {
            let mut chars = lower.chars();
            if let Some(first) = chars.next() {
                out.push(first.to_ascii_uppercase());
                for ch in chars {
                    out.push(ch);
                }
            }
        }
    }
    out
}

/// Convert a raw Matter field name into its acronym-preserving wire field name using
/// [`FIELD_NAME_OVERRIDES`] and CHIP acronym rules.
#[must_use]
pub fn matter_name_to_wire_field(raw_name: &str, cluster_name: Option<&str>) -> String {
    let prop_name = matter_name_to_property_field(raw_name);
    let canon_prop = canonical_key(&prop_name);

    if let Some(cl_name) = cluster_name {
        let canon_cl = canonical_key(cl_name);
        let canon_cl_stripped = canon_cl.strip_suffix("cluster").unwrap_or(&canon_cl);
        for &(ovr_cluster, ovr_prop, ovr_wire) in FIELD_NAME_OVERRIDES {
            if ovr_cluster != "*" {
                let ovr_cl_canon = canonical_key(ovr_cluster);
                let ovr_cl_stripped = ovr_cl_canon
                    .strip_suffix("cluster")
                    .unwrap_or(&ovr_cl_canon);
                if (ovr_cl_canon == canon_cl || ovr_cl_stripped == canon_cl_stripped)
                    && canonical_key(ovr_prop) == canon_prop
                {
                    return ovr_wire.to_string();
                }
            }
        }
    }

    for &(ovr_cluster, ovr_prop, ovr_wire) in FIELD_NAME_OVERRIDES {
        if ovr_cluster == "*" && canonical_key(ovr_prop) == canon_prop {
            return ovr_wire.to_string();
        }
    }

    // Apply acronym-preserving camelCase for non-initial words such as `Id` -> `ID`, `Url` -> `URL`, `Uri` -> `URI`.
    let words = split_identifier_words(raw_name.trim());
    if words.len() <= 1 {
        return prop_name;
    }

    let mut out = String::with_capacity(raw_name.len());
    for (idx, word) in words.iter().enumerate() {
        let lower = word.to_ascii_lowercase();
        if idx == 0 {
            out.push_str(&lower);
        } else if matches!(
            lower.as_str(),
            "id" | "url"
                | "uri"
                | "utc"
                | "dst"
                | "ice"
                | "sdp"
                | "osd"
                | "hdr"
                | "pin"
                | "csr"
                | "noc"
                | "icac"
                | "rcac"
                | "ipk"
                | "acl"
                | "icd"
                | "ota"
                | "dns"
                | "ntp"
                | "rtc"
        ) {
            out.push_str(&lower.to_ascii_uppercase());
        } else if lower == "ids" {
            out.push_str("IDs");
        } else if lower == "urls" {
            out.push_str("URLs");
        } else if lower == "uris" {
            out.push_str("URIs");
        } else {
            let mut chars = lower.chars();
            if let Some(first) = chars.next() {
                out.push(first.to_ascii_uppercase());
                for ch in chars {
                    out.push(ch);
                }
            }
        }
    }
    out
}

fn split_identifier_words(input: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut current = String::new();
    let chars: Vec<char> = input.chars().collect();

    for i in 0..chars.len() {
        let ch = chars[i];
        if !ch.is_ascii_alphanumeric() {
            if !current.is_empty() {
                words.push(std::mem::take(&mut current));
            }
            continue;
        }

        if ch.is_ascii_uppercase() && !current.is_empty() {
            let prev = chars[i - 1];
            let next_is_lower = chars.get(i + 1).is_some_and(|n| n.is_ascii_lowercase());
            let prev_is_lower_or_digit = prev.is_ascii_lowercase() || prev.is_ascii_digit();
            let prev_is_upper = prev.is_ascii_uppercase();

            // Keep `WebRTC` split into `Web` + `RTC` and `IPv4` / `IPv6` split cleanly.
            if prev_is_lower_or_digit || (prev_is_upper && next_is_lower) {
                words.push(std::mem::take(&mut current));
            }
        }
        current.push(ch);
    }

    if !current.is_empty() {
        words.push(current);
    }
    words
}

// ============================================================================
// Diagnostic Snapshot (`ClusterCodecRegistrySnapshot`)
// ============================================================================

/// Point-in-time diagnostic snapshot of [`ClusterCodecRegistry`] (`CODING_STANDARDS.md`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    try_from = "RawClusterCodecRegistrySnapshot",
    into = "RawClusterCodecRegistrySnapshot"
)]
pub struct ClusterCodecRegistrySnapshot {
    pub standard_cluster_count: usize,
    pub custom_cluster_count: usize,
    pub total_cluster_count: usize,
    pub total_attribute_count: usize,
    pub total_command_count: usize,
    pub total_event_count: usize,
    pub standard_cluster_ids: Vec<u32>,
    pub custom_cluster_ids: Vec<u32>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawClusterCodecRegistrySnapshot {
    standard_cluster_count: usize,
    custom_cluster_count: usize,
    total_cluster_count: usize,
    total_attribute_count: usize,
    total_command_count: usize,
    total_event_count: usize,
    standard_cluster_ids: Vec<u32>,
    custom_cluster_ids: Vec<u32>,
}

impl ClusterCodecRegistrySnapshot {
    /// Validate structural invariants on [`ClusterCodecRegistrySnapshot`].
    pub fn validate(&self) -> Result<(), CodecError> {
        if self.standard_cluster_count != self.standard_cluster_ids.len() {
            return Err(CodecError::InvalidSnapshot(format!(
                "standard_cluster_count ({}) does not match standard_cluster_ids.len() ({})",
                self.standard_cluster_count,
                self.standard_cluster_ids.len()
            )));
        }
        if self.custom_cluster_count != self.custom_cluster_ids.len() {
            return Err(CodecError::InvalidSnapshot(format!(
                "custom_cluster_count ({}) does not match custom_cluster_ids.len() ({})",
                self.custom_cluster_count,
                self.custom_cluster_ids.len()
            )));
        }
        if self.total_cluster_count != self.standard_cluster_count + self.custom_cluster_count {
            return Err(CodecError::InvalidSnapshot(format!(
                "total_cluster_count ({}) != standard_cluster_count ({}) + custom_cluster_count ({})",
                self.total_cluster_count, self.standard_cluster_count, self.custom_cluster_count
            )));
        }
        if self.total_cluster_count == 0 {
            return Err(CodecError::InvalidSnapshot(
                "total_cluster_count must be > 0".to_string(),
            ));
        }
        for window in self.standard_cluster_ids.windows(2) {
            if window[0] >= window[1] {
                return Err(CodecError::InvalidSnapshot(
                    "standard_cluster_ids must be strictly sorted in ascending order".to_string(),
                ));
            }
        }
        for window in self.custom_cluster_ids.windows(2) {
            if window[0] >= window[1] {
                return Err(CodecError::InvalidSnapshot(
                    "custom_cluster_ids must be strictly sorted in ascending order".to_string(),
                ));
            }
        }
        Ok(())
    }
}

impl TryFrom<RawClusterCodecRegistrySnapshot> for ClusterCodecRegistrySnapshot {
    type Error = CodecError;

    fn try_from(raw: RawClusterCodecRegistrySnapshot) -> Result<Self, Self::Error> {
        let snap = Self {
            standard_cluster_count: raw.standard_cluster_count,
            custom_cluster_count: raw.custom_cluster_count,
            total_cluster_count: raw.total_cluster_count,
            total_attribute_count: raw.total_attribute_count,
            total_command_count: raw.total_command_count,
            total_event_count: raw.total_event_count,
            standard_cluster_ids: raw.standard_cluster_ids,
            custom_cluster_ids: raw.custom_cluster_ids,
        };
        snap.validate()?;
        Ok(snap)
    }
}

impl From<ClusterCodecRegistrySnapshot> for RawClusterCodecRegistrySnapshot {
    fn from(snap: ClusterCodecRegistrySnapshot) -> Self {
        Self {
            standard_cluster_count: snap.standard_cluster_count,
            custom_cluster_count: snap.custom_cluster_count,
            total_cluster_count: snap.total_cluster_count,
            total_attribute_count: snap.total_attribute_count,
            total_command_count: snap.total_command_count,
            total_event_count: snap.total_event_count,
            standard_cluster_ids: snap.standard_cluster_ids,
            custom_cluster_ids: snap.custom_cluster_ids,
        }
    }
}

// ============================================================================
// ClusterCodecRegistry
// ============================================================================

/// Server-side schema catalog that translates between `rs-matter-controller` TLV payloads
/// (`OwnedTlv` and `TlvValue`) and the Open Home Foundation JSON wire format (`GLOSSARY.md`).
#[derive(Debug, Clone)]
pub struct ClusterCodecRegistry {
    clusters_by_id: BTreeMap<u32, CustomClusterSchema>,
    clusters_by_name: HashMap<String, u32>,
    global_attributes: Vec<CustomAttributeDef>,
}

impl Default for ClusterCodecRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl ClusterCodecRegistry {
    /// Construct a new [`ClusterCodecRegistry`] populated with all standard Matter 1.6 clusters,
    /// all custom vendor/draft clusters, and all standard cluster extensions.
    #[must_use]
    pub fn new() -> Self {
        let mut registry = Self {
            clusters_by_id: BTreeMap::new(),
            clusters_by_name: HashMap::new(),
            global_attributes: global_cluster_attributes(),
        };

        for schema in standard_cluster_schemas() {
            registry.register_cluster(schema);
        }
        for schema in all_custom_cluster_schemas() {
            registry.register_cluster(schema);
        }
        for extension in custom_cluster_extensions() {
            registry.register_extension(extension);
        }

        registry
    }

    /// Register or replace a cluster schema in this registry.
    pub fn register_cluster(&mut self, mut schema: CustomClusterSchema) {
        for global_attr in &self.global_attributes {
            if !schema.attributes.iter().any(|a| a.id == global_attr.id) {
                schema.attributes.push(global_attr.clone());
            }
        }

        let id = schema.id;
        let primary_key = canonical_key(&schema.name);
        if !primary_key.is_empty() {
            self.clusters_by_name.insert(primary_key.clone(), id);
            if let Some(stripped) = primary_key.strip_suffix("cluster")
                && !stripped.is_empty()
            {
                self.clusters_by_name.insert(stripped.to_string(), id);
            }
        }
        for alias in &schema.aliases {
            let alias_key = canonical_key(alias);
            if !alias_key.is_empty() {
                self.clusters_by_name.insert(alias_key.clone(), id);
                if let Some(stripped) = alias_key.strip_suffix("cluster")
                    && !stripped.is_empty()
                {
                    self.clusters_by_name.insert(stripped.to_string(), id);
                }
            }
        }

        self.clusters_by_id.insert(id, schema);
    }

    /// Merge a vendor cluster extension into an existing cluster schema (or register it if absent).
    pub fn register_extension(&mut self, extension: CustomClusterSchema) {
        let id = extension.id;
        if let Some(existing) = self.clusters_by_id.get_mut(&id) {
            existing.merge_extension(&extension);
            for alias in &extension.aliases {
                let key = canonical_key(alias);
                if !key.is_empty() {
                    self.clusters_by_name.insert(key, id);
                }
            }
            let ext_name_key = canonical_key(&extension.name);
            if !ext_name_key.is_empty() {
                self.clusters_by_name.insert(ext_name_key, id);
            }
        } else {
            self.register_cluster(extension);
        }
    }

    /// Look up a cluster schema by numeric `cluster_id`.
    #[must_use]
    pub fn cluster(&self, cluster_id: u32) -> Option<&CustomClusterSchema> {
        self.clusters_by_id.get(&cluster_id)
    }

    /// Look up a cluster schema by name (case- and separator-insensitive).
    #[must_use]
    pub fn cluster_by_name(&self, name: &str) -> Option<&CustomClusterSchema> {
        let id = self.cluster_id_by_name(name)?;
        self.clusters_by_id.get(&id)
    }

    /// Resolve a cluster name (or decimal/hex string) to its numeric `cluster_id`.
    #[must_use]
    pub fn cluster_id_by_name(&self, name: &str) -> Option<u32> {
        let trimmed = name.trim();
        if let Ok(id) = trimmed.parse::<u32>()
            && self.clusters_by_id.contains_key(&id)
        {
            return Some(id);
        }
        if let Some(hex_part) = trimmed
            .strip_prefix("0x")
            .or_else(|| trimmed.strip_prefix("0X"))
            && let Ok(id) = u32::from_str_radix(hex_part, 16)
            && self.clusters_by_id.contains_key(&id)
        {
            return Some(id);
        }
        let key = canonical_key(trimmed);
        self.clusters_by_name.get(&key).copied().or_else(|| {
            let stripped = key.strip_suffix("cluster")?;
            self.clusters_by_name.get(stripped).copied()
        })
    }

    /// Return all registered cluster IDs in ascending order.
    #[must_use]
    pub fn cluster_ids(&self) -> Vec<u32> {
        self.clusters_by_id.keys().copied().collect()
    }

    /// Return all registered standard Matter cluster IDs in ascending order.
    #[must_use]
    pub fn standard_cluster_ids(&self) -> Vec<u32> {
        self.clusters_by_id
            .values()
            .filter(|c| !c.is_custom)
            .map(|c| c.id)
            .collect()
    }

    /// Return all registered custom vendor/draft cluster IDs in ascending order.
    #[must_use]
    pub fn custom_cluster_ids(&self) -> Vec<u32> {
        self.clusters_by_id
            .values()
            .filter(|c| c.is_custom)
            .map(|c| c.id)
            .collect()
    }

    /// Look up an attribute definition on `cluster_id` (falling back to global attributes `0xFFF8..=0xFFFD`).
    #[must_use]
    pub fn attribute(&self, cluster_id: u32, attr_id: u32) -> Option<&CustomAttributeDef> {
        if let Some(cluster) = self.clusters_by_id.get(&cluster_id)
            && let Some(attr) = cluster.attribute(attr_id)
        {
            return Some(attr);
        }
        self.global_attributes.iter().find(|a| a.id == attr_id)
    }

    /// Look up a command definition on `cluster_id` by numeric `command_id`.
    #[must_use]
    pub fn command(&self, cluster_id: u32, command_id: u32) -> Option<&CustomCommandDef> {
        self.clusters_by_id
            .get(&cluster_id)
            .and_then(|c| c.command(command_id))
    }

    /// Look up a command definition on `cluster_id` by name (camelCase, snake_case, or numeric ID).
    #[must_use]
    pub fn command_by_name(
        &self,
        cluster_id: u32,
        command_name: &str,
    ) -> Option<&CustomCommandDef> {
        self.clusters_by_id
            .get(&cluster_id)
            .and_then(|c| c.command_by_name(command_name))
    }

    /// Look up an event definition on `cluster_id` by numeric `event_id`.
    #[must_use]
    pub fn event(&self, cluster_id: u32, event_id: u32) -> Option<&CustomEventDef> {
        self.clusters_by_id
            .get(&cluster_id)
            .and_then(|c| c.event(event_id))
    }

    /// Capture a deterministic point-in-time [`ClusterCodecRegistrySnapshot`] (`CODING_STANDARDS.md`).
    #[must_use]
    pub fn diagnostic_snapshot(&self) -> ClusterCodecRegistrySnapshot {
        let standard_cluster_ids = self.standard_cluster_ids();
        let custom_cluster_ids = self.custom_cluster_ids();
        let standard_cluster_count = standard_cluster_ids.len();
        let custom_cluster_count = custom_cluster_ids.len();
        let total_cluster_count = self.clusters_by_id.len();
        let total_attribute_count = self
            .clusters_by_id
            .values()
            .map(|c| c.attributes.len())
            .sum();
        let total_command_count = self.clusters_by_id.values().map(|c| c.commands.len()).sum();
        let total_event_count = self.clusters_by_id.values().map(|c| c.events.len()).sum();

        ClusterCodecRegistrySnapshot {
            standard_cluster_count,
            custom_cluster_count,
            total_cluster_count,
            total_attribute_count,
            total_command_count,
            total_event_count,
            standard_cluster_ids,
            custom_cluster_ids,
        }
    }

    // ========================================================================
    // Tag-Based Attribute Conversion (AttributesData, read_attribute, subscribe, attribute_updated)
    // ========================================================================

    /// Decode a Matter attribute [`TlvValue`] into tag-based JSON (`"0"`, `"1"`, ... keys for structs).
    #[must_use]
    pub fn decode_attribute_tlv_to_json(
        &self,
        cluster_id: u32,
        attr_id: u32,
        tlv: &TlvValue,
    ) -> serde_json::Value {
        if let Some(attr_def) = self.attribute(cluster_id, attr_id) {
            decode_tlv_with_type(tlv, &attr_def.field_type, SerializationMode::TagBased, None)
        } else {
            decode_tlv_unmodeled(tlv)
        }
    }

    /// Alias for [`Self::decode_attribute_tlv_to_json`] matching `spec.md` Section 4.
    #[must_use]
    pub fn decode_attribute_tag_based(
        &self,
        cluster_id: u32,
        attr_id: u32,
        tlv: &TlvValue,
    ) -> serde_json::Value {
        self.decode_attribute_tlv_to_json(cluster_id, attr_id, tlv)
    }

    /// Decode an [`OwnedTlv`] attribute payload into tag-based JSON.
    pub fn decode_attribute_owned_tlv_to_json(
        &self,
        cluster_id: u32,
        attr_id: u32,
        tlv: &OwnedTlv,
    ) -> Result<serde_json::Value, CodecError> {
        let decoded = tlv
            .decode_tlv_value()
            .map_err(|e| CodecError::TlvDecode(e.to_string()))?;
        Ok(self.decode_attribute_tlv_to_json(cluster_id, attr_id, &decoded))
    }

    /// Encode a JSON attribute value (tag-based or named struct keys) into an [`OwnedTlv`].
    pub fn encode_attribute_json_to_tlv(
        &self,
        cluster_id: u32,
        attr_id: u32,
        value: &serde_json::Value,
    ) -> Result<OwnedTlv, CodecError> {
        let tlv_val = if let Some(attr_def) = self.attribute(cluster_id, attr_id) {
            encode_json_with_type(value, &attr_def.field_type, &attr_def.name)?
        } else {
            encode_json_unmodeled(value)?
        };
        OwnedTlv::from_tlv_value(&tlv_val).map_err(|e| CodecError::TlvEncode(e.to_string()))
    }

    /// Alias for [`Self::encode_attribute_json_to_tlv`] matching `spec.md` Section 4.
    pub fn encode_attribute_from_json(
        &self,
        cluster_id: u32,
        attr_id: u32,
        value: &serde_json::Value,
    ) -> Result<OwnedTlv, CodecError> {
        self.encode_attribute_json_to_tlv(cluster_id, attr_id, value)
    }

    // ========================================================================
    // Name-Based Command & Event Conversion (device_command, batched_device_commands, node_event)
    // ========================================================================

    /// Encode a command request JSON payload by `(cluster_id, command_name)` into
    /// `(command_id, Option<OwnedTlv>, requires_timed_invoke)`.
    pub fn encode_command_json_to_tlv(
        &self,
        cluster_id: u32,
        command_name: &str,
        payload: &serde_json::Value,
    ) -> Result<(u32, Option<OwnedTlv>, bool), CodecError> {
        let cluster = self
            .clusters_by_id
            .get(&cluster_id)
            .ok_or(CodecError::UnknownCluster { cluster_id })?;

        let Some(cmd) = cluster.command_by_name(command_name) else {
            return Err(CodecError::UnknownCommand {
                cluster_id,
                command_name: command_name.to_string(),
            });
        };

        let requires_timed = cmd.requires_timed_invoke || matches!(cluster_id, 0x0101 | 0x003C);

        if cmd.request_fields.is_empty() {
            let is_empty_payload =
                payload.is_null() || payload.as_object().is_some_and(serde_json::Map::is_empty);
            if is_empty_payload {
                return Ok((cmd.id, None, requires_timed));
            }
            let tlv_val = encode_json_unmodeled(payload)?;
            let owned = OwnedTlv::from_tlv_value(&tlv_val)
                .map_err(|e| CodecError::TlvEncode(e.to_string()))?;
            return Ok((cmd.id, Some(owned), requires_timed));
        }

        // Support single-field scalar shorthand as well as object payloads.
        let tlv_val = if payload.is_object() {
            encode_json_struct_fields(payload, &cmd.request_fields, &cmd.name)?
        } else if cmd.request_fields.len() == 1 && !payload.is_null() {
            let only_field = &cmd.request_fields[0];
            let inner = encode_json_with_type(payload, &only_field.field_type, &only_field.name)?;
            TlvValue::Struct(vec![(only_field.tag, inner)])
        } else if payload.is_null() && cmd.request_fields.iter().all(|f| f.optional) {
            TlvValue::Struct(Vec::new())
        } else {
            encode_json_struct_fields(payload, &cmd.request_fields, &cmd.name)?
        };

        let owned =
            OwnedTlv::from_tlv_value(&tlv_val).map_err(|e| CodecError::TlvEncode(e.to_string()))?;
        Ok((cmd.id, Some(owned), requires_timed))
    }

    /// Alias for [`Self::encode_command_json_to_tlv`] matching `spec.md` Section 4.
    pub fn encode_command_request(
        &self,
        cluster_id: u32,
        command_name: &str,
        payload: &serde_json::Value,
    ) -> Result<(u32, Option<OwnedTlv>, bool), CodecError> {
        self.encode_command_json_to_tlv(cluster_id, command_name, payload)
    }

    /// Decode a command response (or request) [`TlvValue`] into name-based JSON using
    /// `matter_name_to_wire_field` and [`FIELD_NAME_OVERRIDES`] (emitting both `wire_name` and
    /// `property_name` when they differ).
    #[must_use]
    pub fn decode_command_tlv_to_json(
        &self,
        cluster_id: u32,
        command_id: u32,
        tlv: &TlvValue,
    ) -> serde_json::Value {
        if let Some(cluster) = self.clusters_by_id.get(&cluster_id) {
            if let Some(resp_cmd) = cluster.response_command(command_id)
                && !resp_cmd.response_fields.is_empty()
            {
                let schema = ClusterFieldType::Struct(resp_cmd.response_fields.clone());
                return decode_tlv_with_type(
                    tlv,
                    &schema,
                    SerializationMode::NameBased,
                    Some(&cluster.name),
                );
            }
            if let Some(req_cmd) = cluster.command(command_id) {
                if !req_cmd.response_fields.is_empty() {
                    let schema = ClusterFieldType::Struct(req_cmd.response_fields.clone());
                    return decode_tlv_with_type(
                        tlv,
                        &schema,
                        SerializationMode::NameBased,
                        Some(&cluster.name),
                    );
                }
                if !req_cmd.request_fields.is_empty() {
                    let schema = ClusterFieldType::Struct(req_cmd.request_fields.clone());
                    return decode_tlv_with_type(
                        tlv,
                        &schema,
                        SerializationMode::NameBased,
                        Some(&cluster.name),
                    );
                }
            }
        }
        decode_tlv_unmodeled(tlv)
    }

    /// Decode a command response (or request) [`OwnedTlv`] into name-based JSON.
    pub fn decode_command_owned_tlv_to_json(
        &self,
        cluster_id: u32,
        command_id: u32,
        tlv: &OwnedTlv,
    ) -> Result<serde_json::Value, CodecError> {
        let decoded = tlv
            .decode_tlv_value()
            .map_err(|e| CodecError::TlvDecode(e.to_string()))?;
        Ok(self.decode_command_tlv_to_json(cluster_id, command_id, &decoded))
    }

    /// Decode a Matter event [`TlvValue`] into name-based JSON (`node_event.data`).
    #[must_use]
    pub fn decode_event_tlv_to_json(
        &self,
        cluster_id: u32,
        event_id: u32,
        tlv: &TlvValue,
    ) -> serde_json::Value {
        if let Some(cluster) = self.clusters_by_id.get(&cluster_id)
            && let Some(evt) = cluster.event(event_id)
        {
            if evt.fields.is_empty() {
                return serde_json::Value::Object(serde_json::Map::new());
            }
            let schema = ClusterFieldType::Struct(evt.fields.clone());
            return decode_tlv_with_type(
                tlv,
                &schema,
                SerializationMode::NameBased,
                Some(&cluster.name),
            );
        }
        decode_tlv_unmodeled(tlv)
    }

    /// Decode a Matter event [`OwnedTlv`] into name-based JSON.
    pub fn decode_event_owned_tlv_to_json(
        &self,
        cluster_id: u32,
        event_id: u32,
        tlv: &OwnedTlv,
    ) -> Result<serde_json::Value, CodecError> {
        let decoded = tlv
            .decode_tlv_value()
            .map_err(|e| CodecError::TlvDecode(e.to_string()))?;
        Ok(self.decode_event_tlv_to_json(cluster_id, event_id, &decoded))
    }

    /// Unified name-based decoder for command responses/requests or node events (`spec.md` Section 4).
    #[must_use]
    pub fn decode_command_or_event_name_based(
        &self,
        cluster_id: u32,
        item_id: u32,
        tlv: &TlvValue,
    ) -> serde_json::Value {
        if let Some(cluster) = self.clusters_by_id.get(&cluster_id) {
            if cluster.response_command(item_id).is_some() || cluster.command(item_id).is_some() {
                return self.decode_command_tlv_to_json(cluster_id, item_id, tlv);
            }
            if cluster.event(item_id).is_some() {
                return self.decode_event_tlv_to_json(cluster_id, item_id, tlv);
            }
        }
        decode_tlv_unmodeled(tlv)
    }

    // ========================================================================
    // Wildcard AttributePath Expansion
    // ========================================================================

    /// Expand a concrete or wildcard `AttributePath` selector (`"*"`, `65535`, `4294967295`)
    /// across `attributes`, returning all matching `(path, value)` entries.
    pub fn expand_attribute_path(
        &self,
        pattern: &str,
        attributes: &AttributesData,
    ) -> Result<AttributesData, CodecError> {
        expand_wildcard_attribute_path(pattern, attributes)
    }

    /// Expand multiple concrete or wildcard `AttributePath` selectors across `attributes`.
    pub fn expand_attribute_paths<S: AsRef<str>>(
        &self,
        patterns: &[S],
        attributes: &AttributesData,
    ) -> Result<AttributesData, CodecError> {
        expand_wildcard_attribute_paths(patterns, attributes)
    }

    /// Expand a concrete or wildcard `AttributePath` against an optional [`EndpointTree`] and
    /// cached `attributes` map, returning sorted concrete [`AttributePath`]s.
    pub fn expand_wildcard_paths_with_tree(
        &self,
        pattern: &str,
        endpoint_tree: Option<&EndpointTree>,
        attributes: &AttributesData,
    ) -> Result<Vec<AttributePath>, CodecError> {
        let selector = AttributePath::parse(pattern)
            .map_err(|e| CodecError::InvalidAttributePath(e.to_string()))?;

        if selector.is_concrete() {
            if let (Some(ep), Some(cl), Some(at)) = (
                selector.endpoint_id(),
                selector.cluster_id(),
                selector.attribute_id(),
            ) {
                let key = format!("{ep}/{cl}/{at}");
                let in_attrs = attributes.contains_key(&key);
                let in_tree = endpoint_tree.is_some_and(|tree| {
                    tree.get(ep)
                        .is_some_and(|ep_rec| ep_rec.server_clusters.contains(&cl))
                        && self.attribute(cl, at).is_some()
                });
                if in_attrs || in_tree {
                    return Ok(vec![AttributePath::new(ep, cl, at)]);
                }
            }
            return Ok(Vec::new());
        }

        let mut matched: BTreeSet<(u16, u32, u32)> = BTreeSet::new();

        for key in attributes.keys() {
            if let Ok(concrete) = AttributePath::parse_concrete(key)
                && let (Some(ep), Some(cl), Some(at)) = (
                    concrete.endpoint_id(),
                    concrete.cluster_id(),
                    concrete.attribute_id(),
                )
                && selector.matches(ep, cl, at)
            {
                matched.insert((ep, cl, at));
            }
        }

        if let Some(tree) = endpoint_tree {
            for ep_rec in &tree.endpoints {
                let ep = ep_rec.endpoint_id;
                if selector.endpoint_id().is_some_and(|target| target != ep) {
                    continue;
                }
                for &cl in &ep_rec.server_clusters {
                    if selector.cluster_id().is_some_and(|target| target != cl) {
                        continue;
                    }
                    if let Some(target_attr) = selector.attribute_id() {
                        if self.attribute(cl, target_attr).is_some() {
                            matched.insert((ep, cl, target_attr));
                        }
                    } else if let Some(schema) = self.cluster(cl) {
                        for attr_def in &schema.attributes {
                            if attr_def.id < 0xFFF8 {
                                matched.insert((ep, cl, attr_def.id));
                            }
                        }
                    }
                }
            }
        }

        Ok(matched
            .into_iter()
            .map(|(ep, cl, at)| AttributePath::new(ep, cl, at))
            .collect())
    }
}

// ============================================================================
// Standalone Wildcard AttributePath Expansion & MatterNodeData Helpers
// ============================================================================

/// Expand a single concrete or wildcard Attribute Path (`"*"`, `65535` / `0xffff`, `4294967295` / `0xffffffff`)
/// against a node's cached `attributes` map.
pub fn expand_wildcard_attribute_path(
    pattern: &str,
    attributes: &AttributesData,
) -> Result<AttributesData, CodecError> {
    let selector = AttributePath::parse(pattern)
        .map_err(|e| CodecError::InvalidAttributePath(e.to_string()))?;

    if selector.is_concrete() {
        let mut out = BTreeMap::new();
        if let Some(val) = attributes.get(selector.as_str()) {
            out.insert(selector.as_str().to_string(), val.clone());
        }
        return Ok(out);
    }

    let mut out = BTreeMap::new();
    for (key, val) in attributes {
        if let Ok(concrete) = AttributePath::parse_concrete(key)
            && let (Some(ep), Some(cl), Some(at)) = (
                concrete.endpoint_id(),
                concrete.cluster_id(),
                concrete.attribute_id(),
            )
            && selector.matches(ep, cl, at)
        {
            out.insert(key.clone(), val.clone());
        }
    }
    Ok(out)
}

/// Expand multiple concrete or wildcard Attribute Path strings across `attributes`.
pub fn expand_wildcard_attribute_paths<S: AsRef<str>>(
    patterns: &[S],
    attributes: &AttributesData,
) -> Result<AttributesData, CodecError> {
    let mut out = BTreeMap::new();
    for pattern in patterns {
        let partial = expand_wildcard_attribute_path(pattern.as_ref(), attributes)?;
        out.extend(partial);
    }
    Ok(out)
}

/// Return sorted concrete [`AttributePath`]s from `attributes` matching `pattern`.
pub fn matching_attribute_paths(
    pattern: &str,
    attributes: &AttributesData,
) -> Result<Vec<AttributePath>, CodecError> {
    let expanded = expand_wildcard_attribute_path(pattern, attributes)?;
    let mut out = Vec::with_capacity(expanded.len());
    for key in expanded.keys() {
        let path = AttributePath::parse_concrete(key)
            .map_err(|e| CodecError::InvalidAttributePath(e.to_string()))?;
        out.push(path);
    }
    Ok(out)
}

/// Format a [`SystemTime`] as a Python Matter Server / `matterjs-server` timestamp string
/// (`"YYYY-MM-DDTHH:MM:SS.mmm000"`).
#[must_use]
pub fn get_date_as_string(time: SystemTime) -> String {
    let duration = time.duration_since(UNIX_EPOCH).unwrap_or_default();
    let total_secs = duration.as_secs();
    let millis = duration.subsec_millis();

    let days = total_secs / 86_400;
    let rem_secs = total_secs % 86_400;
    let hour = rem_secs / 3_600;
    let minute = (rem_secs % 3_600) / 60;
    let second = rem_secs % 60;

    let (year, month, day) = civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}000")
}

fn civil_from_days(days_since_epoch: u64) -> (u64, u64, u64) {
    let z = days_since_epoch + 719_468;
    let era = z / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    (year, m, d)
}

/// Return `true` if any endpoint's Descriptor `DeviceTypeList` (`"<ep>/29/0"`) contains
/// Aggregator (`0x000e` = `14`) or BridgedNode (`0x0013` = `19`).
#[must_use]
pub fn is_bridge_node(attributes: &AttributesData) -> bool {
    for (path, val) in attributes {
        if !path.ends_with("/29/0") {
            continue;
        }
        let Some(arr) = val.as_array() else {
            continue;
        };
        for item in arr {
            let Some(obj) = item.as_object() else {
                continue;
            };
            let dt = obj
                .get("0")
                .or_else(|| obj.get("deviceType"))
                .or_else(|| obj.get("deviceTypeID"))
                .or_else(|| obj.get("deviceTypeId"))
                .or_else(|| obj.get("type"))
                .and_then(json_value_as_u64);
            if matches!(dt, Some(0x000e | 0x0013)) {
                return true;
            }
        }
    }
    false
}

/// Derive `MatterNodeData.matter_version` from BasicInformation `SpecificationVersion` (`"0/40/21"`)
/// or `DataModelRevision` (`"0/40/0"`).
#[must_use]
pub fn determine_matter_version(attributes: &AttributesData) -> Option<String> {
    if let Some(spec) = attributes.get("0/40/21").and_then(json_value_as_u64)
        && spec > 0
    {
        let major = (spec >> 24) & 0xFF;
        let minor = (spec >> 16) & 0xFF;
        let patch = (spec >> 8) & 0xFF;
        return Some(format!("{major}.{minor}.{patch}"));
    }
    if let Some(dm_rev) = attributes.get("0/40/0").and_then(json_value_as_u64) {
        if dm_rev <= 16 {
            return Some("<1.2.0".to_string());
        } else if dm_rev == 17 {
            return Some("1.2.0".to_string());
        }
    }
    None
}

/// Compute `MatterNodeData.endpoint_parents` from Descriptor `PartsList` (`"<ep>/29/3"`)
/// across all non-root endpoints present in `attributes`.
#[must_use]
pub fn compute_endpoint_parents(attributes: &AttributesData) -> EndpointParentsData {
    let mut all_endpoints: BTreeSet<u16> = BTreeSet::new();
    let mut parts_by_endpoint: BTreeMap<u16, Vec<u16>> = BTreeMap::new();

    for (path, val) in attributes {
        let Ok(parsed) = AttributePath::parse_concrete(path) else {
            continue;
        };
        let Some(ep) = parsed.endpoint_id() else {
            continue;
        };
        all_endpoints.insert(ep);
        if parsed.cluster_id() == Some(29)
            && parsed.attribute_id() == Some(3)
            && let Some(arr) = val.as_array()
        {
            let parts: Vec<u16> = arr
                .iter()
                .filter_map(json_value_as_u64)
                .filter_map(|v| u16::try_from(v).ok())
                .collect();
            for &child in &parts {
                all_endpoints.insert(child);
            }
            parts_by_endpoint.insert(ep, parts);
        }
    }

    let mut parents: EndpointParentsData = BTreeMap::new();

    // First assign children listed on root endpoint 0 to parent 0.
    if let Some(root_parts) = parts_by_endpoint.get(&0) {
        for &child in root_parts {
            if child != 0 {
                parents.insert(child.to_string(), 0);
            }
        }
    }

    // Non-root endpoints with their own `PartsList` refine direct parent relationships
    // (supporting both tree-composition and flat-root-list + sub-endpoint-list topologies).
    for (&parent_ep, children) in &parts_by_endpoint {
        if parent_ep == 0 {
            continue;
        }
        for &child in children {
            if child != 0 && child != parent_ep {
                parents.insert(child.to_string(), parent_ep);
            }
        }
    }

    // Any remaining non-root endpoint observed in `attributes` defaults to root parent 0
    // when root endpoint 0 is present.
    if all_endpoints.contains(&0) {
        for ep in all_endpoints {
            if ep != 0 {
                parents.entry(ep.to_string()).or_insert(0);
            }
        }
    }

    parents
}

// ============================================================================
// Core TLV <-> JSON Encoding and Decoding Engine
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SerializationMode {
    TagBased,
    NameBased,
}

fn decode_tlv_with_type(
    tlv: &TlvValue,
    field_type: &ClusterFieldType,
    mode: SerializationMode,
    cluster_name: Option<&str>,
) -> serde_json::Value {
    if matches!(tlv, TlvValue::Null) {
        return serde_json::Value::Null;
    }
    if let Some(value) = float::schema_less_float(tlv) {
        return float::float_to_json(value);
    }

    match field_type {
        ClusterFieldType::Nullable(inner) => decode_tlv_with_type(tlv, inner, mode, cluster_name),
        ClusterFieldType::Bool => match tlv {
            TlvValue::Bool(b) => serde_json::Value::Bool(*b),
            TlvValue::Unsigned(u) => serde_json::Value::Bool(*u != 0),
            TlvValue::Signed(i) => serde_json::Value::Bool(*i != 0),
            other => decode_tlv_unmodeled(other),
        },
        ClusterFieldType::UInt8
        | ClusterFieldType::UInt16
        | ClusterFieldType::UInt32
        | ClusterFieldType::UInt64 => match tlv {
            TlvValue::Unsigned(u) => serde_json::Value::Number(serde_json::Number::from(*u)),
            TlvValue::Signed(i) => {
                if let Ok(u) = u64::try_from(*i) {
                    serde_json::Value::Number(serde_json::Number::from(u))
                } else {
                    serde_json::Value::Number(serde_json::Number::from(*i))
                }
            }
            other => decode_tlv_unmodeled(other),
        },
        ClusterFieldType::Int8
        | ClusterFieldType::Int16
        | ClusterFieldType::Int32
        | ClusterFieldType::Int64 => match tlv {
            TlvValue::Signed(i) => serde_json::Value::Number(serde_json::Number::from(*i)),
            TlvValue::Unsigned(u) => {
                let signed = match field_type {
                    ClusterFieldType::Int8 => u8::try_from(*u).ok().map(|b| i64::from(b as i8)),
                    ClusterFieldType::Int16 => u16::try_from(*u).ok().map(|w| i64::from(w as i16)),
                    ClusterFieldType::Int32 => u32::try_from(*u).ok().map(|d| i64::from(d as i32)),
                    _ => i64::try_from(*u).ok(),
                };
                if let Some(i) = signed {
                    serde_json::Value::Number(serde_json::Number::from(i))
                } else {
                    serde_json::Value::Number(serde_json::Number::from(*u))
                }
            }
            other => decode_tlv_unmodeled(other),
        },
        ClusterFieldType::Float32 => float::typed_float_from_tlv_value(tlv, FloatWidth::Single)
            .map_or_else(|| decode_tlv_unmodeled(tlv), float::float_to_json),
        ClusterFieldType::Float64 => float::typed_float_from_tlv_value(tlv, FloatWidth::Double)
            .map_or_else(|| decode_tlv_unmodeled(tlv), float::float_to_json),
        ClusterFieldType::Utf8String => match tlv {
            TlvValue::Utf8(s) => serde_json::Value::String(s.clone()),
            TlvValue::Octets(bytes) => match std::str::from_utf8(bytes) {
                Ok(s) => serde_json::Value::String(s.to_string()),
                Err(_) => serde_json::Value::String(BASE64.encode(bytes)),
            },
            other => decode_tlv_unmodeled(other),
        },
        ClusterFieldType::OctetString => match tlv {
            TlvValue::Octets(bytes) => serde_json::Value::String(BASE64.encode(bytes)),
            TlvValue::Utf8(s) => serde_json::Value::String(BASE64.encode(s.as_bytes())),
            other => decode_tlv_unmodeled(other),
        },
        // Raw Matter epoch, as matterjs-server and python-matter-server serve it (ADR-0002).
        ClusterFieldType::EpochS | ClusterFieldType::EpochUs => match tlv {
            TlvValue::Unsigned(u) => serde_json::Value::Number(serde_json::Number::from(*u)),
            TlvValue::Signed(i) => serde_json::Value::Number(serde_json::Number::from(*i)),
            other => decode_tlv_unmodeled(other),
        },
        ClusterFieldType::Bitmap32 => {
            let packed: u32 = match tlv {
                TlvValue::Unsigned(u) => (*u & 0xFFFF_FFFF) as u32,
                TlvValue::Signed(i) => *i as u32,
                TlvValue::Bool(b) => u32::from(*b),
                TlvValue::Struct(fields) => {
                    let mut acc = 0u32;
                    for (tag, val) in fields {
                        if *tag < 32 {
                            let set = match val {
                                TlvValue::Bool(b) => *b,
                                TlvValue::Unsigned(u) => *u != 0,
                                TlvValue::Signed(i) => *i != 0,
                                _ => false,
                            };
                            if set {
                                acc |= 1u32 << *tag;
                            }
                        }
                    }
                    acc
                }
                other => return decode_tlv_unmodeled(other),
            };
            serde_json::Value::Number(serde_json::Number::from(packed))
        }
        ClusterFieldType::Array(item_type) => match tlv {
            TlvValue::List(items) => {
                let arr = items
                    .iter()
                    .map(|(_, item)| decode_tlv_with_type(item, item_type, mode, cluster_name))
                    .collect();
                serde_json::Value::Array(arr)
            }
            other => decode_tlv_unmodeled(other),
        },
        ClusterFieldType::Struct(fields_schema) => match tlv {
            TlvValue::Struct(fields) => {
                let mut map = serde_json::Map::new();
                for (tag, val) in fields {
                    if let Some(field_schema) = fields_schema.iter().find(|f| f.tag == *tag) {
                        let decoded_val =
                            decode_tlv_with_type(val, &field_schema.field_type, mode, cluster_name);
                        match mode {
                            SerializationMode::TagBased => {
                                map.insert(tag.to_string(), decoded_val);
                            }
                            SerializationMode::NameBased => {
                                let prop_name = matter_name_to_property_field(&field_schema.name);
                                let wire_name =
                                    matter_name_to_wire_field(&field_schema.name, cluster_name);
                                if wire_name != prop_name {
                                    map.insert(wire_name, decoded_val.clone());
                                    map.insert(prop_name, decoded_val);
                                } else {
                                    map.insert(wire_name, decoded_val);
                                }
                            }
                        }
                    } else {
                        map.insert(tag.to_string(), decode_tlv_unmodeled(val));
                    }
                }
                serde_json::Value::Object(map)
            }
            // If a single-field command response was encoded as a bare scalar in TLV, wrap it in
            // the expected named object when in NameBased mode with a 1-field schema.
            other if mode == SerializationMode::NameBased && fields_schema.len() == 1 => {
                let field_schema = &fields_schema[0];
                let decoded_val =
                    decode_tlv_with_type(other, &field_schema.field_type, mode, cluster_name);
                let mut map = serde_json::Map::new();
                let prop_name = matter_name_to_property_field(&field_schema.name);
                let wire_name = matter_name_to_wire_field(&field_schema.name, cluster_name);
                if wire_name != prop_name {
                    map.insert(wire_name, decoded_val.clone());
                    map.insert(prop_name, decoded_val);
                } else {
                    map.insert(wire_name, decoded_val);
                }
                serde_json::Value::Object(map)
            }
            other => decode_tlv_unmodeled(other),
        },
    }
}

/// Unmodeled fallback decoder: serves the schema-less float marker as its number, converts
/// `Octets` to base64, maps `List` recursively, and preserves `Struct` as a tag-keyed JSON object.
#[must_use]
pub fn decode_tlv_unmodeled(tlv: &TlvValue) -> serde_json::Value {
    if let Some(value) = float::schema_less_float(tlv) {
        return float::float_to_json(value);
    }
    match tlv {
        TlvValue::Null => serde_json::Value::Null,
        TlvValue::Bool(b) => serde_json::Value::Bool(*b),
        TlvValue::Unsigned(u) => serde_json::Value::Number(serde_json::Number::from(*u)),
        TlvValue::Signed(i) => serde_json::Value::Number(serde_json::Number::from(*i)),
        TlvValue::Utf8(s) => serde_json::Value::String(s.clone()),
        TlvValue::Octets(bytes) => serde_json::Value::String(BASE64.encode(bytes)),
        TlvValue::List(items) => {
            let arr = items
                .iter()
                .map(|(_, item)| decode_tlv_unmodeled(item))
                .collect();
            serde_json::Value::Array(arr)
        }
        TlvValue::Struct(fields) => {
            let mut map = serde_json::Map::new();
            for (tag, val) in fields {
                map.insert(tag.to_string(), decode_tlv_unmodeled(val));
            }
            serde_json::Value::Object(map)
        }
    }
}

fn encode_json_with_type(
    value: &serde_json::Value,
    field_type: &ClusterFieldType,
    field_name: &str,
) -> Result<TlvValue, CodecError> {
    if value.is_null() {
        if field_type.is_nullable() {
            return Ok(TlvValue::Null);
        }
        return Err(CodecError::TypeMismatch {
            expected: format!("{field_type:?}"),
            actual: "null".to_string(),
        });
    }

    match field_type {
        ClusterFieldType::Nullable(inner) => encode_json_with_type(value, inner, field_name),
        ClusterFieldType::Bool => {
            if let Some(b) = value.as_bool() {
                return Ok(TlvValue::Bool(b));
            }
            if let Some(u) = json_value_as_u64(value)
                && u <= 1
            {
                return Ok(TlvValue::Bool(u != 0));
            }
            Err(CodecError::TypeMismatch {
                expected: "bool".to_string(),
                actual: json_type_label(value),
            })
        }
        ClusterFieldType::UInt8 => {
            let u = parse_json_u128(value, field_name)?;
            let v = u8::try_from(u).map_err(|_| CodecError::OutOfRange {
                field: field_name.to_string(),
                details: format!("{u} out of u8 range (0..=255)"),
            })?;
            Ok(TlvValue::Unsigned(u64::from(v)))
        }
        ClusterFieldType::UInt16 => {
            let u = parse_json_u128(value, field_name)?;
            let v = u16::try_from(u).map_err(|_| CodecError::OutOfRange {
                field: field_name.to_string(),
                details: format!("{u} out of u16 range (0..=65535)"),
            })?;
            Ok(TlvValue::Unsigned(u64::from(v)))
        }
        ClusterFieldType::UInt32 => {
            let u = parse_json_u128(value, field_name)?;
            let v = u32::try_from(u).map_err(|_| CodecError::OutOfRange {
                field: field_name.to_string(),
                details: format!("{u} out of u32 range"),
            })?;
            Ok(TlvValue::Unsigned(u64::from(v)))
        }
        ClusterFieldType::UInt64 => {
            let u = parse_json_u128(value, field_name)?;
            let v = u64::try_from(u).map_err(|_| CodecError::OutOfRange {
                field: field_name.to_string(),
                details: format!("{u} out of u64 range"),
            })?;
            Ok(TlvValue::Unsigned(v))
        }
        ClusterFieldType::Int8 => {
            let i = parse_json_i128(value, field_name)?;
            let v = i8::try_from(i).map_err(|_| CodecError::OutOfRange {
                field: field_name.to_string(),
                details: format!("{i} out of i8 range (-128..=127)"),
            })?;
            Ok(TlvValue::Signed(i64::from(v)))
        }
        ClusterFieldType::Int16 => {
            let i = parse_json_i128(value, field_name)?;
            let v = i16::try_from(i).map_err(|_| CodecError::OutOfRange {
                field: field_name.to_string(),
                details: format!("{i} out of i16 range"),
            })?;
            Ok(TlvValue::Signed(i64::from(v)))
        }
        ClusterFieldType::Int32 => {
            let i = parse_json_i128(value, field_name)?;
            let v = i32::try_from(i).map_err(|_| CodecError::OutOfRange {
                field: field_name.to_string(),
                details: format!("{i} out of i32 range"),
            })?;
            Ok(TlvValue::Signed(i64::from(v)))
        }
        ClusterFieldType::Int64 => {
            let i = parse_json_i128(value, field_name)?;
            let v = i64::try_from(i).map_err(|_| CodecError::OutOfRange {
                field: field_name.to_string(),
                details: format!("{i} out of i64 range"),
            })?;
            Ok(TlvValue::Signed(v))
        }
        ClusterFieldType::Float32 => {
            let f = parse_json_f64(value, field_name)?;
            float::typed_float_to_tlv_value(f, FloatWidth::Single).ok_or_else(|| {
                CodecError::OutOfRange {
                    field: field_name.to_string(),
                    details: format!("{f} is not a finite float32"),
                }
            })
        }
        ClusterFieldType::Float64 => {
            let f = parse_json_f64(value, field_name)?;
            float::typed_float_to_tlv_value(f, FloatWidth::Double).ok_or_else(|| {
                CodecError::OutOfRange {
                    field: field_name.to_string(),
                    details: format!("{f} is not a finite float64"),
                }
            })
        }
        ClusterFieldType::Utf8String => {
            let Some(s) = value.as_str() else {
                return Err(CodecError::TypeMismatch {
                    expected: "utf8 string".to_string(),
                    actual: json_type_label(value),
                });
            };
            Ok(TlvValue::Utf8(s.to_string()))
        }
        ClusterFieldType::OctetString => {
            let bytes = decode_wire_octet_string(value)?;
            Ok(TlvValue::Octets(bytes))
        }
        // Raw Matter epoch, sent to the device unchanged as both reference servers send it
        // (ADR-0002): epoch-s is unsigned 32-bit and epoch-us unsigned 64-bit.
        ClusterFieldType::EpochS => {
            let u = parse_json_u128(value, field_name)?;
            let v = u32::try_from(u).map_err(|_| CodecError::OutOfRange {
                field: field_name.to_string(),
                details: format!("epoch-s {u} out of u32 range"),
            })?;
            Ok(TlvValue::Unsigned(u64::from(v)))
        }
        ClusterFieldType::EpochUs => {
            let u = parse_json_u128(value, field_name)?;
            let v = u64::try_from(u).map_err(|_| CodecError::OutOfRange {
                field: field_name.to_string(),
                details: format!("epoch-us {u} out of u64 range"),
            })?;
            Ok(TlvValue::Unsigned(v))
        }
        ClusterFieldType::Bitmap32 => {
            let bits = parse_json_bitmap32(value, field_name)?;
            Ok(TlvValue::Unsigned(u64::from(bits)))
        }
        ClusterFieldType::Array(item_type) => {
            let Some(arr) = value.as_array() else {
                return Err(CodecError::TypeMismatch {
                    expected: "array".to_string(),
                    actual: json_type_label(value),
                });
            };
            let mut items = Vec::with_capacity(arr.len());
            for elem in arr {
                let tlv_elem = encode_json_with_type(elem, item_type, field_name)?;
                items.push((None, tlv_elem));
            }
            Ok(TlvValue::List(items))
        }
        ClusterFieldType::Struct(fields_schema) => {
            encode_json_struct_fields(value, fields_schema, field_name)
        }
    }
}

fn encode_json_struct_fields(
    value: &serde_json::Value,
    fields_schema: &[ClusterFieldSchema],
    struct_name: &str,
) -> Result<TlvValue, CodecError> {
    let Some(obj) = value.as_object() else {
        return Err(CodecError::TypeMismatch {
            expected: format!("struct object ({struct_name})"),
            actual: json_type_label(value),
        });
    };

    let mut out_fields: Vec<(u8, TlvValue)> = Vec::new();
    let mut matched_keys: BTreeSet<String> = BTreeSet::new();

    for field in fields_schema {
        let tag_str = field.tag.to_string();
        let prop_name = matter_name_to_property_field(&field.name);
        let wire_name = matter_name_to_wire_field(&field.name, None);
        let field_canon = canonical_key(&field.name);

        let found = obj
            .get(&tag_str)
            .map(|v| (tag_str.clone(), v))
            .or_else(|| obj.get(&field.name).map(|v| (field.name.clone(), v)))
            .or_else(|| obj.get(&wire_name).map(|v| (wire_name.clone(), v)))
            .or_else(|| obj.get(&prop_name).map(|v| (prop_name.clone(), v)))
            .or_else(|| {
                obj.iter()
                    .find(|(k, _)| canonical_key(k) == field_canon)
                    .map(|(k, v)| (k.clone(), v))
            });

        match found {
            Some((matched_k, val)) => {
                matched_keys.insert(matched_k);
                // Also mark any dual-key sibling as consumed so both wire_name and property_name can coexist.
                matched_keys.insert(wire_name);
                matched_keys.insert(prop_name);
                if val.is_null() && field.optional && !field.field_type.is_nullable() {
                    continue;
                }
                let encoded = encode_json_with_type(val, &field.field_type, &field.name)?;
                out_fields.push((field.tag, encoded));
            }
            None => {
                if !field.optional {
                    if field.field_type.is_nullable() {
                        out_fields.push((field.tag, TlvValue::Null));
                    } else {
                        return Err(CodecError::MissingRequiredField {
                            field: field.name.clone(),
                            tag: field.tag,
                        });
                    }
                }
            }
        }
    }

    // Preserve any additional numeric tag keys not explicitly listed in `fields_schema`.
    for (k, v) in obj {
        if matched_keys.contains(k) {
            continue;
        }
        if let Ok(tag) = k.parse::<u8>()
            && !out_fields.iter().any(|(t, _)| *t == tag)
        {
            out_fields.push((tag, encode_json_unmodeled(v)?));
        }
    }

    out_fields.sort_by_key(|(tag, _)| *tag);
    Ok(TlvValue::Struct(out_fields))
}

/// What the schema-less conversion ([`encode_json_schema_less`]) does with a JSON value that
/// upstream `TlvValue` cannot carry as sent: a number without a finite `f64` value, a `hex:` or
/// `HEX:` string whose rest is not an even number of hex digits, or an object key that is not the
/// decimal text of a context tag. The mode decides nothing else (ADR-0003, ticket 40).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SchemaLessMode {
    /// Live writes and invokes (`write_attribute`, `device_command`, and
    /// `batched_device_commands`): reject such a value with [`CodecError::OutOfRange`],
    /// [`CodecError::InvalidByteEncoding`], or [`CodecError::InvalidStructKey`], so the client
    /// gets `InvalidArguments` and nothing is sent.
    Strict,
    /// First-start migration of the Legacy Data Store, which never rejects a value: keep such a
    /// number or string as UTF-8 text, and skip such a key. Never returns an error.
    Migration,
}

/// Convert JSON that no schema describes into upstream `TlvValue`. This is the only such
/// conversion: the registry uses it for attributes and command payloads that it does not model,
/// and first-start migration for attributes that the registry does not model or rejects. Every
/// rule but the three that `mode` decides is shared:
///
/// - `null` and booleans stay as they are;
/// - a number becomes `Unsigned`, `Signed`, or the schema-less float marker (`codec::float`);
/// - a BigInt marker string (U+E000, a marker, `:`, then the integer) becomes `Unsigned`, else
///   `Signed`; a marker whose digits fit neither stays a string;
/// - a string that starts with `hex:` or `HEX:` becomes the bytes that the rest spells in hex;
/// - any other string stays UTF-8;
/// - an array becomes a list of anonymous members;
/// - an object becomes a struct of the members whose keys are the decimal text of a context tag,
///   `"0"` to `"255"` without sign or leading zero, in ascending tag order, so no two members
///   share a tag.
pub(crate) fn encode_json_schema_less(
    value: &serde_json::Value,
    mode: SchemaLessMode,
) -> Result<TlvValue, CodecError> {
    match value {
        serde_json::Value::Null => Ok(TlvValue::Null),
        serde_json::Value::Bool(b) => Ok(TlvValue::Bool(*b)),
        serde_json::Value::Number(num) => {
            if let Some(tlv) = float::json_number_to_tlv_value(num) {
                return Ok(tlv);
            }
            match mode {
                SchemaLessMode::Strict => Err(CodecError::OutOfRange {
                    field: "unmodeled_number".to_string(),
                    details: format!("unsupported numeric literal `{num}`"),
                }),
                SchemaLessMode::Migration => Ok(TlvValue::Utf8(num.to_string())),
            }
        }
        serde_json::Value::String(s) => {
            if let Some(integer) = bigint_marker_to_tlv_value(s) {
                return Ok(integer);
            }
            if let Some(hex_part) = strip_hex_prefix(s) {
                match (decode_hex_bytes(hex_part), mode) {
                    (Ok(bytes), _) => return Ok(TlvValue::Octets(bytes)),
                    (Err(err), SchemaLessMode::Strict) => return Err(err),
                    (Err(_), SchemaLessMode::Migration) => {}
                }
            }
            Ok(TlvValue::Utf8(s.clone()))
        }
        serde_json::Value::Array(arr) => {
            let mut items = Vec::with_capacity(arr.len());
            for elem in arr {
                items.push((None, encode_json_schema_less(elem, mode)?));
            }
            Ok(TlvValue::List(items))
        }
        serde_json::Value::Object(map) => {
            let mut fields = Vec::with_capacity(map.len());
            for (key, member) in map {
                match (context_tag_of_key(key), mode) {
                    (Some(tag), _) => fields.push((tag, encode_json_schema_less(member, mode)?)),
                    (None, SchemaLessMode::Strict) => {
                        return Err(CodecError::InvalidStructKey { key: key.clone() });
                    }
                    (None, SchemaLessMode::Migration) => {}
                }
            }
            fields.sort_by_key(|(tag, _)| *tag);
            Ok(TlvValue::Struct(fields))
        }
    }
}

/// The `Strict` mode of the schema-less conversion (`encode_json_schema_less`) for a value that no
/// cluster or attribute schema of the registry describes: it rejects a number without a finite
/// `f64` value, a `hex:` or `HEX:` string whose rest is not an even number of hex digits, and an
/// object key that is not the decimal text of a context tag.
pub fn encode_json_unmodeled(value: &serde_json::Value) -> Result<TlvValue, CodecError> {
    encode_json_schema_less(value, SchemaLessMode::Strict)
}

/// The integer that a BigInt marker string carries (U+E000, a marker, `:`, then the integer): an
/// `Unsigned` when it fits a `u64`, else a `Signed` when it fits an `i64`.
fn bigint_marker_to_tlv_value(s: &str) -> Option<TlvValue> {
    let (_marker, digits) = s.strip_prefix('\u{e000}')?.split_once(':')?;
    let digits = digits.trim();
    digits
        .parse::<u64>()
        .map(TlvValue::Unsigned)
        .or_else(|_| digits.parse::<i64>().map(TlvValue::Signed))
        .ok()
}

/// The context tag that an object key names: only its decimal text, `"0"` to `"255"` without sign
/// or leading zero, which `decode_tlv_unmodeled` serves, so no two keys name one tag.
fn context_tag_of_key(key: &str) -> Option<u8> {
    key.parse::<u8>().ok().filter(|tag| tag.to_string() == key)
}

/// Decode an `OctetString` from either a `"hex:<hex>"` string, a base64 string, or a JSON byte array.
pub fn decode_wire_octet_string(value: &serde_json::Value) -> Result<Vec<u8>, CodecError> {
    if let Some(s) = value.as_str() {
        if let Some(hex_part) = strip_hex_prefix(s) {
            return decode_hex_bytes(hex_part);
        }
        if s.is_empty() {
            return Ok(Vec::new());
        }
        if let Ok(bytes) = BASE64.decode(s.trim()) {
            return Ok(bytes);
        }
        if let Ok(bytes) = base64::engine::general_purpose::STANDARD_NO_PAD.decode(s.trim()) {
            return Ok(bytes);
        }
        if let Ok(bytes) = base64::engine::general_purpose::URL_SAFE.decode(s.trim()) {
            return Ok(bytes);
        }
        if let Ok(bytes) = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(s.trim()) {
            return Ok(bytes);
        }
        return Err(CodecError::InvalidByteEncoding(format!(
            "invalid base64 or `hex:` octet string: `{s}`"
        )));
    }

    if let Some(arr) = value.as_array() {
        let mut out = Vec::with_capacity(arr.len());
        for (idx, elem) in arr.iter().enumerate() {
            let Some(u) = elem.as_u64() else {
                return Err(CodecError::InvalidByteEncoding(format!(
                    "octet array element [{idx}] is not an unsigned integer"
                )));
            };
            let b = u8::try_from(u).map_err(|_| {
                CodecError::InvalidByteEncoding(format!(
                    "octet array element [{idx}] = {u} out of u8 range"
                ))
            })?;
            out.push(b);
        }
        return Ok(out);
    }

    Err(CodecError::TypeMismatch {
        expected: "base64 string, `hex:<hex>` string, or byte array".to_string(),
        actual: json_type_label(value),
    })
}

fn decode_hex_bytes(hex_part: &str) -> Result<Vec<u8>, CodecError> {
    let trimmed = hex_part.trim();
    if !trimmed.len().is_multiple_of(2) {
        return Err(CodecError::InvalidByteEncoding(format!(
            "odd-length hex string `{trimmed}`"
        )));
    }
    hex::decode(trimmed)
        .map_err(|e| CodecError::InvalidByteEncoding(format!("invalid hex `{trimmed}`: {e}")))
}

/// The rest of a string that starts with `hex:` or `HEX:`, the prefix with which an octet string,
/// and a string without a schema, may carry bytes as hex digits instead of base64.
fn strip_hex_prefix(s: &str) -> Option<&str> {
    s.strip_prefix("hex:").or_else(|| s.strip_prefix("HEX:"))
}

fn parse_json_bitmap32(value: &serde_json::Value, field_name: &str) -> Result<u32, CodecError> {
    if let Some(u) = json_value_as_u64(value) {
        return u32::try_from(u).map_err(|_| CodecError::OutOfRange {
            field: field_name.to_string(),
            details: format!("bitmap value {u} exceeds u32::MAX"),
        });
    }
    if let Some(obj) = value.as_object() {
        let mut bits = 0u32;
        for (key, flag_val) in obj {
            let enabled = match flag_val {
                serde_json::Value::Bool(b) => *b,
                serde_json::Value::Number(n) => n.as_u64().is_some_and(|u| u != 0),
                _ => {
                    return Err(CodecError::TypeMismatch {
                        expected: "boolean or integer bitmap flag".to_string(),
                        actual: json_type_label(flag_val),
                    });
                }
            };
            let Some(bit_index) = resolve_bitmap_flag_bit(key) else {
                return Err(CodecError::OutOfRange {
                    field: field_name.to_string(),
                    details: format!("unrecognized bitmap flag `{key}`"),
                });
            };
            if bit_index >= 32 {
                return Err(CodecError::OutOfRange {
                    field: field_name.to_string(),
                    details: format!("bitmap bit index {bit_index} for `{key}` >= 32"),
                });
            }
            if enabled {
                bits |= 1u32 << bit_index;
            }
        }
        return Ok(bits);
    }
    Err(CodecError::TypeMismatch {
        expected: "u32 bitmap integer or boolean-flag object".to_string(),
        actual: json_type_label(value),
    })
}

fn resolve_bitmap_flag_bit(key: &str) -> Option<u8> {
    let trimmed = key.trim();
    if let Ok(bit) = trimmed.parse::<u8>() {
        return (bit < 32).then_some(bit);
    }
    let canon = canonical_key(trimmed);
    for prefix in ["bit", "flag"] {
        if let Some(rest) = canon.strip_prefix(prefix) {
            if let Ok(bit) = rest.parse::<u8>() {
                return (bit < 32).then_some(bit);
            }
            if rest.len() == 1 {
                let ch = rest.as_bytes()[0];
                if ch.is_ascii_lowercase() {
                    let bit = ch - b'a';
                    return (bit < 32).then_some(bit);
                }
            }
        }
    }
    if canon.len() == 1 {
        let ch = canon.as_bytes()[0];
        if ch.is_ascii_lowercase() {
            let bit = ch - b'a';
            return (bit < 32).then_some(bit);
        }
    }

    match canon.as_str() {
        // OnOff / LevelControl / ColorControl / OccupancySensing / WindowCovering / Thermostat / DoorLock / IcdManagement / CameraAVStreamManagement features & bitmaps
        "onoff"
        | "lighting"
        | "hueandsaturation"
        | "heat"
        | "lift"
        | "pir"
        | "checkinprotocolsupport"
        | "audio"
        | "pincredential"
        | "operational"
        | "executeifoff"
        | " masking" => Some(0),
        "deadfrontbehavior"
        | "enhancedhue"
        | "cool"
        | "tilt"
        | "ultrasonic"
        | "useractivemodetrigger"
        | "video"
        | "rfidcredential"
        | "online"
        | "couplecolortemptolevel" => Some(1),
        "offonly"
        | "colorloop"
        | "occupancy"
        | "positionawarelift"
        | "physicalcontact"
        | "longidletimesupport"
        | "snapshot"
        | "fingercredentials"
        | "openmovementreversed" => Some(2),
        "xy"
        | "scheduleconfiguration"
        | "absoluteposition"
        | "dynamicsitlitsupport"
        | "privacy"
        | "liftpositionaware" => Some(3),
        "colortemperature"
        | "setback"
        | "positionawaretilt"
        | "speaker"
        | "weekdayaccessschedules"
        | "tiltpositionaware" => Some(4),
        "automode" | "imagecontrol" | "yeardayaccessschedules" | "liftencodercontrolled" => Some(5),
        "localtemperaturenotexposed"
        | "watermark"
        | "holidayschedules"
        | "tiltencodercontrolled" => Some(6),
        "onscreendisplay" | "matterscheduleconfiguration" => Some(7),
        "localstorage" | "user" => Some(8),
        "highdynamicrange" | "notification" => Some(9),
        "nightvision" | "credentialovertheairaccess" => Some(10),
        _ => None,
    }
}

fn json_value_as_u64(val: &serde_json::Value) -> Option<u64> {
    if let Some(u) = val.as_u64() {
        return Some(u);
    }
    if let Some(i) = val.as_i64() {
        return u64::try_from(i).ok();
    }
    if let Some(s) = val.as_str() {
        let trimmed = s.trim();
        if let Some(rest) = trimmed.strip_prefix('\u{e000}')
            && let Some((_marker, num_part)) = rest.split_once(':')
        {
            return num_part.trim().parse::<u64>().ok();
        }
        if let Some(hex_part) = trimmed
            .strip_prefix("0x")
            .or_else(|| trimmed.strip_prefix("0X"))
        {
            return u64::from_str_radix(hex_part, 16).ok();
        }
        return trimmed.parse::<u64>().ok();
    }
    if let serde_json::Value::Number(n) = val {
        return n.to_string().parse::<u64>().ok();
    }
    None
}

fn parse_json_u128(val: &serde_json::Value, field_name: &str) -> Result<u128, CodecError> {
    if let Some(u) = val.as_u64() {
        return Ok(u128::from(u));
    }
    if let Some(i) = val.as_i64() {
        return u128::try_from(i).map_err(|_| CodecError::OutOfRange {
            field: field_name.to_string(),
            details: format!("negative integer {i} invalid for unsigned field"),
        });
    }
    if let serde_json::Value::Number(num) = val {
        let raw = num.to_string();
        if raw.starts_with('-') {
            return Err(CodecError::OutOfRange {
                field: field_name.to_string(),
                details: format!("negative integer {raw} invalid for unsigned field"),
            });
        }
        if let Ok(u) = raw.parse::<u128>() {
            return Ok(u);
        }
    }
    if let Some(s) = val.as_str() {
        let trimmed = s.trim();
        if let Some(rest) = trimmed.strip_prefix('\u{e000}')
            && let Some((_marker, num_part)) = rest.split_once(':')
            && let Ok(u) = num_part.trim().parse::<u128>()
        {
            return Ok(u);
        }
        if let Some(hex_part) = trimmed
            .strip_prefix("0x")
            .or_else(|| trimmed.strip_prefix("0X"))
            && let Ok(u) = u128::from_str_radix(hex_part, 16)
        {
            return Ok(u);
        }
        if trimmed.starts_with('-') {
            return Err(CodecError::OutOfRange {
                field: field_name.to_string(),
                details: format!("negative integer {trimmed} invalid for unsigned field"),
            });
        }
        if let Ok(u) = trimmed.parse::<u128>() {
            return Ok(u);
        }
    }
    Err(CodecError::TypeMismatch {
        expected: "unsigned integer".to_string(),
        actual: json_type_label(val),
    })
}

fn parse_json_i128(val: &serde_json::Value, field_name: &str) -> Result<i128, CodecError> {
    if let Some(i) = val.as_i64() {
        return Ok(i128::from(i));
    }
    if let Some(u) = val.as_u64() {
        return Ok(i128::from(u));
    }
    if let serde_json::Value::Number(num) = val {
        let raw = num.to_string();
        if let Ok(i) = raw.parse::<i128>() {
            return Ok(i);
        }
    }
    if let Some(s) = val.as_str() {
        let trimmed = s.trim();
        if let Some(rest) = trimmed.strip_prefix('\u{e000}')
            && let Some((_marker, num_part)) = rest.split_once(':')
            && let Ok(i) = num_part.trim().parse::<i128>()
        {
            return Ok(i);
        }
        if let Some(hex_part) = trimmed
            .strip_prefix("0x")
            .or_else(|| trimmed.strip_prefix("0X"))
            && let Ok(i) = i128::from_str_radix(hex_part, 16)
        {
            return Ok(i);
        }
        if let Ok(i) = trimmed.parse::<i128>() {
            return Ok(i);
        }
    }
    Err(CodecError::TypeMismatch {
        expected: format!("signed integer for `{field_name}`"),
        actual: json_type_label(val),
    })
}

fn parse_json_f64(val: &serde_json::Value, field_name: &str) -> Result<f64, CodecError> {
    if let Some(f) = val.as_f64() {
        return Ok(f);
    }
    if let serde_json::Value::Number(num) = val
        && let Ok(f) = num.to_string().parse::<f64>()
    {
        return Ok(f);
    }
    if let Some(s) = val.as_str()
        && let Ok(f) = s.trim().parse::<f64>()
    {
        return Ok(f);
    }
    Err(CodecError::TypeMismatch {
        expected: format!("floating-point number for `{field_name}`"),
        actual: json_type_label(val),
    })
}

fn json_type_label(val: &serde_json::Value) -> String {
    match val {
        serde_json::Value::Null => "null".to_string(),
        serde_json::Value::Bool(_) => "bool".to_string(),
        serde_json::Value::Number(_) => "number".to_string(),
        serde_json::Value::String(_) => "string".to_string(),
        serde_json::Value::Array(_) => "array".to_string(),
        serde_json::Value::Object(_) => "object".to_string(),
    }
}

// ============================================================================
// Standard Matter 1.6 Cluster Schemas
// ============================================================================

fn global_cluster_attributes() -> Vec<CustomAttributeDef> {
    vec![
        CustomAttributeDef::read_only(
            GLOBAL_ATTR_GENERATED_COMMAND_LIST,
            "generatedCommandList",
            ClusterFieldType::array(ClusterFieldType::UInt32),
        ),
        CustomAttributeDef::read_only(
            GLOBAL_ATTR_ACCEPTED_COMMAND_LIST,
            "acceptedCommandList",
            ClusterFieldType::array(ClusterFieldType::UInt32),
        ),
        CustomAttributeDef::read_only(
            GLOBAL_ATTR_EVENT_LIST,
            "eventList",
            ClusterFieldType::array(ClusterFieldType::UInt32),
        ),
        CustomAttributeDef::read_only(
            GLOBAL_ATTR_ATTRIBUTE_LIST,
            "attributeList",
            ClusterFieldType::array(ClusterFieldType::UInt32),
        ),
        CustomAttributeDef::read_only(
            GLOBAL_ATTR_FEATURE_MAP,
            "featureMap",
            ClusterFieldType::Bitmap32,
        ),
        CustomAttributeDef::read_only(
            GLOBAL_ATTR_CLUSTER_REVISION,
            "clusterRevision",
            ClusterFieldType::UInt16,
        ),
    ]
}

/// Return the built-in standard Matter 1.6 cluster schemas, a named subset of the standard
/// clusters that includes the ten Concentration Measurement clusters.
#[must_use]
pub fn standard_cluster_schemas() -> Vec<CustomClusterSchema> {
    let mut schemas = vec![
        identify_cluster_schema(),
        groups_cluster_schema(),
        on_off_cluster_schema(),
        level_control_cluster_schema(),
        descriptor_cluster_schema(),
        binding_cluster_schema(),
        access_control_cluster_schema(),
        basic_information_cluster_schema(),
        ota_software_update_provider_cluster_schema(),
        ota_software_update_requestor_cluster_schema(),
        general_commissioning_cluster_schema(),
        network_commissioning_cluster_schema(),
        general_diagnostics_cluster_schema(),
        software_diagnostics_cluster_schema(),
        thread_network_diagnostics_cluster_schema(),
        wifi_network_diagnostics_cluster_schema(),
        ethernet_network_diagnostics_cluster_schema(),
        time_synchronization_cluster_schema(),
        bridged_device_basic_information_cluster_schema(),
        administrator_commissioning_cluster_schema(),
        op_creds_cluster_schema(),
        group_key_management_cluster_schema(),
        fixed_label_cluster_schema(),
        user_label_cluster_schema(),
        boolean_state_cluster_schema(),
        icd_management_cluster_schema(),
        scenes_management_cluster_schema(),
        electrical_power_measurement_cluster_schema(),
        electrical_energy_measurement_cluster_schema(),
        door_lock_cluster_schema(),
        window_covering_cluster_schema(),
        thermostat_cluster_schema(),
        color_control_cluster_schema(),
        temperature_measurement_cluster_schema(),
        relative_humidity_measurement_cluster_schema(),
        occupancy_sensing_cluster_schema(),
        camera_av_stream_management_cluster(),
        webrtc_transport_provider_cluster(),
        webrtc_transport_requestor_cluster(),
        chime_cluster(),
    ];
    schemas.extend(
        CONCENTRATION_MEASUREMENT_CLUSTERS
            .iter()
            .map(|&(cluster_id, name)| concentration_measurement_cluster_schema(cluster_id, name)),
    );
    schemas
}

fn identify_cluster_schema() -> CustomClusterSchema {
    CustomClusterSchema::new_standard(0x0003, "Identify")
        .with_attributes(vec![
            CustomAttributeDef::read_write(0x0000, "identifyTime", ClusterFieldType::UInt16),
            CustomAttributeDef::read_only(0x0001, "identifyType", ClusterFieldType::UInt8),
        ])
        .with_commands(vec![
            CustomCommandDef::new(
                0x00,
                "identify",
                vec![ClusterFieldSchema::new(
                    0,
                    "identifyTime",
                    ClusterFieldType::UInt16,
                )],
            ),
            CustomCommandDef::new(
                0x40,
                "triggerEffect",
                vec![
                    ClusterFieldSchema::new(0, "effectIdentifier", ClusterFieldType::UInt8),
                    ClusterFieldSchema::new(1, "effectVariant", ClusterFieldType::UInt8),
                ],
            ),
        ])
}

fn groups_cluster_schema() -> CustomClusterSchema {
    CustomClusterSchema::new_standard(0x0004, "Groups")
        .with_attributes(vec![CustomAttributeDef::read_only(
            0x0000,
            "nameSupport",
            ClusterFieldType::Bitmap32,
        )])
        .with_commands(vec![
            CustomCommandDef::new(
                0x00,
                "addGroup",
                vec![
                    ClusterFieldSchema::new(0, "groupId", ClusterFieldType::UInt16),
                    ClusterFieldSchema::new(1, "groupName", ClusterFieldType::Utf8String),
                ],
            )
            .with_response(
                0x00,
                vec![
                    ClusterFieldSchema::new(0, "status", ClusterFieldType::UInt8),
                    ClusterFieldSchema::new(1, "groupId", ClusterFieldType::UInt16),
                ],
            ),
            CustomCommandDef::new(
                0x01,
                "viewGroup",
                vec![ClusterFieldSchema::new(
                    0,
                    "groupId",
                    ClusterFieldType::UInt16,
                )],
            )
            .with_response(
                0x01,
                vec![
                    ClusterFieldSchema::new(0, "status", ClusterFieldType::UInt8),
                    ClusterFieldSchema::new(1, "groupId", ClusterFieldType::UInt16),
                    ClusterFieldSchema::new(2, "groupName", ClusterFieldType::Utf8String),
                ],
            ),
            CustomCommandDef::new(
                0x02,
                "getGroupMembership",
                vec![ClusterFieldSchema::new(
                    0,
                    "groupList",
                    ClusterFieldType::array(ClusterFieldType::UInt16),
                )],
            )
            .with_response(
                0x02,
                vec![
                    ClusterFieldSchema::new(
                        0,
                        "capacity",
                        ClusterFieldType::nullable(ClusterFieldType::UInt8),
                    ),
                    ClusterFieldSchema::new(
                        1,
                        "groupList",
                        ClusterFieldType::array(ClusterFieldType::UInt16),
                    ),
                ],
            ),
            CustomCommandDef::new(
                0x03,
                "removeGroup",
                vec![ClusterFieldSchema::new(
                    0,
                    "groupId",
                    ClusterFieldType::UInt16,
                )],
            )
            .with_response(
                0x03,
                vec![
                    ClusterFieldSchema::new(0, "status", ClusterFieldType::UInt8),
                    ClusterFieldSchema::new(1, "groupId", ClusterFieldType::UInt16),
                ],
            ),
            CustomCommandDef::new(0x04, "removeAllGroups", Vec::new()),
            CustomCommandDef::new(
                0x05,
                "addGroupIfIdentifying",
                vec![
                    ClusterFieldSchema::new(0, "groupId", ClusterFieldType::UInt16),
                    ClusterFieldSchema::new(1, "groupName", ClusterFieldType::Utf8String),
                ],
            ),
        ])
}

fn on_off_cluster_schema() -> CustomClusterSchema {
    CustomClusterSchema::new_standard(0x0006, "OnOff")
        .with_attributes(vec![
            CustomAttributeDef::read_only(0x0000, "onOff", ClusterFieldType::Bool),
            CustomAttributeDef::read_only(0x4000, "globalSceneControl", ClusterFieldType::Bool),
            CustomAttributeDef::read_write(0x4001, "onTime", ClusterFieldType::UInt16),
            CustomAttributeDef::read_write(0x4002, "offWaitTime", ClusterFieldType::UInt16),
            CustomAttributeDef::read_write(
                0x4003,
                "startUpOnOff",
                ClusterFieldType::nullable(ClusterFieldType::UInt8),
            ),
        ])
        .with_commands(vec![
            CustomCommandDef::new(0x00, "off", Vec::new()),
            CustomCommandDef::new(0x01, "on", Vec::new()),
            CustomCommandDef::new(0x02, "toggle", Vec::new()),
            CustomCommandDef::new(
                0x40,
                "offWithEffect",
                vec![
                    ClusterFieldSchema::new(0, "effectIdentifier", ClusterFieldType::UInt8),
                    ClusterFieldSchema::new(1, "effectVariant", ClusterFieldType::UInt8),
                ],
            ),
            CustomCommandDef::new(0x41, "onWithRecallGlobalScene", Vec::new()),
            CustomCommandDef::new(
                0x42,
                "onWithTimedOff",
                vec![
                    ClusterFieldSchema::new(0, "onOffControl", ClusterFieldType::Bitmap32),
                    ClusterFieldSchema::new(1, "onTime", ClusterFieldType::UInt16),
                    ClusterFieldSchema::new(2, "offWaitTime", ClusterFieldType::UInt16),
                ],
            ),
        ])
}

fn level_control_cluster_schema() -> CustomClusterSchema {
    let move_to_level_fields = vec![
        ClusterFieldSchema::new(0, "level", ClusterFieldType::UInt8),
        ClusterFieldSchema::optional(
            1,
            "transitionTime",
            ClusterFieldType::nullable(ClusterFieldType::UInt16),
        ),
        ClusterFieldSchema::optional(2, "optionsMask", ClusterFieldType::Bitmap32),
        ClusterFieldSchema::optional(3, "optionsOverride", ClusterFieldType::Bitmap32),
    ];
    let stop_fields = vec![
        ClusterFieldSchema::optional(0, "optionsMask", ClusterFieldType::Bitmap32),
        ClusterFieldSchema::optional(1, "optionsOverride", ClusterFieldType::Bitmap32),
    ];

    CustomClusterSchema::new_standard(0x0008, "LevelControl")
        .with_attributes(vec![
            CustomAttributeDef::read_only(
                0x0000,
                "currentLevel",
                ClusterFieldType::nullable(ClusterFieldType::UInt8),
            ),
            CustomAttributeDef::read_only(0x0001, "remainingTime", ClusterFieldType::UInt16),
            CustomAttributeDef::read_only(0x0002, "minLevel", ClusterFieldType::UInt8),
            CustomAttributeDef::read_only(0x0003, "maxLevel", ClusterFieldType::UInt8),
            CustomAttributeDef::read_write(0x000f, "options", ClusterFieldType::Bitmap32),
            CustomAttributeDef::read_write(0x0010, "onOffTransitionTime", ClusterFieldType::UInt16),
            CustomAttributeDef::read_write(
                0x0011,
                "onLevel",
                ClusterFieldType::nullable(ClusterFieldType::UInt8),
            ),
            CustomAttributeDef::read_write(
                0x4000,
                "startUpCurrentLevel",
                ClusterFieldType::nullable(ClusterFieldType::UInt8),
            ),
        ])
        .with_commands(vec![
            CustomCommandDef::new(0x00, "moveToLevel", move_to_level_fields.clone()),
            CustomCommandDef::new(
                0x01,
                "move",
                vec![
                    ClusterFieldSchema::new(0, "moveMode", ClusterFieldType::UInt8),
                    ClusterFieldSchema::optional(
                        1,
                        "rate",
                        ClusterFieldType::nullable(ClusterFieldType::UInt8),
                    ),
                    ClusterFieldSchema::optional(2, "optionsMask", ClusterFieldType::Bitmap32),
                    ClusterFieldSchema::optional(3, "optionsOverride", ClusterFieldType::Bitmap32),
                ],
            ),
            CustomCommandDef::new(
                0x02,
                "step",
                vec![
                    ClusterFieldSchema::new(0, "stepMode", ClusterFieldType::UInt8),
                    ClusterFieldSchema::new(1, "stepSize", ClusterFieldType::UInt8),
                    ClusterFieldSchema::optional(
                        2,
                        "transitionTime",
                        ClusterFieldType::nullable(ClusterFieldType::UInt16),
                    ),
                    ClusterFieldSchema::optional(3, "optionsMask", ClusterFieldType::Bitmap32),
                    ClusterFieldSchema::optional(4, "optionsOverride", ClusterFieldType::Bitmap32),
                ],
            ),
            CustomCommandDef::new(0x03, "stop", stop_fields.clone()),
            CustomCommandDef::new(0x04, "moveToLevelWithOnOff", move_to_level_fields),
            CustomCommandDef::new(0x07, "stopWithOnOff", stop_fields),
        ])
}

fn descriptor_cluster_schema() -> CustomClusterSchema {
    let device_type_struct = ClusterFieldType::structure(vec![
        ClusterFieldSchema::new(0, "deviceType", ClusterFieldType::UInt32),
        ClusterFieldSchema::new(1, "revision", ClusterFieldType::UInt16),
    ]);
    let semantic_tag_struct = ClusterFieldType::structure(vec![
        ClusterFieldSchema::optional(
            0,
            "mfgCode",
            ClusterFieldType::nullable(ClusterFieldType::UInt16),
        ),
        ClusterFieldSchema::new(1, "namespaceId", ClusterFieldType::UInt8),
        ClusterFieldSchema::new(2, "tag", ClusterFieldType::UInt8),
        ClusterFieldSchema::optional(
            3,
            "label",
            ClusterFieldType::nullable(ClusterFieldType::Utf8String),
        ),
    ]);

    CustomClusterSchema::new_standard(0x001D, "Descriptor").with_attributes(vec![
        CustomAttributeDef::read_only(
            0x0000,
            "deviceTypeList",
            ClusterFieldType::array(device_type_struct),
        ),
        CustomAttributeDef::read_only(
            0x0001,
            "serverList",
            ClusterFieldType::array(ClusterFieldType::UInt32),
        ),
        CustomAttributeDef::read_only(
            0x0002,
            "clientList",
            ClusterFieldType::array(ClusterFieldType::UInt32),
        ),
        CustomAttributeDef::read_only(
            0x0003,
            "partsList",
            ClusterFieldType::array(ClusterFieldType::UInt16),
        ),
        CustomAttributeDef::read_only(
            0x0004,
            "tagList",
            ClusterFieldType::array(semantic_tag_struct.clone()),
        ),
        CustomAttributeDef::read_only(0x0005, "endpointUniqueId", ClusterFieldType::Utf8String),
    ])
}

fn binding_cluster_schema() -> CustomClusterSchema {
    let target_struct = ClusterFieldType::structure(vec![
        ClusterFieldSchema::optional(1, "node", ClusterFieldType::UInt64),
        ClusterFieldSchema::optional(2, "group", ClusterFieldType::UInt16),
        ClusterFieldSchema::optional(3, "endpoint", ClusterFieldType::UInt16),
        ClusterFieldSchema::optional(4, "cluster", ClusterFieldType::UInt32),
        ClusterFieldSchema::optional(254, "fabricIndex", ClusterFieldType::UInt8),
    ]);

    CustomClusterSchema::new_standard(0x001E, "Binding").with_attributes(vec![
        CustomAttributeDef::read_write(0x0000, "binding", ClusterFieldType::array(target_struct)),
    ])
}

fn access_control_cluster_schema() -> CustomClusterSchema {
    let acl_target_struct = ClusterFieldType::structure(vec![
        ClusterFieldSchema::optional(
            0,
            "cluster",
            ClusterFieldType::nullable(ClusterFieldType::UInt32),
        ),
        ClusterFieldSchema::optional(
            1,
            "endpoint",
            ClusterFieldType::nullable(ClusterFieldType::UInt16),
        ),
        ClusterFieldSchema::optional(
            2,
            "deviceType",
            ClusterFieldType::nullable(ClusterFieldType::UInt32),
        ),
    ]);
    let acl_entry_struct = ClusterFieldType::structure(vec![
        ClusterFieldSchema::new(1, "privilege", ClusterFieldType::UInt8),
        ClusterFieldSchema::new(2, "authMode", ClusterFieldType::UInt8),
        ClusterFieldSchema::optional(
            3,
            "subjects",
            ClusterFieldType::nullable(ClusterFieldType::array(ClusterFieldType::UInt64)),
        ),
        ClusterFieldSchema::optional(
            4,
            "targets",
            ClusterFieldType::nullable(ClusterFieldType::array(acl_target_struct)),
        ),
        ClusterFieldSchema::optional(254, "fabricIndex", ClusterFieldType::UInt8),
    ]);
    let acl_ext_struct = ClusterFieldType::structure(vec![
        ClusterFieldSchema::new(1, "data", ClusterFieldType::OctetString),
        ClusterFieldSchema::optional(254, "fabricIndex", ClusterFieldType::UInt8),
    ]);

    CustomClusterSchema::new_standard(0x001F, "AccessControl")
        .with_attributes(vec![
            CustomAttributeDef::read_write(
                0x0000,
                "acl",
                ClusterFieldType::array(acl_entry_struct.clone()),
            ),
            CustomAttributeDef::read_write(
                0x0001,
                "extension",
                ClusterFieldType::array(acl_ext_struct.clone()),
            ),
            CustomAttributeDef::read_only(
                0x0002,
                "subjectsPerAccessControlEntry",
                ClusterFieldType::UInt16,
            ),
            CustomAttributeDef::read_only(
                0x0003,
                "targetsPerAccessControlEntry",
                ClusterFieldType::UInt16,
            ),
            CustomAttributeDef::read_only(
                0x0004,
                "accessControlEntriesPerFabric",
                ClusterFieldType::UInt16,
            ),
        ])
        .with_events(vec![
            CustomEventDef::new(
                0x00,
                "accessControlEntryChanged",
                vec![
                    ClusterFieldSchema::optional(
                        1,
                        "adminNodeId",
                        ClusterFieldType::nullable(ClusterFieldType::UInt64),
                    ),
                    ClusterFieldSchema::optional(
                        2,
                        "adminPasscodeId",
                        ClusterFieldType::nullable(ClusterFieldType::UInt16),
                    ),
                    ClusterFieldSchema::new(3, "changeType", ClusterFieldType::UInt8),
                    ClusterFieldSchema::optional(
                        4,
                        "latestValue",
                        ClusterFieldType::nullable(acl_entry_struct),
                    ),
                    ClusterFieldSchema::optional(254, "fabricIndex", ClusterFieldType::UInt8),
                ],
            ),
            CustomEventDef::new(
                0x01,
                "accessControlExtensionChanged",
                vec![
                    ClusterFieldSchema::optional(
                        1,
                        "adminNodeId",
                        ClusterFieldType::nullable(ClusterFieldType::UInt64),
                    ),
                    ClusterFieldSchema::optional(
                        2,
                        "adminPasscodeId",
                        ClusterFieldType::nullable(ClusterFieldType::UInt16),
                    ),
                    ClusterFieldSchema::new(3, "changeType", ClusterFieldType::UInt8),
                    ClusterFieldSchema::optional(
                        4,
                        "latestValue",
                        ClusterFieldType::nullable(acl_ext_struct),
                    ),
                    ClusterFieldSchema::optional(254, "fabricIndex", ClusterFieldType::UInt8),
                ],
            ),
        ])
}

fn basic_information_cluster_schema() -> CustomClusterSchema {
    let cap_minima_struct = ClusterFieldType::structure(vec![
        ClusterFieldSchema::new(0, "caseSessionsPerFabric", ClusterFieldType::UInt16),
        ClusterFieldSchema::new(1, "subscriptionsPerFabric", ClusterFieldType::UInt16),
    ]);
    let appearance_struct = ClusterFieldType::structure(vec![
        ClusterFieldSchema::new(0, "finish", ClusterFieldType::UInt8),
        ClusterFieldSchema::optional(
            1,
            "primaryColor",
            ClusterFieldType::nullable(ClusterFieldType::UInt8),
        ),
    ]);

    CustomClusterSchema::new_standard(0x0028, "BasicInformation")
        .with_attributes(vec![
            CustomAttributeDef::read_only(0x0000, "dataModelRevision", ClusterFieldType::UInt16),
            CustomAttributeDef::read_only(0x0001, "vendorName", ClusterFieldType::Utf8String),
            CustomAttributeDef::read_only(0x0002, "vendorId", ClusterFieldType::UInt16),
            CustomAttributeDef::read_only(0x0003, "productName", ClusterFieldType::Utf8String),
            CustomAttributeDef::read_only(0x0004, "productId", ClusterFieldType::UInt16),
            CustomAttributeDef::read_write(0x0005, "nodeLabel", ClusterFieldType::Utf8String),
            CustomAttributeDef::read_write(0x0006, "location", ClusterFieldType::Utf8String),
            CustomAttributeDef::read_only(0x0007, "hardwareVersion", ClusterFieldType::UInt16),
            CustomAttributeDef::read_only(
                0x0008,
                "hardwareVersionString",
                ClusterFieldType::Utf8String,
            ),
            CustomAttributeDef::read_only(0x0009, "softwareVersion", ClusterFieldType::UInt32),
            CustomAttributeDef::read_only(
                0x000a,
                "softwareVersionString",
                ClusterFieldType::Utf8String,
            ),
            CustomAttributeDef::read_only(
                0x000b,
                "manufacturingDate",
                ClusterFieldType::Utf8String,
            ),
            CustomAttributeDef::read_only(0x000c, "partNumber", ClusterFieldType::Utf8String),
            CustomAttributeDef::read_only(0x000d, "productUrl", ClusterFieldType::Utf8String),
            CustomAttributeDef::read_only(0x000e, "productLabel", ClusterFieldType::Utf8String),
            CustomAttributeDef::read_only(0x000f, "serialNumber", ClusterFieldType::Utf8String),
            CustomAttributeDef::read_write(0x0010, "localConfigDisabled", ClusterFieldType::Bool),
            CustomAttributeDef::read_only(0x0011, "reachable", ClusterFieldType::Bool),
            CustomAttributeDef::read_only(0x0012, "uniqueId", ClusterFieldType::Utf8String),
            CustomAttributeDef::read_only(0x0013, "capabilityMinima", cap_minima_struct),
            CustomAttributeDef::read_only(0x0014, "productAppearance", appearance_struct),
            CustomAttributeDef::read_only(0x0015, "specificationVersion", ClusterFieldType::UInt32),
            CustomAttributeDef::read_only(0x0016, "maxPathsPerInvoke", ClusterFieldType::UInt16),
        ])
        .with_events(vec![
            CustomEventDef::new(
                0x00,
                "startUp",
                vec![ClusterFieldSchema::new(
                    0,
                    "softwareVersion",
                    ClusterFieldType::UInt32,
                )],
            ),
            CustomEventDef::new(0x01, "shutDown", Vec::new()),
            CustomEventDef::new(
                0x02,
                "leave",
                vec![ClusterFieldSchema::new(
                    0,
                    "fabricIndex",
                    ClusterFieldType::UInt8,
                )],
            ),
            CustomEventDef::new(
                0x03,
                "reachableChanged",
                vec![ClusterFieldSchema::new(
                    0,
                    "reachableNewValue",
                    ClusterFieldType::Bool,
                )],
            ),
        ])
}

fn ota_software_update_provider_cluster_schema() -> CustomClusterSchema {
    CustomClusterSchema::new_standard(0x0029, "OtaSoftwareUpdateProvider")
        .with_aliases(["OTASoftwareUpdateProvider"])
        .with_commands(vec![
            CustomCommandDef::new(
                0x00,
                "queryImage",
                vec![
                    ClusterFieldSchema::new(0, "vendorId", ClusterFieldType::UInt16),
                    ClusterFieldSchema::new(1, "productId", ClusterFieldType::UInt16),
                    ClusterFieldSchema::new(2, "softwareVersion", ClusterFieldType::UInt32),
                    ClusterFieldSchema::optional(
                        3,
                        "protocolsSupported",
                        ClusterFieldType::array(ClusterFieldType::UInt8),
                    ),
                    ClusterFieldSchema::optional(4, "hardwareVersion", ClusterFieldType::UInt16),
                    ClusterFieldSchema::optional(5, "location", ClusterFieldType::Utf8String),
                    ClusterFieldSchema::optional(6, "requestorCanConsent", ClusterFieldType::Bool),
                    ClusterFieldSchema::optional(
                        7,
                        "metadataForProvider",
                        ClusterFieldType::OctetString,
                    ),
                ],
            )
            .with_response(
                0x01,
                vec![
                    ClusterFieldSchema::new(0, "status", ClusterFieldType::UInt8),
                    ClusterFieldSchema::optional(1, "delayedActionTime", ClusterFieldType::UInt32),
                    ClusterFieldSchema::optional(2, "imageUri", ClusterFieldType::Utf8String),
                    ClusterFieldSchema::optional(3, "softwareVersion", ClusterFieldType::UInt32),
                    ClusterFieldSchema::optional(
                        4,
                        "softwareVersionString",
                        ClusterFieldType::Utf8String,
                    ),
                    ClusterFieldSchema::optional(5, "updateToken", ClusterFieldType::OctetString),
                    ClusterFieldSchema::optional(6, "userConsentNeeded", ClusterFieldType::Bool),
                    ClusterFieldSchema::optional(
                        7,
                        "metadataForRequestor",
                        ClusterFieldType::OctetString,
                    ),
                ],
            ),
            CustomCommandDef::new(
                0x02,
                "applyUpdateRequest",
                vec![
                    ClusterFieldSchema::new(0, "updateToken", ClusterFieldType::OctetString),
                    ClusterFieldSchema::new(1, "newVersion", ClusterFieldType::UInt32),
                ],
            )
            .with_response(
                0x03,
                vec![
                    ClusterFieldSchema::new(0, "action", ClusterFieldType::UInt8),
                    ClusterFieldSchema::new(1, "delayedActionTime", ClusterFieldType::UInt32),
                ],
            ),
            CustomCommandDef::new(
                0x04,
                "notifyUpdateApplied",
                vec![
                    ClusterFieldSchema::new(0, "updateToken", ClusterFieldType::OctetString),
                    ClusterFieldSchema::new(1, "softwareVersion", ClusterFieldType::UInt32),
                ],
            ),
        ])
}

fn ota_software_update_requestor_cluster_schema() -> CustomClusterSchema {
    let provider_location_struct = ClusterFieldType::structure(vec![
        ClusterFieldSchema::new(1, "providerNodeId", ClusterFieldType::UInt64),
        ClusterFieldSchema::new(2, "endpoint", ClusterFieldType::UInt16),
        ClusterFieldSchema::optional(254, "fabricIndex", ClusterFieldType::UInt8),
    ]);

    CustomClusterSchema::new_standard(0x002A, "OtaSoftwareUpdateRequestor")
        .with_aliases(["OTASoftwareUpdateRequestor"])
        .with_attributes(vec![
            CustomAttributeDef::read_write(
                0x0000,
                "defaultOtaProviders",
                ClusterFieldType::array(provider_location_struct),
            ),
            CustomAttributeDef::read_only(0x0001, "updatePossible", ClusterFieldType::Bool),
            CustomAttributeDef::read_only(0x0002, "updateState", ClusterFieldType::UInt8),
            CustomAttributeDef::read_only(
                0x0003,
                "updateStateProgress",
                ClusterFieldType::nullable(ClusterFieldType::UInt8),
            ),
        ])
        .with_commands(vec![CustomCommandDef::new(
            0x00,
            "announceOtaProvider",
            vec![
                ClusterFieldSchema::new(0, "providerNodeId", ClusterFieldType::UInt64),
                ClusterFieldSchema::new(1, "vendorId", ClusterFieldType::UInt16),
                ClusterFieldSchema::new(2, "announcementReason", ClusterFieldType::UInt8),
                ClusterFieldSchema::optional(3, "metadataForNode", ClusterFieldType::OctetString),
                ClusterFieldSchema::new(4, "endpoint", ClusterFieldType::UInt16),
            ],
        )])
        .with_events(vec![
            CustomEventDef::new(
                0x00,
                "stateTransition",
                vec![
                    ClusterFieldSchema::new(0, "previousState", ClusterFieldType::UInt8),
                    ClusterFieldSchema::new(1, "newState", ClusterFieldType::UInt8),
                    ClusterFieldSchema::new(2, "reason", ClusterFieldType::UInt8),
                    ClusterFieldSchema::optional(
                        3,
                        "targetSoftwareVersion",
                        ClusterFieldType::nullable(ClusterFieldType::UInt32),
                    ),
                ],
            ),
            CustomEventDef::new(
                0x01,
                "versionApplied",
                vec![
                    ClusterFieldSchema::new(0, "softwareVersion", ClusterFieldType::UInt32),
                    ClusterFieldSchema::new(1, "productId", ClusterFieldType::UInt16),
                ],
            ),
            CustomEventDef::new(
                0x02,
                "downloadError",
                vec![
                    ClusterFieldSchema::new(0, "softwareVersion", ClusterFieldType::UInt32),
                    ClusterFieldSchema::new(1, "bytesDownloaded", ClusterFieldType::UInt64),
                    ClusterFieldSchema::optional(
                        2,
                        "progressPercent",
                        ClusterFieldType::nullable(ClusterFieldType::UInt8),
                    ),
                    ClusterFieldSchema::optional(
                        3,
                        "platformCode",
                        ClusterFieldType::nullable(ClusterFieldType::Int64),
                    ),
                ],
            ),
        ])
}

fn general_commissioning_cluster_schema() -> CustomClusterSchema {
    let basic_comm_info_struct = ClusterFieldType::structure(vec![
        ClusterFieldSchema::new(0, "failSafeExpiryLengthSeconds", ClusterFieldType::UInt16),
        ClusterFieldSchema::new(1, "maxCumulativeFailsafeSeconds", ClusterFieldType::UInt16),
    ]);
    let comm_resp_fields = vec![
        ClusterFieldSchema::new(0, "errorCode", ClusterFieldType::UInt8),
        ClusterFieldSchema::optional(1, "debugText", ClusterFieldType::Utf8String),
    ];

    CustomClusterSchema::new_standard(0x0030, "GeneralCommissioning")
        .with_attributes(vec![
            CustomAttributeDef::read_write(0x0000, "breadcrumb", ClusterFieldType::UInt64),
            CustomAttributeDef::read_only(0x0001, "basicCommissioningInfo", basic_comm_info_struct),
            CustomAttributeDef::read_only(0x0002, "regulatoryConfig", ClusterFieldType::UInt8),
            CustomAttributeDef::read_only(0x0003, "locationCapability", ClusterFieldType::UInt8),
            CustomAttributeDef::read_only(
                0x0004,
                "supportsConcurrentConnection",
                ClusterFieldType::Bool,
            ),
        ])
        .with_commands(vec![
            CustomCommandDef::new(
                0x00,
                "armFailSafe",
                vec![
                    ClusterFieldSchema::new(0, "expiryLengthSeconds", ClusterFieldType::UInt16),
                    ClusterFieldSchema::new(1, "breadcrumb", ClusterFieldType::UInt64),
                ],
            )
            .with_response(0x01, comm_resp_fields.clone()),
            CustomCommandDef::new(
                0x02,
                "setRegulatoryConfig",
                vec![
                    ClusterFieldSchema::new(0, "newRegulatoryConfig", ClusterFieldType::UInt8),
                    ClusterFieldSchema::new(1, "countryCode", ClusterFieldType::Utf8String),
                    ClusterFieldSchema::new(2, "breadcrumb", ClusterFieldType::UInt64),
                ],
            )
            .with_response(0x03, comm_resp_fields.clone()),
            CustomCommandDef::new(0x04, "commissioningComplete", Vec::new())
                .with_response(0x05, comm_resp_fields),
        ])
}

fn network_commissioning_cluster_schema() -> CustomClusterSchema {
    let network_info_struct = ClusterFieldType::structure(vec![
        ClusterFieldSchema::new(0, "networkId", ClusterFieldType::OctetString),
        ClusterFieldSchema::new(1, "connected", ClusterFieldType::Bool),
    ]);
    let config_resp_fields = vec![
        ClusterFieldSchema::new(0, "networkingStatus", ClusterFieldType::UInt8),
        ClusterFieldSchema::optional(1, "debugText", ClusterFieldType::Utf8String),
        ClusterFieldSchema::optional(2, "networkIndex", ClusterFieldType::UInt8),
    ];

    CustomClusterSchema::new_standard(0x0031, "NetworkCommissioning")
        .with_attributes(vec![
            CustomAttributeDef::read_only(0x0000, "maxNetworks", ClusterFieldType::UInt8),
            CustomAttributeDef::read_only(
                0x0001,
                "networks",
                ClusterFieldType::array(network_info_struct),
            ),
            CustomAttributeDef::read_only(0x0002, "scanMaxTimeSeconds", ClusterFieldType::UInt8),
            CustomAttributeDef::read_only(0x0003, "connectMaxTimeSeconds", ClusterFieldType::UInt8),
            CustomAttributeDef::read_write(0x0004, "interfaceEnabled", ClusterFieldType::Bool),
            CustomAttributeDef::read_only(
                0x0005,
                "lastNetworkingStatus",
                ClusterFieldType::nullable(ClusterFieldType::UInt8),
            ),
            CustomAttributeDef::read_only(
                0x0006,
                "lastNetworkId",
                ClusterFieldType::nullable(ClusterFieldType::OctetString),
            ),
            CustomAttributeDef::read_only(
                0x0007,
                "lastConnectErrorValue",
                ClusterFieldType::nullable(ClusterFieldType::Int32),
            ),
        ])
        .with_commands(vec![
            CustomCommandDef::new(
                0x00,
                "scanNetworks",
                vec![
                    ClusterFieldSchema::optional(
                        0,
                        "ssid",
                        ClusterFieldType::nullable(ClusterFieldType::OctetString),
                    ),
                    ClusterFieldSchema::optional(1, "breadcrumb", ClusterFieldType::UInt64),
                ],
            )
            .with_response(
                0x01,
                vec![
                    ClusterFieldSchema::new(0, "networkingStatus", ClusterFieldType::UInt8),
                    ClusterFieldSchema::optional(1, "debugText", ClusterFieldType::Utf8String),
                ],
            ),
            CustomCommandDef::new(
                0x02,
                "addOrUpdateWiFiNetwork",
                vec![
                    ClusterFieldSchema::new(0, "ssid", ClusterFieldType::OctetString),
                    ClusterFieldSchema::new(1, "credentials", ClusterFieldType::OctetString),
                    ClusterFieldSchema::optional(2, "breadcrumb", ClusterFieldType::UInt64),
                ],
            )
            .with_response(0x05, config_resp_fields.clone()),
            CustomCommandDef::new(
                0x03,
                "addOrUpdateThreadNetwork",
                vec![
                    ClusterFieldSchema::new(0, "operationalDataset", ClusterFieldType::OctetString),
                    ClusterFieldSchema::optional(1, "breadcrumb", ClusterFieldType::UInt64),
                ],
            )
            .with_response(0x05, config_resp_fields.clone()),
            CustomCommandDef::new(
                0x04,
                "removeNetwork",
                vec![
                    ClusterFieldSchema::new(0, "networkId", ClusterFieldType::OctetString),
                    ClusterFieldSchema::optional(1, "breadcrumb", ClusterFieldType::UInt64),
                ],
            )
            .with_response(0x05, config_resp_fields),
            CustomCommandDef::new(
                0x06,
                "connectNetwork",
                vec![
                    ClusterFieldSchema::new(0, "networkId", ClusterFieldType::OctetString),
                    ClusterFieldSchema::optional(1, "breadcrumb", ClusterFieldType::UInt64),
                ],
            )
            .with_response(
                0x07,
                vec![
                    ClusterFieldSchema::new(0, "networkingStatus", ClusterFieldType::UInt8),
                    ClusterFieldSchema::optional(1, "debugText", ClusterFieldType::Utf8String),
                    ClusterFieldSchema::optional(
                        2,
                        "errorValue",
                        ClusterFieldType::nullable(ClusterFieldType::Int32),
                    ),
                ],
            ),
        ])
}

fn general_diagnostics_cluster_schema() -> CustomClusterSchema {
    let net_if_struct = ClusterFieldType::structure(vec![
        ClusterFieldSchema::new(0, "name", ClusterFieldType::Utf8String),
        ClusterFieldSchema::new(1, "isOperational", ClusterFieldType::Bool),
        ClusterFieldSchema::optional(
            2,
            "offPremiseServicesReachableIPv4",
            ClusterFieldType::nullable(ClusterFieldType::Bool),
        ),
        ClusterFieldSchema::optional(
            3,
            "offPremiseServicesReachableIPv6",
            ClusterFieldType::nullable(ClusterFieldType::Bool),
        ),
        ClusterFieldSchema::new(4, "hardwareAddress", ClusterFieldType::OctetString),
        ClusterFieldSchema::optional(
            5,
            "iPv4Addresses",
            ClusterFieldType::array(ClusterFieldType::OctetString),
        ),
        ClusterFieldSchema::optional(
            6,
            "iPv6Addresses",
            ClusterFieldType::array(ClusterFieldType::OctetString),
        ),
        ClusterFieldSchema::new(7, "type", ClusterFieldType::UInt8),
    ]);

    CustomClusterSchema::new_standard(0x0033, "GeneralDiagnostics")
        .with_attributes(vec![
            CustomAttributeDef::read_only(
                0x0000,
                "networkInterfaces",
                ClusterFieldType::array(net_if_struct),
            ),
            CustomAttributeDef::read_only(0x0001, "rebootCount", ClusterFieldType::UInt16),
            CustomAttributeDef::read_only(0x0002, "upTime", ClusterFieldType::UInt64),
            CustomAttributeDef::read_only(
                0x0003,
                "totalOperationalHours",
                ClusterFieldType::UInt32,
            ),
            CustomAttributeDef::read_only(0x0004, "bootReason", ClusterFieldType::UInt8),
            CustomAttributeDef::read_only(
                0x0008,
                "testEventTriggersEnabled",
                ClusterFieldType::Bool,
            ),
        ])
        .with_commands(vec![CustomCommandDef::new(
            0x00,
            "testEventTrigger",
            vec![
                ClusterFieldSchema::new(0, "enableKey", ClusterFieldType::OctetString),
                ClusterFieldSchema::new(1, "eventTrigger", ClusterFieldType::UInt64),
            ],
        )])
        .with_events(vec![CustomEventDef::new(
            0x03,
            "bootReason",
            vec![ClusterFieldSchema::new(
                0,
                "bootReason",
                ClusterFieldType::UInt8,
            )],
        )])
}

fn software_diagnostics_cluster_schema() -> CustomClusterSchema {
    let thread_metric_struct = ClusterFieldType::structure(vec![
        ClusterFieldSchema::new(0, "id", ClusterFieldType::UInt64),
        ClusterFieldSchema::optional(1, "name", ClusterFieldType::Utf8String),
        ClusterFieldSchema::optional(2, "stackFreeCurrent", ClusterFieldType::UInt32),
        ClusterFieldSchema::optional(3, "stackFreeMinimum", ClusterFieldType::UInt32),
        ClusterFieldSchema::optional(4, "stackSize", ClusterFieldType::UInt32),
    ]);

    CustomClusterSchema::new_standard(0x0034, "SoftwareDiagnostics")
        .with_attributes(vec![
            CustomAttributeDef::read_only(
                0x0000,
                "threadMetrics",
                ClusterFieldType::array(thread_metric_struct),
            ),
            CustomAttributeDef::read_only(0x0001, "currentHeapFree", ClusterFieldType::UInt64),
            CustomAttributeDef::read_only(0x0002, "currentHeapUsed", ClusterFieldType::UInt64),
            CustomAttributeDef::read_only(
                0x0003,
                "currentHeapHighWatermark",
                ClusterFieldType::UInt64,
            ),
        ])
        .with_commands(vec![CustomCommandDef::new(
            0x00,
            "resetWatermarks",
            Vec::new(),
        )])
}

fn thread_network_diagnostics_cluster_schema() -> CustomClusterSchema {
    let neighbor_table_struct = ClusterFieldType::structure(vec![
        ClusterFieldSchema::new(0, "extAddress", ClusterFieldType::UInt64),
        ClusterFieldSchema::new(1, "age", ClusterFieldType::UInt32),
        ClusterFieldSchema::new(2, "rloc16", ClusterFieldType::UInt16),
        ClusterFieldSchema::new(3, "linkFrameCounter", ClusterFieldType::UInt32),
        ClusterFieldSchema::new(4, "mleFrameCounter", ClusterFieldType::UInt32),
        ClusterFieldSchema::new(5, "lqi", ClusterFieldType::UInt8),
        ClusterFieldSchema::optional(
            6,
            "averageRssi",
            ClusterFieldType::nullable(ClusterFieldType::Int8),
        ),
        ClusterFieldSchema::optional(
            7,
            "lastRssi",
            ClusterFieldType::nullable(ClusterFieldType::Int8),
        ),
        ClusterFieldSchema::optional(8, "frameErrorRate", ClusterFieldType::UInt8),
        ClusterFieldSchema::optional(9, "messageErrorRate", ClusterFieldType::UInt8),
        ClusterFieldSchema::new(10, "rxOnWhenIdle", ClusterFieldType::Bool),
        ClusterFieldSchema::new(11, "fullThreadDevice", ClusterFieldType::Bool),
        ClusterFieldSchema::new(12, "fullNetworkData", ClusterFieldType::Bool),
        ClusterFieldSchema::new(13, "isChild", ClusterFieldType::Bool),
    ]);
    let route_table_struct = ClusterFieldType::structure(vec![
        ClusterFieldSchema::new(0, "extAddress", ClusterFieldType::UInt64),
        ClusterFieldSchema::new(1, "rloc16", ClusterFieldType::UInt16),
        ClusterFieldSchema::new(2, "routerId", ClusterFieldType::UInt8),
        ClusterFieldSchema::new(3, "nextHop", ClusterFieldType::UInt8),
        ClusterFieldSchema::new(4, "pathCost", ClusterFieldType::UInt8),
        ClusterFieldSchema::new(5, "lqiIn", ClusterFieldType::UInt8),
        ClusterFieldSchema::new(6, "lqiOut", ClusterFieldType::UInt8),
        ClusterFieldSchema::new(7, "age", ClusterFieldType::UInt8),
        ClusterFieldSchema::new(8, "allocated", ClusterFieldType::Bool),
        ClusterFieldSchema::new(9, "linkEstablished", ClusterFieldType::Bool),
    ]);

    CustomClusterSchema::new_standard(0x0035, "ThreadNetworkDiagnostics")
        .with_attributes(vec![
            CustomAttributeDef::read_only(
                0x0000,
                "channel",
                ClusterFieldType::nullable(ClusterFieldType::UInt16),
            ),
            CustomAttributeDef::read_only(
                0x0001,
                "routingRole",
                ClusterFieldType::nullable(ClusterFieldType::UInt8),
            ),
            CustomAttributeDef::read_only(
                0x0002,
                "networkName",
                ClusterFieldType::nullable(ClusterFieldType::Utf8String),
            ),
            CustomAttributeDef::read_only(
                0x0003,
                "panId",
                ClusterFieldType::nullable(ClusterFieldType::UInt16),
            ),
            CustomAttributeDef::read_only(
                0x0004,
                "extendedPanId",
                ClusterFieldType::nullable(ClusterFieldType::UInt64),
            ),
            CustomAttributeDef::read_only(
                0x0005,
                "meshLocalPrefix",
                ClusterFieldType::nullable(ClusterFieldType::OctetString),
            ),
            CustomAttributeDef::read_only(0x0006, "overrunCount", ClusterFieldType::UInt64),
            CustomAttributeDef::read_only(
                0x0007,
                "neighborTable",
                ClusterFieldType::array(neighbor_table_struct),
            ),
            CustomAttributeDef::read_only(
                0x0008,
                "routeTable",
                ClusterFieldType::array(route_table_struct),
            ),
            CustomAttributeDef::read_only(
                0x0009,
                "partitionId",
                ClusterFieldType::nullable(ClusterFieldType::UInt32),
            ),
            CustomAttributeDef::read_only(
                0x000e,
                "rloc16",
                ClusterFieldType::nullable(ClusterFieldType::UInt16),
            ),
            CustomAttributeDef::read_only(
                0x0040,
                "extAddress",
                ClusterFieldType::nullable(ClusterFieldType::UInt64),
            ),
        ])
        .with_commands(vec![CustomCommandDef::new(0x00, "resetCounts", Vec::new())])
}

fn wifi_network_diagnostics_cluster_schema() -> CustomClusterSchema {
    CustomClusterSchema::new_standard(0x0036, "WiFiNetworkDiagnostics")
        .with_attributes(vec![
            CustomAttributeDef::read_only(
                0x0000,
                "bssid",
                ClusterFieldType::nullable(ClusterFieldType::OctetString),
            ),
            CustomAttributeDef::read_only(
                0x0001,
                "securityType",
                ClusterFieldType::nullable(ClusterFieldType::UInt8),
            ),
            CustomAttributeDef::read_only(
                0x0002,
                "wiFiVersion",
                ClusterFieldType::nullable(ClusterFieldType::UInt8),
            ),
            CustomAttributeDef::read_only(
                0x0003,
                "channelNumber",
                ClusterFieldType::nullable(ClusterFieldType::UInt16),
            ),
            CustomAttributeDef::read_only(
                0x0004,
                "rssi",
                ClusterFieldType::nullable(ClusterFieldType::Int8),
            ),
        ])
        .with_commands(vec![CustomCommandDef::new(0x00, "resetCounts", Vec::new())])
}

fn ethernet_network_diagnostics_cluster_schema() -> CustomClusterSchema {
    CustomClusterSchema::new_standard(0x0037, "EthernetNetworkDiagnostics")
        .with_attributes(vec![
            CustomAttributeDef::read_only(
                0x0000,
                "phyRate",
                ClusterFieldType::nullable(ClusterFieldType::UInt8),
            ),
            CustomAttributeDef::read_only(
                0x0001,
                "fullDuplex",
                ClusterFieldType::nullable(ClusterFieldType::Bool),
            ),
            CustomAttributeDef::read_only(0x0002, "packetRxCount", ClusterFieldType::UInt64),
            CustomAttributeDef::read_only(0x0003, "packetTxCount", ClusterFieldType::UInt64),
            CustomAttributeDef::read_only(
                0x0007,
                "carrierDetect",
                ClusterFieldType::nullable(ClusterFieldType::Bool),
            ),
        ])
        .with_commands(vec![CustomCommandDef::new(0x00, "resetCounts", Vec::new())])
}

fn time_synchronization_cluster_schema() -> CustomClusterSchema {
    let trusted_time_source_struct = ClusterFieldType::structure(vec![
        ClusterFieldSchema::new(0, "fabricIndex", ClusterFieldType::UInt8),
        ClusterFieldSchema::new(1, "nodeId", ClusterFieldType::UInt64),
        ClusterFieldSchema::new(2, "endpoint", ClusterFieldType::UInt16),
    ]);
    let fabric_scoped_tts_struct = ClusterFieldType::structure(vec![
        ClusterFieldSchema::new(0, "nodeId", ClusterFieldType::UInt64),
        ClusterFieldSchema::new(1, "endpoint", ClusterFieldType::UInt16),
    ]);
    let time_zone_struct = ClusterFieldType::structure(vec![
        ClusterFieldSchema::new(0, "offset", ClusterFieldType::Int32),
        ClusterFieldSchema::new(1, "validAt", ClusterFieldType::EpochUs),
        ClusterFieldSchema::optional(2, "name", ClusterFieldType::Utf8String),
    ]);
    let dst_offset_struct = ClusterFieldType::structure(vec![
        ClusterFieldSchema::new(0, "offset", ClusterFieldType::Int32),
        ClusterFieldSchema::new(1, "validStarting", ClusterFieldType::EpochUs),
        ClusterFieldSchema::new(
            2,
            "validUntil",
            ClusterFieldType::nullable(ClusterFieldType::EpochUs),
        ),
    ]);

    CustomClusterSchema::new_standard(0x0038, "TimeSynchronization")
        .with_attributes(vec![
            CustomAttributeDef::read_only(
                0x0000,
                "utcTime",
                ClusterFieldType::nullable(ClusterFieldType::EpochUs),
            ),
            CustomAttributeDef::read_only(0x0001, "granularity", ClusterFieldType::UInt8),
            CustomAttributeDef::read_write(0x0002, "timeSource", ClusterFieldType::UInt8),
            CustomAttributeDef::read_only(
                0x0003,
                "trustedTimeSource",
                ClusterFieldType::nullable(trusted_time_source_struct),
            ),
            CustomAttributeDef::read_only(
                0x0004,
                "defaultNtp",
                ClusterFieldType::nullable(ClusterFieldType::Utf8String),
            ),
            CustomAttributeDef::read_only(
                0x0005,
                "timeZone",
                ClusterFieldType::array(time_zone_struct.clone()),
            ),
            CustomAttributeDef::read_only(
                0x0006,
                "dstOffset",
                ClusterFieldType::array(dst_offset_struct.clone()),
            ),
            CustomAttributeDef::read_only(
                0x0007,
                "localTime",
                ClusterFieldType::nullable(ClusterFieldType::EpochUs),
            ),
            CustomAttributeDef::read_only(0x0008, "timeZoneDatabase", ClusterFieldType::UInt8),
            CustomAttributeDef::read_only(0x0009, "ntpServerAvailable", ClusterFieldType::Bool),
            CustomAttributeDef::read_only(0x000a, "timeZoneListMaxSize", ClusterFieldType::UInt8),
            CustomAttributeDef::read_only(0x000b, "dstOffsetListMaxSize", ClusterFieldType::UInt8),
            CustomAttributeDef::read_only(0x000c, "supportsDnsResolve", ClusterFieldType::Bool),
        ])
        .with_commands(vec![
            CustomCommandDef::new(
                0x00,
                "setUtcTime",
                vec![
                    ClusterFieldSchema::new(0, "utcTime", ClusterFieldType::EpochUs),
                    ClusterFieldSchema::new(1, "granularity", ClusterFieldType::UInt8),
                    ClusterFieldSchema::optional(2, "timeSource", ClusterFieldType::UInt8),
                ],
            ),
            CustomCommandDef::new(
                0x01,
                "setTrustedTimeSource",
                vec![ClusterFieldSchema::new(
                    0,
                    "trustedTimeSource",
                    ClusterFieldType::nullable(fabric_scoped_tts_struct),
                )],
            ),
            CustomCommandDef::new(
                0x02,
                "setTimeZone",
                vec![ClusterFieldSchema::new(
                    0,
                    "timeZone",
                    ClusterFieldType::array(time_zone_struct),
                )],
            )
            .with_response(
                0x03,
                vec![ClusterFieldSchema::new(
                    0,
                    "dstOffsetRequired",
                    ClusterFieldType::Bool,
                )],
            ),
            CustomCommandDef::new(
                0x04,
                "setDstOffset",
                vec![ClusterFieldSchema::new(
                    0,
                    "dstOffset",
                    ClusterFieldType::array(dst_offset_struct),
                )],
            ),
            CustomCommandDef::new(
                0x05,
                "setDefaultNtp",
                vec![ClusterFieldSchema::new(
                    0,
                    "defaultNtp",
                    ClusterFieldType::nullable(ClusterFieldType::Utf8String),
                )],
            ),
        ])
        .with_events(vec![
            CustomEventDef::new(0x00, "dstTableEmpty", Vec::new()),
            CustomEventDef::new(
                0x01,
                "dstStatus",
                vec![ClusterFieldSchema::new(
                    0,
                    "dstOffsetActive",
                    ClusterFieldType::Bool,
                )],
            ),
            CustomEventDef::new(
                0x02,
                "timeZoneStatus",
                vec![
                    ClusterFieldSchema::new(0, "offset", ClusterFieldType::Int32),
                    ClusterFieldSchema::optional(1, "name", ClusterFieldType::Utf8String),
                ],
            ),
            CustomEventDef::new(0x03, "timeFailure", Vec::new()),
            CustomEventDef::new(0x04, "missingTrustedTimeSource", Vec::new()),
        ])
}

fn bridged_device_basic_information_cluster_schema() -> CustomClusterSchema {
    CustomClusterSchema::new_standard(0x0039, "BridgedDeviceBasicInformation")
        .with_attributes(vec![
            CustomAttributeDef::read_only(0x0001, "vendorName", ClusterFieldType::Utf8String),
            CustomAttributeDef::read_only(0x0002, "vendorId", ClusterFieldType::UInt16),
            CustomAttributeDef::read_only(0x0003, "productName", ClusterFieldType::Utf8String),
            CustomAttributeDef::read_only(0x0004, "productId", ClusterFieldType::UInt16),
            CustomAttributeDef::read_write(0x0005, "nodeLabel", ClusterFieldType::Utf8String),
            CustomAttributeDef::read_only(0x0007, "hardwareVersion", ClusterFieldType::UInt16),
            CustomAttributeDef::read_only(
                0x0008,
                "hardwareVersionString",
                ClusterFieldType::Utf8String,
            ),
            CustomAttributeDef::read_only(0x0009, "softwareVersion", ClusterFieldType::UInt32),
            CustomAttributeDef::read_only(
                0x000a,
                "softwareVersionString",
                ClusterFieldType::Utf8String,
            ),
            CustomAttributeDef::read_only(0x000f, "serialNumber", ClusterFieldType::Utf8String),
            CustomAttributeDef::read_only(0x0011, "reachable", ClusterFieldType::Bool),
            CustomAttributeDef::read_only(0x0012, "uniqueId", ClusterFieldType::Utf8String),
        ])
        .with_events(vec![CustomEventDef::new(
            0x03,
            "reachableChanged",
            vec![ClusterFieldSchema::new(
                0,
                "reachableNewValue",
                ClusterFieldType::Bool,
            )],
        )])
}

fn administrator_commissioning_cluster_schema() -> CustomClusterSchema {
    CustomClusterSchema::new_standard(0x003C, "AdministratorCommissioning")
        .with_attributes(vec![
            CustomAttributeDef::read_only(0x0000, "windowStatus", ClusterFieldType::UInt8),
            CustomAttributeDef::read_only(
                0x0001,
                "adminFabricIndex",
                ClusterFieldType::nullable(ClusterFieldType::UInt8),
            ),
            CustomAttributeDef::read_only(
                0x0002,
                "adminVendorId",
                ClusterFieldType::nullable(ClusterFieldType::UInt16),
            ),
        ])
        .with_commands(vec![
            CustomCommandDef::new(
                0x00,
                "openCommissioningWindow",
                vec![
                    ClusterFieldSchema::new(0, "commissioningTimeout", ClusterFieldType::UInt16),
                    ClusterFieldSchema::new(
                        1,
                        "pakePasscodeVerifier",
                        ClusterFieldType::OctetString,
                    ),
                    ClusterFieldSchema::new(2, "discriminator", ClusterFieldType::UInt16),
                    ClusterFieldSchema::new(3, "iterations", ClusterFieldType::UInt32),
                    ClusterFieldSchema::new(4, "salt", ClusterFieldType::OctetString),
                ],
            )
            .with_timed_invoke(true),
            CustomCommandDef::new(
                0x01,
                "openBasicCommissioningWindow",
                vec![ClusterFieldSchema::new(
                    0,
                    "commissioningTimeout",
                    ClusterFieldType::UInt16,
                )],
            )
            .with_timed_invoke(true),
            CustomCommandDef::new(0x02, "revokeCommissioning", Vec::new()).with_timed_invoke(true),
        ])
}

fn op_creds_cluster_schema() -> CustomClusterSchema {
    let noc_struct = ClusterFieldType::structure(vec![
        ClusterFieldSchema::new(1, "noc", ClusterFieldType::OctetString),
        ClusterFieldSchema::optional(
            2,
            "icac",
            ClusterFieldType::nullable(ClusterFieldType::OctetString),
        ),
        ClusterFieldSchema::optional(254, "fabricIndex", ClusterFieldType::UInt8),
    ]);
    let fabric_desc_struct = ClusterFieldType::structure(vec![
        ClusterFieldSchema::new(1, "rootPublicKey", ClusterFieldType::OctetString),
        ClusterFieldSchema::new(2, "vendorId", ClusterFieldType::UInt16),
        ClusterFieldSchema::new(3, "fabricId", ClusterFieldType::UInt64),
        ClusterFieldSchema::new(4, "nodeId", ClusterFieldType::UInt64),
        ClusterFieldSchema::new(5, "label", ClusterFieldType::Utf8String),
        ClusterFieldSchema::optional(254, "fabricIndex", ClusterFieldType::UInt8),
    ]);
    let noc_resp_fields = vec![
        ClusterFieldSchema::new(0, "statusCode", ClusterFieldType::UInt8),
        ClusterFieldSchema::optional(1, "fabricIndex", ClusterFieldType::UInt8),
        ClusterFieldSchema::optional(2, "debugText", ClusterFieldType::Utf8String),
    ];

    CustomClusterSchema::new_standard(0x003E, "OperationalCredentials")
        .with_attributes(vec![
            CustomAttributeDef::read_only(0x0000, "nocs", ClusterFieldType::array(noc_struct)),
            CustomAttributeDef::read_only(
                0x0001,
                "fabrics",
                ClusterFieldType::array(fabric_desc_struct),
            ),
            CustomAttributeDef::read_only(0x0002, "supportedFabrics", ClusterFieldType::UInt8),
            CustomAttributeDef::read_only(0x0003, "commissionedFabrics", ClusterFieldType::UInt8),
            CustomAttributeDef::read_only(
                0x0004,
                "trustedRootCertificates",
                ClusterFieldType::array(ClusterFieldType::OctetString),
            ),
            CustomAttributeDef::read_only(0x0005, "currentFabricIndex", ClusterFieldType::UInt8),
        ])
        .with_commands(vec![
            CustomCommandDef::new(
                0x00,
                "attestationRequest",
                vec![ClusterFieldSchema::new(
                    0,
                    "attestationNonce",
                    ClusterFieldType::OctetString,
                )],
            )
            .with_response(
                0x01,
                vec![
                    ClusterFieldSchema::new(
                        0,
                        "attestationElements",
                        ClusterFieldType::OctetString,
                    ),
                    ClusterFieldSchema::new(
                        1,
                        "attestationSignature",
                        ClusterFieldType::OctetString,
                    ),
                ],
            ),
            CustomCommandDef::new(
                0x02,
                "certificateChainRequest",
                vec![ClusterFieldSchema::new(
                    0,
                    "certificateType",
                    ClusterFieldType::UInt8,
                )],
            )
            .with_response(
                0x03,
                vec![ClusterFieldSchema::new(
                    0,
                    "certificate",
                    ClusterFieldType::OctetString,
                )],
            ),
            CustomCommandDef::new(
                0x04,
                "csrRequest",
                vec![
                    ClusterFieldSchema::new(0, "csrNonce", ClusterFieldType::OctetString),
                    ClusterFieldSchema::optional(1, "isForUpdateNoc", ClusterFieldType::Bool),
                ],
            )
            .with_response(
                0x05,
                vec![
                    ClusterFieldSchema::new(0, "nocsrElements", ClusterFieldType::OctetString),
                    ClusterFieldSchema::new(
                        1,
                        "attestationSignature",
                        ClusterFieldType::OctetString,
                    ),
                ],
            ),
            CustomCommandDef::new(
                0x06,
                "addNoc",
                vec![
                    ClusterFieldSchema::new(0, "nocValue", ClusterFieldType::OctetString),
                    ClusterFieldSchema::optional(1, "icacValue", ClusterFieldType::OctetString),
                    ClusterFieldSchema::new(2, "ipkValue", ClusterFieldType::OctetString),
                    ClusterFieldSchema::new(3, "caseAdminSubject", ClusterFieldType::UInt64),
                    ClusterFieldSchema::new(4, "adminVendorId", ClusterFieldType::UInt16),
                ],
            )
            .with_response(0x08, noc_resp_fields.clone()),
            CustomCommandDef::new(
                0x07,
                "updateNoc",
                vec![
                    ClusterFieldSchema::new(0, "nocValue", ClusterFieldType::OctetString),
                    ClusterFieldSchema::optional(1, "icacValue", ClusterFieldType::OctetString),
                ],
            )
            .with_response(0x08, noc_resp_fields.clone()),
            CustomCommandDef::new(
                0x09,
                "updateFabricLabel",
                vec![ClusterFieldSchema::new(
                    0,
                    "label",
                    ClusterFieldType::Utf8String,
                )],
            )
            .with_response(0x08, noc_resp_fields.clone()),
            CustomCommandDef::new(
                0x0a,
                "removeFabric",
                vec![ClusterFieldSchema::new(
                    0,
                    "fabricIndex",
                    ClusterFieldType::UInt8,
                )],
            )
            .with_response(0x08, noc_resp_fields),
            CustomCommandDef::new(
                0x0b,
                "addTrustedRootCertificate",
                vec![ClusterFieldSchema::new(
                    0,
                    "rootCaCertificate",
                    ClusterFieldType::OctetString,
                )],
            ),
        ])
}

fn group_key_management_cluster_schema() -> CustomClusterSchema {
    let group_key_map_struct = ClusterFieldType::structure(vec![
        ClusterFieldSchema::new(1, "groupId", ClusterFieldType::UInt16),
        ClusterFieldSchema::new(2, "groupKeySetId", ClusterFieldType::UInt16),
        ClusterFieldSchema::optional(254, "fabricIndex", ClusterFieldType::UInt8),
    ]);
    let group_info_map_struct = ClusterFieldType::structure(vec![
        ClusterFieldSchema::new(1, "groupId", ClusterFieldType::UInt16),
        ClusterFieldSchema::new(
            2,
            "endpoints",
            ClusterFieldType::array(ClusterFieldType::UInt16),
        ),
        ClusterFieldSchema::optional(3, "groupName", ClusterFieldType::Utf8String),
        ClusterFieldSchema::optional(254, "fabricIndex", ClusterFieldType::UInt8),
    ]);
    let group_key_set_struct = ClusterFieldType::structure(vec![
        ClusterFieldSchema::new(0, "groupKeySetId", ClusterFieldType::UInt16),
        ClusterFieldSchema::new(1, "groupKeySecurityPolicy", ClusterFieldType::UInt8),
        ClusterFieldSchema::new(
            2,
            "epochKey0",
            ClusterFieldType::nullable(ClusterFieldType::OctetString),
        ),
        ClusterFieldSchema::new(
            3,
            "epochStartTime0",
            ClusterFieldType::nullable(ClusterFieldType::EpochUs),
        ),
        ClusterFieldSchema::new(
            4,
            "epochKey1",
            ClusterFieldType::nullable(ClusterFieldType::OctetString),
        ),
        ClusterFieldSchema::new(
            5,
            "epochStartTime1",
            ClusterFieldType::nullable(ClusterFieldType::EpochUs),
        ),
        ClusterFieldSchema::new(
            6,
            "epochKey2",
            ClusterFieldType::nullable(ClusterFieldType::OctetString),
        ),
        ClusterFieldSchema::new(
            7,
            "epochStartTime2",
            ClusterFieldType::nullable(ClusterFieldType::EpochUs),
        ),
    ]);

    CustomClusterSchema::new_standard(0x003F, "GroupKeyManagement")
        .with_attributes(vec![
            CustomAttributeDef::read_write(
                0x0000,
                "groupKeyMap",
                ClusterFieldType::array(group_key_map_struct),
            ),
            CustomAttributeDef::read_only(
                0x0001,
                "groupTable",
                ClusterFieldType::array(group_info_map_struct),
            ),
            CustomAttributeDef::read_only(0x0002, "maxGroupsPerFabric", ClusterFieldType::UInt16),
            CustomAttributeDef::read_only(
                0x0003,
                "maxGroupKeysPerFabric",
                ClusterFieldType::UInt16,
            ),
        ])
        .with_commands(vec![
            CustomCommandDef::new(
                0x00,
                "keySetWrite",
                vec![ClusterFieldSchema::new(
                    0,
                    "groupKeySet",
                    group_key_set_struct.clone(),
                )],
            ),
            CustomCommandDef::new(
                0x01,
                "keySetRead",
                vec![ClusterFieldSchema::new(
                    0,
                    "groupKeySetId",
                    ClusterFieldType::UInt16,
                )],
            )
            .with_response(
                0x02,
                vec![ClusterFieldSchema::new(
                    0,
                    "groupKeySet",
                    group_key_set_struct,
                )],
            ),
            CustomCommandDef::new(
                0x03,
                "keySetRemove",
                vec![ClusterFieldSchema::new(
                    0,
                    "groupKeySetId",
                    ClusterFieldType::UInt16,
                )],
            ),
        ])
}

fn fixed_label_cluster_schema() -> CustomClusterSchema {
    let label_struct = ClusterFieldType::structure(vec![
        ClusterFieldSchema::new(0, "label", ClusterFieldType::Utf8String),
        ClusterFieldSchema::new(1, "value", ClusterFieldType::Utf8String),
    ]);
    CustomClusterSchema::new_standard(0x0040, "FixedLabel").with_attributes(vec![
        CustomAttributeDef::read_only(0x0000, "labelList", ClusterFieldType::array(label_struct)),
    ])
}

fn user_label_cluster_schema() -> CustomClusterSchema {
    let label_struct = ClusterFieldType::structure(vec![
        ClusterFieldSchema::new(0, "label", ClusterFieldType::Utf8String),
        ClusterFieldSchema::new(1, "value", ClusterFieldType::Utf8String),
    ]);
    CustomClusterSchema::new_standard(0x0041, "UserLabel").with_attributes(vec![
        CustomAttributeDef::read_write(0x0000, "labelList", ClusterFieldType::array(label_struct)),
    ])
}

fn boolean_state_cluster_schema() -> CustomClusterSchema {
    CustomClusterSchema::new_standard(0x0045, "BooleanState")
        .with_attributes(vec![CustomAttributeDef::read_only(
            0x0000,
            "stateValue",
            ClusterFieldType::Bool,
        )])
        .with_events(vec![CustomEventDef::new(
            0x00,
            "stateChange",
            vec![ClusterFieldSchema::new(
                0,
                "stateValue",
                ClusterFieldType::Bool,
            )],
        )])
}

fn icd_management_cluster_schema() -> CustomClusterSchema {
    let monitoring_reg_struct = ClusterFieldType::structure(vec![
        ClusterFieldSchema::new(1, "checkInNodeId", ClusterFieldType::UInt64),
        ClusterFieldSchema::new(2, "monitoredSubject", ClusterFieldType::UInt64),
        ClusterFieldSchema::optional(3, "clientType", ClusterFieldType::UInt8),
        ClusterFieldSchema::optional(254, "fabricIndex", ClusterFieldType::UInt8),
    ]);

    CustomClusterSchema::new_standard(0x0046, "IcdManagement")
        .with_aliases(["ICDManagement"])
        .with_attributes(vec![
            CustomAttributeDef::read_only(0x0000, "idleModeDuration", ClusterFieldType::UInt32),
            CustomAttributeDef::read_only(0x0001, "activeModeDuration", ClusterFieldType::UInt32),
            CustomAttributeDef::read_only(0x0002, "activeModeThreshold", ClusterFieldType::UInt16),
            CustomAttributeDef::read_only(
                0x0003,
                "registeredClients",
                ClusterFieldType::array(monitoring_reg_struct),
            ),
            CustomAttributeDef::read_only(0x0004, "icdCounter", ClusterFieldType::UInt32),
            CustomAttributeDef::read_only(
                0x0005,
                "clientsSupportedPerFabric",
                ClusterFieldType::UInt16,
            ),
            CustomAttributeDef::read_only(
                0x0006,
                "userActiveModeTriggerHint",
                ClusterFieldType::Bitmap32,
            ),
            CustomAttributeDef::read_only(
                0x0007,
                "userActiveModeTriggerInstruction",
                ClusterFieldType::Utf8String,
            ),
            CustomAttributeDef::read_only(0x0008, "operatingMode", ClusterFieldType::UInt8),
            CustomAttributeDef::read_only(
                0x0009,
                "maximumCheckInBackOff",
                ClusterFieldType::UInt32,
            ),
        ])
        .with_commands(vec![
            CustomCommandDef::new(
                0x00,
                "registerClient",
                vec![
                    ClusterFieldSchema::new(0, "checkInNodeId", ClusterFieldType::UInt64),
                    ClusterFieldSchema::new(1, "monitoredSubject", ClusterFieldType::UInt64),
                    ClusterFieldSchema::new(2, "key", ClusterFieldType::OctetString),
                    ClusterFieldSchema::optional(
                        3,
                        "verificationKey",
                        ClusterFieldType::OctetString,
                    ),
                    ClusterFieldSchema::optional(4, "clientType", ClusterFieldType::UInt8),
                ],
            )
            .with_response(
                0x01,
                vec![ClusterFieldSchema::new(
                    0,
                    "icdCounter",
                    ClusterFieldType::UInt32,
                )],
            ),
            CustomCommandDef::new(
                0x02,
                "unregisterClient",
                vec![
                    ClusterFieldSchema::new(0, "checkInNodeId", ClusterFieldType::UInt64),
                    ClusterFieldSchema::optional(
                        1,
                        "verificationKey",
                        ClusterFieldType::OctetString,
                    ),
                ],
            ),
            CustomCommandDef::new(
                0x03,
                "stayActiveRequest",
                vec![ClusterFieldSchema::new(
                    0,
                    "stayActiveDuration",
                    ClusterFieldType::UInt32,
                )],
            )
            .with_response(
                0x04,
                vec![ClusterFieldSchema::new(
                    0,
                    "promisedActiveDuration",
                    ClusterFieldType::UInt32,
                )],
            ),
        ])
}

fn scenes_management_cluster_schema() -> CustomClusterSchema {
    CustomClusterSchema::new_standard(0x0062, "ScenesManagement")
        .with_attributes(vec![
            CustomAttributeDef::read_only(0x0001, "sceneTableSize", ClusterFieldType::UInt16),
            CustomAttributeDef::read_only(
                0x0002,
                "fabricSceneInfo",
                ClusterFieldType::array(ClusterFieldType::structure(vec![
                    ClusterFieldSchema::new(0, "sceneCount", ClusterFieldType::UInt8),
                    ClusterFieldSchema::new(1, "currentScene", ClusterFieldType::UInt8),
                    ClusterFieldSchema::new(2, "currentGroup", ClusterFieldType::UInt16),
                    ClusterFieldSchema::new(3, "sceneValid", ClusterFieldType::Bool),
                    ClusterFieldSchema::new(4, "remainingCapacity", ClusterFieldType::UInt8),
                    ClusterFieldSchema::optional(254, "fabricIndex", ClusterFieldType::UInt8),
                ])),
            ),
        ])
        .with_commands(vec![
            CustomCommandDef::new(
                0x00,
                "addScene",
                vec![
                    ClusterFieldSchema::new(0, "groupId", ClusterFieldType::UInt16),
                    ClusterFieldSchema::new(1, "sceneId", ClusterFieldType::UInt8),
                    ClusterFieldSchema::new(2, "transitionTime", ClusterFieldType::UInt32),
                    ClusterFieldSchema::new(3, "sceneName", ClusterFieldType::Utf8String),
                ],
            )
            .with_response(
                0x00,
                vec![
                    ClusterFieldSchema::new(0, "status", ClusterFieldType::UInt8),
                    ClusterFieldSchema::new(1, "groupId", ClusterFieldType::UInt16),
                    ClusterFieldSchema::new(2, "sceneId", ClusterFieldType::UInt8),
                ],
            ),
            CustomCommandDef::new(
                0x01,
                "viewScene",
                vec![
                    ClusterFieldSchema::new(0, "groupId", ClusterFieldType::UInt16),
                    ClusterFieldSchema::new(1, "sceneId", ClusterFieldType::UInt8),
                ],
            ),
            CustomCommandDef::new(
                0x02,
                "removeScene",
                vec![
                    ClusterFieldSchema::new(0, "groupId", ClusterFieldType::UInt16),
                    ClusterFieldSchema::new(1, "sceneId", ClusterFieldType::UInt8),
                ],
            ),
            CustomCommandDef::new(
                0x03,
                "removeAllScenes",
                vec![ClusterFieldSchema::new(
                    0,
                    "groupId",
                    ClusterFieldType::UInt16,
                )],
            ),
            CustomCommandDef::new(
                0x04,
                "storeScene",
                vec![
                    ClusterFieldSchema::new(0, "groupId", ClusterFieldType::UInt16),
                    ClusterFieldSchema::new(1, "sceneId", ClusterFieldType::UInt8),
                ],
            ),
            CustomCommandDef::new(
                0x05,
                "recallScene",
                vec![
                    ClusterFieldSchema::new(0, "groupId", ClusterFieldType::UInt16),
                    ClusterFieldSchema::new(1, "sceneId", ClusterFieldType::UInt8),
                    ClusterFieldSchema::optional(
                        2,
                        "transitionTime",
                        ClusterFieldType::nullable(ClusterFieldType::UInt32),
                    ),
                ],
            ),
        ])
}

fn electrical_power_measurement_cluster_schema() -> CustomClusterSchema {
    CustomClusterSchema::new_standard(0x0090, "ElectricalPowerMeasurement").with_attributes(vec![
        CustomAttributeDef::read_only(0x0000, "powerMode", ClusterFieldType::UInt8),
        CustomAttributeDef::read_only(0x0001, "numberOfMeasurementTypes", ClusterFieldType::UInt8),
        CustomAttributeDef::read_only(
            0x0004,
            "voltage",
            ClusterFieldType::nullable(ClusterFieldType::Int64),
        ),
        CustomAttributeDef::read_only(
            0x0005,
            "activeCurrent",
            ClusterFieldType::nullable(ClusterFieldType::Int64),
        ),
        CustomAttributeDef::read_only(
            0x0006,
            "reactiveCurrent",
            ClusterFieldType::nullable(ClusterFieldType::Int64),
        ),
        CustomAttributeDef::read_only(
            0x0007,
            "apparentCurrent",
            ClusterFieldType::nullable(ClusterFieldType::Int64),
        ),
        CustomAttributeDef::read_only(
            0x0008,
            "activePower",
            ClusterFieldType::nullable(ClusterFieldType::Int64),
        ),
        CustomAttributeDef::read_only(
            0x0009,
            "reactivePower",
            ClusterFieldType::nullable(ClusterFieldType::Int64),
        ),
        CustomAttributeDef::read_only(
            0x000a,
            "apparentPower",
            ClusterFieldType::nullable(ClusterFieldType::Int64),
        ),
        CustomAttributeDef::read_only(
            0x000b,
            "rmsVoltage",
            ClusterFieldType::nullable(ClusterFieldType::Int64),
        ),
        CustomAttributeDef::read_only(
            0x000c,
            "rmsCurrent",
            ClusterFieldType::nullable(ClusterFieldType::Int64),
        ),
        CustomAttributeDef::read_only(
            0x000d,
            "rmsPower",
            ClusterFieldType::nullable(ClusterFieldType::Int64),
        ),
        CustomAttributeDef::read_only(
            0x000e,
            "frequency",
            ClusterFieldType::nullable(ClusterFieldType::Int64),
        ),
        CustomAttributeDef::read_only(
            0x0011,
            "powerFactor",
            ClusterFieldType::nullable(ClusterFieldType::Int64),
        ),
    ])
}

fn electrical_energy_measurement_cluster_schema() -> CustomClusterSchema {
    let energy_measurement_struct = ClusterFieldType::structure(vec![
        ClusterFieldSchema::new(0, "energy", ClusterFieldType::Int64),
        ClusterFieldSchema::optional(1, "startTimestamp", ClusterFieldType::EpochS),
        ClusterFieldSchema::optional(2, "endTimestamp", ClusterFieldType::EpochS),
        ClusterFieldSchema::optional(3, "startSystime", ClusterFieldType::UInt64),
        ClusterFieldSchema::optional(4, "endSystime", ClusterFieldType::UInt64),
    ]);
    let reset_struct = ClusterFieldType::structure(vec![
        ClusterFieldSchema::optional(
            0,
            "importedResetTimestamp",
            ClusterFieldType::nullable(ClusterFieldType::EpochS),
        ),
        ClusterFieldSchema::optional(
            1,
            "exportedResetTimestamp",
            ClusterFieldType::nullable(ClusterFieldType::EpochS),
        ),
        ClusterFieldSchema::optional(
            2,
            "importedResetSystime",
            ClusterFieldType::nullable(ClusterFieldType::UInt64),
        ),
        ClusterFieldSchema::optional(
            3,
            "exportedResetSystime",
            ClusterFieldType::nullable(ClusterFieldType::UInt64),
        ),
    ]);

    CustomClusterSchema::new_standard(0x0091, "ElectricalEnergyMeasurement")
        .with_attributes(vec![
            CustomAttributeDef::read_only(
                0x0001,
                "cumulativeEnergyImported",
                ClusterFieldType::nullable(energy_measurement_struct.clone()),
            ),
            CustomAttributeDef::read_only(
                0x0002,
                "cumulativeEnergyExported",
                ClusterFieldType::nullable(energy_measurement_struct.clone()),
            ),
            CustomAttributeDef::read_only(
                0x0003,
                "periodicEnergyImported",
                ClusterFieldType::nullable(energy_measurement_struct.clone()),
            ),
            CustomAttributeDef::read_only(
                0x0004,
                "periodicEnergyExported",
                ClusterFieldType::nullable(energy_measurement_struct.clone()),
            ),
            CustomAttributeDef::read_only(
                0x0005,
                "cumulativeEnergyReset",
                ClusterFieldType::nullable(reset_struct),
            ),
        ])
        .with_events(vec![
            CustomEventDef::new(
                0x00,
                "cumulativeEnergyMeasured",
                vec![
                    ClusterFieldSchema::optional(
                        0,
                        "energyImported",
                        energy_measurement_struct.clone(),
                    ),
                    ClusterFieldSchema::optional(
                        1,
                        "energyExported",
                        energy_measurement_struct.clone(),
                    ),
                ],
            ),
            CustomEventDef::new(
                0x01,
                "periodicEnergyMeasured",
                vec![
                    ClusterFieldSchema::optional(
                        0,
                        "energyImported",
                        energy_measurement_struct.clone(),
                    ),
                    ClusterFieldSchema::optional(1, "energyExported", energy_measurement_struct),
                ],
            ),
        ])
}

fn door_lock_cluster_schema() -> CustomClusterSchema {
    CustomClusterSchema::new_standard(0x0101, "DoorLock")
        .with_attributes(vec![
            CustomAttributeDef::read_only(
                0x0000,
                "lockState",
                ClusterFieldType::nullable(ClusterFieldType::UInt8),
            ),
            CustomAttributeDef::read_only(0x0001, "lockType", ClusterFieldType::UInt8),
            CustomAttributeDef::read_only(0x0002, "actuatorEnabled", ClusterFieldType::Bool),
            CustomAttributeDef::read_only(
                0x0003,
                "doorState",
                ClusterFieldType::nullable(ClusterFieldType::UInt8),
            ),
            CustomAttributeDef::read_write(0x0023, "autoRelockTime", ClusterFieldType::UInt32),
            CustomAttributeDef::read_write(0x0024, "soundVolume", ClusterFieldType::UInt8),
            CustomAttributeDef::read_write(0x0025, "operatingMode", ClusterFieldType::UInt8),
            CustomAttributeDef::read_only(
                0x0026,
                "supportedOperatingModes",
                ClusterFieldType::Bitmap32,
            ),
        ])
        .with_commands(vec![
            CustomCommandDef::new(
                0x00,
                "lockDoor",
                vec![ClusterFieldSchema::optional(
                    0,
                    "pinCode",
                    ClusterFieldType::OctetString,
                )],
            )
            .with_timed_invoke(true),
            CustomCommandDef::new(
                0x01,
                "unlockDoor",
                vec![ClusterFieldSchema::optional(
                    0,
                    "pinCode",
                    ClusterFieldType::OctetString,
                )],
            )
            .with_timed_invoke(true),
            CustomCommandDef::new(
                0x03,
                "unlockWithTimeout",
                vec![
                    ClusterFieldSchema::new(0, "timeout", ClusterFieldType::UInt16),
                    ClusterFieldSchema::optional(1, "pinCode", ClusterFieldType::OctetString),
                ],
            )
            .with_timed_invoke(true),
        ])
        .with_events(vec![
            CustomEventDef::new(
                0x00,
                "doorLockAlarm",
                vec![ClusterFieldSchema::new(
                    0,
                    "alarmCode",
                    ClusterFieldType::UInt8,
                )],
            ),
            CustomEventDef::new(
                0x01,
                "doorStateChange",
                vec![ClusterFieldSchema::new(
                    0,
                    "doorState",
                    ClusterFieldType::UInt8,
                )],
            ),
            CustomEventDef::new(
                0x02,
                "lockOperation",
                vec![
                    ClusterFieldSchema::new(0, "lockOperationType", ClusterFieldType::UInt8),
                    ClusterFieldSchema::new(1, "operationSource", ClusterFieldType::UInt8),
                    ClusterFieldSchema::optional(
                        2,
                        "userIndex",
                        ClusterFieldType::nullable(ClusterFieldType::UInt16),
                    ),
                    ClusterFieldSchema::optional(
                        3,
                        "fabricIndex",
                        ClusterFieldType::nullable(ClusterFieldType::UInt8),
                    ),
                    ClusterFieldSchema::optional(
                        4,
                        "sourceNode",
                        ClusterFieldType::nullable(ClusterFieldType::UInt64),
                    ),
                ],
            ),
        ])
}

fn window_covering_cluster_schema() -> CustomClusterSchema {
    CustomClusterSchema::new_standard(0x0102, "WindowCovering")
        .with_attributes(vec![
            CustomAttributeDef::read_only(0x0000, "type", ClusterFieldType::UInt8),
            CustomAttributeDef::read_only(0x0007, "configStatus", ClusterFieldType::Bitmap32),
            CustomAttributeDef::read_only(0x000a, "operationalStatus", ClusterFieldType::Bitmap32),
            CustomAttributeDef::read_only(
                0x000b,
                "targetPositionLiftPercent100ths",
                ClusterFieldType::nullable(ClusterFieldType::UInt16),
            ),
            CustomAttributeDef::read_only(
                0x000c,
                "targetPositionTiltPercent100ths",
                ClusterFieldType::nullable(ClusterFieldType::UInt16),
            ),
            CustomAttributeDef::read_only(
                0x000e,
                "currentPositionLiftPercent100ths",
                ClusterFieldType::nullable(ClusterFieldType::UInt16),
            ),
            CustomAttributeDef::read_only(
                0x000f,
                "currentPositionTiltPercent100ths",
                ClusterFieldType::nullable(ClusterFieldType::UInt16),
            ),
            CustomAttributeDef::read_write(0x0017, "mode", ClusterFieldType::Bitmap32),
        ])
        .with_commands(vec![
            CustomCommandDef::new(0x00, "upOrOpen", Vec::new()),
            CustomCommandDef::new(0x01, "downOrClose", Vec::new()),
            CustomCommandDef::new(0x02, "stopMotion", Vec::new()),
            CustomCommandDef::new(
                0x04,
                "goToLiftValue",
                vec![ClusterFieldSchema::new(
                    0,
                    "liftValue",
                    ClusterFieldType::UInt16,
                )],
            ),
            CustomCommandDef::new(
                0x05,
                "goToLiftPercentage",
                vec![ClusterFieldSchema::new(
                    0,
                    "liftPercent100thsValue",
                    ClusterFieldType::UInt16,
                )],
            ),
            CustomCommandDef::new(
                0x07,
                "goToTiltValue",
                vec![ClusterFieldSchema::new(
                    0,
                    "tiltValue",
                    ClusterFieldType::UInt16,
                )],
            ),
            CustomCommandDef::new(
                0x08,
                "goToTiltPercentage",
                vec![ClusterFieldSchema::new(
                    0,
                    "tiltPercent100thsValue",
                    ClusterFieldType::UInt16,
                )],
            ),
        ])
}

fn thermostat_cluster_schema() -> CustomClusterSchema {
    CustomClusterSchema::new_standard(0x0201, "Thermostat")
        .with_attributes(vec![
            CustomAttributeDef::read_only(
                0x0000,
                "localTemperature",
                ClusterFieldType::nullable(ClusterFieldType::Int16),
            ),
            CustomAttributeDef::read_only(
                0x0003,
                "absMinHeatSetpointLimit",
                ClusterFieldType::Int16,
            ),
            CustomAttributeDef::read_only(
                0x0004,
                "absMaxHeatSetpointLimit",
                ClusterFieldType::Int16,
            ),
            CustomAttributeDef::read_only(
                0x0005,
                "absMinCoolSetpointLimit",
                ClusterFieldType::Int16,
            ),
            CustomAttributeDef::read_only(
                0x0006,
                "absMaxCoolSetpointLimit",
                ClusterFieldType::Int16,
            ),
            CustomAttributeDef::read_write(
                0x0011,
                "occupiedCoolingSetpoint",
                ClusterFieldType::Int16,
            ),
            CustomAttributeDef::read_write(
                0x0012,
                "occupiedHeatingSetpoint",
                ClusterFieldType::Int16,
            ),
            CustomAttributeDef::read_write(
                0x001b,
                "controlSequenceOfOperation",
                ClusterFieldType::UInt8,
            ),
            CustomAttributeDef::read_write(0x001c, "systemMode", ClusterFieldType::UInt8),
            CustomAttributeDef::read_only(0x001e, "thermostatRunningMode", ClusterFieldType::UInt8),
            CustomAttributeDef::read_only(
                0x0029,
                "thermostatRunningState",
                ClusterFieldType::Bitmap32,
            ),
        ])
        .with_commands(vec![CustomCommandDef::new(
            0x00,
            "setpointRaiseLower",
            vec![
                ClusterFieldSchema::new(0, "mode", ClusterFieldType::UInt8),
                ClusterFieldSchema::new(1, "amount", ClusterFieldType::Int8),
            ],
        )])
}

fn color_control_cluster_schema() -> CustomClusterSchema {
    CustomClusterSchema::new_standard(0x0300, "ColorControl")
        .with_attributes(vec![
            CustomAttributeDef::read_only(0x0000, "currentHue", ClusterFieldType::UInt8),
            CustomAttributeDef::read_only(0x0001, "currentSaturation", ClusterFieldType::UInt8),
            CustomAttributeDef::read_only(0x0002, "remainingTime", ClusterFieldType::UInt16),
            CustomAttributeDef::read_only(0x0003, "currentX", ClusterFieldType::UInt16),
            CustomAttributeDef::read_only(0x0004, "currentY", ClusterFieldType::UInt16),
            CustomAttributeDef::read_only(
                0x0007,
                "colorTemperatureMireds",
                ClusterFieldType::UInt16,
            ),
            CustomAttributeDef::read_only(0x0008, "colorMode", ClusterFieldType::UInt8),
            CustomAttributeDef::read_write(0x000f, "options", ClusterFieldType::Bitmap32),
            CustomAttributeDef::read_only(0x400a, "colorCapabilities", ClusterFieldType::Bitmap32),
            CustomAttributeDef::read_only(
                0x400b,
                "colorTempPhysicalMinMireds",
                ClusterFieldType::UInt16,
            ),
            CustomAttributeDef::read_only(
                0x400c,
                "colorTempPhysicalMaxMireds",
                ClusterFieldType::UInt16,
            ),
            CustomAttributeDef::read_write(
                0x4010,
                "startUpColorTemperatureMireds",
                ClusterFieldType::nullable(ClusterFieldType::UInt16),
            ),
        ])
        .with_commands(vec![
            CustomCommandDef::new(
                0x00,
                "moveToHue",
                vec![
                    ClusterFieldSchema::new(0, "hue", ClusterFieldType::UInt8),
                    ClusterFieldSchema::new(1, "direction", ClusterFieldType::UInt8),
                    ClusterFieldSchema::new(2, "transitionTime", ClusterFieldType::UInt16),
                    ClusterFieldSchema::optional(3, "optionsMask", ClusterFieldType::Bitmap32),
                    ClusterFieldSchema::optional(4, "optionsOverride", ClusterFieldType::Bitmap32),
                ],
            ),
            CustomCommandDef::new(
                0x03,
                "moveToSaturation",
                vec![
                    ClusterFieldSchema::new(0, "saturation", ClusterFieldType::UInt8),
                    ClusterFieldSchema::new(1, "transitionTime", ClusterFieldType::UInt16),
                    ClusterFieldSchema::optional(2, "optionsMask", ClusterFieldType::Bitmap32),
                    ClusterFieldSchema::optional(3, "optionsOverride", ClusterFieldType::Bitmap32),
                ],
            ),
            CustomCommandDef::new(
                0x06,
                "moveToHueAndSaturation",
                vec![
                    ClusterFieldSchema::new(0, "hue", ClusterFieldType::UInt8),
                    ClusterFieldSchema::new(1, "saturation", ClusterFieldType::UInt8),
                    ClusterFieldSchema::new(2, "transitionTime", ClusterFieldType::UInt16),
                    ClusterFieldSchema::optional(3, "optionsMask", ClusterFieldType::Bitmap32),
                    ClusterFieldSchema::optional(4, "optionsOverride", ClusterFieldType::Bitmap32),
                ],
            ),
            CustomCommandDef::new(
                0x07,
                "moveToColor",
                vec![
                    ClusterFieldSchema::new(0, "colorX", ClusterFieldType::UInt16),
                    ClusterFieldSchema::new(1, "colorY", ClusterFieldType::UInt16),
                    ClusterFieldSchema::new(2, "transitionTime", ClusterFieldType::UInt16),
                    ClusterFieldSchema::optional(3, "optionsMask", ClusterFieldType::Bitmap32),
                    ClusterFieldSchema::optional(4, "optionsOverride", ClusterFieldType::Bitmap32),
                ],
            ),
            CustomCommandDef::new(
                0x0a,
                "moveToColorTemperature",
                vec![
                    ClusterFieldSchema::new(0, "colorTemperatureMireds", ClusterFieldType::UInt16),
                    ClusterFieldSchema::new(1, "transitionTime", ClusterFieldType::UInt16),
                    ClusterFieldSchema::optional(2, "optionsMask", ClusterFieldType::Bitmap32),
                    ClusterFieldSchema::optional(3, "optionsOverride", ClusterFieldType::Bitmap32),
                ],
            ),
            CustomCommandDef::new(
                0x47,
                "stopMoveStep",
                vec![
                    ClusterFieldSchema::optional(0, "optionsMask", ClusterFieldType::Bitmap32),
                    ClusterFieldSchema::optional(1, "optionsOverride", ClusterFieldType::Bitmap32),
                ],
            ),
        ])
}

fn temperature_measurement_cluster_schema() -> CustomClusterSchema {
    CustomClusterSchema::new_standard(0x0402, "TemperatureMeasurement").with_attributes(vec![
        CustomAttributeDef::read_only(
            0x0000,
            "measuredValue",
            ClusterFieldType::nullable(ClusterFieldType::Int16),
        ),
        CustomAttributeDef::read_only(
            0x0001,
            "minMeasuredValue",
            ClusterFieldType::nullable(ClusterFieldType::Int16),
        ),
        CustomAttributeDef::read_only(
            0x0002,
            "maxMeasuredValue",
            ClusterFieldType::nullable(ClusterFieldType::Int16),
        ),
        CustomAttributeDef::read_only(0x0003, "tolerance", ClusterFieldType::UInt16),
    ])
}

fn relative_humidity_measurement_cluster_schema() -> CustomClusterSchema {
    CustomClusterSchema::new_standard(0x0405, "RelativeHumidityMeasurement").with_attributes(vec![
        CustomAttributeDef::read_only(
            0x0000,
            "measuredValue",
            ClusterFieldType::nullable(ClusterFieldType::UInt16),
        ),
        CustomAttributeDef::read_only(
            0x0001,
            "minMeasuredValue",
            ClusterFieldType::nullable(ClusterFieldType::UInt16),
        ),
        CustomAttributeDef::read_only(
            0x0002,
            "maxMeasuredValue",
            ClusterFieldType::nullable(ClusterFieldType::UInt16),
        ),
        CustomAttributeDef::read_only(0x0003, "tolerance", ClusterFieldType::UInt16),
    ])
}

fn occupancy_sensing_cluster_schema() -> CustomClusterSchema {
    CustomClusterSchema::new_standard(0x0406, "OccupancySensing").with_attributes(vec![
        CustomAttributeDef::read_only(0x0000, "occupancy", ClusterFieldType::Bitmap32),
        CustomAttributeDef::read_only(0x0001, "occupancySensorType", ClusterFieldType::UInt8),
        CustomAttributeDef::read_only(
            0x0002,
            "occupancySensorTypeBitmap",
            ClusterFieldType::Bitmap32,
        ),
    ])
}

/// The ten Concentration Measurement clusters, which share one attribute layout (CHIP SDK
/// `v1.4.2.0`, `src/app/zap-templates/zcl/data-model/chip/concentration-measurement-cluster.xml`).
const CONCENTRATION_MEASUREMENT_CLUSTERS: [(u32, &str); 10] = [
    (0x040C, "CarbonMonoxideConcentrationMeasurement"),
    (0x040D, "CarbonDioxideConcentrationMeasurement"),
    (0x0413, "NitrogenDioxideConcentrationMeasurement"),
    (0x0415, "OzoneConcentrationMeasurement"),
    (0x042A, "Pm25ConcentrationMeasurement"),
    (0x042B, "FormaldehydeConcentrationMeasurement"),
    (0x042C, "Pm1ConcentrationMeasurement"),
    (0x042D, "Pm10ConcentrationMeasurement"),
    (
        0x042E,
        "TotalVolatileOrganicCompoundsConcentrationMeasurement",
    ),
    (0x042F, "RadonConcentrationMeasurement"),
];

/// A Concentration Measurement cluster: the measured, minimum, maximum, peak, and average values
/// are nullable `single`, the two windows `elapsed-s`, the uncertainty a `single`, and the unit,
/// medium, and level `enum8`.
fn concentration_measurement_cluster_schema(cluster_id: u32, name: &str) -> CustomClusterSchema {
    let measurement = || ClusterFieldType::nullable(ClusterFieldType::Float32);
    CustomClusterSchema::new_standard(cluster_id, name).with_attributes(vec![
        CustomAttributeDef::read_only(0x0000, "measuredValue", measurement()),
        CustomAttributeDef::read_only(0x0001, "minMeasuredValue", measurement()),
        CustomAttributeDef::read_only(0x0002, "maxMeasuredValue", measurement()),
        CustomAttributeDef::read_only(0x0003, "peakMeasuredValue", measurement()),
        CustomAttributeDef::read_only(0x0004, "peakMeasuredValueWindow", ClusterFieldType::UInt32),
        CustomAttributeDef::read_only(0x0005, "averageMeasuredValue", measurement()),
        CustomAttributeDef::read_only(
            0x0006,
            "averageMeasuredValueWindow",
            ClusterFieldType::UInt32,
        ),
        CustomAttributeDef::read_only(0x0007, "uncertainty", ClusterFieldType::Float32),
        CustomAttributeDef::read_only(0x0008, "measurementUnit", ClusterFieldType::UInt8),
        CustomAttributeDef::read_only(0x0009, "measurementMedium", ClusterFieldType::UInt8),
        CustomAttributeDef::read_only(0x000A, "levelValue", ClusterFieldType::UInt8),
    ])
}
