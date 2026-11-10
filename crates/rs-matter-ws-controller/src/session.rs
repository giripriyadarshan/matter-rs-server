//! Stateful `/ws` WebSocket Session connection and adaptive backpressure (`WebSocketSession`).

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;
use tokio::sync::{Notify, watch};

use rs_matter_ws_client::{
    AttributePath, ErrorResultMessage, EventMessage, EventName, MatterNodeData, ServerErrorCode,
    ServerInfoMessage, SubscriptionEndedData, SubscriptionReportData, SuccessResultMessage,
    WsResultMessage, format_json_unquoted_bigint,
};

use crate::codec::canonical_key;
use crate::ota_upload::normalize_peer_ip;
use crate::test_nodes::is_test_node_id;

/// Per-node debounce window (`2000` ms = 2 seconds) for coalescing rapid `node_updated` events.
pub const NODE_UPDATED_DEBOUNCE_MS: u64 = 2_000;

/// Maximum deferral window (`10000` ms = 10 seconds) for a debounced `node_updated` event.
pub const NODE_UPDATED_MAX_DEFERRAL_MS: u64 = 10_000;

/// Interval (`30000` ms = 30 seconds) between WebSocket control ping keepalive frames.
pub const PING_INTERVAL_MS: u64 = 30_000;

/// Outbound flush watchdog deadline (`300000` ms = 5 minutes) before closing a stalled session with `1011`.
pub const FLUSH_TIMEOUT_MS: u64 = 300_000;

/// Maximum consecutive unanswered keepalive pings (`3`) before terminating the session.
pub const MAX_UNANSWERED_PINGS: u32 = 3;

/// Dynamic high-water mark floor (`1 MiB` = `1_048_576` bytes).
pub const HIGH_WATER_FLOOR_BYTES: usize = 1024 * 1024;

/// Dynamic high-water mark ceiling (`50 MiB` = `52_428_800` bytes).
pub const HIGH_WATER_CEILING_BYTES: usize = 50 * 1024 * 1024;

/// Default outbox capacity (`1024` entries).
pub const DEFAULT_OUTBOX_CAPACITY: usize = 1024;

/// Minimum dynamic outbox capacity (`1000` entries) when scaling by `node_count * 20`.
pub const MIN_DYNAMIC_OUTBOX_CAPACITY: usize = 1000;

/// Outbox capacity multiplier per node (`20` entries per node).
pub const OUTBOX_ENTRIES_PER_NODE: usize = 20;

/// Standard RFC 6455 normal closure code (`1000`).
pub const CLOSE_CODE_NORMAL: u16 = 1000;

/// Standard RFC 6455 going-away closure code (`1001`) used during server shutdown.
pub const CLOSE_CODE_GOING_AWAY: u16 = 1001;

/// Standard RFC 6455 internal-error / stall closure code (`1011`) used on flush timeout or pinned overflow.
pub const CLOSE_CODE_STALL_OR_OVERFLOW: u16 = 1011;

fn default_clock_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| u64::try_from(d.as_millis()).ok())
        .unwrap_or(0)
}

/// Compute the dynamic outbox capacity `max(1000, node_count * 20)`.
#[must_use]
pub const fn compute_outbox_capacity(node_count: usize) -> usize {
    let scaled = node_count.saturating_mul(OUTBOX_ENTRIES_PER_NODE);
    if scaled > MIN_DYNAMIC_OUTBOX_CAPACITY {
        scaled
    } else {
        MIN_DYNAMIC_OUTBOX_CAPACITY
    }
}

/// Normalize a coalescable event key so equivalent forms (such as `"attr:1:0/6/0"` and `"attr:1/0/6/0"`,
/// or `"node_updated:1"` and `"node:1"`) map to the same canonical key.
#[must_use]
pub fn normalize_coalesce_key(raw_key: &str) -> String {
    let trimmed = raw_key.trim();
    if let Some(rest) = trimmed.strip_prefix("attr:") {
        if let Some((node_part, path_part)) = rest.split_once(':') {
            return format!("attr:{node_part}:{path_part}");
        }
        if let Some((node_part, path_part)) = rest.split_once('/') {
            return format!("attr:{node_part}:{path_part}");
        }
        return format!("attr:{rest}");
    }
    if let Some(node_part) = trimmed.strip_prefix("node:") {
        return format!("node_updated:{node_part}");
    }
    if let Some(node_part) = trimmed.strip_prefix("node_updated:") {
        return format!("node_updated:{node_part}");
    }
    if trimmed == "network_topology" || trimmed == "network_topology_updated" {
        return "network_topology_updated".to_string();
    }
    if let Some(ext) = trimmed.strip_prefix("thread:") {
        return format!(
            "thread_diagnostics_updated:{}",
            ext.trim().to_ascii_uppercase()
        );
    }
    if let Some(ext) = trimmed.strip_prefix("thread_diagnostics_updated:") {
        return format!(
            "thread_diagnostics_updated:{}",
            ext.trim().to_ascii_uppercase()
        );
    }
    trimmed.to_string()
}

/// Canonicalize a JSON value into a deterministic string with sorted object keys.
#[must_use]
pub fn canonical_json_string(value: &serde_json::Value) -> String {
    let canonical = canonicalize_json_value(value);
    serde_json::to_string(&canonical).unwrap_or_else(|_| "null".to_string())
}

fn canonicalize_json_value(value: &serde_json::Value) -> serde_json::Value {
    match value {
        serde_json::Value::Object(map) => {
            let mut sorted_keys: Vec<&String> = map.keys().collect();
            sorted_keys.sort();
            let mut out = serde_json::Map::with_capacity(map.len());
            for k in sorted_keys {
                if let Some(v) = map.get(k) {
                    out.insert(k.clone(), canonicalize_json_value(v));
                }
            }
            serde_json::Value::Object(out)
        }
        serde_json::Value::Array(items) => {
            serde_json::Value::Array(items.iter().map(canonicalize_json_value).collect())
        }
        other => other.clone(),
    }
}

/// Per-connection deduplication key for a unicast `device_command` invocation.
///
/// Compares the full canonical `payload_json` in memory (`PartialEq`, `Eq`, `Hash`) for
/// collision-free deduplication, while [`fmt::Display`] formats a redacted diagnostic string
/// (`"{node_id}:{endpoint_id}:{cluster_id}:{command_name}:sha256:{hex}"`) for
/// [`WebSocketSessionSnapshot::in_flight_dedup_keys`] so sensitive command arguments
/// (PINs, Wi-Fi/Thread credentials) are never exposed in diagnostic snapshots.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct InvokeDedupKey {
    pub node_id: u64,
    pub endpoint_id: u16,
    pub cluster_id: u32,
    pub command_name: String,
    pub timed_timeout_ms: Option<u64>,
    pub interaction_timeout_ms: Option<u64>,
    pub payload_json: String,
}

impl InvokeDedupKey {
    /// Construct a new [`InvokeDedupKey`] for a unicast `device_command` invocation.
    #[must_use]
    pub fn new(
        node_id: u64,
        endpoint_id: u16,
        cluster_id: u32,
        command_name: &str,
        payload: &serde_json::Value,
    ) -> Self {
        Self::with_timeouts(
            node_id,
            endpoint_id,
            cluster_id,
            command_name,
            None,
            None,
            payload,
        )
    }

    /// Construct a new [`InvokeDedupKey`] incorporating optional timed and interaction timeout parameters.
    #[must_use]
    pub fn with_timeouts(
        node_id: u64,
        endpoint_id: u16,
        cluster_id: u32,
        command_name: &str,
        timed_timeout_ms: Option<u64>,
        interaction_timeout_ms: Option<u64>,
        payload: &serde_json::Value,
    ) -> Self {
        Self {
            node_id,
            endpoint_id,
            cluster_id,
            command_name: canonical_key(command_name),
            timed_timeout_ms,
            interaction_timeout_ms,
            payload_json: canonical_json_string(payload),
        }
    }

    /// Compute the lowercase hex SHA-256 digest of the canonical `payload_json`.
    #[must_use]
    pub fn payload_sha256_hex(&self) -> String {
        let digest = Sha256::digest(self.payload_json.as_bytes());
        hex::encode(digest)
    }
}

impl fmt::Display for InvokeDedupKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let hex = self.payload_sha256_hex();
        match (self.timed_timeout_ms, self.interaction_timeout_ms) {
            (None, None) => write!(
                f,
                "{}:{}:{}:{}:sha256:{hex}",
                self.node_id, self.endpoint_id, self.cluster_id, self.command_name
            ),
            (t, i) => write!(
                f,
                "{}:{}:{}:{}:t={t:?}:i={i:?}:sha256:{hex}",
                self.node_id, self.endpoint_id, self.cluster_id, self.command_name
            ),
        }
    }
}

impl fmt::Debug for InvokeDedupKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("InvokeDedupKey")
            .field("node_id", &self.node_id)
            .field("endpoint_id", &self.endpoint_id)
            .field("cluster_id", &self.cluster_id)
            .field("command_name", &self.command_name)
            .field("timed_timeout_ms", &self.timed_timeout_ms)
            .field("interaction_timeout_ms", &self.interaction_timeout_ms)
            .field("payload_sha256", &self.payload_sha256_hex())
            .finish()
    }
}

impl From<&str> for InvokeDedupKey {
    fn from(raw: &str) -> Self {
        let mut parts = raw.splitn(5, ':');
        if let (Some(n), Some(ep), Some(cl), Some(cmd), Some(payload)) = (
            parts.next().and_then(|s| s.parse::<u64>().ok()),
            parts.next().and_then(|s| s.parse::<u16>().ok()),
            parts.next().and_then(|s| s.parse::<u32>().ok()),
            parts.next(),
            parts.next(),
        ) {
            Self {
                node_id: n,
                endpoint_id: ep,
                cluster_id: cl,
                command_name: canonical_key(cmd),
                timed_timeout_ms: None,
                interaction_timeout_ms: None,
                payload_json: payload.to_string(),
            }
        } else {
            Self {
                node_id: 0,
                endpoint_id: 0,
                cluster_id: 0,
                command_name: "raw".to_string(),
                timed_timeout_ms: None,
                interaction_timeout_ms: None,
                payload_json: raw.to_string(),
            }
        }
    }
}

impl From<String> for InvokeDedupKey {
    fn from(raw: String) -> Self {
        Self::from(raw.as_str())
    }
}

/// Build the per-connection deduplication key for a unicast `device_command` invocation.
///
/// Compares the full canonical JSON payload in memory while formatting diagnostic snapshots
/// as `"<node_id>:<endpoint_id>:<cluster_id>:<command_name>:sha256:<hex>"`.
#[must_use]
pub fn build_device_command_dedup_key(
    node_id: u64,
    endpoint_id: u16,
    cluster_id: u32,
    command_name: &str,
    payload: &serde_json::Value,
) -> InvokeDedupKey {
    InvokeDedupKey::new(node_id, endpoint_id, cluster_id, command_name, payload)
}

/// Build an extended per-connection deduplication key that also incorporates optional timeout parameters.
#[must_use]
pub fn build_device_command_dedup_key_with_timeouts(
    node_id: u64,
    endpoint_id: u16,
    cluster_id: u32,
    command_name: &str,
    timed_timeout_ms: Option<u64>,
    interaction_timeout_ms: Option<u64>,
    payload: &serde_json::Value,
) -> InvokeDedupKey {
    InvokeDedupKey::with_timeouts(
        node_id,
        endpoint_id,
        cluster_id,
        command_name,
        timed_timeout_ms,
        interaction_timeout_ms,
        payload,
    )
}

