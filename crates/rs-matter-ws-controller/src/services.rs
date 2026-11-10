//! Background schedulers (`NodeProcessor`, `CustomClusterPoller`, `TimeSyncManager`).

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rs_matter_controller::clusters::{AttrId, ClusterId, CmdId, EndpointId};
use rs_matter_controller::rs_matter::tlv::{TlvValue, decode_tlv, encode_tlv};
use rs_matter_controller::subscription::OwnedTlv;
use rs_matter_controller::{ControllerError, MatterController, QueuedIcdCommand};
use tokio::sync::{Notify, broadcast};
use tokio::task::JoinHandle;

/// Boxed async future alias used across background service traits.
pub type BoxServiceFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Attribute map keyed by slash-delimited Attribute Path `"<endpoint_id>/<cluster_id>/<attribute_id>"`.
pub type AttributesData = BTreeMap<String, serde_json::Value>;

/// Maximum timer delay fitting a signed 32-bit millisecond counter (`2_147_483_647` ms).
pub const MAX_TIMER_DELAY: Duration = Duration::from_millis(2_147_483_647);

/// Default spacing between non-LIT nodes inside one processing cycle (`2 seconds`).
pub const INTER_NODE_DELAY: Duration = Duration::from_secs(2);

/// Attribute Path for `IcdManagement.OperatingMode` (`"0/70/8"`).
pub const ICD_OPERATING_MODE_PATH: &str = "0/70/8";
/// Attribute Path for `IcdManagement.FeatureMap` (`"0/70/65532"`).
pub const ICD_FEATURE_MAP_PATH: &str = "0/70/65532";
/// Attribute Path for `BasicInformation.SpecificationVersion` (`"0/40/21"`).
pub const BASIC_SPECIFICATION_VERSION_PATH: &str = "0/40/21";

/// `IcdManagement::OperatingMode::Lit` (`1`).
pub const ICD_OPERATING_MODE_LIT: u64 = 1;
/// `IcdManagement::Feature::LongIdleTimeSupport` bit (`1 << 2 = 0x04`).
pub const ICD_FEATURE_LONG_IDLE_TIME_SUPPORT: u64 = 1 << 2;
/// Minimum Matter specification version (`1.4.0` = `0x0104_0000`) for LIT ICD batching.
pub const MIN_LIT_SPECIFICATION_VERSION: u64 = 0x0104_0000;

/// Eve Systems vendor ID (`0x130a` = `4874`).
pub const VENDOR_ID_EVE: u64 = 0x130a;
/// Eve Systems custom cluster ID (`0x130afc01` = `319486977`).
pub const EVE_CLUSTER_ID: u32 = 0x130a_fc01;
/// Standard `ElectricalPowerMeasurement` cluster ID (`0x0090` = `144`).
pub const ELECTRICAL_POWER_MEASUREMENT_CLUSTER_ID: u32 = 0x0090;

/// Eve custom `voltage` attribute ID (`0x130a0008` = `319422472`).
pub const EVE_ATTR_VOLTAGE: u32 = 0x130a_0008;
/// Eve custom `current` attribute ID (`0x130a0009` = `319422473`).
pub const EVE_ATTR_CURRENT: u32 = 0x130a_0009;
/// Eve custom `watt` attribute ID (`0x130a000a` = `319422474`).
pub const EVE_ATTR_WATT: u32 = 0x130a_000a;
/// Eve custom `wattAccumulated` attribute ID (`0x130a000b` = `319422475`).
pub const EVE_ATTR_WATT_ACCUMULATED: u32 = 0x130a_000b;

/// Ordered list of Eve energy attributes polled by [`CustomClusterPoller`].
pub const EVE_ENERGY_ATTRIBUTE_IDS: [u32; 4] = [
    EVE_ATTR_WATT,
    EVE_ATTR_WATT_ACCUMULATED,
    EVE_ATTR_VOLTAGE,
    EVE_ATTR_CURRENT,
];

/// Default custom cluster poll interval (`60 seconds`).
pub const DEFAULT_CUSTOM_CLUSTER_POLL_INTERVAL: Duration = Duration::from_secs(60);
/// Minimum custom cluster poll interval (`60 seconds`).
pub const MIN_CUSTOM_CLUSTER_POLL_INTERVAL: Duration = Duration::from_secs(60);
/// Maximum custom cluster poll interval (`86400 seconds` = `24 hours`).
pub const MAX_CUSTOM_CLUSTER_POLL_INTERVAL: Duration = Duration::from_secs(86_400);
/// Base initial delay for [`CustomClusterPoller`] (`30 seconds`, jittered to `30..=60 seconds`).
pub const CUSTOM_CLUSTER_INITIAL_DELAY_BASE: Duration = Duration::from_secs(30);

/// Matter `TimeSynchronization` cluster ID (`0x0038` = `56`).
pub const TIME_SYNC_CLUSTER_ID: u32 = 0x0038;
/// `TimeSynchronization::TimeFailure` event ID (`0x03`).
pub const TIME_FAILURE_EVENT_ID: u32 = 0x03;

/// Seconds between Unix epoch (`1970-01-01T00:00:00Z`) and Matter epoch (`2000-01-01T00:00:00Z`).
pub const MATTER_EPOCH_OFFSET_S: i64 = 946_684_800;
/// Microseconds between Unix epoch (`1970-01-01T00:00:00Z`) and Matter epoch (`2000-01-01T00:00:00Z`).
pub const MATTER_EPOCH_OFFSET_US: i64 = 946_684_800_000_000;

/// Base startup delay before the first periodic time sync (`3 minutes`).
pub const TIME_SYNC_STARTUP_BASE_DELAY: Duration = Duration::from_secs(180);
/// Per-node startup delay added to [`TIME_SYNC_STARTUP_BASE_DELAY`] (`10 seconds`).
pub const TIME_SYNC_STARTUP_DELAY_PER_NODE: Duration = Duration::from_secs(10);
/// Periodic time resynchronization interval (`24 hours`).
pub const TIME_SYNC_RESYNC_INTERVAL: Duration = Duration::from_secs(86_400);
/// Margin past an upcoming host time zone transition before running an accelerated resync (`1 minute`).
pub const TIME_SYNC_POST_CHANGE_MARGIN: Duration = Duration::from_secs(60);
/// Minimum accelerated periodic resync delay (`1 minute`).
pub const TIME_SYNC_MIN_ACCELERATED_DELAY: Duration = Duration::from_secs(60);
/// Cooldown between reconnect-triggered time syncs for the same node (`24 hours`).
pub const RECONNECT_SYNC_COOLDOWN: Duration = Duration::from_secs(86_400);
/// Cooldown between reactive `timeFailure`-triggered time syncs for the same node (`1 minute`).
pub const TIME_FAILURE_SYNC_COOLDOWN: Duration = Duration::from_secs(60);
/// Guard window preventing back-to-back periodic and reconnect syncs on the same node (`1 minute`).
pub const RECENT_SYNC_GUARD: Duration = Duration::from_secs(60);

/// Days scanned backward when building a host IANA time zone plan (`400 days`).
pub const SCAN_BACK_DAYS: i64 = 400;
/// Days scanned forward when building a host IANA time zone plan (`550 days`).
pub const SCAN_FORWARD_DAYS: i64 = 550;
/// Probe window after the last observed transition to distinguish permanent vs seasonal offsets (`400 days`).
pub const PROBE_DAYS: i64 = 400;

/// Milliseconds per calendar day (`86_400_000`).
const DAY_MS: i64 = 86_400_000;

/// `TimeSynchronization::GranularityEnum::MillisecondsGranularity` (`3`).
pub const GRANULARITY_MILLISECONDS: u8 = 3;
/// `TimeSynchronization::TimeSourceEnum::Admin` (`1`).
pub const TIME_SOURCE_ADMIN: u8 = 1;
/// `TimeSynchronization::StatusCodeEnum::TimeNotAccepted` (`2`).
pub const STATUS_CODE_TIME_NOT_ACCEPTED: u8 = 2;

/// `TimeSynchronization` command IDs (`0x0038`).
pub const CMD_SET_UTC_TIME: u32 = 0x00;
pub const CMD_SET_TIME_ZONE: u32 = 0x02;
pub const CMD_SET_DST_OFFSET: u32 = 0x04;

/// Errors raised by background node services (`NodeProcessor`, `CustomClusterPoller`, `TimeSyncManager`).
#[derive(Debug, thiserror::Error)]
pub enum ServiceError {
    /// Underlying controller error.
    #[error("controller error: {0}")]
    Controller(#[from] ControllerError),
    /// Cluster status `TimeNotAccepted` returned by `SetUtcTime`.
    #[error("node {node_id} declined provided UTC time (TimeNotAccepted)")]
    TimeNotAccepted { node_id: u64 },
    /// Invalid service configuration or snapshot constraint.
    #[error("invalid service configuration: {0}")]
    InvalidConfig(String),
    /// Command or attribute operation failed.
    #[error("operation failed on node {node_id}: {message}")]
    OperationFailed { node_id: u64, message: String },
}

/// Extract an unsigned 64-bit integer from a JSON value if present.
#[must_use]
pub fn json_as_u64(value: &serde_json::Value) -> Option<u64> {
    if let Some(u) = value.as_u64() {
        return Some(u);
    }
    if let Some(i) = value.as_i64() {
        return u64::try_from(i).ok();
    }
    if let Some(s) = value.as_str() {
        return s.parse::<u64>().ok();
    }
    None
}

/// Return `true` if `attributes` advertises Long Idle Time (LIT) ICD capability:
/// - `"0/70/65532"` (`IcdManagement.FeatureMap`) has bit `1 << 2` (`0x04`) set, OR is an object with
///   `"longIdleTimeSupport": true`, AND
/// - `"0/40/21"` (`BasicInformation.SpecificationVersion`) `>= 0x0104_0000`.
#[must_use]
pub fn is_long_idle_time_capable(attributes: &AttributesData) -> bool {
    let has_lit_feature = match attributes.get(ICD_FEATURE_MAP_PATH) {
        Some(val) => {
            if let Some(bits) = json_as_u64(val) {
                (bits & ICD_FEATURE_LONG_IDLE_TIME_SUPPORT) != 0
            } else if let Some(obj) = val.as_object() {
                obj.get("longIdleTimeSupport")
                    .or_else(|| obj.get("lits"))
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(false)
            } else {
                false
            }
        }
        None => false,
    };
    if !has_lit_feature {
        return false;
    }

    let Some(spec_version) = attributes
        .get(BASIC_SPECIFICATION_VERSION_PATH)
        .and_then(json_as_u64)
    else {
        return false;
    };
    spec_version >= MIN_LIT_SPECIFICATION_VERSION
}

/// Return `true` if `attributes` classifies the node as currently operating in Long Idle Time (LIT) ICD mode:
/// - `"0/70/8"` (`IcdManagement.OperatingMode`) `== 1` (`Lit`), AND
/// - [`is_long_idle_time_capable`] is `true`.
#[must_use]
pub fn is_long_idle_time_device(attributes: &AttributesData) -> bool {
    let Some(operating_mode) = attributes
        .get(ICD_OPERATING_MODE_PATH)
        .and_then(json_as_u64)
    else {
        return false;
    };
    operating_mode == ICD_OPERATING_MODE_LIT && is_long_idle_time_capable(attributes)
}

/// Notification emitted when [`CustomClusterPoller`] reads an updated attribute value.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PolledAttributeUpdate {
    pub node_id: u64,
    pub attribute_path: String,
    pub value: serde_json::Value,
}