/// Typed errors produced by [`WebSocketSession`] operations (`CODING_STANDARDS.md`).
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SessionError {
    /// Session is already closed.
    #[error("WebSocket session `{session_id}` is closed (code={close_code:?}, reason=`{reason}`)")]
    Closed {
        session_id: String,
        close_code: Option<u16>,
        reason: String,
    },

    /// Outbox overflowed with pinned lifecycle events, forcing session disconnect (`1011`).
    #[error(
        "WebSocket session `{session_id}` pinned outbox exceeded capacity {capacity}; closing session"
    )]
    PinnedOutboxOverflow { session_id: String, capacity: usize },

    /// Outbound flush watchdog timed out (`1011`).
    #[error("WebSocket session `{session_id}` flush stalled for >= {timeout_ms} ms")]
    FlushTimeout { session_id: String, timeout_ms: u64 },

    /// Keepalive ping timed out after unanswered pings (`1011`).
    #[error("WebSocket session `{session_id}` timed out after {unanswered_pings} unanswered pings")]
    PingTimeout {
        session_id: String,
        unanswered_pings: u32,
    },

    /// Requested raw `(node_id, subscription_id)` is not owned by this session.
    #[error("subscription {subscription_id} on node {node_id} is not owned by this session")]
    SubscriptionNotFound { node_id: u64, subscription_id: u32 },

    /// JSON serialization error.
    #[error("WebSocket session JSON serialization error: {0}")]
    Codec(String),

    /// Invalid [`WebSocketSessionSnapshot`] invariant.
    #[error("invalid WebSocketSessionSnapshot: {0}")]
    InvalidSnapshot(String),

    /// An availability announcement that is not a `node_updated` carrying a Commissioned Node's
    /// `MatterNodeData` (ticket 30).
    #[error("invalid availability announcement: {0}")]
    InvalidAvailabilityAnnouncement(String),
}

impl SessionError {
    /// Map this [`SessionError`] to a wire [`ServerErrorCode`].
    #[must_use]
    pub const fn server_error_code(&self) -> ServerErrorCode {
        match self {
            Self::SubscriptionNotFound { .. }
            | Self::InvalidSnapshot(_)
            | Self::InvalidAvailabilityAnnouncement(_) => ServerErrorCode::InvalidArguments,
            Self::Closed { .. }
            | Self::PinnedOutboxOverflow { .. }
            | Self::FlushTimeout { .. }
            | Self::PingTimeout { .. }
            | Self::Codec(_) => ServerErrorCode::SDKStackError,
        }
    }
}

/// Adaptive outbound backpressure mode for a [`WebSocketSession`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum BackpressureMode {
    /// Outbound frames are written directly to the wire buffer (`buffered_bytes <= high_water_bytes`).
    #[default]
    Direct,
    /// Outbound notifications are buffered, coalesced, or evicted in the bounded outbox while the socket drains.
    Queued,
}

/// Outbound WebSocket frame emitted by a [`WebSocketSession`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum WsOutboundFrame {
    /// UTF-8 JSON text frame.
    Text(String),
    /// WebSocket control Ping frame.
    Ping(Vec<u8>),
    /// WebSocket control Pong frame.
    Pong(Vec<u8>),
    /// WebSocket control Close frame (`code`, `reason`).
    Close { code: u16, reason: String },
}

impl WsOutboundFrame {
    /// Byte length of the frame payload.
    #[must_use]
    pub fn byte_len(&self) -> usize {
        match self {
            Self::Text(s) => s.len(),
            Self::Ping(b) | Self::Pong(b) => b.len(),
            Self::Close { reason, .. } => reason.len() + 2,
        }
    }

    /// Return the text payload if this is a [`WsOutboundFrame::Text`] frame.
    #[must_use]
    pub fn as_text(&self) -> Option<&str> {
        match self {
            Self::Text(s) => Some(s.as_str()),
            _ => None,
        }
    }
}

/// Priority tier for ordered outbound notifications (`send_ordered`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OrderedPriority {
    /// Pinned lifecycle notification (`pinned == true`); never dropped.
    Pinned,
    /// Droppable notification (`pinned == false`); evicted oldest-first when the outbox is full.
    Droppable,
}

/// Outbound delivery classification for an [`EventMessage`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeliveryClass {
    /// Tier 1 (`send_reliable`): bypasses the outbox so it is never dropped.
    Reliable,
    /// Tier 2 (`send_ordered`): enqueued in the ordered outbox with the given [`OrderedPriority`].
    Ordered(OrderedPriority),
    /// Tier 3 (`send_coalescable`): latest-wins in-place coalescing by canonical key.
    Coalescable { key: String },
}

/// Classify the outbound [`DeliveryClass`] for an [`EventMessage`] (`ADR-0002`, `spec.md` Section 3).
#[must_use]
pub fn classify_event(event: &EventMessage) -> DeliveryClass {
    match event.event {
        EventName::ServerInfoUpdated | EventName::ServerShutdown | EventName::SubscriptionEnded => {
            DeliveryClass::Reliable
        }
        EventName::NodeAdded
        | EventName::NodeRemoved
        | EventName::EndpointAdded
        | EventName::EndpointRemoved
        | EventName::WebrtcCallback
        | EventName::CameraSessionEnded
        | EventName::CameraStreamEvicted => DeliveryClass::Ordered(OrderedPriority::Pinned),
        EventName::NodeEvent | EventName::OtaUpdateProgress | EventName::SubscriptionReport => {
            DeliveryClass::Ordered(OrderedPriority::Droppable)
        }
        EventName::AttributeUpdated => {
            let key = if let Some(arr) = event.data.as_array() {
                let nid = arr.first().and_then(serde_json::Value::as_u64).unwrap_or(0);
                let path = arr
                    .get(1)
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("*");
                format!("attr:{nid}:{path}")
            } else {
                "attr:0:*".to_string()
            };
            DeliveryClass::Coalescable { key }
        }
        EventName::NodeUpdated => {
            let nid = event
                .data
                .get("node_id")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(0);
            DeliveryClass::Coalescable {
                key: format!("node_updated:{nid}"),
            }
        }
        EventName::ThreadDiagnosticsUpdated => {
            let key = event
                .data
                .get("extPanId")
                .or_else(|| event.data.get("ext_pan_id_hex"))
                .and_then(serde_json::Value::as_str)
                .map(|xp| format!("thread_diagnostics_updated:{}", xp.to_ascii_uppercase()))
                .unwrap_or_else(|| "thread_diagnostics_updated".to_string());
            DeliveryClass::Coalescable { key }
        }
        EventName::NetworkTopologyUpdated => DeliveryClass::Coalescable {
            key: "network_topology_updated".to_string(),
        },
    }
}

/// Node ID and `available` of `value` when it is the `MatterNodeData` JSON of a Commissioned Node.
/// Test Nodes keep the `available` of their imported dump, so they are left out (ticket 30).
fn commissioned_node_availability(value: &serde_json::Value) -> Option<(u64, bool)> {
    let node_id = value.get("node_id")?.as_u64()?;
    let available = value.get("available")?.as_bool()?;
    let node_data = value
        .get("attributes")
        .is_some_and(serde_json::Value::is_object)
        && value.get("interview_version").is_some();
    (node_data && !is_test_node_id(node_id)).then_some((node_id, available))
}

/// `available` of each Commissioned Node as a WebSocket Session last sent, queued, or held it
/// (ticket 30). The first frame that carries a node's `available` records it; from then on only an
/// availability announcement changes it, and every later frame that carries the node's
/// `available` takes the recorded value when it reaches the wire buffer.
#[derive(Debug, Default)]
struct NodeAvailabilityRecord(BTreeMap<u64, bool>);

impl NodeAvailabilityRecord {
    /// Record the announced `available` of `node_id`.
    fn announce(&mut self, node_id: u64, available: bool) {
        self.0.insert(node_id, available);
    }

    /// The `available` that a frame carrying `available` for `node_id` must carry: the recorded
    /// value, or `available` itself, recorded now, when the node has none yet.
    fn align(&mut self, node_id: u64, available: bool) -> bool {
        *self.0.entry(node_id).or_insert(available)
    }
}

/// A place where an outgoing payload carries a Commissioned Node's `available`.
struct AvailabilitySite {
    node_id: u64,
    available: bool,
    /// JSON pointer to the `available` value in the payload.
    pointer: String,
}

/// Every place where `value`, an outgoing payload, carries a Commissioned Node's `available`
/// (ticket 30): `value` itself when it is the node's `MatterNodeData` (`node_added`,
/// `node_updated`, `get_node`), each item of an array (`start_listening`, `get_nodes`), or each
/// array item of an object's fields (`diagnostics`). A reply that describes one node without
/// naming it (`IcdStateData`) comes stamped with the node's ID as `stamp`, and its own `available`
/// is the place.
fn availability_sites(value: &serde_json::Value, stamp: Option<u64>) -> Vec<AvailabilitySite> {
    let mut sites = Vec::new();
    let mut add = |node_id: u64, available: bool, at: String| {
        sites.push(AvailabilitySite {
            node_id,
            available,
            pointer: at + "/available",
        });
    };
    if let Some(node_id) = stamp {
        if let Some(available) = value.get("available").and_then(serde_json::Value::as_bool)
            && !is_test_node_id(node_id)
        {
            add(node_id, available, String::new());
        }
    } else if let Some((node_id, available)) = commissioned_node_availability(value) {
        add(node_id, available, String::new());
    } else if let serde_json::Value::Array(items) = value {
        for (index, item) in items.iter().enumerate() {
            if let Some((node_id, available)) = commissioned_node_availability(item) {
                add(node_id, available, format!("/{index}"));
            }
        }
    } else if let serde_json::Value::Object(fields) = value {
        for (name, field) in fields {
            let Some(items) = field.as_array() else {
                continue;
            };
            let name = name.replace('~', "~0").replace('/', "~1");
            for (index, item) in items.iter().enumerate() {
                if let Some((node_id, available)) = commissioned_node_availability(item) {
                    add(node_id, available, format!("/{name}/{index}"));
                }
            }
        }
    }
    sites
}

/// Align every Commissioned Node `available` in an outgoing payload (found by
/// [`availability_sites`]) with `record`, the session's availability record (ticket 30). Returns
/// the aligned copy of `value` when a value had to change, and `None` when `value` already agrees.
fn align_node_availability(
    value: &serde_json::Value,
    stamp: Option<u64>,
    record: &mut NodeAvailabilityRecord,
) -> Option<serde_json::Value> {
    let mut aligned: Option<serde_json::Value> = None;
    for site in availability_sites(value, stamp) {
        let served = record.align(site.node_id, site.available);
        if served != site.available
            && let Some(available) = aligned
                .get_or_insert_with(|| value.clone())
                .pointer_mut(&site.pointer)
        {
            *available = serde_json::Value::Bool(served);
        }
    }
    aligned
}

/// Serialize a `node_added` or `node_updated` event as it reaches the wire buffer, with the
/// `available` that `record` holds then (ticket 30).
fn node_data_frame(event: &EventMessage, record: &mut NodeAvailabilityRecord) -> Option<String> {
    let aligned = align_node_availability(&event.data, None, record).map(|data| EventMessage {
        event: event.event,
        data,
    });
    format_json_unquoted_bigint(aligned.as_ref().unwrap_or(event)).ok()
}

/// How a `node_added` or `node_updated` behaves in the outbox (ticket 30).
enum NodeDataDelivery {
    /// Never dropped: `node_added`, and a `node_updated` flushed ahead of `endpoint_added`.
    Pinned,
    /// Replaced in place by a later entry under the same normalized `key` (latest-wins).
    Coalescable { key: String },
}

impl NodeDataDelivery {
    /// Coalescable latest-wins under `raw_key`, normalized.
    fn coalescable(raw_key: &str) -> Self {
        Self::Coalescable {
            key: normalize_coalesce_key(raw_key),
        }
    }

    /// Coalescable latest-wins with the other `node_updated` of `node_id`.
    fn node_updated(node_id: u64) -> Self {
        Self::coalescable(&format!("node_updated:{node_id}"))
    }
}

enum OutboxEntry {
    Ordered {
        frame: String,
        pinned: bool,
    },
    Coalescable {
        key: String,
        build_fn: Box<dyn FnOnce() -> String + Send>,
    },
    /// A `node_added` or `node_updated`, serialized only when it reaches the wire buffer, so that
    /// it carries the `available` that the session records at that moment (ticket 30).
    NodeData {
        event: EventMessage,
        delivery: NodeDataDelivery,
    },
}

impl OutboxEntry {
    const fn is_pinned(&self) -> bool {
        matches!(
            self,
            Self::Ordered { pinned: true, .. }
                | Self::NodeData {
                    delivery: NodeDataDelivery::Pinned,
                    ..
                }
        )
    }

    const fn is_droppable(&self) -> bool {
        matches!(self, Self::Ordered { pinned: false, .. })
    }

    const fn is_coalescable(&self) -> bool {
        matches!(
            self,
            Self::Coalescable { .. }
                | Self::NodeData {
                    delivery: NodeDataDelivery::Coalescable { .. },
                    ..
                }
        )
    }

    fn coalesce_key(&self) -> Option<&str> {
        match self {
            Self::Coalescable { key, .. }
            | Self::NodeData {
                delivery: NodeDataDelivery::Coalescable { key },
                ..
            } => Some(key.as_str()),
            Self::Ordered { .. }
            | Self::NodeData {
                delivery: NodeDataDelivery::Pinned,
                ..
            } => None,
        }
    }

    /// The frame text, with `record` supplying the `available` of a [`Self::NodeData`] entry.
    fn into_frame_string(self, record: &mut NodeAvailabilityRecord) -> Option<String> {
        match self {
            Self::Ordered { frame, .. } => Some(frame),
            Self::Coalescable { build_fn, .. } => Some(build_fn()),
            Self::NodeData { event, .. } => node_data_frame(&event, record),
        }
    }
}

#[derive(Debug, Clone)]
struct PendingNodeUpdated {
    node_id: u64,
    latest_node: MatterNodeData,
    first_queued_at_ms: u64,
    due_at_ms: u64,
}

/// Cleanup callback invoked when a raw subscription is cancelled or its owning session closes.
pub type RawSubscriptionCleanupCb = Arc<dyn Fn(u64, u32) + Send + Sync>;

type ClosedSubscriptionList = Vec<(u64, u32, Option<RawSubscriptionCleanupCb>)>;

type InFlightInvokeOutcome = Result<serde_json::Value, ErrorResultMessage>;

type InFlightInvokeRx = watch::Receiver<Option<InFlightInvokeOutcome>>;

/// Raw per-session subscription record created via `subscribe` when `--disable-auto-subscription` is active.
#[derive(Clone)]
pub struct RawSubscriptionEntry {
    pub node_id: u64,
    pub subscription_id: u32,
    pub attribute_paths: Vec<AttributePath>,
    pub event_paths: Vec<AttributePath>,
    pub min_interval_secs: u16,
    pub max_interval_secs: u16,
    pub fabric_filtered: bool,
    pub priming_complete: bool,
    pub held_reports: Vec<SubscriptionReportData>,
    cleanup_cb: Option<RawSubscriptionCleanupCb>,
}

impl fmt::Debug for RawSubscriptionEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RawSubscriptionEntry")
            .field("node_id", &self.node_id)
            .field("subscription_id", &self.subscription_id)
            .field("min_interval_secs", &self.min_interval_secs)
            .field("max_interval_secs", &self.max_interval_secs)
            .field("fabric_filtered", &self.fabric_filtered)
            .field("priming_complete", &self.priming_complete)
            .field("held_reports_len", &self.held_reports.len())
            .finish()
    }
}

/// Leader guard for an in-flight deduplicated `device_command` invocation on a [`WebSocketSession`].
pub struct InFlightInvokeLeader {
    session: WebSocketSession,
    dedup_key: InvokeDedupKey,
    tx: watch::Sender<Option<Result<serde_json::Value, ErrorResultMessage>>>,
    completed: bool,
}

impl InFlightInvokeLeader {
    /// Complete the in-flight invocation and broadcast `outcome` to all awaiting duplicate callers on this session.
    pub fn complete(mut self, outcome: Result<serde_json::Value, ErrorResultMessage>) {
        self.completed = true;
        self.session.finish_in_flight_invoke(&self.dedup_key);
        self.tx.send(Some(outcome)).ok();
    }
}

impl Drop for InFlightInvokeLeader {
    fn drop(&mut self) {
        if !self.completed {
            self.session.finish_in_flight_invoke(&self.dedup_key);
            let fallback_err = ErrorResultMessage {
                message_id: "0".to_string(),
                error_code: ServerErrorCode::SDKStackError,
                details: Some("In-flight device_command was cancelled".to_string()),
                status: None,
                cluster_status: None,
                reason: None,
                admin_vendor_ids: None,
                missing_clusters: None,
            };
            self.tx.send(Some(Err(fallback_err))).ok();
        }
    }
}

enum DedupAcquire {
    Leader(InFlightInvokeLeader),
    Follower(InFlightInvokeRx),
}

/// Point-in-time diagnostic snapshot of a [`WebSocketSession`] (`ADR-0002`, `CODING_STANDARDS.md`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    try_from = "RawWebSocketSessionSnapshot",
    into = "RawWebSocketSessionSnapshot"
)]
pub struct WebSocketSessionSnapshot {
    pub session_id: String,
    pub peer_addr: String,
    pub listening: bool,
    pub backpressure_mode: BackpressureMode,
    pub buffered_bytes: usize,
    pub high_water_bytes: usize,
    pub outbox_len: usize,
    pub outbox_capacity: usize,
    pub pinned_outbox_count: usize,
    pub droppable_outbox_count: usize,
    pub coalescable_outbox_count: usize,
    pub dropped_event_count: u64,
    pub coalesced_event_count: u64,
    pub deduplicated_invoke_count: u64,
    pub pending_node_updated_count: usize,
    pub in_flight_dedup_keys: Vec<String>,
    pub active_raw_subscriptions: Vec<(u64, u32)>,
    pub unanswered_pings: u32,
    pub thread_diagnostics_opt_in: bool,
    pub network_topology_opt_in: bool,
    pub webrtc_opt_in: bool,
    pub camera_opt_in: bool,
    pub closed: bool,
    pub close_code: Option<u16>,
}

fn default_peer_loopback() -> String {
    "loopback".to_string()
}