/// Trait abstracting node connectivity and attribute reading for [`CustomClusterPoller`] and [`NodeProcessor`].
pub trait NodeAttributeReader: Send + Sync + 'static {
    /// Read a batch of slash-delimited attribute paths from `node_id` with `fabric_filtered`.
    fn handle_read_attributes<'a>(
        &'a self,
        node_id: u64,
        attribute_paths: &'a [String],
        fabric_filtered: bool,
    ) -> BoxServiceFuture<'a, Result<AttributesData, ServiceError>>;

    /// Return `true` when `node_id` is currently connected / available for polling.
    fn node_connected(&self, node_id: u64) -> bool;
}

/// Adapter implementing [`NodeAttributeReader`] over a [`MatterController`] and broadcasting
/// [`PolledAttributeUpdate`] events whenever attributes are read.
#[derive(Clone)]
pub struct ControllerAttributeReader {
    controller: MatterController,
    update_tx: broadcast::Sender<PolledAttributeUpdate>,
}

impl std::fmt::Debug for ControllerAttributeReader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ControllerAttributeReader").finish()
    }
}

impl ControllerAttributeReader {
    /// Construct a new [`ControllerAttributeReader`] wrapping `controller`.
    #[must_use]
    pub fn new(controller: MatterController) -> Self {
        let (update_tx, _) = broadcast::channel(256);
        Self {
            controller,
            update_tx,
        }
    }

    /// Subscribe to [`PolledAttributeUpdate`] events emitted when attributes are polled.
    #[must_use]
    pub fn subscribe_updates(&self) -> broadcast::Receiver<PolledAttributeUpdate> {
        self.update_tx.subscribe()
    }
}

impl NodeAttributeReader for ControllerAttributeReader {
    fn handle_read_attributes<'a>(
        &'a self,
        node_id: u64,
        attribute_paths: &'a [String],
        _fabric_filtered: bool,
    ) -> BoxServiceFuture<'a, Result<AttributesData, ServiceError>> {
        Box::pin(async move {
            let node = self.controller.node(node_id).await?;
            let mut result = AttributesData::new();
            for path in attribute_paths {
                let Some((ep, cluster, attr)) = parse_concrete_attribute_path(path) else {
                    continue;
                };
                match node
                    .read_attr_raw(EndpointId(ep), ClusterId(cluster), AttrId(attr))
                    .await
                {
                    Ok(tlv) => {
                        let json_val = tlv_bytes_to_tag_json(&tlv.0);
                        self.update_tx
                            .send(PolledAttributeUpdate {
                                node_id,
                                attribute_path: path.clone(),
                                value: json_val.clone(),
                            })
                            .ok();
                        result.insert(path.clone(), json_val);
                    }
                    Err(err) => {
                        tracing::debug!(
                            node_id,
                            attribute_path = %path,
                            error = %err,
                            "Custom cluster attribute read failed"
                        );
                    }
                }
            }
            Ok(result)
        })
    }

    fn node_connected(&self, node_id: u64) -> bool {
        self.controller
            .node_diagnostic_snapshot(node_id)
            .map(|snap| snap.case_session_active || snap.subscription.is_some())
            .unwrap_or(false)
    }
}

/// Parse a concrete `"<endpoint>/<cluster>/<attribute>"` string into `(u16, u32, u32)`.
#[must_use]
pub fn parse_concrete_attribute_path(path: &str) -> Option<(u16, u32, u32)> {
    let mut parts = path.split('/');
    let ep = parts.next()?.parse::<u16>().ok()?;
    let cluster = parts.next()?.parse::<u32>().ok()?;
    let attr = parts.next()?.parse::<u32>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((ep, cluster, attr))
}

/// Convert raw Matter TLV bytes into a JSON value (supporting IEEE 754 single/double floats for Eve energy attributes).
#[must_use]
pub fn tlv_bytes_to_tag_json(bytes: &[u8]) -> serde_json::Value {
    // Check raw IEEE-754 single float TLV control byte (0x0A = anonymous Float32)
    if bytes.len() == 5 && bytes[0] == 0x0A {
        let raw = [bytes[1], bytes[2], bytes[3], bytes[4]];
        let val = f32::from_le_bytes(raw);
        if let Some(num) = serde_json::Number::from_f64(f64::from(val)) {
            return serde_json::Value::Number(num);
        }
    }
    // Check raw IEEE-754 double float TLV control byte (0x0B = anonymous Float64)
    if bytes.len() == 9 && bytes[0] == 0x0B {
        let raw = [
            bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7], bytes[8],
        ];
        let val = f64::from_le_bytes(raw);
        if let Some(num) = serde_json::Number::from_f64(val) {
            return serde_json::Value::Number(num);
        }
    }
    match decode_tlv(bytes) {
        Ok(tlv) => tlv_value_to_tag_json(&tlv),
        Err(_) => serde_json::Value::Null,
    }
}

fn tlv_value_to_tag_json(tlv: &TlvValue) -> serde_json::Value {
    match tlv {
        TlvValue::Null => serde_json::Value::Null,
        TlvValue::Bool(b) => serde_json::Value::Bool(*b),
        TlvValue::Unsigned(u) => serde_json::Value::Number(serde_json::Number::from(*u)),
        TlvValue::Signed(i) => serde_json::Value::Number(serde_json::Number::from(*i)),
        TlvValue::Utf8(s) => serde_json::Value::String(s.clone()),
        TlvValue::Octets(bytes) => {
            use base64::Engine as _;
            serde_json::Value::String(base64::engine::general_purpose::STANDARD.encode(bytes))
        }
        TlvValue::Struct(fields) => {
            let mut map = serde_json::Map::new();
            for (tag, val) in fields {
                map.insert(tag.to_string(), tlv_value_to_tag_json(val));
            }
            serde_json::Value::Object(map)
        }
        TlvValue::List(items) => serde_json::Value::Array(
            items
                .iter()
                .map(|(_, v)| tlv_value_to_tag_json(v))
                .collect(),
        ),
    }
}

/// Callback trait implemented by concrete periodic node processors ([`CustomClusterPoller`], [`TimeSyncManager`]).
pub trait NodeProcessorTask: Send + Sync + 'static {
    /// Return `true` if `node_id` is currently eligible to be processed in this cycle.
    fn should_process(&self, node_id: u64) -> bool;

    /// Perform per-node work for `node_id`. Must handle its own errors cleanly.
    fn process_node<'a>(&'a self, node_id: u64) -> BoxServiceFuture<'a, ()>;

    /// Invoked at the start of a processing cycle before snapshotting registered nodes.
    fn on_cycle_start(&self) {}

    /// Invoked after a serial processing cycle completes.
    fn on_cycle_complete(&self, _processed_count: usize, _next_interval: Option<Duration>) {}

    /// Compute the delay before the next cycle.
    fn next_cycle_delay(&self, target_interval: Duration) -> Duration {
        target_interval
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RawNodeProcessorSnapshot {
    name: String,
    registered_node_count: usize,
    lit_node_count: usize,
    is_processing: bool,
    lit_batch_running: bool,
    timer_running: bool,
    closed: bool,
    current_interval_ms: u64,
    completed_cycles: u64,
    skipped_lit_batches: u64,
}

/// Point-in-time diagnostic snapshot of a [`NodeProcessor`].
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(
    try_from = "RawNodeProcessorSnapshot",
    into = "RawNodeProcessorSnapshot"
)]
pub struct NodeProcessorSnapshot {
    pub name: String,
    pub registered_node_count: usize,
    pub lit_node_count: usize,
    pub is_processing: bool,
    pub lit_batch_running: bool,
    pub timer_running: bool,
    pub closed: bool,
    pub current_interval_ms: u64,
    pub completed_cycles: u64,
    pub skipped_lit_batches: u64,
}

impl NodeProcessorSnapshot {
    /// Validate invariants on [`NodeProcessorSnapshot`].
    pub fn validate(&self) -> Result<(), ServiceError> {
        if self.name.trim().is_empty() {
            return Err(ServiceError::InvalidConfig(
                "NodeProcessorSnapshot::name must not be empty".to_string(),
            ));
        }
        if self.lit_node_count > self.registered_node_count {
            return Err(ServiceError::InvalidConfig(
                "NodeProcessorSnapshot::lit_node_count cannot exceed registered_node_count"
                    .to_string(),
            ));
        }
        Ok(())
    }
}

impl TryFrom<RawNodeProcessorSnapshot> for NodeProcessorSnapshot {
    type Error = ServiceError;

    fn try_from(raw: RawNodeProcessorSnapshot) -> Result<Self, Self::Error> {
        let snap = Self {
            name: raw.name,
            registered_node_count: raw.registered_node_count,
            lit_node_count: raw.lit_node_count,
            is_processing: raw.is_processing,
            lit_batch_running: raw.lit_batch_running,
            timer_running: raw.timer_running,
            closed: raw.closed,
            current_interval_ms: raw.current_interval_ms,
            completed_cycles: raw.completed_cycles,
            skipped_lit_batches: raw.skipped_lit_batches,
        };
        snap.validate()?;
        Ok(snap)
    }
}

impl From<NodeProcessorSnapshot> for RawNodeProcessorSnapshot {
    fn from(value: NodeProcessorSnapshot) -> Self {
        Self {
            name: value.name,
            registered_node_count: value.registered_node_count,
            lit_node_count: value.lit_node_count,
            is_processing: value.is_processing,
            lit_batch_running: value.lit_batch_running,
            timer_running: value.timer_running,
            closed: value.closed,
            current_interval_ms: value.current_interval_ms,
            completed_cycles: value.completed_cycles,
            skipped_lit_batches: value.skipped_lit_batches,
        }
    }
}

struct NodeProcessorState {
    nodes: Vec<u64>,
    long_idle_time_nodes: BTreeSet<u64>,
    is_processing: bool,
    timer_running: bool,
    closed: bool,
    current_interval: Duration,
    completed_cycles: u64,
    skipped_lit_batches: u64,
    timer_handle: Option<JoinHandle<()>>,
    lit_batch_handle: Option<JoinHandle<()>>,
}

/// Timer-driven periodic node processor that processes non-LIT nodes serially with an
/// inter-node delay (default `2 seconds`) and launches Long Idle Time (LIT) ICD nodes
/// concurrently in a non-stacking background batch.
pub struct NodeProcessor<T: NodeProcessorTask> {
    name: String,
    initial_delay: Duration,
    target_interval: Duration,
    inter_node_delay: Duration,
    task: Arc<T>,
    state: Arc<Mutex<NodeProcessorState>>,
    cancel_delay_notify: Arc<Notify>,
    cycle_done_notify: Arc<Notify>,
    lit_batch_running: Arc<AtomicBool>,
}

impl<T: NodeProcessorTask> std::fmt::Debug for NodeProcessor<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NodeProcessor")
            .field("name", &self.name)
            .field("initial_delay", &self.initial_delay)
            .field("target_interval", &self.target_interval)
            .field("inter_node_delay", &self.inter_node_delay)
            .finish()
    }
}

impl<T: NodeProcessorTask> Clone for NodeProcessor<T> {
    fn clone(&self) -> Self {
        Self {
            name: self.name.clone(),
            initial_delay: self.initial_delay,
            target_interval: self.target_interval,
            inter_node_delay: self.inter_node_delay,
            task: Arc::clone(&self.task),
            state: Arc::clone(&self.state),
            cancel_delay_notify: Arc::clone(&self.cancel_delay_notify),
            cycle_done_notify: Arc::clone(&self.cycle_done_notify),
            lit_batch_running: Arc::clone(&self.lit_batch_running),
        }
    }
}

impl<T: NodeProcessorTask> NodeProcessor<T> {
    /// Create a new [`NodeProcessor`] with default `INTER_NODE_DELAY` (`2 seconds`).
    #[must_use]
    pub fn new(
        name: impl Into<String>,
        initial_delay: Duration,
        target_interval: Duration,
        task: Arc<T>,
    ) -> Self {
        Self::with_inter_node_delay(name, initial_delay, target_interval, INTER_NODE_DELAY, task)
    }

    /// Create a new [`NodeProcessor`] with an explicit `inter_node_delay`.
    #[must_use]
    pub fn with_inter_node_delay(
        name: impl Into<String>,
        initial_delay: Duration,
        target_interval: Duration,
        inter_node_delay: Duration,
        task: Arc<T>,
    ) -> Self {
        let clamped_initial = initial_delay.min(MAX_TIMER_DELAY);
        let clamped_target = target_interval.min(MAX_TIMER_DELAY);
        Self {
            name: name.into(),
            initial_delay: clamped_initial,
            target_interval: clamped_target,
            inter_node_delay,
            task,
            state: Arc::new(Mutex::new(NodeProcessorState {
                nodes: Vec::new(),
                long_idle_time_nodes: BTreeSet::new(),
                is_processing: false,
                timer_running: false,
                closed: false,
                current_interval: clamped_initial,
                completed_cycles: 0,
                skipped_lit_batches: 0,
                timer_handle: None,
                lit_batch_handle: None,
            })),
            cancel_delay_notify: Arc::new(Notify::new()),
            cycle_done_notify: Arc::new(Notify::new()),
            lit_batch_running: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Return a reference to the underlying [`NodeProcessorTask`].
    #[must_use]
    pub fn task(&self) -> &Arc<T> {
        &self.task
    }

    /// Return `true` if this processor has been stopped.
    #[must_use]
    pub fn is_closed(&self) -> bool {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).closed
    }

    /// Return `true` if `node_id` is currently registered.
    #[must_use]
    pub fn has_node(&self, node_id: u64) -> bool {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .nodes
            .contains(&node_id)
    }

    /// Return `true` if `node_id` is registered as a Long Idle Time (LIT) ICD node.
    #[must_use]
    pub fn is_long_idle_time(&self, node_id: u64) -> bool {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .long_idle_time_nodes
            .contains(&node_id)
    }

    /// Return `true` if the next-cycle delay can currently be adjusted (no timer or cycle is active).
    #[must_use]
    pub fn cycle_delay_adjustable(&self) -> bool {
        let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        !st.timer_running && !st.is_processing && !st.closed
    }

    /// Override the delay before the next cycle if no timer or cycle is currently running.
    pub fn set_next_cycle_delay(&self, delay: Duration) -> bool {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if st.timer_running || st.is_processing || st.closed {
            return false;
        }
        st.current_interval = delay.min(MAX_TIMER_DELAY);
        true
    }

    /// Register `node_id` (updating its `long_idle_time` classification). Returns `true` if newly added.
    pub fn register_node_entry(&self, node_id: u64, long_idle_time: bool) -> bool {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let is_new = if st.nodes.contains(&node_id) {
            false
        } else {
            st.nodes.push(node_id);
            true
        };
        if long_idle_time {
            st.long_idle_time_nodes.insert(node_id);
        } else {
            st.long_idle_time_nodes.remove(&node_id);
        }
        is_new
    }

    /// Unregister `node_id`. If no registered nodes remain, stops the timer and resets the interval
    /// to `initial_delay`. Returns `true` if `node_id` was registered.
    pub fn unregister_node_entry(&self, node_id: u64) -> bool {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let before = st.nodes.len();
        st.nodes.retain(|&id| id != node_id);
        st.long_idle_time_nodes.remove(&node_id);
        let removed = st.nodes.len() != before;
        if removed && st.nodes.is_empty() {
            if let Some(handle) = st.timer_handle.take() {
                handle.abort();
            }
            st.timer_running = false;
            st.current_interval = self.initial_delay;
        }
        removed
    }

    /// Arm the background timer for the next cycle if nodes are registered and no timer or cycle is running.
    pub fn schedule_if_needed(&self) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if st.nodes.is_empty() || st.closed || st.timer_running || st.is_processing {
            return;
        }
        let delay = st.current_interval;
        st.timer_running = true;
        let this = self.clone();
        let Ok(runtime_handle) = tokio::runtime::Handle::try_current() else {
            st.timer_running = false;
            return;
        };
        st.timer_handle = Some(runtime_handle.spawn(async move {
            tokio::time::sleep(delay).await;
            {
                let mut guard = this.state.lock().unwrap_or_else(|e| e.into_inner());
                guard.timer_running = false;
                guard.timer_handle = None;
                if guard.closed {
                    return;
                }
            }
            this.run_cycle().await;
        }));
    }

    /// Execute one full processing cycle immediately:
    /// - Processes non-LIT nodes serially with `inter_node_delay` between nodes.
    /// - Arms the next cycle timer.
    /// - Launches held-back LIT nodes concurrently in a non-stacking background batch.
    pub async fn run_cycle(&self) -> usize {
        let snapshot_nodes = {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if st.is_processing || st.closed {
                return 0;
            }
            let next_interval = self
                .task
                .next_cycle_delay(self.target_interval)
                .min(MAX_TIMER_DELAY);
            st.current_interval = next_interval;
            st.is_processing = true;
            if let Some(handle) = st.timer_handle.take() {
                handle.abort();
            }
            st.timer_running = false;
            st.nodes.clone()
        };

        self.task.on_cycle_start();

        let mut processed_count = 0usize;
        let mut lit_candidates = Vec::new();

        for node_id in snapshot_nodes {
            let (closed, still_registered, is_lit) = {
                let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                (
                    st.closed,
                    st.nodes.contains(&node_id),
                    st.long_idle_time_nodes.contains(&node_id),
                )
            };
            if closed {
                break;
            }
            if !still_registered || !self.task.should_process(node_id) {
                continue;
            }
            if is_lit {
                lit_candidates.push(node_id);
                continue;
            }
            if processed_count > 0 && !self.inter_node_delay.is_zero() {
                tokio::select! {
                    () = tokio::time::sleep(self.inter_node_delay) => {}
                    () = self.cancel_delay_notify.notified() => {}
                }
                let (closed_after, still_reg_after) = {
                    let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                    (st.closed, st.nodes.contains(&node_id))
                };
                if closed_after {
                    break;
                }
                if !still_reg_after || !self.task.should_process(node_id) {
                    continue;
                }
            }
            processed_count += 1;
            self.task.process_node(node_id).await;
        }

        {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.is_processing = false;
            st.completed_cycles += 1;
        }
        self.cycle_done_notify.notify_waiters();

        self.schedule_if_needed();
        self.start_long_idle_time_batch(lit_candidates, processed_count);

        let (closed, next_interval) = {
            let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            (
                st.closed,
                if st.timer_running {
                    Some(st.current_interval)
                } else {
                    None
                },
            )
        };
        if !closed {
            self.task.on_cycle_complete(processed_count, next_interval);
        }

        processed_count
    }

    fn start_long_idle_time_batch(&self, candidates: Vec<u64>, processed_count: usize) {
        if candidates.is_empty() || self.is_closed() {
            return;
        }
        if self.lit_batch_running.load(Ordering::SeqCst) {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.skipped_lit_batches += 1;
            tracing::info!(
                processor = %self.name,
                processed_count,
                skipped_lit_count = candidates.len(),
                "Skipping long idle time batch because previous batch is still running"
            );
            return;
        }

        let pending: Vec<u64> = {
            let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            candidates
                .into_iter()
                .filter(|&node_id| {
                    st.nodes.contains(&node_id)
                        && st.long_idle_time_nodes.contains(&node_id)
                        && self.task.should_process(node_id)
                })
                .collect()
        };

        if pending.is_empty() {
            return;
        }

        if self
            .lit_batch_running
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.skipped_lit_batches += 1;
            return;
        }

        let task = Arc::clone(&self.task);
        let flag = Arc::clone(&self.lit_batch_running);
        let name = self.name.clone();
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            let handle = rt.spawn(async move {
                let mut handles = Vec::with_capacity(pending.len());
                for node_id in pending {
                    let t = Arc::clone(&task);
                    handles.push(tokio::spawn(async move {
                        t.process_node(node_id).await;
                    }));
                }
                for h in handles {
                    h.await.ok();
                }
                flag.store(false, Ordering::SeqCst);
                tracing::info!(processor = %name, "Long idle time batch complete");
            });
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.lit_batch_handle = Some(handle);
        } else {
            flag.store(false, Ordering::SeqCst);
        }
    }

    /// Stop the processor, cancelling any scheduled timer or inter-node delay and awaiting any
    /// in-flight serial cycle (without waiting on sleeping LIT ICD batches).
    pub async fn stop(&self) {
        let wait_cycle = {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.closed = true;
            if let Some(handle) = st.timer_handle.take() {
                handle.abort();
            }
            st.timer_running = false;
            st.is_processing
        };
        self.cancel_delay_notify.notify_waiters();
        if wait_cycle {
            loop {
                let notified = self.cycle_done_notify.notified();
                let still_processing = self
                    .state
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .is_processing;
                if !still_processing {
                    break;
                }
                notified.await;
            }
        }
    }

    /// Capture a point-in-time [`NodeProcessorSnapshot`].
    #[must_use]
    pub fn snapshot(&self) -> NodeProcessorSnapshot {
        let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        NodeProcessorSnapshot {
            name: self.name.clone(),
            registered_node_count: st.nodes.len(),
            lit_node_count: st.long_idle_time_nodes.len(),
            is_processing: st.is_processing,
            lit_batch_running: self.lit_batch_running.load(Ordering::SeqCst),
            timer_running: st.timer_running,
            closed: st.closed,
            current_interval_ms: u64::try_from(st.current_interval.as_millis()).unwrap_or(u64::MAX),
            completed_cycles: st.completed_cycles,
            skipped_lit_batches: st.skipped_lit_batches,
        }
    }
}

/// Clamp `poll_interval` to `[MIN_CUSTOM_CLUSTER_POLL_INTERVAL, MAX_TIMER_DELAY]`.
#[must_use]
pub fn effective_poll_interval(poll_interval: Duration) -> Duration {
    if poll_interval < MIN_CUSTOM_CLUSTER_POLL_INTERVAL {
        MIN_CUSTOM_CLUSTER_POLL_INTERVAL
    } else {
        poll_interval.min(MAX_TIMER_DELAY)
    }
}

/// Generate a random initial delay in `30..=60` seconds (`30_000..=60_000` whole milliseconds).
#[must_use]
pub fn random_custom_cluster_initial_delay() -> Duration {
    let mut raw = [0u8; 4];
    let jitter_ms = if getrandom::getrandom(&mut raw).is_ok() {
        u64::from(u32::from_le_bytes(raw) % 30_001)
    } else {
        15_000
    };
    CUSTOM_CLUSTER_INITIAL_DELAY_BASE + Duration::from_millis(jitter_ms)
}

/// Inspect `attributes` and return the set of Eve (`0x130a` / `4874`) custom energy attribute paths
/// (`0x130afc01` / `319486977`) that require periodic polling.
///
/// Returns an empty set if:
/// 1. `"0/40/2"` (`BasicInformation.VendorID`) is not `4874` (`0x130a`),
/// 2. No endpoint exposes cluster `319486977` (`0x130afc01`), OR
/// 3. Any endpoint exposes standard `ElectricalPowerMeasurement` (`144` / `0x0090`).
#[must_use]
pub fn check_polled_attributes(attributes: &AttributesData) -> BTreeSet<String> {
    let mut polled = BTreeSet::new();

    let Some(vendor_id) = attributes.get("0/40/2").and_then(json_as_u64) else {
        return polled;
    };
    if vendor_id != VENDOR_ID_EVE {
        return polled;
    }

    let mut eve_endpoints = BTreeSet::new();
    for path in attributes.keys() {
        let mut parts = path.split('/');
        let Some(ep_str) = parts.next() else {
            continue;
        };
        let Some(cluster_str) = parts.next() else {
            continue;
        };
        let Ok(cluster_id) = cluster_str.parse::<u32>() else {
            continue;
        };
        if cluster_id == ELECTRICAL_POWER_MEASUREMENT_CLUSTER_ID {
            return BTreeSet::new();
        }
        if cluster_id == EVE_CLUSTER_ID
            && let Ok(ep) = ep_str.parse::<u16>()
        {
            eve_endpoints.insert(ep);
        }
    }

    if eve_endpoints.is_empty() {
        return polled;
    }

    for ep in eve_endpoints {
        for attr_id in EVE_ENERGY_ATTRIBUTE_IDS {
            let candidate_path = format!("{ep}/{EVE_CLUSTER_ID}/{attr_id}");
            if attributes.contains_key(&candidate_path) {
                polled.insert(candidate_path);
            }
        }
    }

    polled
}