const fn default_outbox_cap() -> usize {
    DEFAULT_OUTBOX_CAPACITY
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawWebSocketSessionSnapshot {
    session_id: String,
    #[serde(default = "default_peer_loopback")]
    peer_addr: String,
    #[serde(alias = "listening_started")]
    listening: bool,
    backpressure_mode: BackpressureMode,
    buffered_bytes: usize,
    high_water_bytes: usize,
    outbox_len: usize,
    #[serde(default = "default_outbox_cap")]
    outbox_capacity: usize,
    #[serde(default)]
    pinned_outbox_count: usize,
    #[serde(default)]
    droppable_outbox_count: usize,
    #[serde(default)]
    coalescable_outbox_count: usize,
    dropped_event_count: u64,
    coalesced_event_count: u64,
    #[serde(default)]
    deduplicated_invoke_count: u64,
    #[serde(default)]
    pending_node_updated_count: usize,
    #[serde(default)]
    in_flight_dedup_keys: Vec<String>,
    #[serde(default)]
    active_raw_subscriptions: Vec<(u64, u32)>,
    #[serde(default)]
    unanswered_pings: u32,
    #[serde(default)]
    thread_diagnostics_opt_in: bool,
    #[serde(default)]
    network_topology_opt_in: bool,
    #[serde(default)]
    webrtc_opt_in: bool,
    #[serde(default)]
    camera_opt_in: bool,
    #[serde(default)]
    closed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    close_code: Option<u16>,
}

impl WebSocketSessionSnapshot {
    /// Validate invariants on [`WebSocketSessionSnapshot`] (`CODING_STANDARDS.md` Section 3):
    /// - `session_id` must be non-empty
    /// - `high_water_bytes` must lie in `1 MiB..=50 MiB` (`HIGH_WATER_FLOOR_BYTES..=HIGH_WATER_CEILING_BYTES`)
    /// - `outbox_capacity > 0` and `outbox_len <= outbox_capacity`
    pub fn validate(&self) -> Result<(), SessionError> {
        if self.session_id.trim().is_empty() {
            return Err(SessionError::InvalidSnapshot(
                "WebSocketSessionSnapshot session_id must not be empty".to_string(),
            ));
        }
        if self.peer_addr.trim().is_empty() {
            return Err(SessionError::InvalidSnapshot(
                "WebSocketSessionSnapshot peer_addr must not be empty".to_string(),
            ));
        }
        if !(HIGH_WATER_FLOOR_BYTES..=HIGH_WATER_CEILING_BYTES).contains(&self.high_water_bytes) {
            return Err(SessionError::InvalidSnapshot(format!(
                "WebSocketSessionSnapshot high_water_bytes ({}) must lie in {}..={}",
                self.high_water_bytes, HIGH_WATER_FLOOR_BYTES, HIGH_WATER_CEILING_BYTES
            )));
        }
        if self.outbox_capacity == 0 {
            return Err(SessionError::InvalidSnapshot(
                "WebSocketSessionSnapshot outbox_capacity must be > 0".to_string(),
            ));
        }
        if self.outbox_len > self.outbox_capacity {
            return Err(SessionError::InvalidSnapshot(format!(
                "WebSocketSessionSnapshot outbox_len ({}) exceeds outbox_capacity ({})",
                self.outbox_len, self.outbox_capacity
            )));
        }
        Ok(())
    }
}

impl TryFrom<RawWebSocketSessionSnapshot> for WebSocketSessionSnapshot {
    type Error = SessionError;

    fn try_from(raw: RawWebSocketSessionSnapshot) -> Result<Self, Self::Error> {
        let snap = Self {
            session_id: raw.session_id,
            peer_addr: raw.peer_addr,
            listening: raw.listening,
            backpressure_mode: raw.backpressure_mode,
            buffered_bytes: raw.buffered_bytes,
            high_water_bytes: raw.high_water_bytes,
            outbox_len: raw.outbox_len,
            outbox_capacity: raw.outbox_capacity,
            pinned_outbox_count: raw.pinned_outbox_count,
            droppable_outbox_count: raw.droppable_outbox_count,
            coalescable_outbox_count: raw.coalescable_outbox_count,
            dropped_event_count: raw.dropped_event_count,
            coalesced_event_count: raw.coalesced_event_count,
            deduplicated_invoke_count: raw.deduplicated_invoke_count,
            pending_node_updated_count: raw.pending_node_updated_count,
            in_flight_dedup_keys: raw.in_flight_dedup_keys,
            active_raw_subscriptions: raw.active_raw_subscriptions,
            unanswered_pings: raw.unanswered_pings,
            thread_diagnostics_opt_in: raw.thread_diagnostics_opt_in,
            network_topology_opt_in: raw.network_topology_opt_in,
            webrtc_opt_in: raw.webrtc_opt_in,
            camera_opt_in: raw.camera_opt_in,
            closed: raw.closed,
            close_code: raw.close_code,
        };
        snap.validate()?;
        Ok(snap)
    }
}

impl From<WebSocketSessionSnapshot> for RawWebSocketSessionSnapshot {
    fn from(snap: WebSocketSessionSnapshot) -> Self {
        Self {
            session_id: snap.session_id,
            peer_addr: snap.peer_addr,
            listening: snap.listening,
            backpressure_mode: snap.backpressure_mode,
            buffered_bytes: snap.buffered_bytes,
            high_water_bytes: snap.high_water_bytes,
            outbox_len: snap.outbox_len,
            outbox_capacity: snap.outbox_capacity,
            pinned_outbox_count: snap.pinned_outbox_count,
            droppable_outbox_count: snap.droppable_outbox_count,
            coalescable_outbox_count: snap.coalescable_outbox_count,
            dropped_event_count: snap.dropped_event_count,
            coalesced_event_count: snap.coalesced_event_count,
            deduplicated_invoke_count: snap.deduplicated_invoke_count,
            pending_node_updated_count: snap.pending_node_updated_count,
            in_flight_dedup_keys: snap.in_flight_dedup_keys,
            active_raw_subscriptions: snap.active_raw_subscriptions,
            unanswered_pings: snap.unanswered_pings,
            thread_diagnostics_opt_in: snap.thread_diagnostics_opt_in,
            network_topology_opt_in: snap.network_topology_opt_in,
            webrtc_opt_in: snap.webrtc_opt_in,
            camera_opt_in: snap.camera_opt_in,
            closed: snap.closed,
            close_code: snap.close_code,
        }
    }
}

struct SessionState {
    listening_started: bool,
    thread_diagnostics_opt_in: bool,
    network_topology_opt_in: bool,
    webrtc_opt_in: bool,
    camera_opt_in: bool,
    backpressure_mode: BackpressureMode,
    buffered_bytes: usize,
    simulated_buffered_bytes: usize,
    high_water_bytes: usize,
    outbox_capacity: usize,
    outbox: VecDeque<OutboxEntry>,
    wire_frames: VecDeque<WsOutboundFrame>,
    dropped_event_count: u64,
    coalesced_event_count: u64,
    deduplicated_invoke_count: u64,
    pending_node_updates: BTreeMap<u64, PendingNodeUpdated>,
    /// `available` of each Commissioned Node as this session last sent, queued, or held it
    /// (ticket 30).
    node_availability: NodeAvailabilityRecord,
    /// The latest availability announcement per node, held while the `start_listening` gate is
    /// closed and sent as soon as it opens (ticket 30).
    held_availability_announcements: BTreeMap<u64, EventMessage>,
    in_flight_invokes: HashMap<InvokeDedupKey, InFlightInvokeRx>,
    raw_subscriptions: BTreeMap<(u64, u32), RawSubscriptionEntry>,
    unanswered_pings: u32,
    last_inbound_at_ms: u64,
    flush_started_at_ms: Option<u64>,
    closed: bool,
    close_code: Option<u16>,
    close_reason: Option<String>,
}

impl SessionState {
    fn total_buffered_bytes(&self) -> usize {
        self.buffered_bytes
            .saturating_add(self.simulated_buffered_bytes)
    }

    fn update_flush_watchdog_clock(&mut self, now_ms: u64) {
        if self.total_buffered_bytes() > 0 || !self.outbox.is_empty() {
            if self.flush_started_at_ms.is_none() {
                self.flush_started_at_ms = Some(now_ms);
            }
        } else {
            self.flush_started_at_ms = None;
        }
    }

    fn push_wire_frame(&mut self, frame: WsOutboundFrame, now_ms: u64) {
        let len = frame.byte_len();
        self.buffered_bytes = self.buffered_bytes.saturating_add(len);
        self.wire_frames.push_back(frame);
        self.update_flush_watchdog_clock(now_ms);
    }

    fn evict_for_pinned(&mut self) -> bool {
        if let Some(drop_idx) = self.outbox.iter().position(OutboxEntry::is_droppable) {
            self.outbox.remove(drop_idx);
            self.dropped_event_count = self.dropped_event_count.saturating_add(1);
            true
        } else if let Some(coal_idx) = self.outbox.iter().position(OutboxEntry::is_coalescable) {
            self.outbox.remove(coal_idx);
            self.dropped_event_count = self.dropped_event_count.saturating_add(1);
            true
        } else {
            false
        }
    }

    fn close_internal(
        &mut self,
        code: u16,
        reason: impl Into<String>,
        now_ms: u64,
    ) -> ClosedSubscriptionList {
        if self.closed {
            return Vec::new();
        }
        let reason_str = reason.into();
        self.closed = true;
        self.close_code = Some(code);
        self.close_reason = Some(reason_str.clone());
        self.outbox.clear();
        self.pending_node_updates.clear();
        self.held_availability_announcements.clear();
        self.push_wire_frame(
            WsOutboundFrame::Close {
                code,
                reason: reason_str,
            },
            now_ms,
        );

        let subs = std::mem::take(&mut self.raw_subscriptions);
        subs.into_iter()
            .map(|((nid, sid), entry)| (nid, sid, entry.cleanup_cb))
            .collect()
    }
}

/// Stateful `/ws` WebSocket Session connection managing the initial `ServerInfoMessage` greeting,
/// `start_listening` event gate, adaptive `Direct`/`Queued` backpressure (`send_reliable`,
/// `send_ordered` pinned/droppable, `send_coalescable`), `node_updated` 2s/10s debounce with
/// pre-`endpoint_added` flush, 30s keepalive pings, 5m flush watchdog, per-connection concurrent
/// `device_command` deduplication, and `--disable-auto-subscription` raw subscription ownership.
#[derive(Clone)]
pub struct WebSocketSession {
    session_id: String,
    peer_addr: String,
    state: Arc<Mutex<SessionState>>,
    outbound_notify: Arc<Notify>,
    closed_flag: Arc<AtomicBool>,
    next_raw_sub_id: Arc<AtomicU64>,
    clock_ms: Arc<dyn Fn() -> u64 + Send + Sync>,
}

impl fmt::Debug for WebSocketSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> fmt::Result {
        let snap = self.snapshot();
        f.debug_struct("WebSocketSession")
            .field("session_id", &self.session_id)
            .field("peer_addr", &self.peer_addr)
            .field("listening", &snap.listening)
            .field("backpressure_mode", &snap.backpressure_mode)
            .field("outbox_len", &snap.outbox_len)
            .field("closed", &snap.closed)
            .finish()
    }
}

impl WebSocketSession {
    /// Create a new [`WebSocketSession`] and immediately enqueue the `ServerInfoMessage` greeting
    /// via [`Self::send_reliable`].
    pub fn new(
        session_id: impl Into<String>,
        peer_addr: impl Into<String>,
        greeting: &ServerInfoMessage,
    ) -> Result<Self, SessionError> {
        Self::with_config(
            session_id,
            peer_addr,
            greeting,
            DEFAULT_OUTBOX_CAPACITY,
            Arc::new(default_clock_ms),
        )
    }

    /// Create a new [`WebSocketSession`] with custom outbox capacity and injectable millisecond clock.
    pub fn with_config(
        session_id: impl Into<String>,
        peer_addr: impl Into<String>,
        greeting: &ServerInfoMessage,
        outbox_capacity: usize,
        clock_ms: Arc<dyn Fn() -> u64 + Send + Sync>,
    ) -> Result<Self, SessionError> {
        let sid = session_id.into();
        if sid.trim().is_empty() {
            return Err(SessionError::InvalidSnapshot(
                "session_id must not be empty".to_string(),
            ));
        }
        let raw_peer = peer_addr.into();
        let normalized_peer = normalize_peer_ip(&raw_peer);
        let now_ms = clock_ms();
        let cap = outbox_capacity.max(1);

        let session = Self {
            session_id: sid,
            peer_addr: normalized_peer,
            state: Arc::new(Mutex::new(SessionState {
                listening_started: false,
                thread_diagnostics_opt_in: false,
                network_topology_opt_in: false,
                webrtc_opt_in: false,
                camera_opt_in: false,
                backpressure_mode: BackpressureMode::Direct,
                buffered_bytes: 0,
                simulated_buffered_bytes: 0,
                high_water_bytes: HIGH_WATER_FLOOR_BYTES,
                outbox_capacity: cap,
                outbox: VecDeque::new(),
                wire_frames: VecDeque::new(),
                dropped_event_count: 0,
                coalesced_event_count: 0,
                deduplicated_invoke_count: 0,
                pending_node_updates: BTreeMap::new(),
                node_availability: NodeAvailabilityRecord::default(),
                held_availability_announcements: BTreeMap::new(),
                in_flight_invokes: HashMap::new(),
                raw_subscriptions: BTreeMap::new(),
                unanswered_pings: 0,
                last_inbound_at_ms: now_ms,
                flush_started_at_ms: None,
                closed: false,
                close_code: None,
                close_reason: None,
            })),
            outbound_notify: Arc::new(Notify::new()),
            closed_flag: Arc::new(AtomicBool::new(false)),
            next_raw_sub_id: Arc::new(AtomicU64::new(1)),
            clock_ms,
        };

        let greeting_json = format_json_unquoted_bigint(greeting)
            .map_err(|e| SessionError::Codec(e.to_string()))?;
        session.send_reliable(greeting_json)?;
        Ok(session)
    }

    /// Return this session's unique identifier.
    #[must_use]
    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    /// Return the normalized peer address (`"loopback"` for loopback / Unix sockets).
    #[must_use]
    pub fn peer_addr(&self) -> &str {
        &self.peer_addr
    }

    /// Return `true` if `start_listening` has completed on this session.
    #[must_use]
    pub fn listening_started(&self) -> bool {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .listening_started
    }

    /// Alias for [`Self::listening_started`].
    #[must_use]
    pub fn is_listening(&self) -> bool {
        self.listening_started()
    }

    /// Enable or disable the `start_listening` event gate for this session. Opening it sends the
    /// availability announcements held while it was closed (ticket 30).
    pub fn set_listening_started(&self, started: bool) {
        let held = {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.listening_started = started;
            if started {
                std::mem::take(&mut st.held_availability_announcements)
            } else {
                BTreeMap::new()
            }
        };
        for (node_id, announcement) in held {
            if self
                .send_node_data_event(announcement, NodeDataDelivery::node_updated(node_id))
                .is_err()
            {
                break;
            }
        }
    }

    /// Return `true` if this session opted into `thread_diagnostics_updated` notifications.
    #[must_use]
    pub fn thread_diagnostics_opt_in(&self) -> bool {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .thread_diagnostics_opt_in
    }

    /// Opt this session into `thread_diagnostics_updated` notifications.
    pub fn set_thread_diagnostics_opt_in(&self, enabled: bool) {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .thread_diagnostics_opt_in = enabled;
    }