struct CustomClusterPollerTask<R: NodeAttributeReader> {
    reader: Arc<R>,
    polled_attributes: Mutex<BTreeMap<u64, Vec<String>>>,
    update_tx: broadcast::Sender<PolledAttributeUpdate>,
}

impl<R: NodeAttributeReader> NodeProcessorTask for CustomClusterPollerTask<R> {
    fn should_process(&self, node_id: u64) -> bool {
        self.reader.node_connected(node_id)
    }

    fn process_node<'a>(&'a self, node_id: u64) -> BoxServiceFuture<'a, ()> {
        Box::pin(async move {
            let paths = {
                let guard = self
                    .polled_attributes
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                guard.get(&node_id).cloned()
            };
            let Some(paths) = paths else {
                return;
            };
            if paths.is_empty() {
                return;
            }
            match self
                .reader
                .handle_read_attributes(node_id, &paths, true)
                .await
            {
                Ok(values) => {
                    for (path, val) in values {
                        self.update_tx
                            .send(PolledAttributeUpdate {
                                node_id,
                                attribute_path: path,
                                value: val,
                            })
                            .ok();
                    }
                }
                Err(err) => {
                    tracing::warn!(
                        node_id,
                        error = %err,
                        "Failed to poll custom cluster attributes"
                    );
                }
            }
        })
    }
}

/// Periodic background poller for non-subscribable custom vendor cluster attributes
/// (Eve Energy `0x130afc01` when standard `ElectricalPowerMeasurement` `0x0090` is absent).
#[derive(Clone)]
pub struct CustomClusterPoller<R: NodeAttributeReader = ControllerAttributeReader> {
    processor: NodeProcessor<CustomClusterPollerTask<R>>,
    task: Arc<CustomClusterPollerTask<R>>,
}

impl<R: NodeAttributeReader> std::fmt::Debug for CustomClusterPoller<R> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CustomClusterPoller")
            .field("processor", &self.processor.snapshot())
            .finish()
    }
}

impl<R: NodeAttributeReader> CustomClusterPoller<R> {
    /// Create a [`CustomClusterPoller`] with a randomized `30..=60s` initial delay and `poll_interval`.
    #[must_use]
    pub fn new(reader: Arc<R>, poll_interval: Duration) -> Self {
        Self::with_delays(
            reader,
            random_custom_cluster_initial_delay(),
            effective_poll_interval(poll_interval),
            INTER_NODE_DELAY,
        )
    }

    /// Create a [`CustomClusterPoller`] with explicit initial, poll, and inter-node delays.
    #[must_use]
    pub fn with_delays(
        reader: Arc<R>,
        initial_delay: Duration,
        poll_interval: Duration,
        inter_node_delay: Duration,
    ) -> Self {
        let (update_tx, _) = broadcast::channel(256);
        let task = Arc::new(CustomClusterPollerTask {
            reader,
            polled_attributes: Mutex::new(BTreeMap::new()),
            update_tx,
        });
        let processor = NodeProcessor::with_inter_node_delay(
            "custom-cluster-poller",
            initial_delay,
            effective_poll_interval(poll_interval),
            inter_node_delay,
            Arc::clone(&task),
        );
        Self { processor, task }
    }

    /// Register or update `node_id` based on its cached `attributes`.
    /// If the node has no eligible custom attributes, unregisters it.
    pub fn register_node(&self, node_id: u64, attributes: &AttributesData) {
        if self.processor.is_closed() {
            return;
        }
        let to_poll = check_polled_attributes(attributes);
        if to_poll.is_empty() {
            self.unregister_node(node_id);
            return;
        }
        let ordered_paths: Vec<String> = to_poll.into_iter().collect();
        self.task
            .polled_attributes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(node_id, ordered_paths);
        self.processor
            .register_node_entry(node_id, is_long_idle_time_device(attributes));
        self.processor.schedule_if_needed();
    }

    /// Unregister `node_id` from custom cluster polling.
    pub fn unregister_node(&self, node_id: u64) {
        self.task
            .polled_attributes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&node_id);
        self.processor.unregister_node_entry(node_id);
    }

    /// Return the list of attribute paths currently registered for `node_id`.
    #[must_use]
    pub fn polled_paths_for(&self, node_id: u64) -> Vec<String> {
        self.task
            .polled_attributes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&node_id)
            .cloned()
            .unwrap_or_default()
    }

    /// Subscribe to `attribute_updated` notifications emitted by this poller.
    #[must_use]
    pub fn subscribe_attribute_updates(&self) -> broadcast::Receiver<PolledAttributeUpdate> {
        self.task.update_tx.subscribe()
    }

    /// Run one poll cycle immediately and return the count of serially processed nodes.
    pub async fn run_cycle(&self) -> usize {
        self.processor.run_cycle().await
    }

    /// Stop the poller and clear registered node paths.
    pub async fn stop(&self) {
        self.processor.stop().await;
        self.task
            .polled_attributes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }

    /// Capture a point-in-time [`NodeProcessorSnapshot`].
    #[must_use]
    pub fn snapshot(&self) -> NodeProcessorSnapshot {
        self.processor.snapshot()
    }
}

/// Constant-offset segment spanning a scanned range around `from_ms`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OffsetSegment {
    /// Total UTC offset in seconds in effect throughout the segment.
    pub offset_seconds: i32,
    /// UTC instant (Unix epoch ms) the segment begins; `None` when it began before the scan range.
    pub start_ms: Option<i64>,
    /// UTC instant (Unix epoch ms) the segment ends; `None` when it holds past the scan range.
    pub end_ms: Option<i64>,
}

/// Standard (non-DST) UTC offset regime for `TimeSynchronization::SetTimeZone`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StandardOffsetRegime {
    /// Standard (non-DST) UTC offset in seconds.
    pub offset_seconds: i32,
    /// UTC instant (Unix epoch ms) the regime takes over; `None` for the regime already in effect at `from_ms`.
    pub valid_from_ms: Option<i64>,
}

/// DST delta window on top of a [`StandardOffsetRegime`] for `TimeSynchronization::SetDstOffset`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DstWindow {
    /// Offset in seconds added on top of the active standard offset.
    pub offset_seconds: i32,
    /// UTC instant (Unix epoch ms) the offset starts applying, or `None` when already in effect before scan start.
    pub valid_starting_ms: Option<i64>,
    /// UTC instant (Unix epoch ms) the offset stops applying, or `None` when open-ended.
    pub valid_until_ms: Option<i64>,
}

/// Decomposed standard-offset regimes and DST windows for `TimeSynchronization`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TimeZonePlan {
    pub regimes: Vec<StandardOffsetRegime>,
    pub dst_windows: Vec<DstWindow>,
}

/// List capacity limits reported by a node's `TimeSynchronization` cluster.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TimeZonePlanLimits {
    /// Node's `TimeZoneListMaxSize` (clamped to `1..=2`).
    pub max_regimes: usize,
    /// Node's `DSTOffsetListMaxSize` (floored at `1`).
    pub max_windows: usize,
}

impl Default for TimeZonePlanLimits {
    fn default() -> Self {
        Self {
            max_regimes: 2,
            max_windows: 2,
        }
    }
}

/// Resolve the host's IANA time zone name (from `TZ`, `/etc/timezone`, or `/etc/localtime` symlink),
/// defaulting to `"UTC"`.
#[must_use]
pub fn resolve_host_time_zone() -> String {
    if let Ok(tz) = std::env::var("TZ") {
        let trimmed = tz.trim().trim_start_matches(':');
        if !trimmed.is_empty() && !trimmed.starts_with('/') {
            return trimmed.to_string();
        }
    }
    if let Ok(target) = std::fs::read_link("/etc/localtime") {
        let path_str = target.to_string_lossy();
        if let Some((_, zone)) = path_str.split_once("zoneinfo/")
            && !zone.is_empty()
        {
            return zone.to_string();
        }
    }
    if let Ok(contents) = std::fs::read_to_string("/etc/timezone") {
        let trimmed = contents.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    "UTC".to_string()
}

/// Compute the total UTC offset in seconds for IANA `zone` at Unix timestamp `at_ms` (truncated to whole seconds).
#[must_use]
pub fn offset_seconds_at(zone: &str, at_ms: i64) -> i32 {
    let at_sec = at_ms.div_euclid(1000);
    if let Some(offset) = tzif_offset_seconds_at(zone, at_sec) {
        return offset;
    }
    builtin_zone_offset_seconds_at(zone, at_sec)
}

fn tzif_offset_seconds_at(zone: &str, at_sec: i64) -> Option<i32> {
    if zone.is_empty() || zone.contains("..") || zone.starts_with('/') {
        return None;
    }
    let path = Path::new("/usr/share/zoneinfo").join(zone);
    let data = std::fs::read(path).ok()?;
    parse_tzif_offset(&data, at_sec)
}

fn parse_tzif_offset(data: &[u8], at_sec: i64) -> Option<i32> {
    if data.len() < 44 || &data[0..4] != b"TZif" {
        return None;
    }
    let version = data[4];
    let v1_tzh_ttisutcnt = u32::from_be_bytes([data[20], data[21], data[22], data[23]]) as usize;
    let v1_tzh_ttisstdcnt = u32::from_be_bytes([data[24], data[25], data[26], data[27]]) as usize;
    let v1_tzh_leapcnt = u32::from_be_bytes([data[28], data[29], data[30], data[31]]) as usize;
    let v1_tzh_timecnt = u32::from_be_bytes([data[32], data[33], data[34], data[35]]) as usize;
    let v1_tzh_typecnt = u32::from_be_bytes([data[36], data[37], data[38], data[39]]) as usize;
    let v1_tzh_charcnt = u32::from_be_bytes([data[40], data[41], data[42], data[43]]) as usize;

    let v1_block_len = v1_tzh_timecnt
        .checked_mul(5)?
        .checked_add(v1_tzh_typecnt.checked_mul(6)?)?
        .checked_add(v1_tzh_charcnt)?
        .checked_add(v1_tzh_leapcnt.checked_mul(8)?)?
        .checked_add(v1_tzh_ttisstdcnt)?
        .checked_add(v1_tzh_ttisutcnt)?;

    if version == b'2' || version == b'3' {
        let v2_start = 44usize.checked_add(v1_block_len)?;
        if data.len() >= v2_start + 44 && &data[v2_start..v2_start + 4] == b"TZif" {
            let hdr = &data[v2_start..v2_start + 44];
            let timecnt = u32::from_be_bytes([hdr[32], hdr[33], hdr[34], hdr[35]]) as usize;
            let typecnt = u32::from_be_bytes([hdr[36], hdr[37], hdr[38], hdr[39]]) as usize;
            let times_start = v2_start + 44;
            let types_idx_start = times_start.checked_add(timecnt.checked_mul(8)?)?;
            let ttinfo_start = types_idx_start.checked_add(timecnt)?;
            let ttinfo_end = ttinfo_start.checked_add(typecnt.checked_mul(6)?)?;
            if typecnt > 0 && data.len() >= ttinfo_end {
                if timecnt == 0 {
                    return read_ttinfo_utoff(&data[ttinfo_start..ttinfo_end], 0);
                }
                // Binary search 64-bit transition times
                let mut chosen_type: Option<usize> = None;
                for i in 0..timecnt {
                    let off = times_start + i * 8;
                    let t = i64::from_be_bytes([
                        data[off],
                        data[off + 1],
                        data[off + 2],
                        data[off + 3],
                        data[off + 4],
                        data[off + 5],
                        data[off + 6],
                        data[off + 7],
                    ]);
                    if at_sec >= t {
                        chosen_type = Some(usize::from(data[types_idx_start + i]));
                    } else {
                        break;
                    }
                }
                let type_idx = chosen_type.unwrap_or_else(|| usize::from(data[types_idx_start]));
                return read_ttinfo_utoff(&data[ttinfo_start..ttinfo_end], type_idx);
            }
        }
    }

    // Fallback to v1 (32-bit transition times)
    let times_start = 44usize;
    let types_idx_start = times_start.checked_add(v1_tzh_timecnt.checked_mul(4)?)?;
    let ttinfo_start = types_idx_start.checked_add(v1_tzh_timecnt)?;
    let ttinfo_end = ttinfo_start.checked_add(v1_tzh_typecnt.checked_mul(6)?)?;
    if v1_tzh_typecnt == 0 || data.len() < ttinfo_end {
        return None;
    }
    if v1_tzh_timecnt == 0 {
        return read_ttinfo_utoff(&data[ttinfo_start..ttinfo_end], 0);
    }
    let mut chosen_type: Option<usize> = None;
    for i in 0..v1_tzh_timecnt {
        let off = times_start + i * 4;
        let t = i64::from(i32::from_be_bytes([
            data[off],
            data[off + 1],
            data[off + 2],
            data[off + 3],
        ]));
        if at_sec >= t {
            chosen_type = Some(usize::from(data[types_idx_start + i]));
        } else {
            break;
        }
    }
    let type_idx = chosen_type.unwrap_or_else(|| usize::from(data[types_idx_start]));
    read_ttinfo_utoff(&data[ttinfo_start..ttinfo_end], type_idx)
}

fn read_ttinfo_utoff(ttinfo_slice: &[u8], type_idx: usize) -> Option<i32> {
    let off = type_idx.checked_mul(6)?;
    if off + 4 > ttinfo_slice.len() {
        return None;
    }
    Some(i32::from_be_bytes([
        ttinfo_slice[off],
        ttinfo_slice[off + 1],
        ttinfo_slice[off + 2],
        ttinfo_slice[off + 3],
    ]))
}

/// Built-in fallback rules for common IANA zones when `/usr/share/zoneinfo` is unavailable.
fn builtin_zone_offset_seconds_at(zone: &str, at_sec: i64) -> i32 {
    match zone {
        "UTC" | "Etc/UTC" | "GMT" | "Etc/GMT" => 0,
        "Asia/Tokyo" => 9 * 3600,
        "Asia/Shanghai" | "Asia/Singapore" => 8 * 3600,
        "Europe/Berlin" | "Europe/Paris" | "Europe/Amsterdam" | "Europe/Rome" | "Europe/Madrid" => {
            if is_eu_dst(at_sec) {
                7200
            } else {
                3600
            }
        }
        "Europe/London" => {
            if is_eu_dst(at_sec) {
                3600
            } else {
                0
            }
        }
        "America/New_York" => {
            if is_us_dst(at_sec, -5 * 3600) {
                -4 * 3600
            } else {
                -5 * 3600
            }
        }
        "America/Chicago" => {
            if is_us_dst(at_sec, -6 * 3600) {
                -5 * 3600
            } else {
                -6 * 3600
            }
        }
        "America/Denver" => {
            if is_us_dst(at_sec, -7 * 3600) {
                -6 * 3600
            } else {
                -7 * 3600
            }
        }
        "America/Los_Angeles" => {
            if is_us_dst(at_sec, -8 * 3600) {
                -7 * 3600
            } else {
                -8 * 3600
            }
        }
        _ => 0,
    }
}

/// Civil year/month/day from Unix epoch seconds (Howard Hinnant's algorithm).
fn civil_from_unix_secs(secs: i64) -> (i32, u32, u32, u32) {
    let days = secs.div_euclid(86_400);
    let sec_of_day = secs.rem_euclid(86_400) as u32;
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u32;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    (year as i32, m, d, sec_of_day)
}

fn unix_days_from_civil(year: i32, month: u32, day: u32) -> i64 {
    let y = i64::from(year) - if month <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u32;
    let m = month;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + i64::from(doe) - 719_468
}

fn last_sunday_of_month(year: i32, month: u32, last_day: u32) -> u32 {
    let days = unix_days_from_civil(year, month, last_day);
    // 1970-01-01 was Thursday (4); Sunday is 0
    let dow = (days + 4).rem_euclid(7) as u32;
    last_day - dow
}

fn nth_sunday_of_month(year: i32, month: u32, nth: u32) -> u32 {
    let days = unix_days_from_civil(year, month, 1);
    let dow = (days + 4).rem_euclid(7) as u32;
    let first_sunday = if dow == 0 { 1 } else { 8 - dow };
    first_sunday + (nth - 1) * 7
}

fn is_eu_dst(at_sec: i64) -> bool {
    let (year, _, _, _) = civil_from_unix_secs(at_sec);
    let march_sun = last_sunday_of_month(year, 3, 31);
    let oct_sun = last_sunday_of_month(year, 10, 31);
    let start_sec = unix_days_from_civil(year, 3, march_sun) * 86_400 + 3600;
    let end_sec = unix_days_from_civil(year, 10, oct_sun) * 86_400 + 3600;
    at_sec >= start_sec && at_sec < end_sec
}

fn is_us_dst(at_sec: i64, std_offset_secs: i32) -> bool {
    let (year, _, _, _) = civil_from_unix_secs(at_sec);
    let march_sun = nth_sunday_of_month(year, 3, 2);
    let nov_sun = nth_sunday_of_month(year, 11, 1);
    // Starts 02:00 standard time, ends 02:00 DST (01:00 standard time)
    let start_sec =
        unix_days_from_civil(year, 3, march_sun) * 86_400 + 2 * 3600 - i64::from(std_offset_secs);
    let end_sec =
        unix_days_from_civil(year, 11, nov_sun) * 86_400 + 3600 - i64::from(std_offset_secs);
    at_sec >= start_sec && at_sec < end_sec
}

/// Binary-search the exact millisecond in `(before_ms, after_ms]` where `offset_fn` transitions.
#[must_use]
pub fn find_transition_instant_with<F>(offset_fn: &F, before_ms: i64, after_ms: i64) -> i64
where
    F: Fn(i64) -> i32,
{
    let mut lo = before_ms;
    let mut hi = after_ms;
    let lo_offset = offset_fn(lo);
    while hi - lo > 1 {
        let mid = lo + (hi - lo) / 2;
        if offset_fn(mid) == lo_offset {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    hi
}

/// Binary-search the exact millisecond in `(before_ms, after_ms]` where IANA `zone` transitions.
#[must_use]
pub fn find_transition_instant(zone: &str, before_ms: i64, after_ms: i64) -> i64 {
    find_transition_instant_with(&|ms| offset_seconds_at(zone, ms), before_ms, after_ms)
}

fn next_transition_after_with<F>(offset_fn: &F, after_ms: i64, horizon_ms: i64) -> Option<i64>
where
    F: Fn(i64) -> i32,
{
    let base_offset = offset_fn(after_ms);
    let mut prev = after_ms;
    let mut t = after_ms.saturating_add(DAY_MS);
    while t <= horizon_ms {
        if offset_fn(t) != base_offset {
            return Some(find_transition_instant_with(offset_fn, prev, t));
        }
        prev = t;
        t = t.saturating_add(DAY_MS);
    }
    None
}

/// Scan `SCAN_BACK_DAYS` (`400`) back and `SCAN_FORWARD_DAYS` (`550`) forward around `from_ms`
/// (plus a `PROBE_DAYS` = `400`-day probe window) using `offset_fn` to produce chronological,
/// gap-free [`OffsetSegment`]s.
#[must_use]
pub fn offset_segments_with<F>(offset_fn: &F, from_ms: i64) -> Vec<OffsetSegment>
where
    F: Fn(i64) -> i32,
{
    let scan_start = from_ms.saturating_sub(SCAN_BACK_DAYS * DAY_MS);
    let scan_end = from_ms.saturating_add(SCAN_FORWARD_DAYS * DAY_MS);

    let mut transitions = Vec::new();
    let mut prev = scan_start;
    let mut prev_offset = offset_fn(prev);
    let mut t = scan_start.saturating_add(DAY_MS);
    while t <= scan_end {
        let offset = offset_fn(t);
        if offset != prev_offset {
            transitions.push(find_transition_instant_with(offset_fn, prev, t));
            prev_offset = offset;
        }
        prev = t;
        t = t.saturating_add(DAY_MS);
    }

    let mut segments = Vec::with_capacity(transitions.len() + 1);
    let mut start: Option<i64> = None;
    for transition in transitions {
        segments.push(OffsetSegment {
            offset_seconds: offset_fn(start.unwrap_or(scan_start)),
            start_ms: start,
            end_ms: Some(transition),
        });
        start = Some(transition);
    }
    let final_end = start.and_then(|s| {
        next_transition_after_with(offset_fn, s, s.saturating_add(PROBE_DAYS * DAY_MS))
    });
    segments.push(OffsetSegment {
        offset_seconds: offset_fn(start.unwrap_or(scan_start)),
        start_ms: start,
        end_ms: final_end,
    });
    segments
}

/// Scan `SCAN_BACK_DAYS` (`400`) back and `SCAN_FORWARD_DAYS` (`550`) forward around `from_ms`
/// for IANA `zone`.
#[must_use]
pub fn offset_segments(zone: &str, from_ms: i64) -> Vec<OffsetSegment> {
    offset_segments_with(&|ms| offset_seconds_at(zone, ms), from_ms)
}

fn permanent_change_index(covered: &[OffsetSegment]) -> Option<usize> {
    let last = covered.last()?;
    if last.end_ms.is_some() {
        return None;
    }
    for i in 1..covered.len() {
        let before = &covered[..i];
        let after = &covered[i..];
        let before_min = before.iter().map(|s| s.offset_seconds).min()?;
        let after_min = after.iter().map(|s| s.offset_seconds).min()?;
        let after_contains_before_min = after.iter().any(|s| s.offset_seconds == before_min);
        if before_min != after_min && !after_contains_before_min {
            return Some(i);
        }
    }
    None
}

fn windows_needed(runs: &[&[OffsetSegment]]) -> usize {
    let mut total = 0usize;
    for run in runs {
        if let Some(base) = run.iter().map(|s| s.offset_seconds).min() {
            total += run.iter().filter(|s| s.offset_seconds != base).count();
        }
    }
    total
}

/// Decompose a zone's upcoming offsets into standard-offset regimes (`SetTimeZone`) and
/// DST windows (`SetDstOffset`) around `from_ms`.
#[must_use]
pub fn time_zone_plan_with<F>(
    offset_fn: &F,
    from_ms: i64,
    limits: TimeZonePlanLimits,
) -> TimeZonePlan
where
    F: Fn(i64) -> i32,
{
    let segments = offset_segments_with(offset_fn, from_ms);
    let current_index = segments.iter().position(|s| {
        s.start_ms.is_none_or(|st| st <= from_ms) && s.end_ms.is_none_or(|en| en > from_ms)
    });
    let Some(current_index) = current_index else {
        return TimeZonePlan {
            regimes: vec![StandardOffsetRegime {
                offset_seconds: offset_fn(from_ms),
                valid_from_ms: None,
            }],
            dst_windows: Vec::new(),
        };
    };

    let covered = &segments[current_index..];
    let window_limit = limits.max_windows.max(1);
    let regime_limit = limits.max_regimes.clamp(1, 2);
    let split_index = if regime_limit >= 2 {
        permanent_change_index(covered)
    } else {
        None
    };

    let runs: Vec<&[OffsetSegment]> = if let Some(idx) = split_index {
        let split_runs = [&covered[..idx], &covered[idx..]];
        if windows_needed(&split_runs) > window_limit {
            vec![covered]
        } else {
            split_runs.to_vec()
        }
    } else {
        vec![covered]
    };

    let mut regimes = Vec::with_capacity(runs.len());
    for (idx, run) in runs.iter().enumerate() {
        let std_offset = run.iter().map(|s| s.offset_seconds).min().unwrap_or(0);
        let valid_from = if idx == 0 {
            None
        } else {
            run.first().and_then(|s| s.start_ms)
        };
        regimes.push(StandardOffsetRegime {
            offset_seconds: std_offset,
            valid_from_ms: valid_from,
        });
    }

    let mut dst_windows = Vec::new();
    for (idx, run) in runs.iter().enumerate() {
        let standard = regimes[idx].offset_seconds;
        for segment in *run {
            if dst_windows.len() >= window_limit || segment.offset_seconds == standard {
                continue;
            }
            dst_windows.push(DstWindow {
                offset_seconds: segment.offset_seconds - standard,
                valid_starting_ms: segment.start_ms,
                valid_until_ms: segment.end_ms,
            });
        }
    }

    if let Some(last) = dst_windows.last().cloned()
        && let Some(until_ms) = last.valid_until_ms
        && dst_windows.len() < window_limit
    {
        dst_windows.push(DstWindow {
            offset_seconds: 0,
            valid_starting_ms: Some(until_ms),
            valid_until_ms: None,
        });
    }

    TimeZonePlan {
        regimes,
        dst_windows,
    }
}

/// Decompose IANA `zone`'s upcoming offsets into standard-offset regimes and DST windows around `from_ms`.
#[must_use]
pub fn time_zone_plan(zone: &str, from_ms: i64, limits: TimeZonePlanLimits) -> TimeZonePlan {
    time_zone_plan_with(&|ms| offset_seconds_at(zone, ms), from_ms, limits)
}

/// Return the next instant after `from_ms` where `plan` changes its effective UTC offset, or `None`.
#[must_use]
pub fn next_offset_change_ms(plan: &TimeZonePlan, from_ms: i64) -> Option<i64> {
    let mut next: Option<i64> = None;
    for boundary in plan
        .regimes
        .iter()
        .filter_map(|r| r.valid_from_ms)
        .chain(plan.dst_windows.iter().filter_map(|w| w.valid_starting_ms))
        .chain(plan.dst_windows.iter().filter_map(|w| w.valid_until_ms))
    {
        if boundary > from_ms {
            next = Some(match next {
                Some(cur) => cur.min(boundary),
                None => boundary,
            });
        }
    }
    next
}

/// Compute the startup window delay before the first periodic time sync (`min(3m + 10s * node_count, MAX_TIMER_DELAY)`).
#[must_use]
pub fn startup_delay(commissioned_node_count: usize) -> Duration {
    let extra = TIME_SYNC_STARTUP_DELAY_PER_NODE
        .saturating_mul(u32::try_from(commissioned_node_count).unwrap_or(u32::MAX));
    TIME_SYNC_STARTUP_BASE_DELAY
        .saturating_add(extra)
        .min(MAX_TIMER_DELAY)
}

/// Compute the delay before the next periodic resync: normally `24 hours`, brought forward to
/// `next_change_ms + 1 minute` (floored at `1 minute`) when an offset change falls within 24 hours.
#[must_use]
pub fn resync_delay(now_ms: i64, next_change_ms: Option<i64>) -> Duration {
    let Some(next_change) = next_change_ms else {
        return TIME_SYNC_RESYNC_INTERVAL;
    };
    let margin_ms = i64::try_from(TIME_SYNC_POST_CHANGE_MARGIN.as_millis()).unwrap_or(60_000);
    let min_accel_ms = i64::try_from(TIME_SYNC_MIN_ACCELERATED_DELAY.as_millis()).unwrap_or(60_000);
    let resync_ms = i64::try_from(TIME_SYNC_RESYNC_INTERVAL.as_millis()).unwrap_or(86_400_000);

    let delay_ms = next_change.saturating_add(margin_ms).saturating_sub(now_ms);
    if delay_ms < min_accel_ms || delay_ms >= resync_ms {
        TIME_SYNC_RESYNC_INTERVAL
    } else {
        Duration::from_millis(u64::try_from(delay_ms).unwrap_or(86_400_000))
    }
}

/// Return `true` if `attributes` advertises `TimeSynchronization.Granularity` (`"0/56/1"`).
#[must_use]
pub fn has_time_sync_cluster(attributes: &AttributesData) -> bool {
    attributes.contains_key("0/56/1")
}

/// Return `true` if `attributes` advertises `TimeSynchronization.TimeZone` (`"0/56/5"`).
#[must_use]
pub fn has_time_zone_feature(attributes: &AttributesData) -> bool {
    attributes.contains_key("0/56/5")
}

/// Return `TimeSynchronization.TimeZoneListMaxSize` (`"0/56/10"`) if present.
#[must_use]
pub fn time_zone_list_max_size(attributes: &AttributesData) -> Option<usize> {
    attributes
        .get("0/56/10")
        .and_then(json_as_u64)
        .and_then(|v| usize::try_from(v).ok())
}

/// Return `TimeSynchronization.DSTOffsetListMaxSize` (`"0/56/11"`) if present.
#[must_use]
pub fn dst_offset_list_max_size(attributes: &AttributesData) -> Option<usize> {
    attributes
        .get("0/56/11")
        .and_then(json_as_u64)
        .and_then(|v| usize::try_from(v).ok())
}

/// Convert Unix epoch milliseconds (`ms`) to Matter epoch microseconds (since `2000-01-01T00:00:00Z`).
#[must_use]
pub const fn unix_ms_to_matter_epoch_us(ms: i64) -> u64 {
    let unix_us = ms.saturating_mul(1000);
    if unix_us <= MATTER_EPOCH_OFFSET_US {
        0
    } else {
        (unix_us - MATTER_EPOCH_OFFSET_US) as u64
    }
}

/// Convert Unix epoch milliseconds (`ms`) to Unix epoch microseconds, the form matter.js's
/// `TlvEpochUs` takes (`MATTER_EPOCH_OFFSET_US` is Matter epoch `0`). Neither `/ws` nor a device
/// uses this form: both use Matter epoch microseconds ([`unix_ms_to_matter_epoch_us`]).
#[must_use]
pub const fn unix_ms_to_wire_epoch_us(ms: i64) -> i64 {
    ms.saturating_mul(1000)
}

/// Request payload for `TimeSynchronization::SetUtcTime`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetUtcTimeRequest {
    /// UTC time in Matter epoch microseconds (since `2000-01-01T00:00:00Z`).
    pub utc_time_matter_us: u64,
    /// UTC time in Unix epoch microseconds (since `1970-01-01T00:00:00Z`), the form matter.js's
    /// `TlvEpochUs` takes. `ControllerNodeTimeInvokers` sends [`Self::utc_time_matter_us`] instead.
    pub utc_time: i64,
    /// `TimeSynchronization::GranularityEnum` (`3` = `MillisecondsGranularity`).
    pub granularity: u8,
    /// `TimeSynchronization::TimeSourceEnum` (`1` = `Admin`).
    pub time_source: u8,
}

/// Single entry in `TimeSynchronization::SetTimeZoneRequest::timeZone`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TimeZoneEntry {
    /// Standard offset from UTC in seconds.
    pub offset: i32,
    /// Unix epoch microseconds when this entry takes effect (`MATTER_EPOCH_OFFSET_US` for entry 0),
    /// the form matter.js's `TlvEpochUs` takes. `ControllerNodeTimeInvokers` sends
    /// [`Self::valid_at_matter_us`] instead.
    #[serde(rename = "validAt", alias = "valid_at")]
    pub valid_at: i64,
    /// Matter epoch microseconds (`0` for entry 0).
    pub valid_at_matter_us: u64,
    /// Optional IANA zone name.
    pub name: Option<String>,
}

/// Request payload for `TimeSynchronization::SetTimeZone`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetTimeZoneRequest {
    #[serde(rename = "timeZone", alias = "time_zone")]
    pub time_zone: Vec<TimeZoneEntry>,
}