    /// Return `true` if this session opted into `network_topology_updated` notifications.
    #[must_use]
    pub fn network_topology_opt_in(&self) -> bool {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .network_topology_opt_in
    }

    /// Opt this session into `network_topology_updated` notifications.
    pub fn set_network_topology_opt_in(&self, enabled: bool) {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .network_topology_opt_in = enabled;
    }

    /// Return `true` if this session opted into `webrtc_callback` notifications.
    #[must_use]
    pub fn webrtc_opt_in(&self) -> bool {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .webrtc_opt_in
    }

    /// Opt this session into `webrtc_callback` notifications.
    pub fn set_webrtc_opt_in(&self, enabled: bool) {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .webrtc_opt_in = enabled;
    }

    /// Return `true` if this session opted into `camera_session_ended` and `camera_stream_evicted` notifications.
    #[must_use]
    pub fn camera_opt_in(&self) -> bool {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .camera_opt_in
    }

    /// Opt this session into `camera_session_ended` and `camera_stream_evicted` notifications.
    pub fn set_camera_opt_in(&self, enabled: bool) {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .camera_opt_in = enabled;
    }

    /// Return the current [`BackpressureMode`] (`Direct` or `Queued`).
    #[must_use]
    pub fn backpressure_mode(&self) -> BackpressureMode {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .backpressure_mode
    }

    /// Return `true` if this session has been closed.
    #[must_use]
    pub fn is_closed(&self) -> bool {
        self.closed_flag.load(Ordering::Relaxed)
    }

    /// Return the WebSocket close code if this session has been closed.
    #[must_use]
    pub fn close_code(&self) -> Option<u16> {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .close_code
    }