/// Response payload from `TimeSynchronization::SetTimeZone`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetTimeZoneResponse {
    #[serde(rename = "dstOffsetRequired", alias = "dst_offset_required")]
    pub dst_offset_required: bool,
}

/// Single entry in `TimeSynchronization::SetDstOffsetRequest::dstOffset`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DstOffsetEntry {
    /// DST offset in seconds added on top of the active `TimeZoneEntry::offset`.
    pub offset: i32,
    /// Unix epoch microseconds when DST starts (`MATTER_EPOCH_OFFSET_US` when already in effect),
    /// the form matter.js's `TlvEpochUs` takes. `ControllerNodeTimeInvokers` sends
    /// [`Self::valid_starting_matter_us`] instead.
    #[serde(rename = "validStarting", alias = "valid_starting")]
    pub valid_starting: i64,
    /// Matter epoch microseconds when DST starts (`0` when already in effect).
    pub valid_starting_matter_us: u64,
    /// Unix epoch microseconds when DST ends, or `None` when permanent, the form matter.js's
    /// `TlvEpochUs` takes. `ControllerNodeTimeInvokers` sends [`Self::valid_until_matter_us`]
    /// instead.
    #[serde(rename = "validUntil", alias = "valid_until")]
    pub valid_until: Option<i64>,
    /// Matter epoch microseconds when DST ends, or `None` when permanent.
    pub valid_until_matter_us: Option<u64>,
}

/// Request payload for `TimeSynchronization::SetDstOffset`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetDstOffsetRequest {
    #[serde(rename = "dstOffset", alias = "dst_offset")]
    pub dst_offset: Vec<DstOffsetEntry>,
}

/// Trait abstracting the three `TimeSynchronization` cluster commands on Endpoint `0`.
pub trait TimeSyncInvokers: Send + Sync {
    /// Invoke `TimeSynchronization::SetUtcTime`.
    fn set_utc_time<'a>(
        &'a self,
        req: SetUtcTimeRequest,
    ) -> BoxServiceFuture<'a, Result<(), ServiceError>>;

    /// Invoke `TimeSynchronization::SetTimeZone`.
    fn set_time_zone<'a>(
        &'a self,
        req: SetTimeZoneRequest,
    ) -> BoxServiceFuture<'a, Result<Option<SetTimeZoneResponse>, ServiceError>>;

    /// Invoke `TimeSynchronization::SetDstOffset`.
    fn set_dst_offset<'a>(
        &'a self,
        req: SetDstOffsetRequest,
    ) -> BoxServiceFuture<'a, Result<(), ServiceError>>;
}