    /// Update the bounded outbox capacity (for example via `compute_outbox_capacity(node_count)`).
    pub fn set_outbox_capacity(&self, capacity: usize) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.outbox_capacity = capacity.max(1);
    }

    /// Scale the outbox capacity dynamically to `max(1000, node_count * 20)`.
    pub fn update_node_count_capacity(&self, node_count: usize) {
        self.set_outbox_capacity(compute_outbox_capacity(node_count));
    }

    /// Simulate or update transport-level buffered outbound bytes, transitioning between
    /// `Direct` and `Queued` modes according to `high_water_bytes`.
    pub fn set_buffered_bytes(&self, bytes: usize) {
        let now_ms = (self.clock_ms)();
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.simulated_buffered_bytes = bytes;
        if st.total_buffered_bytes() > st.high_water_bytes {
            st.backpressure_mode = BackpressureMode::Queued;
        } else if st.total_buffered_bytes() == 0 {
            Self::drain_outbox_to_wire_locked(&mut st, now_ms);
            st.backpressure_mode = BackpressureMode::Direct;
        }
        st.update_flush_watchdog_clock(now_ms);
        self.outbound_notify.notify_waiters();
    }

    /// Explicitly transition into `Queued` mode (for example when the underlying socket write buffer is full).
    pub fn enter_queued_mode(&self) {
        let now_ms = (self.clock_ms)();
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.backpressure_mode = BackpressureMode::Queued;
        if st.flush_started_at_ms.is_none() {
            st.flush_started_at_ms = Some(now_ms);
        }
    }

    /// Drain all queued outbox entries into the wire buffer and transition back to `Direct` mode.
    pub fn resume_direct_mode(&self) {
        let now_ms = (self.clock_ms)();
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.simulated_buffered_bytes = 0;
        Self::drain_outbox_to_wire_locked(&mut st, now_ms);
        st.backpressure_mode = BackpressureMode::Direct;
        st.update_flush_watchdog_clock(now_ms);
        self.outbound_notify.notify_waiters();
    }

    fn drain_outbox_to_wire_locked(st: &mut SessionState, now_ms: u64) {
        while let Some(entry) = st.outbox.pop_front() {
            Self::push_outbox_entry_locked(st, entry, now_ms);
        }
    }

    /// Move `entry` into the wire buffer. A `node_added` or `node_updated` is serialized here, so it
    /// carries the `available` that the session records now (ticket 30).
    fn push_outbox_entry_locked(st: &mut SessionState, entry: OutboxEntry, now_ms: u64) {
        match entry.into_frame_string(&mut st.node_availability) {
            Some(text) => st.push_wire_frame(WsOutboundFrame::Text(text), now_ms),
            None => st.dropped_event_count = st.dropped_event_count.saturating_add(1),
        }
    }

    fn ensure_open_locked(st: &SessionState, session_id: &str) -> Result<(), SessionError> {
        if st.closed {
            return Err(SessionError::Closed {
                session_id: session_id.to_string(),
                close_code: st.close_code,
                reason: st.close_reason.clone().unwrap_or_default(),
            });
        }
        Ok(())
    }

    fn ratchet_high_water_locked(st: &mut SessionState, frame_bytes: usize) {
        let candidate = frame_bytes
            .saturating_mul(2)
            .clamp(HIGH_WATER_FLOOR_BYTES, HIGH_WATER_CEILING_BYTES);
        if candidate > st.high_water_bytes {
            st.high_water_bytes = candidate;
        }
    }

    // ========================================================================
    // Three-Tier Outbound Delivery Policies
    // ========================================================================

    /// Tier 1 (`send_reliable`): Send a critical frame (`ServerInfoMessage`, command responses,
    /// `server_info_updated`, `subscription_ended`, `server_shutdown`), bypassing the outbox so it is never dropped.
    pub fn send_reliable(&self, frame: impl Into<String>) -> Result<(), SessionError> {
        let text = frame.into();
        let now_ms = (self.clock_ms)();
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        Self::ensure_open_locked(&st, &self.session_id)?;
        Self::push_text_locked(&mut st, text, now_ms);
        drop(st);
        self.outbound_notify.notify_waiters();
        Ok(())
    }

    fn push_text_locked(st: &mut SessionState, text: String, now_ms: u64) {
        Self::ratchet_high_water_locked(st, text.len());
        st.push_wire_frame(WsOutboundFrame::Text(text), now_ms);
        if st.total_buffered_bytes() > st.high_water_bytes {
            st.backpressure_mode = BackpressureMode::Queued;
        }
    }

    /// Send a [`WsResultMessage`] (`SuccessResultMessage` or `ErrorResultMessage`) via the reliable
    /// tier. A result that carries Commissioned Node `MatterNodeData` (`start_listening`,
    /// `get_nodes`, `get_node`, `diagnostics`, and the commissioning commands) takes each node's
    /// `available` from the session's availability record as it reaches the wire buffer, so it never
    /// carries an older value than a frame sent before it (ticket 30).
    pub fn send_result_message(&self, result: &WsResultMessage) -> Result<(), SessionError> {
        self.send_aligned_result_message(result, None)
    }

    /// Send a result that carries Commissioned Node `node_id`'s `available` at its top level
    /// without naming the node (the `IcdStateData` of `get_icd_state`, `register_icd`, and
    /// `unregister_icd`), stamped with `node_id`, so that it takes the recorded `available` like
    /// every other frame (see [`Self::send_result_message`]; ticket 30).
    pub fn send_result_message_for_node(
        &self,
        result: &WsResultMessage,
        node_id: u64,
    ) -> Result<(), SessionError> {
        self.send_aligned_result_message(result, Some(node_id))
    }

    fn send_aligned_result_message(
        &self,
        result: &WsResultMessage,
        stamp: Option<u64>,
    ) -> Result<(), SessionError> {
        let now_ms = (self.clock_ms)();
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        Self::ensure_open_locked(&st, &self.session_id)?;
        let aligned = match result {
            WsResultMessage::Success(success) => {
                align_node_availability(&success.result, stamp, &mut st.node_availability).map(
                    |aligned_result| {
                        WsResultMessage::Success(SuccessResultMessage {
                            message_id: success.message_id.clone(),
                            result: aligned_result,
                        })
                    },
                )
            }
            WsResultMessage::Error(_) => None,
        };
        let json = format_json_unquoted_bigint(aligned.as_ref().unwrap_or(result))
            .map_err(|e| SessionError::Codec(e.to_string()))?;
        Self::push_text_locked(&mut st, json, now_ms);
        drop(st);
        self.outbound_notify.notify_waiters();
        Ok(())
    }

    /// Send a [`SuccessResultMessage`] via [`Self::send_result_message`].
    pub fn send_success(
        &self,
        message_id: impl Into<String>,
        result: serde_json::Value,
    ) -> Result<(), SessionError> {
        let msg = SuccessResultMessage::try_new(message_id, result)
            .map_err(|e| SessionError::Codec(e.to_string()))?;
        self.send_result_message(&WsResultMessage::Success(msg))
    }

    /// Send an [`ErrorResultMessage`] via [`Self::send_reliable`].
    pub fn send_error(&self, err: &ErrorResultMessage) -> Result<(), SessionError> {
        let json =
            format_json_unquoted_bigint(err).map_err(|e| SessionError::Codec(e.to_string()))?;
        self.send_reliable(json)
    }

    /// Tier 2 (`send_ordered`): Enqueue an ordered notification frame.
    ///
    /// - `pinned == true` (`node_added`, `node_removed`, `endpoint_added`, `endpoint_removed`,
    ///   `webrtc_callback`, `camera_session_ended`, `camera_stream_evicted`, and pre-`endpoint_added`
    ///   flushed `node_updated`):
    ///   Never dropped; if pinned entries alone exceed `outbox_capacity`, closes the session with `1011`
    ///   so the client reconnects and resynchronizes via `start_listening`.
    /// - `pinned == false` (droppable: `node_event`, `ota_update_progress`, `subscription_report`):
    ///   When the outbox exceeds `outbox_capacity`, the oldest droppable entry is evicted first.
    pub fn send_ordered(&self, frame: impl Into<String>, pinned: bool) -> Result<(), SessionError> {
        let text = frame.into();
        let now_ms = (self.clock_ms)();
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        Self::ensure_open_locked(&st, &self.session_id)?;

        if st.backpressure_mode == BackpressureMode::Direct && st.outbox.is_empty() {
            Self::ratchet_high_water_locked(&mut st, text.len());
            st.push_wire_frame(WsOutboundFrame::Text(text), now_ms);
            if st.total_buffered_bytes() > st.high_water_bytes {
                st.backpressure_mode = BackpressureMode::Queued;
            }
            drop(st);
            self.outbound_notify.notify_waiters();
            return Ok(());
        }

        let cap = st.outbox_capacity;
        if pinned {
            return self.queue_pinned_locked(
                st,
                OutboxEntry::Ordered {
                    frame: text,
                    pinned: true,
                },
                now_ms,
            );
        }
        if st.outbox.len() >= cap {
            if let Some(drop_idx) = st.outbox.iter().position(OutboxEntry::is_droppable) {
                st.outbox.remove(drop_idx);
                st.dropped_event_count = st.dropped_event_count.saturating_add(1);
                st.outbox.push_back(OutboxEntry::Ordered {
                    frame: text,
                    pinned: false,
                });
            } else {
                // Outbox is full of pinned/coalescable entries; drop the incoming droppable frame
                st.dropped_event_count = st.dropped_event_count.saturating_add(1);
            }
        } else {
            st.outbox.push_back(OutboxEntry::Ordered {
                frame: text,
                pinned: false,
            });
        }

        st.update_flush_watchdog_clock(now_ms);
        Ok(())
    }

    /// Queue `entry` as a pinned entry: evict a droppable or else a coalescable entry when the
    /// outbox is full, and close the session with `1011` when pinned entries alone fill it.
    fn queue_pinned_locked(
        &self,
        mut st: std::sync::MutexGuard<'_, SessionState>,
        entry: OutboxEntry,
        now_ms: u64,
    ) -> Result<(), SessionError> {
        let cap = st.outbox_capacity;
        if st.outbox.len() >= cap && !st.evict_for_pinned() {
            // All entries in outbox are pinned and capacity is exhausted: close with 1011
            let cleanups = st.close_internal(
                CLOSE_CODE_STALL_OR_OVERFLOW,
                "Pinned outbox capacity exceeded",
                now_ms,
            );
            self.closed_flag.store(true, Ordering::Relaxed);
            drop(st);
            for (nid, sid, cb) in cleanups {
                if let Some(f) = cb {
                    f(nid, sid);
                }
            }
            self.outbound_notify.notify_waiters();
            return Err(SessionError::PinnedOutboxOverflow {
                session_id: self.session_id.clone(),
                capacity: cap,
            });
        }
        st.outbox.push_back(entry);
        st.update_flush_watchdog_clock(now_ms);
        Ok(())
    }

    /// Convenience wrapper for `send_ordered(frame, true)` (pinned).
    pub fn send_pinned(&self, frame: impl Into<String>) -> Result<(), SessionError> {
        self.send_ordered(frame, true)
    }

    /// Convenience wrapper for `send_ordered(frame, false)` (droppable).
    pub fn send_droppable(&self, frame: impl Into<String>) -> Result<(), SessionError> {
        self.send_ordered(frame, false)
    }

    /// Tier 3 (`send_coalescable`): Send or coalesce a state-update notification by `key`
    /// (`"attr:<node_id>:<path>"`, `"node_updated:<node_id>"`, `"thread_diagnostics_updated"`,
    /// `"network_topology_updated"`).
    ///
    /// When in `Queued` mode, if an entry with the same normalized `key` is already in the outbox,
    /// its payload is replaced in place (preserving first-seen ordering) and `coalesced_event_count`
    /// is incremented.
    pub fn send_coalescable(
        &self,
        key: impl AsRef<str>,
        frame: impl Into<String>,
    ) -> Result<(), SessionError> {
        let text = frame.into();
        self.send_coalescable_with(key, move || text)
    }

    /// Lazy-builder variant of [`Self::send_coalescable`] that evaluates `build_fn` only when the
    /// frame is emitted to the wire buffer.
    pub fn send_coalescable_with<F>(
        &self,
        key: impl AsRef<str>,
        build_fn: F,
    ) -> Result<(), SessionError>
    where
        F: FnOnce() -> String + Send + 'static,
    {
        let norm_key = normalize_coalesce_key(key.as_ref());
        let now_ms = (self.clock_ms)();
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        Self::ensure_open_locked(&st, &self.session_id)?;

        if st.backpressure_mode == BackpressureMode::Direct && st.outbox.is_empty() {
            let text = build_fn();
            Self::ratchet_high_water_locked(&mut st, text.len());
            st.push_wire_frame(WsOutboundFrame::Text(text), now_ms);
            if st.total_buffered_bytes() > st.high_water_bytes {
                st.backpressure_mode = BackpressureMode::Queued;
            }
            drop(st);
            self.outbound_notify.notify_waiters();
            return Ok(());
        }

        Self::queue_coalescable_locked(
            &mut st,
            OutboxEntry::Coalescable {
                key: norm_key,
                build_fn: Box::new(build_fn),
            },
            now_ms,
        );
        Ok(())
    }

    /// Queue coalescable `entry` latest-wins under its key: an entry with the same key is replaced
    /// in place (preserving first-seen ordering); otherwise the entry is appended after evicting a
    /// droppable or else a coalescable entry when the outbox is full, or dropped when pinned entries
    /// fill it.
    fn queue_coalescable_locked(st: &mut SessionState, entry: OutboxEntry, now_ms: u64) {
        let existing = entry.coalesce_key().and_then(|key| {
            st.outbox
                .iter()
                .position(|queued| queued.coalesce_key() == Some(key))
        });
        if let Some(idx) = existing {
            st.outbox[idx] = entry;
            st.coalesced_event_count = st.coalesced_event_count.saturating_add(1);
            return;
        }

        let cap = st.outbox_capacity;
        if st.outbox.len() >= cap {
            if let Some(drop_idx) = st.outbox.iter().position(OutboxEntry::is_droppable) {
                st.outbox.remove(drop_idx);
                st.dropped_event_count = st.dropped_event_count.saturating_add(1);
            } else if let Some(coal_idx) = st.outbox.iter().position(OutboxEntry::is_coalescable) {
                st.outbox.remove(coal_idx);
                st.dropped_event_count = st.dropped_event_count.saturating_add(1);
            } else {
                // Outbox is full of pinned entries
                st.dropped_event_count = st.dropped_event_count.saturating_add(1);
                return;
            }
        }

        st.outbox.push_back(entry);
        st.update_flush_watchdog_clock(now_ms);
    }

    /// Send a `node_added` or `node_updated` as `delivery` says. The frame is serialized only when
    /// it reaches the wire buffer and then carries the `available` that the session's availability
    /// record holds (ticket 30).
    fn send_node_data_event(
        &self,
        event: EventMessage,
        delivery: NodeDataDelivery,
    ) -> Result<(), SessionError> {
        let now_ms = (self.clock_ms)();
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        Self::ensure_open_locked(&st, &self.session_id)?;

        if st.backpressure_mode == BackpressureMode::Direct && st.outbox.is_empty() {
            let text = node_data_frame(&event, &mut st.node_availability).ok_or_else(|| {
                SessionError::Codec(format!("cannot serialize {:?}", event.event))
            })?;
            Self::push_text_locked(&mut st, text, now_ms);
            drop(st);
            self.outbound_notify.notify_waiters();
            return Ok(());
        }

        let pinned = matches!(delivery, NodeDataDelivery::Pinned);
        let entry = OutboxEntry::NodeData { event, delivery };
        if pinned {
            return self.queue_pinned_locked(st, entry, now_ms);
        }
        Self::queue_coalescable_locked(&mut st, entry, now_ms);
        Ok(())
    }

    // ========================================================================
    // Event Gating, `node_updated` Debounce, and `endpoint_added` Flush Ordering
    // ========================================================================

    /// Schedule a debounced `node_updated` notification for `node.node_id` (`2s` debounce window,
    /// `10s` maximum deferral window).
    ///
    /// Returns `true` if the update was scheduled (i.e. `listening_started == true` and session is open).
    pub fn schedule_node_updated(&self, node: MatterNodeData) -> bool {
        let now_ms = (self.clock_ms)();
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if st.closed || !st.listening_started {
            return false;
        }
        let node_id = node.node_id;
        if let Some(existing) = st.pending_node_updates.get_mut(&node_id) {
            existing.latest_node = node;
            let max_due = existing
                .first_queued_at_ms
                .saturating_add(NODE_UPDATED_MAX_DEFERRAL_MS);
            existing.due_at_ms = now_ms.saturating_add(NODE_UPDATED_DEBOUNCE_MS).min(max_due);
        } else {
            st.pending_node_updates.insert(
                node_id,
                PendingNodeUpdated {
                    node_id,
                    latest_node: node,
                    first_queued_at_ms: now_ms,
                    due_at_ms: now_ms.saturating_add(NODE_UPDATED_DEBOUNCE_MS),
                },
            );
        }
        true
    }

    /// Immediately flush any pending debounced `node_updated` for `node_id` (called before
    /// emitting `endpoint_added` for `node_id` so the client receives the updated `MatterNodeData` first).
    ///
    /// Enqueues the pre-flushed `EventMessage::NodeUpdated` as `OrderedPriority::Pinned` (or
    /// promotes any existing `OutboxEntry::Coalescable` for `node_id` in the outbox in-place to a
    /// pinned `Ordered` entry) so `evict_for_pinned` never drops the pre-flushed `node_updated`
    /// when `endpoint_added` is enqueued under backpressure.
    pub fn flush_node_updated_for(&self, node_id: u64) -> Result<bool, SessionError> {
        let norm_key = normalize_coalesce_key(&format!("node_updated:{node_id}"));
        let pending = self
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pending_node_updates
            .remove(&node_id);

        if let Some(entry) = pending {
            let event = EventMessage::node_updated(&entry.latest_node)
                .map_err(|e| SessionError::Codec(e.to_string()))?;

            let now_ms = (self.clock_ms)();
            {
                let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                Self::ensure_open_locked(&st, &self.session_id)?;
                if let Some(idx) = st
                    .outbox
                    .iter()
                    .position(|queued| queued.coalesce_key() == Some(norm_key.as_str()))
                {
                    st.outbox[idx] = OutboxEntry::NodeData {
                        event,
                        delivery: NodeDataDelivery::Pinned,
                    };
                    st.coalesced_event_count = st.coalesced_event_count.saturating_add(1);
                    st.update_flush_watchdog_clock(now_ms);
                    return Ok(true);
                }
            }

            self.send_node_data_event(event, NodeDataDelivery::Pinned)?;
            return Ok(true);
        }

        let now_ms = (self.clock_ms)();
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        Self::ensure_open_locked(&st, &self.session_id)?;
        if let Some(idx) = st
            .outbox
            .iter()
            .position(|queued| queued.coalesce_key() == Some(norm_key.as_str()))
        {
            let old = std::mem::replace(
                &mut st.outbox[idx],
                OutboxEntry::Ordered {
                    frame: String::new(),
                    pinned: true,
                },
            );
            let promoted = match old {
                OutboxEntry::NodeData { event, .. } => OutboxEntry::NodeData {
                    event,
                    delivery: NodeDataDelivery::Pinned,
                },
                other => OutboxEntry::Ordered {
                    frame: other
                        .into_frame_string(&mut st.node_availability)
                        .unwrap_or_default(),
                    pinned: true,
                },
            };
            st.outbox[idx] = promoted;
            st.update_flush_watchdog_clock(now_ms);
            return Ok(true);
        }

        Ok(false)
    }

    /// Flush all pending `node_updated` entries whose `due_at_ms <= now_ms`.
    pub fn flush_due_node_updates_at(&self, now_ms: u64) -> Result<usize, SessionError> {
        let due_entries: Vec<PendingNodeUpdated> = {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let due_ids: Vec<u64> = st
                .pending_node_updates
                .iter()
                .filter_map(|(&nid, p)| (now_ms >= p.due_at_ms).then_some(nid))
                .collect();
            let mut out = Vec::with_capacity(due_ids.len());
            for nid in due_ids {
                if let Some(entry) = st.pending_node_updates.remove(&nid) {
                    out.push(entry);
                }
            }
            out
        };

        let count = due_entries.len();
        for entry in due_entries {
            let event = EventMessage::node_updated(&entry.latest_node)
                .map_err(|e| SessionError::Codec(e.to_string()))?;
            self.send_node_data_event(event, NodeDataDelivery::node_updated(entry.node_id))?;
        }
        Ok(count)
    }

    /// Flush all pending `node_updated` entries that are due according to the session clock.
    pub fn flush_due_node_updates(&self) -> Result<usize, SessionError> {
        self.flush_due_node_updates_at((self.clock_ms)())
    }

    /// Deliver an availability announcement from the connectivity watcher: a `node_updated` whose
    /// `available` is the Commissioned Node's new value (ticket 30).
    ///
    /// The session records the value before anything else, so every later frame that carries the
    /// node's `MatterNodeData` (`node_added`, `node_updated` from any producer, including the
    /// debounce and outbox coalescing, and command results) carries it as well, and no client
    /// receives an older `available` after a newer one. While the `start_listening` gate is closed,
    /// the latest announcement per node is held and sent as soon as the gate opens.
    pub fn deliver_availability_announcement(
        &self,
        event: &EventMessage,
    ) -> Result<bool, SessionError> {
        let announced = (event.event == EventName::NodeUpdated)
            .then(|| commissioned_node_availability(&event.data))
            .flatten();
        let Some((node_id, available)) = announced else {
            return Err(SessionError::InvalidAvailabilityAnnouncement(format!(
                "expected a Commissioned Node `node_updated`, got {:?}",
                event.event
            )));
        };
        {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if st.closed {
                return Ok(false);
            }
            st.node_availability.announce(node_id, available);
            if !st.listening_started {
                st.held_availability_announcements
                    .insert(node_id, event.clone());
                return Ok(false);
            }
        }
        self.send_node_data_event(event.clone(), NodeDataDelivery::node_updated(node_id))?;
        Ok(true)
    }

    /// Record `available` for Commissioned Node `node_id` without sending a frame: the connectivity
    /// watcher's fallback when it cannot build the node's `node_updated` (ticket 30). Every later
    /// frame that carries the node's `available` takes the recorded value, as after
    /// [`Self::deliver_availability_announcement`], so no frame carries the older one.
    pub fn record_node_availability(
        &self,
        node_id: u64,
        available: bool,
    ) -> Result<(), SessionError> {
        if is_test_node_id(node_id) {
            return Err(SessionError::InvalidAvailabilityAnnouncement(format!(
                "Test Node {node_id} keeps the `available` of its dump"
            )));
        }
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .node_availability
            .announce(node_id, available);
        Ok(())
    }

    /// Deliver an [`EventMessage`] to this session, enforcing the `start_listening` gate,
    /// per-feature opt-in flags, pre-`endpoint_added` `node_updated` flush ordering, and the
    /// appropriate backpressure delivery tier (`send_reliable`, `send_ordered`, or `send_coalescable`).
    ///
    /// `node_added` and `node_updated` take the `available` of the session's availability record
    /// when they reach the wire buffer (see [`Self::deliver_availability_announcement`]).
    pub fn deliver_event(&self, event: &EventMessage) -> Result<bool, SessionError> {
        if self.is_closed() {
            return Ok(false);
        }

        if event.event == EventName::NodeRemoved
            && let Some(node_id) = event.data.as_u64()
        {
            self.state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .held_availability_announcements
                .remove(&node_id);
        }

        match event.event {
            EventName::NodeAdded
            | EventName::NodeUpdated
            | EventName::NodeRemoved
            | EventName::AttributeUpdated
            | EventName::NodeEvent
            | EventName::EndpointAdded
            | EventName::EndpointRemoved => {
                if !self.listening_started() {
                    return Ok(false);
                }
            }
            EventName::ThreadDiagnosticsUpdated => {
                if !self.thread_diagnostics_opt_in() {
                    return Ok(false);
                }
            }
            EventName::NetworkTopologyUpdated => {
                if !self.network_topology_opt_in() {
                    return Ok(false);
                }
            }
            EventName::WebrtcCallback => {
                if !self.webrtc_opt_in() {
                    return Ok(false);
                }
            }
            EventName::CameraSessionEnded | EventName::CameraStreamEvicted => {
                if !self.camera_opt_in() {
                    return Ok(false);
                }
            }
            EventName::ServerInfoUpdated
            | EventName::ServerShutdown
            | EventName::OtaUpdateProgress
            | EventName::SubscriptionReport
            | EventName::SubscriptionEnded => {}
        }

        if event.event == EventName::EndpointAdded
            && let Some(node_id) = event
                .data
                .get("node_id")
                .and_then(serde_json::Value::as_u64)
        {
            self.flush_node_updated_for(node_id)?;
        }

        match event.event {
            EventName::NodeAdded => {
                self.send_node_data_event(event.clone(), NodeDataDelivery::Pinned)?;
                return Ok(true);
            }
            EventName::NodeUpdated => {
                if let DeliveryClass::Coalescable { key } = classify_event(event) {
                    self.send_node_data_event(event.clone(), NodeDataDelivery::coalescable(&key))?;
                    return Ok(true);
                }
            }
            _ => {}
        }

        let json =
            format_json_unquoted_bigint(event).map_err(|e| SessionError::Codec(e.to_string()))?;

        match classify_event(event) {
            DeliveryClass::Reliable => {
                self.send_reliable(json)?;
            }
            DeliveryClass::Ordered(OrderedPriority::Pinned) => {
                self.send_ordered(json, true)?;
            }
            DeliveryClass::Ordered(OrderedPriority::Droppable) => {
                self.send_ordered(json, false)?;
            }
            DeliveryClass::Coalescable { key } => {
                self.send_coalescable(key, json)?;
            }
        }

        Ok(true)
    }

    // ========================================================================
    // 30s Keepalive Ping & 5m Flush Watchdog
    // ========================================================================

    /// Record inbound client activity or a WebSocket Pong frame, resetting `unanswered_pings = 0`.
    pub fn record_pong(&self) {
        let now_ms = (self.clock_ms)();
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.unanswered_pings = 0;
        st.last_inbound_at_ms = now_ms;
    }

    /// Record any inbound message from the client, resetting `unanswered_pings = 0`.
    pub fn record_inbound_activity(&self) {
        self.record_pong();
    }

    /// Execute one `30-second` keepalive ping tick:
    /// - While in `Queued` backpressure mode, resets `unanswered_pings = 0` and does not send a ping.
    /// - When `unanswered_pings >= MAX_UNANSWERED_PINGS` (`3`), closes the session with `1011` and returns
    ///   `Err(SessionError::PingTimeout)`.
    /// - Otherwise increments `unanswered_pings` and enqueues a `WsOutboundFrame::Ping`.
    pub fn tick_keepalive_ping(&self) -> Result<bool, SessionError> {
        let now_ms = (self.clock_ms)();
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        Self::ensure_open_locked(&st, &self.session_id)?;

        if st.backpressure_mode == BackpressureMode::Queued {
            st.unanswered_pings = 0;
            return Ok(false);
        }

        if st.unanswered_pings >= MAX_UNANSWERED_PINGS {
            let count = st.unanswered_pings;
            let cleanups = st.close_internal(
                CLOSE_CODE_STALL_OR_OVERFLOW,
                "Keepalive ping timeout",
                now_ms,
            );
            self.closed_flag.store(true, Ordering::Relaxed);
            drop(st);
            for (nid, sid, cb) in cleanups {
                if let Some(f) = cb {
                    f(nid, sid);
                }
            }
            self.outbound_notify.notify_waiters();
            return Err(SessionError::PingTimeout {
                session_id: self.session_id.clone(),
                unanswered_pings: count,
            });
        }

        st.unanswered_pings = st.unanswered_pings.saturating_add(1);
        st.push_wire_frame(WsOutboundFrame::Ping(Vec::new()), now_ms);
        drop(st);
        self.outbound_notify.notify_waiters();
        Ok(true)
    }

    /// Check the `5-minute` (`FLUSH_TIMEOUT_MS = 300_000`) outbound flush watchdog at `now_ms`.
    /// If outbound frames have been stalled without draining for `>= FLUSH_TIMEOUT_MS`, closes the
    /// session with WebSocket close code `1011` and returns `Err(SessionError::FlushTimeout)`.
    pub fn check_flush_watchdog_at(&self, now_ms: u64) -> Result<bool, SessionError> {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        Self::ensure_open_locked(&st, &self.session_id)?;

        if let Some(started_ms) = st.flush_started_at_ms
            && now_ms.saturating_sub(started_ms) >= FLUSH_TIMEOUT_MS
        {
            let cleanups = st.close_internal(
                CLOSE_CODE_STALL_OR_OVERFLOW,
                "Outbound flush timeout",
                now_ms,
            );
            self.closed_flag.store(true, Ordering::Relaxed);
            drop(st);
            for (nid, sid, cb) in cleanups {
                if let Some(f) = cb {
                    f(nid, sid);
                }
            }
            self.outbound_notify.notify_waiters();
            return Err(SessionError::FlushTimeout {
                session_id: self.session_id.clone(),
                timeout_ms: FLUSH_TIMEOUT_MS,
            });
        }
        Ok(false)
    }

    /// Check the `5-minute` outbound flush watchdog using the session clock.
    pub fn check_flush_watchdog(&self) -> Result<bool, SessionError> {
        self.check_flush_watchdog_at((self.clock_ms)())
    }

    // ========================================================================
    // Per-Connection In-Flight `device_command` Deduplication
    // ========================================================================

    fn acquire_dedup_slot(&self, dedup_key: &InvokeDedupKey) -> DedupAcquire {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(rx) = st.in_flight_invokes.get(dedup_key).cloned() {
            st.deduplicated_invoke_count = st.deduplicated_invoke_count.saturating_add(1);
            return DedupAcquire::Follower(rx);
        }
        let (tx, rx) = watch::channel(None);
        st.in_flight_invokes.insert(dedup_key.clone(), rx);
        DedupAcquire::Leader(InFlightInvokeLeader {
            session: self.clone(),
            dedup_key: dedup_key.clone(),
            tx,
            completed: false,
        })
    }

    fn finish_in_flight_invoke(&self, dedup_key: &InvokeDedupKey) {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .in_flight_invokes
            .remove(dedup_key);
    }

    /// Execute `invoke_fut` with per-session in-flight deduplication keyed by `dedup_key`.
    ///
    /// If an identical unicast `device_command` is already in flight on this [`WebSocketSession`],
    /// awaits and shares the leader's result without issuing a duplicate Matter exchange.
    pub async fn deduplicate_unicast_invoke<K, F, Fut>(
        &self,
        dedup_key: K,
        invoke_fut: F,
    ) -> Result<serde_json::Value, ErrorResultMessage>
    where
        K: Into<InvokeDedupKey>,
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<serde_json::Value, ErrorResultMessage>>,
    {
        let key = dedup_key.into();
        match self.acquire_dedup_slot(&key) {
            DedupAcquire::Leader(leader) => {
                let outcome = invoke_fut().await;
                leader.complete(outcome.clone());
                outcome
            }
            DedupAcquire::Follower(mut rx) => loop {
                if let Some(outcome) = rx.borrow().clone() {
                    return outcome;
                }
                if rx.changed().await.is_err() {
                    if let Some(outcome) = rx.borrow().clone() {
                        return outcome;
                    }
                    return Err(ErrorResultMessage {
                        message_id: "0".to_string(),
                        error_code: ServerErrorCode::SDKStackError,
                        details: Some("In-flight deduplicated command channel closed".to_string()),
                        status: None,
                        cluster_status: None,
                        reason: None,
                        admin_vendor_ids: None,
                        missing_clusters: None,
                    });
                }
            },
        }
    }

    // ========================================================================
    // Per-Session Raw `subscribe` / `unsubscribe` Registry (`--disable-auto-subscription`)
    // ========================================================================

    /// Allocate the next raw `subscription_id` (`u32`) for this session.
    #[must_use]
    pub fn allocate_raw_subscription_id(&self) -> u32 {
        let raw = self.next_raw_sub_id.fetch_add(1, Ordering::Relaxed);
        u32::try_from(raw % u64::from(u32::MAX)).unwrap_or(1).max(1)
    }

    /// Register a raw subscription in priming state (holding any `subscription_report` frames
    /// until [`Self::complete_raw_subscription_priming`] is called after the `subscribe` response is sent).
    #[allow(clippy::too_many_arguments)]
    pub fn register_raw_subscription(
        &self,
        node_id: u64,
        subscription_id: u32,
        attribute_paths: Vec<AttributePath>,
        event_paths: Vec<AttributePath>,
        min_interval_secs: u16,
        max_interval_secs: u16,
        fabric_filtered: bool,
        cleanup_cb: Option<Arc<dyn Fn(u64, u32) + Send + Sync>>,
    ) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.raw_subscriptions.insert(
            (node_id, subscription_id),
            RawSubscriptionEntry {
                node_id,
                subscription_id,
                attribute_paths,
                event_paths,
                min_interval_secs,
                max_interval_secs,
                fabric_filtered,
                priming_complete: false,
                held_reports: Vec::new(),
                cleanup_cb,
            },
        );
    }

    /// Mark priming complete for `(node_id, subscription_id)` and flush any `subscription_report`
    /// notifications that arrived while the priming response was being sent.
    pub fn complete_raw_subscription_priming(
        &self,
        node_id: u64,
        subscription_id: u32,
    ) -> Result<usize, SessionError> {
        let held = {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let Some(entry) = st.raw_subscriptions.get_mut(&(node_id, subscription_id)) else {
                return Ok(0);
            };
            entry.priming_complete = true;
            std::mem::take(&mut entry.held_reports)
        };

        let count = held.len();
        for report in held {
            let data =
                serde_json::to_value(&report).map_err(|e| SessionError::Codec(e.to_string()))?;
            let event = EventMessage::try_new(EventName::SubscriptionReport, data)
                .map_err(|e| SessionError::Codec(e.to_string()))?;
            self.deliver_event(&event)?;
        }
        Ok(count)
    }

    /// Deliver or hold a `subscription_report` for `(report.node_id, report.subscription_id)` if
    /// owned by this session.
    pub fn deliver_or_hold_subscription_report(
        &self,
        report: SubscriptionReportData,
    ) -> Result<bool, SessionError> {
        let key = (report.node_id, report.subscription_id);
        {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if st.closed {
                return Ok(false);
            }
            let Some(entry) = st.raw_subscriptions.get_mut(&key) else {
                return Ok(false);
            };
            if !entry.priming_complete {
                entry.held_reports.push(report);
                return Ok(true);
            }
        }

        let data = serde_json::to_value(&report).map_err(|e| SessionError::Codec(e.to_string()))?;
        let event = EventMessage::try_new(EventName::SubscriptionReport, data)
            .map_err(|e| SessionError::Codec(e.to_string()))?;
        self.deliver_event(&event)
    }

    /// Return `true` if this session owns the raw subscription `(node_id, subscription_id)`.
    #[must_use]
    pub fn owns_raw_subscription(&self, node_id: u64, subscription_id: u32) -> bool {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .raw_subscriptions
            .contains_key(&(node_id, subscription_id))
    }

    /// Return a clone of all active [`RawSubscriptionEntry`] records owned by this session.
    #[must_use]
    pub fn raw_subscriptions(&self) -> Vec<RawSubscriptionEntry> {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .raw_subscriptions
            .values()
            .cloned()
            .collect()
    }

    /// Explicitly cancel a raw subscription via `unsubscribe` (invoking its cleanup callback without
    /// emitting `subscription_ended`).
    pub fn unsubscribe_raw(
        &self,
        node_id: u64,
        subscription_id: u32,
    ) -> Result<RawSubscriptionEntry, SessionError> {
        let removed = self
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .raw_subscriptions
            .remove(&(node_id, subscription_id));
        let Some(entry) = removed else {
            return Err(SessionError::SubscriptionNotFound {
                node_id,
                subscription_id,
            });
        };
        if let Some(ref cb) = entry.cleanup_cb {
            cb(node_id, subscription_id);
        }
        Ok(entry)
    }

    /// Terminate a raw subscription unexpectedly (e.g., on node removal, timeout, or
    /// `keep_subscriptions: false`) and emit `subscription_ended` to this session.
    pub fn end_raw_subscription_unexpectedly(
        &self,
        node_id: u64,
        subscription_id: u32,
    ) -> Result<bool, SessionError> {
        let removed = self
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .raw_subscriptions
            .remove(&(node_id, subscription_id));
        let Some(entry) = removed else {
            return Ok(false);
        };
        if let Some(ref cb) = entry.cleanup_cb {
            cb(node_id, subscription_id);
        }
        let ended = SubscriptionEndedData {
            node_id,
            subscription_id,
        };
        let data = serde_json::to_value(&ended).map_err(|e| SessionError::Codec(e.to_string()))?;
        let event = EventMessage::try_new(EventName::SubscriptionEnded, data)
            .map_err(|e| SessionError::Codec(e.to_string()))?;
        self.deliver_event(&event)
    }

    /// Terminate all raw subscriptions on this session targeting `node_id` (or all nodes if `None`),
    /// emitting `subscription_ended` for each.
    pub fn end_all_raw_subscriptions_for_node(
        &self,
        node_id: Option<u64>,
    ) -> Result<usize, SessionError> {
        let matching_keys: Vec<(u64, u32)> = {
            let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.raw_subscriptions
                .keys()
                .filter(|&&(nid, _)| node_id.is_none_or(|target| target == nid))
                .copied()
                .collect()
        };
        let mut ended_count = 0usize;
        for (nid, sid) in matching_keys {
            if self.end_raw_subscription_unexpectedly(nid, sid)? {
                ended_count = ended_count.saturating_add(1);
            }
        }
        Ok(ended_count)
    }

    // ========================================================================
    // Outbound Frame Consumption & Session Lifecycle
    // ========================================================================

    /// Pop the next outbound [`WsOutboundFrame`] from the wire buffer (and if the wire buffer drains,
    /// promote the next entry from `outbox`, transitioning back to `Direct` mode when `outbox` is empty).
    pub fn try_recv_frame(&self) -> Option<WsOutboundFrame> {
        let now_ms = (self.clock_ms)();
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if st.wire_frames.is_empty()
            && st.simulated_buffered_bytes == 0
            && let Some(entry) = st.outbox.pop_front()
        {
            Self::push_outbox_entry_locked(&mut st, entry, now_ms);
        }
        let frame = st.wire_frames.pop_front()?;
        let len = frame.byte_len();
        st.buffered_bytes = st.buffered_bytes.saturating_sub(len);

        if st.simulated_buffered_bytes == 0 && st.buffered_bytes <= st.high_water_bytes {
            while st.buffered_bytes <= st.high_water_bytes {
                let Some(entry) = st.outbox.pop_front() else {
                    break;
                };
                Self::push_outbox_entry_locked(&mut st, entry, now_ms);
            }
            if st.outbox.is_empty() && st.total_buffered_bytes() <= st.high_water_bytes {
                st.backpressure_mode = BackpressureMode::Direct;
            }
        }

        st.update_flush_watchdog_clock(now_ms);
        Some(frame)
    }

    /// Pop the next outbound UTF-8 JSON text frame, skipping control frames.
    pub fn try_recv_text(&self) -> Option<String> {
        while let Some(frame) = self.try_recv_frame() {
            if let WsOutboundFrame::Text(text) = frame {
                return Some(text);
            }
        }
        None
    }

    /// Await the next outbound [`WsOutboundFrame`] from this session.
    pub async fn recv_frame(&self) -> Option<WsOutboundFrame> {
        loop {
            let notified = self.outbound_notify.notified();
            if let Some(frame) = self.try_recv_frame() {
                return Some(frame);
            }
            if self.is_closed() {
                return None;
            }
            notified.await;
        }
    }

    /// Await the next outbound UTF-8 JSON text frame from this session.
    pub async fn recv_text(&self) -> Option<String> {
        loop {
            let frame = self.recv_frame().await?;
            if let WsOutboundFrame::Text(text) = frame {
                return Some(text);
            }
        }
    }

    /// Drain all currently available outbound text frames (including draining the `outbox` if
    /// `simulated_buffered_bytes == 0`).
    #[must_use]
    pub fn drain_outbound_texts(&self) -> Vec<String> {
        let mut out = Vec::new();
        while let Some(text) = self.try_recv_text() {
            out.push(text);
        }
        out
    }

    /// Close this [`WebSocketSession`] with `code` and `reason`, cleaning up all owned raw subscriptions.
    pub fn close(&self, code: u16, reason: impl Into<String>) {
        let now_ms = (self.clock_ms)();
        let cleanups = {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.close_internal(code, reason, now_ms)
        };
        self.closed_flag.store(true, Ordering::Relaxed);
        for (nid, sid, cb) in cleanups {
            if let Some(f) = cb {
                f(nid, sid);
            }
        }
        self.outbound_notify.notify_waiters();
    }

    /// Capture a deterministic point-in-time [`WebSocketSessionSnapshot`] (`CODING_STANDARDS.md`).
    #[must_use]
    pub fn snapshot(&self) -> WebSocketSessionSnapshot {
        let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let mut pinned_outbox_count = 0usize;
        let mut droppable_outbox_count = 0usize;
        let mut coalescable_outbox_count = 0usize;
        for entry in &st.outbox {
            if entry.is_pinned() {
                pinned_outbox_count += 1;
            } else if entry.is_droppable() {
                droppable_outbox_count += 1;
            } else if entry.is_coalescable() {
                coalescable_outbox_count += 1;
            }
        }
        let mut in_flight_dedup_keys: Vec<String> = st
            .in_flight_invokes
            .keys()
            .map(ToString::to_string)
            .collect();
        in_flight_dedup_keys.sort();
        let active_raw_subscriptions: Vec<(u64, u32)> =
            st.raw_subscriptions.keys().copied().collect();

        WebSocketSessionSnapshot {
            session_id: self.session_id.clone(),
            peer_addr: self.peer_addr.clone(),
            listening: st.listening_started,
            backpressure_mode: st.backpressure_mode,
            buffered_bytes: st.total_buffered_bytes(),
            high_water_bytes: st.high_water_bytes,
            outbox_len: st.outbox.len(),
            outbox_capacity: st.outbox_capacity,
            pinned_outbox_count,
            droppable_outbox_count,
            coalescable_outbox_count,
            dropped_event_count: st.dropped_event_count,
            coalesced_event_count: st.coalesced_event_count,
            deduplicated_invoke_count: st.deduplicated_invoke_count,
            pending_node_updated_count: st.pending_node_updates.len(),
            in_flight_dedup_keys,
            active_raw_subscriptions,
            unanswered_pings: st.unanswered_pings,
            thread_diagnostics_opt_in: st.thread_diagnostics_opt_in,
            network_topology_opt_in: st.network_topology_opt_in,
            webrtc_opt_in: st.webrtc_opt_in,
            camera_opt_in: st.camera_opt_in,
            closed: st.closed,
            close_code: st.close_code,
        }
    }

    /// Alias for [`Self::snapshot`] matching `CODING_STANDARDS.md`.
    #[must_use]
    pub fn diagnostic_snapshot(&self) -> WebSocketSessionSnapshot {
        self.snapshot()
    }
}