/// Execute the full `TimeSynchronization` push sequence for a single node:
/// 1. Always invokes `SetUtcTime` (`Granularity::MillisecondsGranularity` = `3`, `TimeSource::Admin` = `1`).
/// 2. If `has_time_zone_feature(attributes)` (`"0/56/5"` present), computes the [`TimeZonePlan`] for `zone`
///    around `now_ms`, invokes `SetTimeZone`, and when `dst_offset_required == true`, invokes `SetDstOffset`
///    (emitting a single permanent `{ offset: 0, validStarting: MATTER_EPOCH_OFFSET_US, validUntil: None }`
///    entry when `dst_windows` is empty so `LocalTime` is not forced to `null`).
pub async fn push_node_time<I: TimeSyncInvokers + ?Sized>(
    invokers: &I,
    attributes: &AttributesData,
    now_ms: i64,
    zone: &str,
) -> Result<(), ServiceError> {
    let utc_req = SetUtcTimeRequest {
        utc_time_matter_us: unix_ms_to_matter_epoch_us(now_ms),
        utc_time: unix_ms_to_wire_epoch_us(now_ms),
        granularity: GRANULARITY_MILLISECONDS,
        time_source: TIME_SOURCE_ADMIN,
    };
    invokers.set_utc_time(utc_req).await?;

    if !has_time_zone_feature(attributes) {
        return Ok(());
    }

    let limits = TimeZonePlanLimits {
        max_regimes: time_zone_list_max_size(attributes).unwrap_or(2),
        max_windows: dst_offset_list_max_size(attributes).unwrap_or(2),
    };
    let plan = time_zone_plan(zone, now_ms, limits);

    let tz_entries: Vec<TimeZoneEntry> = plan
        .regimes
        .iter()
        .map(|regime| {
            let valid_at = regime
                .valid_from_ms
                .map_or(MATTER_EPOCH_OFFSET_US, unix_ms_to_wire_epoch_us);
            let valid_at_matter_us = regime.valid_from_ms.map_or(0, unix_ms_to_matter_epoch_us);
            TimeZoneEntry {
                offset: regime.offset_seconds,
                valid_at,
                valid_at_matter_us,
                name: Some(zone.to_string()),
            }
        })
        .collect();

    match invokers
        .set_time_zone(SetTimeZoneRequest {
            time_zone: tz_entries,
        })
        .await
    {
        Ok(Some(SetTimeZoneResponse {
            dst_offset_required: true,
        })) => {
            let mut dst_entries: Vec<DstOffsetEntry> = plan
                .dst_windows
                .iter()
                .map(|win| DstOffsetEntry {
                    offset: win.offset_seconds,
                    valid_starting: win
                        .valid_starting_ms
                        .map_or(MATTER_EPOCH_OFFSET_US, unix_ms_to_wire_epoch_us),
                    valid_starting_matter_us: win
                        .valid_starting_ms
                        .map_or(0, unix_ms_to_matter_epoch_us),
                    valid_until: win.valid_until_ms.map(unix_ms_to_wire_epoch_us),
                    valid_until_matter_us: win.valid_until_ms.map(unix_ms_to_matter_epoch_us),
                })
                .collect();

            if dst_entries.is_empty() {
                dst_entries.push(DstOffsetEntry {
                    offset: 0,
                    valid_starting: MATTER_EPOCH_OFFSET_US,
                    valid_starting_matter_us: 0,
                    valid_until: None,
                    valid_until_matter_us: None,
                });
            }

            if let Err(err) = invokers
                .set_dst_offset(SetDstOffsetRequest {
                    dst_offset: dst_entries,
                })
                .await
            {
                tracing::warn!(error = %err, "Failed to push DST offset to node");
            }
        }
        Ok(_) => {}
        Err(err) => {
            tracing::warn!(error = %err, "Failed to push time zone to node");
        }
    }

    Ok(())
}

/// Trigger classification for immediate time sync outside the periodic cycle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SyncTrigger {
    /// Node reconnected after the startup window elapsed (`24h` cooldown + `1m` recent-sync guard).
    Reconnect,
    /// Node emitted a `TimeSynchronization::TimeFailure` (`0/56/3`) event (`1m` cooldown, bypasses recent-sync guard).
    TimeFailure,
}

/// Connector trait used by [`TimeSyncManager`] to push time to nodes and query connectivity.
pub trait TimeSyncConnector: Send + Sync + 'static {
    /// Push current UTC time (and optional TimeZone / DSTOffset) to `node_id`.
    fn sync_time<'a>(&'a self, node_id: u64) -> BoxServiceFuture<'a, Result<(), ServiceError>>;

    /// Return `true` when `node_id` is currently connected.
    fn node_connected(&self, node_id: u64) -> bool;

    /// Return the total count of commissioned nodes for scaling the startup window.
    fn commissioned_node_count(&self) -> usize;
}

/// Concrete [`TimeSyncInvokers`] for a [`MatterController`] node (`Endpoint 0`, Cluster `0x0038`).
pub struct ControllerNodeTimeInvokers {
    controller: MatterController,
    node_id: u64,
    is_lit: bool,
}

impl ControllerNodeTimeInvokers {
    /// Create a [`ControllerNodeTimeInvokers`] for `node_id`.
    #[must_use]
    pub fn new(controller: MatterController, node_id: u64, is_lit: bool) -> Self {
        Self {
            controller,
            node_id,
            is_lit,
        }
    }

    async fn invoke_time_cmd(
        &self,
        command_id: u32,
        payload: &TlvValue,
    ) -> Result<OwnedTlv, ServiceError> {
        let payload_bytes = encode_tlv(payload).map_err(|e| ServiceError::OperationFailed {
            node_id: self.node_id,
            message: e.to_string(),
        })?;
        if self.is_lit {
            let (tx, rx) = tokio::sync::oneshot::channel();
            self.controller
                .enqueue_icd_command(
                    self.node_id,
                    QueuedIcdCommand {
                        endpoint_id: 0,
                        cluster_id: TIME_SYNC_CLUSTER_ID,
                        command_id,
                        payload_tlv: payload_bytes,
                        completion_tx: Some(tx),
                    },
                )
                .await?;
            let resp = rx.await.map_err(|_| ServiceError::OperationFailed {
                node_id: self.node_id,
                message: "ICD command channel closed".to_string(),
            })??;
            return Ok(OwnedTlv(resp));
        }
        let node = self.controller.node(self.node_id).await?;
        let maybe_resp = node
            .invoke_raw(
                EndpointId(0),
                ClusterId(TIME_SYNC_CLUSTER_ID),
                CmdId(command_id),
                Some(&payload_bytes),
                None,
            )
            .await?;
        Ok(maybe_resp.unwrap_or_else(|| OwnedTlv(Vec::new())))
    }
}

impl TimeSyncInvokers for ControllerNodeTimeInvokers {
    fn set_utc_time<'a>(
        &'a self,
        req: SetUtcTimeRequest,
    ) -> BoxServiceFuture<'a, Result<(), ServiceError>> {
        Box::pin(async move {
            let tlv = TlvValue::Struct(vec![
                (0, TlvValue::Unsigned(req.utc_time_matter_us)),
                (1, TlvValue::Unsigned(u64::from(req.granularity))),
                (2, TlvValue::Unsigned(u64::from(req.time_source))),
            ]);
            self.invoke_time_cmd(CMD_SET_UTC_TIME, &tlv)
                .await
                .map(|_| ())
        })
    }

    fn set_time_zone<'a>(
        &'a self,
        req: SetTimeZoneRequest,
    ) -> BoxServiceFuture<'a, Result<Option<SetTimeZoneResponse>, ServiceError>> {
        Box::pin(async move {
            let items: Vec<(Option<u8>, TlvValue)> = req
                .time_zone
                .into_iter()
                .map(|entry| {
                    let mut fields = vec![
                        (0, TlvValue::Signed(i64::from(entry.offset))),
                        (1, TlvValue::Unsigned(entry.valid_at_matter_us)),
                    ];
                    if let Some(name) = entry.name {
                        fields.push((2, TlvValue::Utf8(name)));
                    }
                    (None, TlvValue::Struct(fields))
                })
                .collect();
            let tlv = TlvValue::Struct(vec![(0, TlvValue::List(items))]);
            let resp = self.invoke_time_cmd(CMD_SET_TIME_ZONE, &tlv).await?;
            let dst_required = match decode_tlv(&resp.0) {
                Ok(TlvValue::Struct(fields)) => fields
                    .into_iter()
                    .find(|(tag, _)| *tag == 0)
                    .map(|(_, v)| matches!(v, TlvValue::Bool(true)))
                    .unwrap_or(true),
                _ => true,
            };
            Ok(Some(SetTimeZoneResponse {
                dst_offset_required: dst_required,
            }))
        })
    }

    fn set_dst_offset<'a>(
        &'a self,
        req: SetDstOffsetRequest,
    ) -> BoxServiceFuture<'a, Result<(), ServiceError>> {
        Box::pin(async move {
            let items: Vec<(Option<u8>, TlvValue)> = req
                .dst_offset
                .into_iter()
                .map(|entry| {
                    let until_tlv = match entry.valid_until_matter_us {
                        Some(u) => TlvValue::Unsigned(u),
                        None => TlvValue::Null,
                    };
                    (
                        None,
                        TlvValue::Struct(vec![
                            (0, TlvValue::Signed(i64::from(entry.offset))),
                            (1, TlvValue::Unsigned(entry.valid_starting_matter_us)),
                            (2, until_tlv),
                        ]),
                    )
                })
                .collect();
            let tlv = TlvValue::Struct(vec![(0, TlvValue::List(items))]);
            self.invoke_time_cmd(CMD_SET_DST_OFFSET, &tlv)
                .await
                .map(|_| ())
        })
    }
}

struct TimeSyncManagerState {
    startup_complete: bool,
    node_attributes: BTreeMap<u64, AttributesData>,
    in_flight_syncs: BTreeSet<u64>,
    last_reconnect_sync_ms: BTreeMap<u64, i64>,
    last_time_failure_sync_ms: BTreeMap<u64, i64>,
    last_sync_ms: BTreeMap<u64, i64>,
    cycle_synced_count: usize,
    total_synced_count: u64,
}

struct TimeSyncProcessorTask<C: TimeSyncConnector> {
    connector: Arc<C>,
    state: Arc<Mutex<TimeSyncManagerState>>,
    clock_ms: Arc<dyn Fn() -> i64 + Send + Sync>,
    offset_change_lookup: Arc<dyn Fn(i64) -> Option<i64> + Send + Sync>,
}

impl<C: TimeSyncConnector> TimeSyncProcessorTask<C> {
    fn now_ms(&self) -> i64 {
        (self.clock_ms)()
    }

    fn synced_recently(&self, node_id: u64, now_ms: i64) -> bool {
        let guard_ms = i64::try_from(RECENT_SYNC_GUARD.as_millis()).unwrap_or(60_000);
        let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.last_sync_ms
            .get(&node_id)
            .is_some_and(|&last| now_ms.saturating_sub(last) < guard_ms)
    }
}

impl<C: TimeSyncConnector> NodeProcessorTask for TimeSyncProcessorTask<C> {
    fn should_process(&self, node_id: u64) -> bool {
        if !self.connector.node_connected(node_id) {
            return false;
        }
        let now_ms = self.now_ms();
        let in_flight = self
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .in_flight_syncs
            .contains(&node_id);
        !in_flight && !self.synced_recently(node_id, now_ms)
    }

    fn process_node<'a>(&'a self, node_id: u64) -> BoxServiceFuture<'a, ()> {
        Box::pin(async move {
            let now_ms = self.now_ms();
            {
                let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                if st.in_flight_syncs.contains(&node_id) {
                    return;
                }
                st.in_flight_syncs.insert(node_id);
                st.last_sync_ms.insert(node_id, now_ms);
            }
            let result = self.connector.sync_time(node_id).await;
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.in_flight_syncs.remove(&node_id);
            match result {
                Ok(()) => {
                    st.cycle_synced_count += 1;
                    st.total_synced_count += 1;
                    tracing::info!(node_id, "Periodic resync: synced time on node");
                }
                Err(ServiceError::TimeNotAccepted { .. }) => {
                    tracing::info!(
                        node_id,
                        "Periodic resync: node declined the provided time (TimeNotAccepted)"
                    );
                }
                Err(err) => {
                    tracing::warn!(node_id, error = %err, "Periodic resync: failed to sync time on node");
                }
            }
        })
    }

    fn on_cycle_start(&self) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.cycle_synced_count = 0;
        if !st.startup_complete {
            st.startup_complete = true;
            tracing::info!(
                "Time sync startup window complete, immediate syncs enabled on reconnect"
            );
        }
    }

    fn next_cycle_delay(&self, _target_interval: Duration) -> Duration {
        let now_ms = self.now_ms();
        let next_change = (self.offset_change_lookup)(now_ms);
        resync_delay(now_ms, next_change)
    }
}

/// Background manager synchronizing `TimeSynchronization` (`0x0038` / `56`) across eligible nodes.
#[derive(Clone)]
pub struct TimeSyncManager<C: TimeSyncConnector> {
    enabled: bool,
    processor: NodeProcessor<TimeSyncProcessorTask<C>>,
    task: Arc<TimeSyncProcessorTask<C>>,
}

impl<C: TimeSyncConnector> std::fmt::Debug for TimeSyncManager<C> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TimeSyncManager")
            .field("enabled", &self.enabled)
            .field("processor", &self.processor.snapshot())
            .finish()
    }
}

fn default_clock_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_millis()).ok())
        .unwrap_or(0)
}

fn default_offset_change_lookup(from_ms: i64) -> Option<i64> {
    let zone = resolve_host_time_zone();
    let plan = time_zone_plan(&zone, from_ms, TimeZonePlanLimits::default());
    next_offset_change_ms(&plan, from_ms)
}

impl<C: TimeSyncConnector> TimeSyncManager<C> {
    /// Construct a new [`TimeSyncManager`].
    #[must_use]
    pub fn new(connector: Arc<C>, enabled: bool) -> Self {
        Self::with_clock_and_lookup(
            connector,
            enabled,
            Arc::new(default_clock_ms),
            Arc::new(default_offset_change_lookup),
            INTER_NODE_DELAY,
        )
    }

    /// Construct a [`TimeSyncManager`] with injectable clock, transition lookup, and inter-node delay.
    #[must_use]
    pub fn with_clock_and_lookup(
        connector: Arc<C>,
        enabled: bool,
        clock_ms: Arc<dyn Fn() -> i64 + Send + Sync>,
        offset_change_lookup: Arc<dyn Fn(i64) -> Option<i64> + Send + Sync>,
        inter_node_delay: Duration,
    ) -> Self {
        let state = Arc::new(Mutex::new(TimeSyncManagerState {
            startup_complete: false,
            node_attributes: BTreeMap::new(),
            in_flight_syncs: BTreeSet::new(),
            last_reconnect_sync_ms: BTreeMap::new(),
            last_time_failure_sync_ms: BTreeMap::new(),
            last_sync_ms: BTreeMap::new(),
            cycle_synced_count: 0,
            total_synced_count: 0,
        }));
        let task = Arc::new(TimeSyncProcessorTask {
            connector,
            state,
            clock_ms,
            offset_change_lookup,
        });
        let processor = NodeProcessor::with_inter_node_delay(
            "time-sync-resync",
            TIME_SYNC_STARTUP_BASE_DELAY,
            TIME_SYNC_RESYNC_INTERVAL,
            inter_node_delay,
            Arc::clone(&task),
        );
        Self {
            enabled,
            processor,
            task,
        }
    }

    /// Return `true` when `--enable-time-sync` is active.
    #[must_use]
    pub const fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// Mark the startup window complete so immediate reconnect/event syncs run without waiting.
    pub fn complete_startup(&self) {
        self.task
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .startup_complete = true;
    }

    /// Return `true` if the startup window has completed.
    #[must_use]
    pub fn is_startup_complete(&self) -> bool {
        self.task
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .startup_complete
    }

    /// Register a node if it exposes the `TimeSynchronization` cluster (`"0/56/1"`).
    /// During the startup window, scales the first cycle delay to `startup_delay(commissioned_node_count)`.
    /// After the startup window, triggers an immediate `SyncTrigger::Reconnect` sync.
    pub async fn register_node(&self, node_id: u64, attributes: &AttributesData) {
        if self.processor.is_closed() {
            return;
        }
        if !has_time_sync_cluster(attributes) {
            self.unregister_node(node_id);
            return;
        }
        {
            let mut st = self.task.state.lock().unwrap_or_else(|e| e.into_inner());
            st.node_attributes.insert(node_id, attributes.clone());
        }
        self.processor
            .register_node_entry(node_id, is_long_idle_time_device(attributes));

        if !self.enabled {
            return;
        }

        if self.is_startup_complete() {
            self.sync_node(node_id, SyncTrigger::Reconnect).await;
        } else if self.processor.cycle_delay_adjustable() {
            let count = self.task.connector.commissioned_node_count();
            let delay = startup_delay(count);
            self.processor.set_next_cycle_delay(delay);
        }

        self.processor.schedule_if_needed();
    }

    /// Unregister `node_id` from time synchronization tracking.
    pub fn unregister_node(&self, node_id: u64) {
        {
            let mut st = self.task.state.lock().unwrap_or_else(|e| e.into_inner());
            st.node_attributes.remove(&node_id);
            st.last_reconnect_sync_ms.remove(&node_id);
            st.last_time_failure_sync_ms.remove(&node_id);
            st.last_sync_ms.remove(&node_id);
        }
        self.processor.unregister_node_entry(node_id);
    }

    /// Handle an incoming node event, triggering `SyncTrigger::TimeFailure` if the event is
    /// on Endpoint `0`, Cluster `56` (`0x0038`), Event `3` (`timeFailure`).
    pub async fn handle_node_event(
        &self,
        node_id: u64,
        endpoint_id: u16,
        cluster_id: u32,
        event_id: u32,
    ) -> bool {
        if endpoint_id == 0
            && cluster_id == TIME_SYNC_CLUSTER_ID
            && event_id == TIME_FAILURE_EVENT_ID
        {
            self.sync_node(node_id, SyncTrigger::TimeFailure).await
        } else {
            false
        }
    }

    /// Trigger an immediate time sync for `node_id` subject to startup gating, in-flight deduplication,
    /// `RECENT_SYNC_GUARD` (for `Reconnect` only), and per-trigger cooldowns (`24h` for `Reconnect`,
    /// `1m` for `TimeFailure`). Returns `true` if a sync was executed.
    pub async fn sync_node(&self, node_id: u64, trigger: SyncTrigger) -> bool {
        if !self.enabled
            || self.processor.is_closed()
            || !self.processor.has_node(node_id)
            || !self.task.connector.node_connected(node_id)
        {
            return false;
        }
        let now_ms = self.task.now_ms();
        {
            let mut st = self.task.state.lock().unwrap_or_else(|e| e.into_inner());
            if !st.startup_complete || st.in_flight_syncs.contains(&node_id) {
                return false;
            }
            if trigger != SyncTrigger::TimeFailure {
                let guard_ms = i64::try_from(RECENT_SYNC_GUARD.as_millis()).unwrap_or(60_000);
                if st
                    .last_sync_ms
                    .get(&node_id)
                    .is_some_and(|&last| now_ms.saturating_sub(last) < guard_ms)
                {
                    return false;
                }
            }
            let (cooldown, last_stamp) = match trigger {
                SyncTrigger::TimeFailure => (
                    i64::try_from(TIME_FAILURE_SYNC_COOLDOWN.as_millis()).unwrap_or(60_000),
                    st.last_time_failure_sync_ms.get(&node_id).copied(),
                ),
                SyncTrigger::Reconnect => (
                    i64::try_from(RECONNECT_SYNC_COOLDOWN.as_millis()).unwrap_or(86_400_000),
                    st.last_reconnect_sync_ms.get(&node_id).copied(),
                ),
            };
            if last_stamp.is_some_and(|last| now_ms.saturating_sub(last) < cooldown) {
                return false;
            }
            match trigger {
                SyncTrigger::TimeFailure => {
                    st.last_time_failure_sync_ms.insert(node_id, now_ms);
                }
                SyncTrigger::Reconnect => {
                    st.last_reconnect_sync_ms.insert(node_id, now_ms);
                }
            }
            st.last_sync_ms.insert(node_id, now_ms);
            st.in_flight_syncs.insert(node_id);
        }

        let res = self.task.connector.sync_time(node_id).await;
        {
            let mut st = self.task.state.lock().unwrap_or_else(|e| e.into_inner());
            st.in_flight_syncs.remove(&node_id);
            match res {
                Ok(()) => {
                    st.total_synced_count += 1;
                    tracing::info!(node_id, ?trigger, "Synced time on node");
                }
                Err(ServiceError::TimeNotAccepted { .. }) => {
                    tracing::info!(
                        node_id,
                        ?trigger,
                        "Node declined the provided time (TimeNotAccepted)"
                    );
                }
                Err(err) => {
                    tracing::warn!(node_id, ?trigger, error = %err, "Failed to sync time on node");
                }
            }
        }
        true
    }

    /// On-demand time sync invoked directly (for example before retrying a `stuns:`/`turns:` WebRTC offer
    /// that failed with `INVALID_IN_STATE`), bypassing `--enable-time-sync` and cooldown guards.
    pub async fn sync_node_time(&self, node_id: u64) -> Result<(), ServiceError> {
        let now_ms = self.task.now_ms();
        {
            let mut st = self.task.state.lock().unwrap_or_else(|e| e.into_inner());
            st.last_sync_ms.insert(node_id, now_ms);
        }
        let res = self.task.connector.sync_time(node_id).await;
        if res.is_ok() {
            let mut st = self.task.state.lock().unwrap_or_else(|e| e.into_inner());
            st.total_synced_count += 1;
        }
        res
    }

    /// When a WebRTC `ProvideOffer` carrying `stuns:` or `turns:` URIs in `sdp_offer` fails with
    /// `INVALID_IN_STATE` (`0xCB` = `203`), push time to `node_id` once so the caller can retry `ProvideOffer`.
    /// Returns `true` if `sync_node_time` succeeded and the caller should retry.
    pub async fn sync_before_webrtc_retry(
        &self,
        node_id: u64,
        sdp_offer: &str,
        status_code: Option<u8>,
    ) -> bool {
        let is_invalid_in_state = status_code == Some(0xCB);
        if !is_invalid_in_state {
            return false;
        }
        let lower = sdp_offer.to_ascii_lowercase();
        let has_tls_ice_uri = lower.contains("stuns:") || lower.contains("turns:");
        if !has_tls_ice_uri {
            return false;
        }
        self.sync_node_time(node_id).await.is_ok()
    }

    /// Run one periodic time sync cycle immediately.
    pub async fn run_cycle(&self) -> usize {
        self.processor.run_cycle().await
    }

    /// Return the total count of successful time syncs across periodic, reactive, and on-demand runs.
    #[must_use]
    pub fn total_synced_count(&self) -> u64 {
        self.task
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .total_synced_count
    }

    /// Stop the time sync manager.
    pub async fn stop(&self) {
        self.processor.stop().await;
        let mut st = self.task.state.lock().unwrap_or_else(|e| e.into_inner());
        st.in_flight_syncs.clear();
        st.last_reconnect_sync_ms.clear();
        st.last_time_failure_sync_ms.clear();
        st.last_sync_ms.clear();
    }

    /// Capture a point-in-time [`NodeProcessorSnapshot`].
    #[must_use]
    pub fn snapshot(&self) -> NodeProcessorSnapshot {
        self.processor.snapshot()
    }
}
