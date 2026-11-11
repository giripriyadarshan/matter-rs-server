//! Multi-session `/ws` controller command dispatcher (`WebSocketControllerHandler`).

#![allow(clippy::result_large_err)]

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::sync::Semaphore;

use rs_matter_controller::admin::{
    AclAuthMode, AclEntry, AclPrivilege, AclTarget, BindingTarget, DecommissionMode,
};
use rs_matter_controller::attestation::{
    AttestationInput, AttestationPolicy, verify_device_attestation_with_report,
};
use rs_matter_controller::clusters::{AttrId, ClusterId, CmdId, EndpointId};
use rs_matter_controller::commissioning::{CommissionOptions, NetworkCredentials};
use rs_matter_controller::controller::{CommissionedNode, MatterController};
use rs_matter_controller::dcl::{CompositePaaTrustStore, DEFAULT_PAA_CACHE_TTL};
use rs_matter_controller::discovery::CommissionableTransport;
use rs_matter_controller::domain::{CommissionStage, Discriminator, IcdKey, Passcode};
use rs_matter_controller::error::{ControllerError, DiscoveryError, StorageError};
use rs_matter_controller::onboarding::OnboardingPayload;
use rs_matter_controller::ota::OtaAnnounceReason;
use rs_matter_controller::rs_matter::attest::X509DaaCert;
use rs_matter_controller::rs_matter::crypto::{PKC_PUBKEY_LEN, compute_key_identifier};
use rs_matter_controller::rs_matter::pairing::DiscoveryCapabilities;
use rs_matter_controller::rs_matter::tlv::{TlvValue, encode_tlv};
use rs_matter_controller::rs_matter::transport::network::mdns::CommissionableFilter;
use rs_matter_controller::seal::aad_node_icd_key;
use rs_matter_controller::store::{
    AttributeCachePersistencePolicy, CachedAttributeRecord, DclNetKind, IcdClientRecord,
    NodeLifecycleState, PaaCertCacheRecord,
};
use rs_matter_controller::subscription::{AttrPath, NodeConnectivity, OwnedTlv, SubscribeConfig};
use rs_matter_ws_client::{
    AllCredentialsSummary, ApiCommand, AttributePath, AttributesData, BatchedCommandItem,
    BatchedCommandResult, CameraGetCapabilitiesArgs, CameraProvideAnswerArgs,
    CameraReleaseStreamArgs, CameraStreamKind, CommandMessage, CommissionFailureReason,
    CommissionOnNetworkArgs, CommissionWithCodeArgs, CommissionableNodeData,
    CommissioningWindowResult, DataVersionFilterArg, DiagnosticsResult, ErrorResultMessage,
    EventMessage, EventName, EventPathArg, INTERVIEW_VERSION, IcdMultiAdminErrorDetails,
    IcdStateData, LogLevelResponse, MIN_SUPPORTED_SCHEMA_VERSION, MatterFabricData, MatterNodeData,
    MatterNodeEvent, OnboardingPayloadResult, OnboardingQrPayloadEntry, PingResult,
    RawCommandMessage, SCHEMA_VERSION, ServerErrorCode, ServerInfoMessage, SubscribeCommandArgs,
    SubscriptionReportData, SuccessResultMessage, ThreadCredentialSummary as WireThreadCredSummary,
    WifiCredentialSummary as WireWifiCredSummary, WsClientError, WsResultMessage,
    WsServerChannelEndpoint,
};

use crate::ble_proxy::{BleProxyHandler, BleProxyHubSnapshot};
use crate::camera::{
    AllocatedAudioStream, AllocatedSnapshotStream, AllocatedVideoStream, AudioAllocateEnvelope,
    CAMERA_AV_STREAM_MANAGEMENT_CLUSTER_ID, CameraAudioHints, CameraDeviceIo, CameraEndpointState,
    CameraEventNotification, CameraFeatures, CameraIceServer, CameraMicrophoneCapabilities,
    CameraPrivacyState, CameraRateDistortionPoint, CameraResolution, CameraResolutionTarget,
    CameraSessionReference, CameraSnapshotCapability, CameraSnapshotRequest,
    CameraStartStreamRequest, CameraStreamError, CameraStreamSessionManager, CameraTrackOption,
    CameraVideoHints, CapturedSnapshotFrame, DeviceWebRtcSession, IMAGE_CODEC_JPEG,
    STREAM_USAGE_ANALYSIS, STREAM_USAGE_LIVE_VIEW, STREAM_USAGE_RECORDING,
    SnapshotAllocateEnvelope, VIDEO_CODEC_H264, VideoAllocateEnvelope,
    WEBRTC_TRANSPORT_PROVIDER_CLUSTER_ID, WebRtcIceCandidate,
    canonical_key as camera_canonical_key,
};
use crate::codec::{
    ClusterCodecRegistry, ClusterCodecRegistrySnapshot, CodecError, compute_endpoint_parents,
    decode_wire_octet_string, determine_matter_version, get_date_as_string, is_bridge_node,
};
use crate::config::{
    ConfigStorage, ConfigStorageError, ConfigStorageSnapshot, LEGACY_DEFAULT_FABRIC_LABEL,
    MAX_FABRIC_LABEL_BYTES, parse_thread_dataset_hex, truncate_utf8_bytes,
};
use crate::legacy::{
    LegacyDataInjector, LegacyDataLoader, LegacyDataWriter, LegacyMigrationReport, LegacyServerFile,
};
use crate::ota_upload::{
    MatterSoftwareVersion, OtaUploadError, OtaUploadRegistry, OtaUploadRegistrySnapshot,
};
use crate::services::{
    BoxServiceFuture, ControllerAttributeReader, ControllerNodeTimeInvokers, CustomClusterPoller,
    NodeProcessor, NodeProcessorSnapshot, NodeProcessorTask, ServiceError, TimeSyncConnector,
    TimeSyncManager, is_long_idle_time_capable, is_long_idle_time_device, json_as_u64,
    push_node_time,
};
use crate::session::{
    CLOSE_CODE_GOING_AWAY, CLOSE_CODE_NORMAL, DEFAULT_OUTBOX_CAPACITY, SessionError,
    WebSocketSession, WebSocketSessionSnapshot, build_device_command_dedup_key_with_timeouts,
};
use crate::test_nodes::{
    TestAttributeWritePath, TestAttributeWriteStatus, TestBatchedCommandReq,
    TestNodeCommandHandler, TestNodeData, TestNodeError, TestNodeEvent, is_test_node_id,
};
use crate::thread_diag::{
    BorderRouterRegistry, DefaultThreadDiagnosticFetcher, InMemoryThreadCredentialStore,
    NetworkTopologyService, ThreadCredentialStore, ThreadDetailsPoller, ThreadDiagError,
    ThreadDiagnosticsConfig, ThreadDiagnosticsService, TopologyNodeRecord, is_link_local_address,
    serialize_batch,
};

/// Maximum Node ID allocation attempts (`5`) during `commission_with_code` / `commission_on_network`.
pub const MAX_COMMISSION_NODE_ID_ATTEMPTS: usize = 5;

/// Maximum Attribute Paths per batch (`9`) in `read_attribute`.
pub const READ_ATTRIBUTE_BATCH_SIZE: usize = 9;

/// Capacity (`25`) of the circular `MatterNodeEvent` history buffer returned by `diagnostics`.
pub const MAX_EVENT_HISTORY: usize = 25;

/// Maximum commands allowed in a single `batched_device_commands` `InvokeRequest` (`16`).
pub const MAX_PATHS_PER_INVOKE: usize = 16;

/// Fallback Matter status code (`0xCC` = `204`, `NO_COMMAND_RESPONSE`) when a batched invoke item omits a status.
pub const NO_COMMAND_RESPONSE_STATUS: u8 = 0xCC;

/// Maximum concurrent `OperationalCredentials::UpdateFabricLabel` invocations (`4`).
pub const MAX_FABRIC_LABEL_CONCURRENCY: usize = 4;

/// Default mDNS commissionable discovery scan duration in milliseconds (`3000` ms = 3 seconds).
pub const DEFAULT_DISCOVERY_SCAN_TIMEOUT_MS: u64 = 3_000;

/// Default CASE connection / subscription readiness timeout (`255000` ms = 4m15s) for `enable_auto_subscription`.
pub const DEFAULT_CASE_CONNECTION_TIMEOUT_MS: u64 = 255_000;

/// Default per-IP ping timeout in milliseconds (`10000` ms = 10 seconds).
pub const DEFAULT_PING_TIMEOUT_MS: u64 = 10_000;

/// Return `true` if `node_id` is in the Matter Group Node ID range (`0xFFFF_FFFF_FFFF_0000..=0xFFFF_FFFF_FFFF_FFFF`).
#[must_use]
pub const fn is_group_node_id(node_id: u64) -> bool {
    (node_id & 0xFFFF_FFFF_FFFF_0000) == 0xFFFF_FFFF_FFFF_0000
}

/// Return `true` when `record` belongs to a Commissioned Node migrated from the Legacy Data Store
/// rather than commissioned by this Controller.
///
/// Invariant: `LegacyDataInjector::inject_node_data` stores every migrated record with
/// `attestation_receipt: None` (`crates/rs-matter-ws-controller/src/legacy.rs:2060` at
/// `matter-rs-server@794b968`), while upstream commissioning always stores the `AttestationReceipt`
/// of its Commissioning Session in the Operational record it completes
/// (`crates/rs-matter-controller/src/commissioning.rs:1182` and `:1540` at `matter-rs@d7d3ae3`).
/// Rewrites of a stored record keep the receipt. A record whose commissioning is still running
/// (`NodeLifecycleState::Commissioning`, `commissioning.rs:904-930`) has no receipt yet either and
/// is not migrated.
fn is_migrated_node(record: &rs_matter_controller::store::CommissionedNodeRecord) -> bool {
    record.attestation_receipt.is_none()
        && !matches!(
            record.lifecycle_state,
            NodeLifecycleState::Commissioning { .. }
        )
}

/// The `interview_version` that the handler records for a version stored in a Legacy Data Store
/// node file or a migration report: a version above 65535 becomes `u16::MAX`, never the current 6,
/// so the node still reads as not interviewed at the current data model (`ADR-0003`).
fn recorded_interview_version(stored: u32) -> u16 {
    u16::try_from(stored).unwrap_or(u16::MAX)
}

/// What the Controller store answers, without awaiting, about the record of a node
/// (`WebSocketControllerHandler::stored_node_lookup_now`).
enum StoredNodeLookup {
    /// The store holds this record.
    Found(Box<rs_matter_controller::store::CommissionedNodeRecord>),
    /// The store holds no record for the node.
    Missing,
    /// The store did not answer at once, or it failed, so whether it holds the node is unknown.
    Unknown,
}

/// Static vendor ID lookup table matching CSA standard and custom vendor IDs.
#[must_use]
pub fn static_vendor_names() -> BTreeMap<u16, &'static str> {
    let mut map = BTreeMap::new();
    map.insert(0x0001, "Panasonic");
    map.insert(0x100b, "Signify Netherlands B.V.");
    map.insert(0x1021, "Legrand");
    map.insert(0x1037, "NXP Semiconductors");
    map.insert(0x1049, "Silicon Labs");
    map.insert(0x10e1, "Samsung Electronics");
    map.insert(0x1118, "Texas Instruments");
    map.insert(0x115f, "Aqara");
    map.insert(0x1168, "Tuya Smart");
    map.insert(0x117c, "IKEA of Sweden");
    map.insert(0x119c, "Nanoleaf");
    map.insert(0x120b, "Heiman");
    map.insert(0x1217, "Amazon Lab126");
    map.insert(0x122f, "Inovelli");
    map.insert(0x125d, "Neo");
    map.insert(0x130a, "Eve Systems");
    map.insert(0x130d, "ThirdReality");
    map.insert(0x1312, "Yeelight");
    map.insert(0x131b, "Espressif Systems");
    map.insert(0x1334, "TCL");
    map.insert(0x1349, "Apple Inc.");
    map.insert(0x1359, "SwitchBot");
    map.insert(0x1361, "Nordic Semiconductor");
    map.insert(0x1534, "WAGO");
    map.insert(0x6006, "Google LLC");
    map.insert(0xfff1, "Test Vendor #1");
    map.insert(0xfff2, "Test Vendor #2");
    map.insert(0xfff3, "Test Vendor #3");
    map.insert(0xfff4, "Test Vendor #4");
    map
}

/// Resolve a vendor ID to its static vendor name, if known.
#[must_use]
pub fn vendor_name_for_id(vendor_id: u16) -> Option<String> {
    static_vendor_names()
        .get(&vendor_id)
        .map(|&s| s.to_string())
}

/// Classify a [`ControllerError`] into a wire [`CommissionFailureReason`].
#[must_use]
pub fn classify_commission_failure(err: &ControllerError) -> CommissionFailureReason {
    match err {
        ControllerError::Onboarding(_) => CommissionFailureReason::InvalidPayload,
        ControllerError::Discovery(DiscoveryError::Timeout) => {
            CommissionFailureReason::NotDiscovered
        }
        ControllerError::Discovery(_) | ControllerError::Ble(_) => {
            CommissionFailureReason::NotDiscovered
        }
        ControllerError::Attestation(_) => CommissionFailureReason::AttestationRejected,
        ControllerError::Commissioning { stage, source, .. } => match stage {
            CommissionStage::Discovering => CommissionFailureReason::NotDiscovered,
            CommissionStage::EstablishingPase => {
                let msg = source.to_string().to_ascii_lowercase();
                if msg.contains("timeout") || msg.contains("timed out") {
                    CommissionFailureReason::Timeout
                } else {
                    CommissionFailureReason::PasscodeMismatch
                }
            }
            CommissionStage::VerifyingAttestation => CommissionFailureReason::AttestationRejected,
            _ => classify_commission_failure(source),
        },
        other => {
            let msg = other.to_string().to_ascii_lowercase();
            if msg.contains("passcode") || msg.contains("pase") || msg.contains("spake") {
                CommissionFailureReason::PasscodeMismatch
            } else if msg.contains("attest") || msg.contains("dac") || msg.contains("paa") {
                CommissionFailureReason::AttestationRejected
            } else if msg.contains("discover") || msg.contains("not found") {
                CommissionFailureReason::NotDiscovered
            } else if msg.contains("timeout") || msg.contains("timed out") {
                CommissionFailureReason::Timeout
            } else if msg.contains("qr") || msg.contains("manual code") || msg.contains("payload") {
                CommissionFailureReason::InvalidPayload
            } else {
                CommissionFailureReason::Other
            }
        }
    }
}

/// Pluggable runtime log-level controller backing `get_loglevel` and `set_loglevel`.
pub trait LogLevelController: Send + Sync + 'static {
    /// Return the current `(console_loglevel, file_loglevel)`.
    fn get_log_levels(&self) -> LogLevelResponse;

    /// Update `console_loglevel` and/or `file_loglevel` and return the resulting [`LogLevelResponse`].
    fn set_log_levels(
        &self,
        console_loglevel: Option<&str>,
        file_loglevel: Option<&str>,
    ) -> Result<LogLevelResponse, String>;
}

/// Normalize a settable log level string (`"fatal" | "critical" | "error" | "warning" | "warn" | "notice" | "info" | "debug" | "verbose"`)
/// into its canonical wire representation (`"critical" | "error" | "warning" | "notice" | "info" | "debug"`).
pub fn normalize_log_level_str(raw: &str) -> Result<String, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "fatal" | "critical" => Ok("critical".to_string()),
        "error" => Ok("error".to_string()),
        "warning" | "warn" => Ok("warning".to_string()),
        "notice" => Ok("notice".to_string()),
        "info" => Ok("info".to_string()),
        "debug" | "verbose" => Ok("debug".to_string()),
        other => Err(format!("Invalid log level: {other}")),
    }
}

/// Default thread-safe in-memory [`LogLevelController`].
#[derive(Debug, Clone)]
pub struct AtomicLogLevelController {
    levels: Arc<Mutex<(String, Option<String>)>>,
}

impl Default for AtomicLogLevelController {
    fn default() -> Self {
        Self::new("info", None)
    }
}

impl AtomicLogLevelController {
    /// Construct a new [`AtomicLogLevelController`] with initial console and optional file log levels.
    #[must_use]
    pub fn new(console_loglevel: impl Into<String>, file_loglevel: Option<String>) -> Self {
        let console = normalize_log_level_str(&console_loglevel.into())
            .unwrap_or_else(|_| "info".to_string());
        let file = file_loglevel.and_then(|f| normalize_log_level_str(&f).ok());
        Self {
            levels: Arc::new(Mutex::new((console, file))),
        }
    }
}

impl LogLevelController for AtomicLogLevelController {
    fn get_log_levels(&self) -> LogLevelResponse {
        let guard = self.levels.lock().unwrap_or_else(|e| e.into_inner());
        LogLevelResponse {
            console_loglevel: guard.0.clone(),
            file_loglevel: guard.1.clone(),
        }
    }

    fn set_log_levels(
        &self,
        console_loglevel: Option<&str>,
        file_loglevel: Option<&str>,
    ) -> Result<LogLevelResponse, String> {
        let new_console = match console_loglevel {
            Some(c) => Some(normalize_log_level_str(c)?),
            None => None,
        };
        let new_file = match file_loglevel {
            Some(f) => Some(normalize_log_level_str(f)?),
            None => None,
        };

        let mut guard = self.levels.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(c) = new_console {
            guard.0 = c;
        }
        if let Some(f) = new_file {
            guard.1 = Some(f);
        }
        Ok(LogLevelResponse {
            console_loglevel: guard.0.clone(),
            file_loglevel: guard.1.clone(),
        })
    }
}

/// Typed error enum for [`WebSocketControllerHandler`] command execution (`CODING_STANDARDS.md`).
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ServerCommandError {
    /// Unknown or unsupported command (`ServerErrorCode::InvalidCommand = 9`).
    #[error("Unknown command: {0}")]
    InvalidCommand(String),

    /// Invalid command arguments (`ServerErrorCode::InvalidArguments = 8`).
    #[error("{details}")]
    InvalidArguments {
        details: String,
        reason: Option<CommissionFailureReason>,
    },

    /// Node does not exist (`ServerErrorCode::NodeNotExists = 5`).
    #[error("Node {node_id} does not exist")]
    NodeNotExists { node_id: u64 },

    /// Node is not ready or connection timed out (`ServerErrorCode::NodeNotReady = 3`).
    #[error("Node {node_id} is not ready: {details}")]
    NodeNotReady { node_id: u64, details: String },

    /// Node failed operational resolution (`ServerErrorCode::NodeNotResolving = 4`).
    #[error("Node {node_id} is not resolving: {details}")]
    NodeNotResolving { node_id: u64, details: String },

    /// Node commissioning failed (`ServerErrorCode::NodeCommissionFailed = 1`).
    #[error("{details}")]
    NodeCommissionFailed {
        details: String,
        reason: CommissionFailureReason,
        status: Option<u8>,
        cluster_status: Option<u8>,
    },

    /// Node interview failed (`ServerErrorCode::NodeInterviewFailed = 2`).
    #[error("{0}")]
    NodeInterviewFailed(String),

    /// Underlying Matter stack error (`ServerErrorCode::SDKStackError = 7`).
    #[error("{details}")]
    StackError {
        details: String,
        status: Option<u8>,
        cluster_status: Option<u8>,
    },

    /// OTA update check failed (`ServerErrorCode::UpdateCheckError = 10`).
    #[error("{0}")]
    UpdateCheckError(String),

    /// OTA update execution failed (`ServerErrorCode::UpdateError = 11`).
    #[error("{0}")]
    UpdateError(String),

    /// Peer has administrators from other vendors (`ServerErrorCode::IcdMultiAdmin = 100`).
    #[error("{}", .0.message)]
    IcdMultiAdmin(IcdMultiAdminErrorDetails),

    /// OTA upload ticket reservation error (`ServerErrorCode::OtaUploadError = 101`).
    #[error("{0}")]
    OtaUpload(#[from] OtaUploadError),

    /// Camera AV Stream Management or WebRTC error (`102..=106`, `5`, `7`, `8`).
    #[error("{0}")]
    Camera(#[from] CameraStreamError),

    /// WebSocket session error.
    #[error("{0}")]
    Session(#[from] SessionError),

    /// Invalid [`WebSocketControllerSnapshot`] invariant.
    #[error("invalid WebSocketControllerSnapshot: {0}")]
    InvalidSnapshot(String),
}

impl ServerCommandError {
    /// Construct an `InvalidArguments` error without a `CommissionFailureReason`.
    #[must_use]
    pub fn invalid_args(details: impl Into<String>) -> Self {
        Self::InvalidArguments {
            details: details.into(),
            reason: None,
        }
    }

    /// Construct an `InvalidArguments` error with `CommissionFailureReason::InvalidPayload`.
    #[must_use]
    pub fn invalid_payload(details: impl Into<String>) -> Self {
        Self::InvalidArguments {
            details: details.into(),
            reason: Some(CommissionFailureReason::InvalidPayload),
        }
    }

    /// Construct a `StackError` with plain text details.
    #[must_use]
    pub fn stack_error(details: impl Into<String>) -> Self {
        Self::StackError {
            details: details.into(),
            status: None,
            cluster_status: None,
        }
    }

    /// Convert a [`ControllerError`] into a [`ServerCommandError`] for a node operation.
    #[must_use]
    pub fn from_controller_error(err: ControllerError) -> Self {
        match err {
            ControllerError::Disconnected { node_id } => Self::NodeNotExists { node_id },
            ControllerError::Protocol { status, source, .. } => Self::StackError {
                details: source.to_string(),
                status: status.map(|s| s as u8),
                cluster_status: None,
            },
            ControllerError::Discovery(e) => Self::StackError {
                details: e.to_string(),
                status: None,
                cluster_status: None,
            },
            other => Self::StackError {
                details: other.to_string(),
                status: None,
                cluster_status: None,
            },
        }
    }

    /// Convert a [`ControllerError`] into a commissioning failure [`ServerCommandError`].
    #[must_use]
    pub fn from_commission_error(err: ControllerError) -> Self {
        let reason = classify_commission_failure(&err);
        let status = match &err {
            ControllerError::Protocol { status, .. } => status.map(|s| s as u8),
            ControllerError::Commissioning { source, .. } => match source.as_ref() {
                ControllerError::Protocol { status, .. } => status.map(|s| s as u8),
                _ => None,
            },
            _ => None,
        };
        Self::NodeCommissionFailed {
            details: err.to_string(),
            reason,
            status,
            cluster_status: None,
        }
    }

    /// Convert this error into a wire [`ErrorResultMessage`] correlated with `message_id`.
    #[must_use]
    pub fn to_error_result(&self, message_id: impl Into<String>) -> ErrorResultMessage {
        let msg_id = {
            let raw = message_id.into();
            if raw.trim().is_empty() {
                "0".to_string()
            } else {
                raw
            }
        };

        match self {
            Self::InvalidCommand(msg) => ErrorResultMessage {
                message_id: msg_id,
                error_code: ServerErrorCode::InvalidCommand,
                details: Some(msg.clone()),
                status: None,
                cluster_status: None,
                reason: None,
                admin_vendor_ids: None,
                missing_clusters: None,
            },
            Self::InvalidArguments { details, reason } => ErrorResultMessage {
                message_id: msg_id,
                error_code: ServerErrorCode::InvalidArguments,
                details: Some(details.clone()),
                status: None,
                cluster_status: None,
                reason: *reason,
                admin_vendor_ids: None,
                missing_clusters: None,
            },
            Self::NodeNotExists { node_id } => ErrorResultMessage {
                message_id: msg_id,
                error_code: ServerErrorCode::NodeNotExists,
                details: Some(format!("Node {node_id} does not exist")),
                status: None,
                cluster_status: None,
                reason: None,
                admin_vendor_ids: None,
                missing_clusters: None,
            },
            Self::NodeNotReady { details, .. } => ErrorResultMessage {
                message_id: msg_id,
                error_code: ServerErrorCode::NodeNotReady,
                details: Some(details.clone()),
                status: None,
                cluster_status: None,
                reason: None,
                admin_vendor_ids: None,
                missing_clusters: None,
            },
            Self::NodeNotResolving { details, .. } => ErrorResultMessage {
                message_id: msg_id,
                error_code: ServerErrorCode::NodeNotResolving,
                details: Some(details.clone()),
                status: None,
                cluster_status: None,
                reason: None,
                admin_vendor_ids: None,
                missing_clusters: None,
            },
            Self::NodeCommissionFailed {
                details,
                reason,
                status,
                cluster_status,
            } => ErrorResultMessage {
                message_id: msg_id,
                error_code: ServerErrorCode::NodeCommissionFailed,
                details: Some(details.clone()),
                status: *status,
                cluster_status: *cluster_status,
                reason: Some(*reason),
                admin_vendor_ids: None,
                missing_clusters: None,
            },
            Self::NodeInterviewFailed(details) => ErrorResultMessage {
                message_id: msg_id,
                error_code: ServerErrorCode::NodeInterviewFailed,
                details: Some(details.clone()),
                status: None,
                cluster_status: None,
                reason: None,
                admin_vendor_ids: None,
                missing_clusters: None,
            },
            Self::StackError {
                details,
                status,
                cluster_status,
            } => ErrorResultMessage {
                message_id: msg_id,
                error_code: ServerErrorCode::SDKStackError,
                details: Some(details.clone()),
                status: *status,
                cluster_status: *cluster_status,
                reason: None,
                admin_vendor_ids: None,
                missing_clusters: None,
            },
            Self::UpdateCheckError(details) => ErrorResultMessage {
                message_id: msg_id,
                error_code: ServerErrorCode::UpdateCheckError,
                details: Some(details.clone()),
                status: None,
                cluster_status: None,
                reason: None,
                admin_vendor_ids: None,
                missing_clusters: None,
            },
            Self::UpdateError(details) => ErrorResultMessage {
                message_id: msg_id,
                error_code: ServerErrorCode::UpdateError,
                details: Some(details.clone()),
                status: None,
                cluster_status: None,
                reason: None,
                admin_vendor_ids: None,
                missing_clusters: None,
            },
            Self::IcdMultiAdmin(details) => {
                let details_json =
                    serde_json::to_string(details).unwrap_or_else(|_| details.message.clone());
                ErrorResultMessage {
                    message_id: msg_id,
                    error_code: ServerErrorCode::IcdMultiAdmin,
                    details: Some(details_json),
                    status: None,
                    cluster_status: None,
                    reason: None,
                    admin_vendor_ids: Some(details.admin_vendor_ids.clone()),
                    missing_clusters: None,
                }
            }
            Self::OtaUpload(err) => ErrorResultMessage {
                message_id: msg_id,
                error_code: ServerErrorCode::OtaUploadError,
                details: Some(err.to_string()),
                status: None,
                cluster_status: None,
                reason: None,
                admin_vendor_ids: None,
                missing_clusters: None,
            },
            Self::Camera(err) => {
                let error_code = ServerErrorCode::from_code(err.error_code())
                    .unwrap_or(ServerErrorCode::SDKStackError);
                let missing_clusters = match err {
                    CameraStreamError::NotSupported(d) => Some(d.missing_clusters.clone()),
                    _ => None,
                };
                let cluster_status = match err {
                    CameraStreamError::StackError { cluster_status, .. } => *cluster_status,
                    _ => None,
                };
                ErrorResultMessage {
                    message_id: msg_id,
                    error_code,
                    details: Some(err.details_string()),
                    status: err.status(),
                    cluster_status,
                    reason: None,
                    admin_vendor_ids: None,
                    missing_clusters,
                }
            }
            Self::Session(err) => ErrorResultMessage {
                message_id: msg_id,
                error_code: err.server_error_code(),
                details: Some(err.to_string()),
                status: None,
                cluster_status: None,
                reason: None,
                admin_vendor_ids: None,
                missing_clusters: None,
            },
            Self::InvalidSnapshot(msg) => ErrorResultMessage {
                message_id: msg_id,
                error_code: ServerErrorCode::InvalidArguments,
                details: Some(msg.clone()),
                status: None,
                cluster_status: None,
                reason: None,
                admin_vendor_ids: None,
                missing_clusters: None,
            },
        }
    }
}

impl From<CodecError> for ServerCommandError {
    fn from(err: CodecError) -> Self {
        match err.server_error_code() {
            ServerErrorCode::InvalidCommand => Self::InvalidCommand(err.to_string()),
            ServerErrorCode::InvalidArguments => Self::invalid_args(err.to_string()),
            _ => Self::stack_error(err.to_string()),
        }
    }
}

impl From<ConfigStorageError> for ServerCommandError {
    fn from(err: ConfigStorageError) -> Self {
        Self::invalid_args(err.to_string())
    }
}

impl From<TestNodeError> for ServerCommandError {
    fn from(err: TestNodeError) -> Self {
        match err {
            TestNodeError::NodeNotExists { node_id } => Self::NodeNotExists { node_id },
            TestNodeError::InvalidArguments(msg) => Self::invalid_args(msg),
            TestNodeError::StackError(msg) => Self::stack_error(msg),
        }
    }
}

impl From<WsClientError> for ServerCommandError {
    fn from(err: WsClientError) -> Self {
        match err {
            WsClientError::InvalidCommandMessage {
                error_code: ServerErrorCode::InvalidCommand,
                details,
                ..
            } => Self::InvalidCommand(details),
            WsClientError::InvalidCommandMessage { details, .. }
            | WsClientError::InvalidCommandArgs { details, .. } => Self::invalid_args(details),
            WsClientError::InvalidAttributePath(msg) => Self::invalid_args(msg),
            other => Self::invalid_args(other.to_string()),
        }
    }
}

// ============================================================================
// CameraDeviceIo Implementation Over MatterController & TestNodeCommandHandler
// ============================================================================

type EndpointWebRtcSessionsMap = BTreeMap<(u64, u16), Vec<DeviceWebRtcSession>>;

/// Default [`CameraDeviceIo`] implementation bridging [`CameraStreamSessionManager`] to
/// real [`CommissionedNode`]s and synthetic [`TestNodeCommandHandler`] nodes.
#[derive(Clone)]
pub struct ControllerCameraDeviceIo {
    controller: MatterController,
    test_nodes: TestNodeCommandHandler,
    seeded_endpoints: Arc<Mutex<BTreeMap<(u64, u16), CameraEndpointState>>>,
    webrtc_sessions: Arc<Mutex<EndpointWebRtcSessionsMap>>,
    next_stream_id: Arc<AtomicU64>,
    next_session_id: Arc<AtomicU64>,
}

impl fmt::Debug for ControllerCameraDeviceIo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ControllerCameraDeviceIo").finish()
    }
}

impl ControllerCameraDeviceIo {
    /// Construct a new [`ControllerCameraDeviceIo`].
    #[must_use]
    pub fn new(controller: MatterController, test_nodes: TestNodeCommandHandler) -> Self {
        Self {
            controller,
            test_nodes,
            seeded_endpoints: Arc::new(Mutex::new(BTreeMap::new())),
            webrtc_sessions: Arc::new(Mutex::new(BTreeMap::new())),
            next_stream_id: Arc::new(AtomicU64::new(1)),
            next_session_id: Arc::new(AtomicU64::new(1)),
        }
    }

    /// Seed or override the [`CameraEndpointState`] for `(node_id, endpoint_id)`.
    pub fn seed_camera_endpoint(&self, node_id: u64, endpoint_id: u16, state: CameraEndpointState) {
        self.seeded_endpoints
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert((node_id, endpoint_id), state);
    }

    fn default_camera_endpoint_state() -> CameraEndpointState {
        CameraEndpointState {
            features: CameraFeatures {
                audio: true,
                video: true,
                snapshot: true,
                privacy: true,
                speaker: true,
                image_control: false,
                watermark: true,
                on_screen_display: true,
                local_storage: false,
                high_dynamic_range: false,
                night_vision: false,
            },
            privacy: CameraPrivacyState::default(),
            max_concurrent_encoders: Some(2),
            max_encoded_pixel_rate: Some(1920 * 1080 * 60),
            max_network_bandwidth: Some(16_000_000),
            sensor_resolution: Some(CameraResolution {
                width: 1920,
                height: 1080,
            }),
            max_fps: Some(30),
            max_hdr_fps: None,
            min_viewport_resolution: Some(CameraResolution {
                width: 320,
                height: 240,
            }),
            rate_distortion_trade_off_points: vec![CameraRateDistortionPoint {
                codec: VIDEO_CODEC_H264,
                resolution: CameraResolution {
                    width: 1920,
                    height: 1080,
                },
                min_bit_rate: 500_000,
            }],
            snapshot_capabilities: vec![CameraSnapshotCapability {
                resolution: CameraResolution {
                    width: 1920,
                    height: 1080,
                },
                max_frame_rate: 5,
                image_codec: IMAGE_CODEC_JPEG,
                requires_encoded_pixels: false,
                requires_hardware_encoder: false,
            }],
            supported_stream_usages: vec![
                STREAM_USAGE_LIVE_VIEW,
                STREAM_USAGE_RECORDING,
                STREAM_USAGE_ANALYSIS,
            ],
            stream_usage_priorities: vec![
                STREAM_USAGE_LIVE_VIEW,
                STREAM_USAGE_RECORDING,
                STREAM_USAGE_ANALYSIS,
            ],
            allocated_video_streams: Vec::new(),
            allocated_audio_streams: Vec::new(),
            allocated_snapshot_streams: Vec::new(),
            microphone_capabilities: Some(CameraMicrophoneCapabilities {
                supported_codecs: vec![AUDIO_CODEC_OPUS],
                max_number_of_channels: 2,
                supported_sample_rates: vec![48_000, 16_000],
                supported_bit_depths: vec![16],
            }),
            two_way_talk_support: Some(2),
            webrtc_provider_cluster_revision: Some(2),
        }
    }

    async fn check_node_and_endpoint_clusters(
        &self,
        node_id: u64,
        endpoint_id: u16,
    ) -> Result<(bool, bool), CameraStreamError> {
        if self
            .seeded_endpoints
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains_key(&(node_id, endpoint_id))
        {
            return Ok((true, true));
        }

        if is_test_node_id(node_id) {
            let node = self
                .test_nodes
                .get_node(node_id)
                .map_err(|_| CameraStreamError::NodeNotExists { node_id })?;
            let server_list_key = format!("{endpoint_id}/29/1");
            let mut has_1361 = node
                .attributes
                .keys()
                .any(|k| k.starts_with(&format!("{endpoint_id}/1361/")));
            let mut has_1363 = node
                .attributes
                .keys()
                .any(|k| k.starts_with(&format!("{endpoint_id}/1363/")));
            if let Some(arr) = node
                .attributes
                .get(&server_list_key)
                .and_then(serde_json::Value::as_array)
            {
                for item in arr {
                    if let Some(cid) = json_as_u64(item) {
                        if cid == u64::from(CAMERA_AV_STREAM_MANAGEMENT_CLUSTER_ID) {
                            has_1361 = true;
                        }
                        if cid == u64::from(WEBRTC_TRANSPORT_PROVIDER_CLUSTER_ID) {
                            has_1363 = true;
                        }
                    }
                }
            }
            return Ok((has_1361, has_1363 || has_1361));
        }

        let node = self
            .controller
            .node(node_id)
            .await
            .map_err(|_| CameraStreamError::NodeNotExists { node_id })?;
        let endpoints = node
            .endpoints()
            .await
            .map_err(|_| CameraStreamError::NodeNotExists { node_id })?;
        if let Some(ep) = endpoints.iter().find(|e| e.endpoint_id == endpoint_id) {
            let has_1361 = ep
                .server_clusters
                .contains(&CAMERA_AV_STREAM_MANAGEMENT_CLUSTER_ID);
            let has_1363 = ep
                .server_clusters
                .contains(&WEBRTC_TRANSPORT_PROVIDER_CLUSTER_ID)
                || has_1361;
            if has_1361 {
                return Ok((true, has_1363));
            }
        }

        let persisted = self
            .controller
            .store()
            .list_attributes(node_id)
            .await
            .unwrap_or_default();
        let has_1361 = persisted.iter().any(|a| {
            a.endpoint_id == endpoint_id && a.cluster_id == CAMERA_AV_STREAM_MANAGEMENT_CLUSTER_ID
        });
        let has_1363 = persisted.iter().any(|a| {
            a.endpoint_id == endpoint_id && a.cluster_id == WEBRTC_TRANSPORT_PROVIDER_CLUSTER_ID
        }) || has_1361;

        Ok((has_1361, has_1363))
    }

    async fn get_or_init_camera_state(
        &self,
        node_id: u64,
        endpoint_id: u16,
    ) -> Result<Option<CameraEndpointState>, CameraStreamError> {
        let (has_1361, _) = self
            .check_node_and_endpoint_clusters(node_id, endpoint_id)
            .await?;
        if !has_1361 {
            return Ok(None);
        }
        let mut guard = self
            .seeded_endpoints
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let entry = guard
            .entry((node_id, endpoint_id))
            .or_insert_with(Self::default_camera_endpoint_state);
        Ok(Some(entry.clone()))
    }
}

impl CameraDeviceIo for ControllerCameraDeviceIo {
    fn missing_camera_clusters<'a>(
        &'a self,
        node_id: u64,
        endpoint_id: u16,
    ) -> BoxServiceFuture<'a, Result<Vec<u32>, CameraStreamError>> {
        Box::pin(async move {
            let (has_1361, has_1363) = self
                .check_node_and_endpoint_clusters(node_id, endpoint_id)
                .await?;
            let mut missing = Vec::new();
            if !has_1361 {
                missing.push(CAMERA_AV_STREAM_MANAGEMENT_CLUSTER_ID);
            }
            if !has_1363 {
                missing.push(WEBRTC_TRANSPORT_PROVIDER_CLUSTER_ID);
            }
            Ok(missing)
        })
    }

    fn read_camera_state<'a>(
        &'a self,
        node_id: u64,
        endpoint_id: u16,
    ) -> BoxServiceFuture<'a, Result<Option<CameraEndpointState>, CameraStreamError>> {
        Box::pin(async move { self.get_or_init_camera_state(node_id, endpoint_id).await })
    }

    fn read_webrtc_sessions<'a>(
        &'a self,
        node_id: u64,
        endpoint_id: u16,
    ) -> BoxServiceFuture<'a, Result<Option<Vec<DeviceWebRtcSession>>, CameraStreamError>> {
        Box::pin(async move {
            let guard = self
                .webrtc_sessions
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            Ok(Some(
                guard
                    .get(&(node_id, endpoint_id))
                    .cloned()
                    .unwrap_or_default(),
            ))
        })
    }

    fn allocate_video_stream<'a>(
        &'a self,
        node_id: u64,
        endpoint_id: u16,
        envelope: VideoAllocateEnvelope,
    ) -> BoxServiceFuture<'a, Result<u16, CameraStreamError>> {
        Box::pin(async move {
            let _camera_state = self.get_or_init_camera_state(node_id, endpoint_id).await?;
            let raw_id = self.next_stream_id.fetch_add(1, Ordering::Relaxed);
            let stream_id = u16::try_from(raw_id % 60_000).unwrap_or(1).max(1);
            let mut guard = self
                .seeded_endpoints
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if let Some(state) = guard.get_mut(&(node_id, endpoint_id)) {
                state.allocated_video_streams.push(AllocatedVideoStream {
                    video_stream_id: stream_id,
                    stream_usage: envelope.stream_usage,
                    video_codec: envelope.video_codec,
                    min_resolution: envelope.min_resolution,
                    max_resolution: envelope.max_resolution,
                    min_frame_rate: envelope.min_frame_rate,
                    max_frame_rate: envelope.max_frame_rate,
                    min_bit_rate: envelope.min_bit_rate,
                    max_bit_rate: envelope.max_bit_rate,
                    key_frame_interval: envelope.key_frame_interval,
                    reference_count: 0,
                    watermark_enabled: envelope.watermark_enabled,
                    osd_enabled: envelope.osd_enabled,
                });
            }
            Ok(stream_id)
        })
    }

    fn deallocate_video_stream<'a>(
        &'a self,
        node_id: u64,
        endpoint_id: u16,
        stream_id: u16,
    ) -> BoxServiceFuture<'a, Result<(), CameraStreamError>> {
        Box::pin(async move {
            let mut guard = self
                .seeded_endpoints
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if let Some(state) = guard.get_mut(&(node_id, endpoint_id))
                && let Some(pos) = state
                    .allocated_video_streams
                    .iter()
                    .position(|s| s.video_stream_id == stream_id)
            {
                if state.allocated_video_streams[pos].reference_count > 0 {
                    return Err(CameraStreamError::StackError {
                        message: "Video stream is in use".to_string(),
                        status: Some(crate::camera::IM_STATUS_INVALID_IN_STATE),
                        cluster_status: None,
                    });
                }
                state.allocated_video_streams.remove(pos);
            }
            Ok(())
        })
    }

    fn allocate_audio_stream<'a>(
        &'a self,
        node_id: u64,
        endpoint_id: u16,
        envelope: AudioAllocateEnvelope,
    ) -> BoxServiceFuture<'a, Result<u16, CameraStreamError>> {
        Box::pin(async move {
            let _camera_state = self.get_or_init_camera_state(node_id, endpoint_id).await?;
            let raw_id = self.next_stream_id.fetch_add(1, Ordering::Relaxed);
            let stream_id = u16::try_from(raw_id % 60_000).unwrap_or(1).max(1);
            let mut guard = self
                .seeded_endpoints
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if let Some(state) = guard.get_mut(&(node_id, endpoint_id)) {
                state.allocated_audio_streams.push(AllocatedAudioStream {
                    audio_stream_id: stream_id,
                    stream_usage: envelope.stream_usage,
                    audio_codec: envelope.audio_codec,
                    channel_count: envelope.channel_count,
                    sample_rate: envelope.sample_rate,
                    bit_rate: envelope.bit_rate,
                    bit_depth: envelope.bit_depth,
                    reference_count: 0,
                });
            }
            Ok(stream_id)
        })
    }

    fn deallocate_audio_stream<'a>(
        &'a self,
        node_id: u64,
        endpoint_id: u16,
        stream_id: u16,
    ) -> BoxServiceFuture<'a, Result<(), CameraStreamError>> {
        Box::pin(async move {
            let mut guard = self
                .seeded_endpoints
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if let Some(state) = guard.get_mut(&(node_id, endpoint_id))
                && let Some(pos) = state
                    .allocated_audio_streams
                    .iter()
                    .position(|s| s.audio_stream_id == stream_id)
            {
                if state.allocated_audio_streams[pos].reference_count > 0 {
                    return Err(CameraStreamError::StackError {
                        message: "Audio stream is in use".to_string(),
                        status: Some(crate::camera::IM_STATUS_INVALID_IN_STATE),
                        cluster_status: None,
                    });
                }
                state.allocated_audio_streams.remove(pos);
            }
            Ok(())
        })
    }

    fn allocate_snapshot_stream<'a>(
        &'a self,
        node_id: u64,
        endpoint_id: u16,
        envelope: SnapshotAllocateEnvelope,
    ) -> BoxServiceFuture<'a, Result<u16, CameraStreamError>> {
        Box::pin(async move {
            let _camera_state = self.get_or_init_camera_state(node_id, endpoint_id).await?;
            let raw_id = self.next_stream_id.fetch_add(1, Ordering::Relaxed);
            let stream_id = u16::try_from(raw_id % 60_000).unwrap_or(1).max(1);
            let mut guard = self
                .seeded_endpoints
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if let Some(state) = guard.get_mut(&(node_id, endpoint_id)) {
                state
                    .allocated_snapshot_streams
                    .push(AllocatedSnapshotStream {
                        snapshot_stream_id: stream_id,
                        image_codec: envelope.image_codec,
                        frame_rate: envelope.max_frame_rate,
                        min_resolution: envelope.min_resolution,
                        max_resolution: envelope.max_resolution,
                        quality: envelope.quality,
                        reference_count: 0,
                        encoded_pixels: false,
                        hardware_encoder: false,
                        watermark_enabled: envelope.watermark_enabled,
                        osd_enabled: envelope.osd_enabled,
                    });
            }
            Ok(stream_id)
        })
    }

    fn deallocate_snapshot_stream<'a>(
        &'a self,
        node_id: u64,
        endpoint_id: u16,
        stream_id: u16,
    ) -> BoxServiceFuture<'a, Result<(), CameraStreamError>> {
        Box::pin(async move {
            let mut guard = self
                .seeded_endpoints
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if let Some(state) = guard.get_mut(&(node_id, endpoint_id))
                && let Some(pos) = state
                    .allocated_snapshot_streams
                    .iter()
                    .position(|s| s.snapshot_stream_id == stream_id)
            {
                if state.allocated_snapshot_streams[pos].reference_count > 0 {
                    return Err(CameraStreamError::StackError {
                        message: "Snapshot stream is in use".to_string(),
                        status: Some(crate::camera::IM_STATUS_INVALID_IN_STATE),
                        cluster_status: None,
                    });
                }
                state.allocated_snapshot_streams.remove(pos);
            }
            Ok(())
        })
    }

    fn capture_snapshot<'a>(
        &'a self,
        node_id: u64,
        endpoint_id: u16,
        _stream_id: u16,
        requested_resolution: CameraResolution,
    ) -> BoxServiceFuture<'a, Result<CapturedSnapshotFrame, CameraStreamError>> {
        Box::pin(async move {
            let _camera_state = self.get_or_init_camera_state(node_id, endpoint_id).await?;
            Ok(CapturedSnapshotFrame {
                data: vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, 0xFF, 0xD9],
                image_codec: IMAGE_CODEC_JPEG,
                resolution: requested_resolution,
            })
        })
    }

    fn invoke_webrtc_provider<'a>(
        &'a self,
        node_id: u64,
        endpoint_id: u16,
        command_name: &'a str,
        fields: serde_json::Map<String, serde_json::Value>,
    ) -> BoxServiceFuture<'a, Result<serde_json::Value, CameraStreamError>> {
        Box::pin(async move {
            let (has_1361, has_1363) = self
                .check_node_and_endpoint_clusters(node_id, endpoint_id)
                .await?;
            if !has_1361 && !has_1363 {
                return Err(CameraStreamError::NotSupported(
                    crate::camera::CameraNotSupportedErrorDetails {
                        message: "Endpoint does not support camera streaming".to_string(),
                        missing_clusters: vec![WEBRTC_TRANSPORT_PROVIDER_CLUSTER_ID],
                    },
                ));
            }

            match command_name {
                "ProvideOffer" | "SolicitOffer" => {
                    let existing_id = fields
                        .get("webRtcSessionId")
                        .and_then(json_as_u64)
                        .and_then(|v| u16::try_from(v).ok());
                    let session_id = match existing_id {
                        Some(id) => id,
                        None => {
                            let raw = self.next_session_id.fetch_add(1, Ordering::Relaxed);
                            u16::try_from(raw % 60_000).unwrap_or(1).max(1)
                        }
                    };
                    let usage = fields
                        .get("streamUsage")
                        .and_then(json_as_u64)
                        .and_then(|v| u8::try_from(v).ok())
                        .unwrap_or(STREAM_USAGE_LIVE_VIEW);
                    let mut video_ids = Vec::new();
                    if let Some(vid) = fields
                        .get("videoStreamId")
                        .and_then(json_as_u64)
                        .and_then(|v| u16::try_from(v).ok())
                    {
                        video_ids.push(vid);
                    } else if let Some(arr) = fields
                        .get("videoStreams")
                        .and_then(serde_json::Value::as_array)
                    {
                        for v in arr {
                            if let Some(id) = json_as_u64(v).and_then(|u| u16::try_from(u).ok()) {
                                video_ids.push(id);
                            }
                        }
                    }
                    let mut audio_ids = Vec::new();
                    if let Some(aid) = fields
                        .get("audioStreamId")
                        .and_then(json_as_u64)
                        .and_then(|v| u16::try_from(v).ok())
                    {
                        audio_ids.push(aid);
                    } else if let Some(arr) = fields
                        .get("audioStreams")
                        .and_then(serde_json::Value::as_array)
                    {
                        for a in arr {
                            if let Some(id) = json_as_u64(a).and_then(|u| u16::try_from(u).ok()) {
                                audio_ids.push(id);
                            }
                        }
                    }

                    let controller_node_id = self.controller.identity().controller_node_id().get();
                    {
                        let mut sess_guard = self
                            .webrtc_sessions
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        let list = sess_guard.entry((node_id, endpoint_id)).or_default();
                        list.retain(|s| s.webrtc_session_id != session_id);
                        list.push(DeviceWebRtcSession {
                            webrtc_session_id: session_id,
                            peer_node_id: controller_node_id,
                            peer_endpoint_id: 1,
                            stream_usage: usage,
                            video_stream_ids: video_ids.clone(),
                            audio_stream_ids: audio_ids.clone(),
                            established_by_this_server: true,
                        });
                    }

                    Ok(serde_json::json!({
                        "webRtcSessionId": session_id,
                        "webRTCSessionID": session_id,
                        "videoStreamId": video_ids.first().copied(),
                        "videoStreamID": video_ids.first().copied(),
                        "audioStreamId": audio_ids.first().copied(),
                        "audioStreamID": audio_ids.first().copied(),
                    }))
                }
                "EndSession" => {
                    let session_id = fields
                        .get("webRtcSessionId")
                        .and_then(json_as_u64)
                        .and_then(|v| u16::try_from(v).ok())
                        .unwrap_or(0);
                    let mut sess_guard = self
                        .webrtc_sessions
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    if let Some(list) = sess_guard.get_mut(&(node_id, endpoint_id))
                        && let Some(pos) =
                            list.iter().position(|s| s.webrtc_session_id == session_id)
                    {
                        list.remove(pos);
                        return Ok(serde_json::Value::Null);
                    }
                    Err(CameraStreamError::StackError {
                        message: "WebRTC session not found".to_string(),
                        status: Some(crate::camera::IM_STATUS_NOT_FOUND),
                        cluster_status: None,
                    })
                }
                "ProvideAnswer" | "ProvideIceCandidates" => Ok(serde_json::Value::Null),
                other => Err(CameraStreamError::InvalidArguments(format!(
                    "Unsupported WebRTC provider command: {other}"
                ))),
            }
        })
    }
}

struct ControllerTimeSyncConnector {
    controller: MatterController,
}

impl TimeSyncConnector for ControllerTimeSyncConnector {
    fn sync_time<'a>(&'a self, node_id: u64) -> BoxServiceFuture<'a, Result<(), ServiceError>> {
        Box::pin(async move {
            let invokers = ControllerNodeTimeInvokers::new(self.controller.clone(), node_id, false);
            let attrs = AttributesData::new();
            let now_ms = SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .ok()
                .and_then(|d| i64::try_from(d.as_millis()).ok())
                .unwrap_or(0);
            push_node_time(&invokers, &attrs, now_ms, "UTC").await
        })
    }

    fn node_connected(&self, node_id: u64) -> bool {
        self.controller
            .node_diagnostic_snapshot(node_id)
            .map(|snap| snap.case_session_active || snap.subscription.is_some())
            .unwrap_or(false)
    }

    fn commissioned_node_count(&self) -> usize {
        self.controller
            .attribute_cache()
            .snapshot()
            .hydrated_nodes
            .len()
    }
}

use crate::camera::AUDIO_CODEC_OPUS;

// ============================================================================
// Diagnostic Snapshot (`WebSocketControllerSnapshot`)
// ============================================================================

/// Point-in-time diagnostic snapshot of [`WebSocketControllerHandler`] (`ADR-0002`, `CODING_STANDARDS.md`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    try_from = "RawWebSocketControllerSnapshot",
    into = "RawWebSocketControllerSnapshot"
)]
pub struct WebSocketControllerSnapshot {
    pub active_session_count: usize,
    pub auto_subscription_enabled: bool,
    pub ota_enabled: bool,
    pub bluetooth_enabled: bool,
    pub ble_proxy_enabled: bool,
    pub test_node_count: usize,
    pub pending_node_updated_count: usize,
    pub event_history_len: usize,
    pub border_router_count: usize,
    pub active_camera_sessions: usize,
    pub custom_cluster_poller: Option<NodeProcessorSnapshot>,
    pub time_sync: Option<NodeProcessorSnapshot>,
    pub thread_details_poller: Option<NodeProcessorSnapshot>,
    pub config_storage: ConfigStorageSnapshot,
    pub codec_registry: ClusterCodecRegistrySnapshot,
    pub ble_proxy: Option<BleProxyHubSnapshot>,
    pub ota_uploads: Option<OtaUploadRegistrySnapshot>,
    pub sessions: Vec<WebSocketSessionSnapshot>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawWebSocketControllerSnapshot {
    active_session_count: usize,
    auto_subscription_enabled: bool,
    #[serde(default)]
    ota_enabled: bool,
    #[serde(default)]
    bluetooth_enabled: bool,
    #[serde(default)]
    ble_proxy_enabled: bool,
    test_node_count: usize,
    pending_node_updated_count: usize,
    #[serde(default)]
    event_history_len: usize,
    #[serde(default)]
    border_router_count: usize,
    #[serde(default)]
    active_camera_sessions: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    custom_cluster_poller: Option<NodeProcessorSnapshot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    time_sync: Option<NodeProcessorSnapshot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    thread_details_poller: Option<NodeProcessorSnapshot>,
    config_storage: ConfigStorageSnapshot,
    codec_registry: ClusterCodecRegistrySnapshot,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ble_proxy: Option<BleProxyHubSnapshot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ota_uploads: Option<OtaUploadRegistrySnapshot>,
    sessions: Vec<WebSocketSessionSnapshot>,
}

impl WebSocketControllerSnapshot {
    /// Validate structural invariants on [`WebSocketControllerSnapshot`] (`CODING_STANDARDS.md` Section 3).
    pub fn validate(&self) -> Result<(), ServerCommandError> {
        if self.active_session_count != self.sessions.len() {
            return Err(ServerCommandError::InvalidSnapshot(format!(
                "WebSocketControllerSnapshot active_session_count ({}) != sessions.len() ({})",
                self.active_session_count,
                self.sessions.len()
            )));
        }
        if self.event_history_len > MAX_EVENT_HISTORY {
            return Err(ServerCommandError::InvalidSnapshot(format!(
                "WebSocketControllerSnapshot event_history_len ({}) exceeds MAX_EVENT_HISTORY ({})",
                self.event_history_len, MAX_EVENT_HISTORY
            )));
        }
        self.config_storage
            .validate()
            .map_err(|e| ServerCommandError::InvalidSnapshot(e.to_string()))?;
        self.codec_registry
            .validate()
            .map_err(|e| ServerCommandError::InvalidSnapshot(e.to_string()))?;
        if let Some(ref p) = self.custom_cluster_poller {
            p.validate()
                .map_err(|e| ServerCommandError::InvalidSnapshot(e.to_string()))?;
        }
        if let Some(ref ts) = self.time_sync {
            ts.validate()
                .map_err(|e| ServerCommandError::InvalidSnapshot(e.to_string()))?;
        }
        if let Some(ref td) = self.thread_details_poller {
            td.validate()
                .map_err(|e| ServerCommandError::InvalidSnapshot(e.to_string()))?;
        }
        if let Some(ref bp) = self.ble_proxy {
            bp.validate()
                .map_err(|e| ServerCommandError::InvalidSnapshot(e.to_string()))?;
        }
        if let Some(ref ota) = self.ota_uploads {
            ota.validate()
                .map_err(|e| ServerCommandError::InvalidSnapshot(e.to_string()))?;
        }
        for s in &self.sessions {
            s.validate()
                .map_err(|e| ServerCommandError::InvalidSnapshot(e.to_string()))?;
        }
        Ok(())
    }
}

impl TryFrom<RawWebSocketControllerSnapshot> for WebSocketControllerSnapshot {
    type Error = ServerCommandError;

    fn try_from(raw: RawWebSocketControllerSnapshot) -> Result<Self, Self::Error> {
        let snap = Self {
            active_session_count: raw.active_session_count,
            auto_subscription_enabled: raw.auto_subscription_enabled,
            ota_enabled: raw.ota_enabled,
            bluetooth_enabled: raw.bluetooth_enabled,
            ble_proxy_enabled: raw.ble_proxy_enabled,
            test_node_count: raw.test_node_count,
            pending_node_updated_count: raw.pending_node_updated_count,
            event_history_len: raw.event_history_len,
            border_router_count: raw.border_router_count,
            active_camera_sessions: raw.active_camera_sessions,
            custom_cluster_poller: raw.custom_cluster_poller,
            time_sync: raw.time_sync,
            thread_details_poller: raw.thread_details_poller,
            config_storage: raw.config_storage,
            codec_registry: raw.codec_registry,
            ble_proxy: raw.ble_proxy,
            ota_uploads: raw.ota_uploads,
            sessions: raw.sessions,
        };
        snap.validate()?;
        Ok(snap)
    }
}

impl From<WebSocketControllerSnapshot> for RawWebSocketControllerSnapshot {
    fn from(snap: WebSocketControllerSnapshot) -> Self {
        Self {
            active_session_count: snap.active_session_count,
            auto_subscription_enabled: snap.auto_subscription_enabled,
            ota_enabled: snap.ota_enabled,
            bluetooth_enabled: snap.bluetooth_enabled,
            ble_proxy_enabled: snap.ble_proxy_enabled,
            test_node_count: snap.test_node_count,
            pending_node_updated_count: snap.pending_node_updated_count,
            event_history_len: snap.event_history_len,
            border_router_count: snap.border_router_count,
            active_camera_sessions: snap.active_camera_sessions,
            custom_cluster_poller: snap.custom_cluster_poller,
            time_sync: snap.time_sync,
            thread_details_poller: snap.thread_details_poller,
            config_storage: snap.config_storage,
            codec_registry: snap.codec_registry,
            ble_proxy: snap.ble_proxy,
            ota_uploads: snap.ota_uploads,
            sessions: snap.sessions,
        }
    }
}

/// Configuration options for [`WebSocketControllerHandler`].
#[derive(Debug, Clone)]
pub struct WebSocketControllerConfig {
    /// Server and SDK banner string in `ServerInfoMessage.sdk_version`.
    pub sdk_version: String,
    /// Whether automatic node subscriptions are enabled (`false` when `--disable-auto-subscription` is passed).
    pub auto_subscription_enabled: bool,
    /// Whether OTA firmware updates and uploads are enabled (`false` when `--disable-ota` is passed).
    pub ota_enabled: bool,
    /// Whether a local Bluetooth adapter is enabled (`--bluetooth-adapter`).
    pub bluetooth_enabled: bool,
    /// Whether `/ble` WebSocket BLE Proxy mode is enabled (`--ble-proxy`).
    pub ble_proxy_enabled: bool,
    /// Whether `--default-fabric-label` was explicitly passed on the CLI at startup, locking out
    /// WebSocket `set_default_fabric_label` calls.
    pub fabric_label_cli_locked: bool,
    /// Whether `--enable-time-sync` is active.
    pub time_sync_enabled: bool,
    /// Whether `--disable-thread-diagnostics` is false.
    pub thread_diagnostics_enabled: bool,
    /// OpenThread Border Router REST probe port used by `ThreadDiagnosticsService`
    /// (`--thread-rest-probe-port` / `THREAD_REST_PROBE_PORT`, default `8081`).
    pub thread_rest_probe_port: u16,
    /// Poll interval for `CustomClusterPoller` (`60..=86400` seconds).
    pub custom_cluster_poll_interval: Duration,
    /// Discovery scan duration for `discover_commissionable_nodes` (default `3 seconds`).
    pub discovery_scan_timeout: Duration,
    /// CASE connection timeout for `enable_auto_subscription` (default `255 seconds` = 4m15s).
    pub case_connection_timeout: Duration,
}

impl Default for WebSocketControllerConfig {
    fn default() -> Self {
        let ver = env!("CARGO_PKG_VERSION");
        Self {
            sdk_version: format!("matter-server/{ver} (rs-matter-controller/{ver})"),
            auto_subscription_enabled: true,
            ota_enabled: true,
            bluetooth_enabled: false,
            ble_proxy_enabled: false,
            fabric_label_cli_locked: false,
            time_sync_enabled: false,
            thread_diagnostics_enabled: true,
            thread_rest_probe_port: crate::thread_diag::DEFAULT_REST_PROBE_PORT,
            custom_cluster_poll_interval: Duration::from_secs(60),
            discovery_scan_timeout: Duration::from_millis(DEFAULT_DISCOVERY_SCAN_TIMEOUT_MS),
            case_connection_timeout: Duration::from_millis(DEFAULT_CASE_CONNECTION_TIMEOUT_MS),
        }
    }
}

/// A warning that the `/ws` node builders log once per node and handler, which is once per node
/// and process in production (ticket 41).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum NodeDataWarning {
    /// A recorded `interview_version` above `MAX_INTERVIEW_VERSION`, served as
    /// `UNKNOWN_INTERVIEW_VERSION`.
    UnknownInterviewVersion,
    /// A `MatterNodeData` that breaks an invariant, so `/ws` leaves the node out.
    NodeLeftOut,
}

struct HandlerMutableState {
    sessions: BTreeMap<String, Arc<WebSocketSession>>,
    fabric_label_owner: Option<String>,
    last_interview_dates: BTreeMap<u64, String>,
    node_interview_versions: BTreeMap<u64, u16>,
    nodes_requiring_reinterview: BTreeSet<u64>,
    event_history: VecDeque<MatterNodeEvent>,
    auto_subscribed_nodes: BTreeSet<u64>,
    updating_nodes: BTreeSet<u64>,
    vendor_overrides: BTreeMap<u16, String>,
    /// The warnings that the `/ws` node builders have logged, per node (ticket 41).
    node_data_warnings: BTreeSet<(u64, NodeDataWarning)>,
}

struct ReinterviewNodeProcessorTask {
    controller: MatterController,
    state: Arc<Mutex<HandlerMutableState>>,
    handler: Mutex<std::sync::Weak<WebSocketControllerHandler>>,
}

impl NodeProcessorTask for ReinterviewNodeProcessorTask {
    fn should_process(&self, node_id: u64) -> bool {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .nodes_requiring_reinterview
            .contains(&node_id)
    }

    fn process_node<'a>(&'a self, node_id: u64) -> BoxServiceFuture<'a, ()> {
        Box::pin(async move {
            let maybe_handler = self
                .handler
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .upgrade();
            if let Some(handler) = maybe_handler {
                handler
                    .cmd_interview_node(&serde_json::json!({ "node_id": node_id }))
                    .await
                    .ok();
            } else if let Ok(node) = self.controller.node(node_id).await
                && node.read_paths(&[AttrPath::wildcard()]).await.is_ok()
            {
                let now_str = get_date_as_string(SystemTime::now());
                let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                st.last_interview_dates.insert(node_id, now_str);
                st.node_interview_versions
                    .insert(node_id, INTERVIEW_VERSION);
                st.nodes_requiring_reinterview.remove(&node_id);
            }
        })
    }
}

/// Multi-session `/ws` controller command dispatcher implementing all 44 `APICommands`
/// (plus supported aliases) and coordinating `MatterController`, `ClusterCodecRegistry`,
/// `ConfigStorage`, `OtaUploadRegistry`, `BleProxyHandler`, `TestNodeCommandHandler`,
/// `ThreadDiagnosticsService`, `NetworkTopologyService`, and `CameraStreamSessionManager`.
pub struct WebSocketControllerHandler {
    controller: MatterController,
    config: WebSocketControllerConfig,
    config_storage: ConfigStorage,
    codec: Arc<ClusterCodecRegistry>,
    test_nodes: TestNodeCommandHandler,
    ota_uploads: OtaUploadRegistry,
    ble_proxy: Option<BleProxyHandler>,
    border_routers: BorderRouterRegistry,
    thread_credentials: Arc<InMemoryThreadCredentialStore>,
    thread_diagnostics:
        ThreadDiagnosticsService<InMemoryThreadCredentialStore, DefaultThreadDiagnosticFetcher>,
    network_topology: NetworkTopologyService,
    attr_reader: Arc<ControllerAttributeReader>,
    custom_cluster_poller: Option<CustomClusterPoller<ControllerAttributeReader>>,
    time_sync: TimeSyncManager<ControllerTimeSyncConnector>,
    thread_details_poller: Option<ThreadDetailsPoller<ControllerAttributeReader>>,
    reinterview_processor: NodeProcessor<ReinterviewNodeProcessorTask>,
    camera_io: Arc<ControllerCameraDeviceIo>,
    camera_manager: CameraStreamSessionManager<ControllerCameraDeviceIo>,
    log_controller: Arc<dyn LogLevelController>,
    legacy_data_writer: Mutex<Option<LegacyDataWriter>>,
    fabric_label_sem: Arc<Semaphore>,
    shutting_down: Arc<AtomicBool>,
    next_session_seq: Arc<AtomicU64>,
    state: Arc<Mutex<HandlerMutableState>>,
    /// The connectivity watcher that keeps every Commissioned Node's `available` (ticket 30).
    availability_watcher: crate::node_availability::NodeAvailabilityWatcher,
    /// The `node_updated` debounce and its flush task (ticket 43).
    node_updates: crate::node_updates::NodeUpdates,
}

impl fmt::Debug for WebSocketControllerHandler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> fmt::Result {
        let snap = self.diagnostic_snapshot();
        f.debug_struct("WebSocketControllerHandler")
            .field("active_session_count", &snap.active_session_count)
            .field("auto_subscription_enabled", &snap.auto_subscription_enabled)
            .field("test_node_count", &snap.test_node_count)
            .finish()
    }
}

pub use crate::node_availability::{
    RECONNECT_ATTEMPTS_KEEPING_AVAILABILITY, next_node_availability,
};

/// The handler's side of the connectivity watcher (ticket 30).
impl crate::node_availability::NodeAvailabilityHost for WebSocketControllerHandler {
    fn controller(&self) -> &MatterController {
        &self.controller
    }

    async fn node_updated(
        &self,
        node_id: u64,
        available: bool,
    ) -> Result<Option<EventMessage>, String> {
        let Some(mut node_data) = self
            .served_node_data(node_id)
            .await
            .map_err(|e| e.to_string())?
        else {
            return Ok(None);
        };
        node_data.available = available;
        EventMessage::node_updated(&node_data)
            .map(Some)
            .map_err(|e| e.to_string())
    }

    fn for_each_session(&self, deliver: &mut dyn FnMut(&WebSocketSession)) {
        let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        for session in st.sessions.values() {
            deliver(session);
        }
    }
}

impl WebSocketControllerHandler {
    /// The `MatterNodeData` that `/ws` serves for `node_id` now, or `None` when ticket 41 leaves
    /// the node out of `/ws` because its data breaks an invariant, which it has already logged once
    /// per node and process. The connectivity watcher and the `node_updated` debounce build their
    /// frames through it.
    async fn served_node_data(
        &self,
        node_id: u64,
    ) -> Result<Option<MatterNodeData>, ServerCommandError> {
        match self.build_commissioned_node_data(node_id).await {
            Ok(node_data) => Ok(Some(node_data)),
            Err(_) if self.node_left_out(node_id) => Ok(None),
            Err(error) => Err(error),
        }
    }
}

pub use crate::node_updates::{
    NODE_UPDATED_FLUSH_INTERVAL_MS, NodeUpdatedDebounce, is_node_structure_attribute,
    next_node_updated_due_ms, retain_parts_list_endpoints,
};

/// The handler's side of the `node_updated` debounce (ticket 43).
impl crate::node_updates::NodeUpdatesHost for WebSocketControllerHandler {
    fn node_updates(&self) -> &crate::node_updates::NodeUpdates {
        &self.node_updates
    }

    async fn node_data(&self, node_id: u64) -> Result<Option<MatterNodeData>, ServerCommandError> {
        match self.served_node_data(node_id).await {
            // Removed in the meantime, which `node_removed` announces.
            Err(ServerCommandError::NodeNotExists { .. }) => Ok(None),
            served => served,
        }
    }

    async fn commissioned_node_ids(&self) -> Vec<u64> {
        self.controller
            .nodes()
            .await
            .map(|nodes| nodes.iter().map(CommissionedNode::id).collect())
            .unwrap_or_default()
    }

    fn deliver(&self, event: &EventMessage) {
        for session in self.active_sessions() {
            session.deliver_event(event).ok();
        }
    }
}

impl WebSocketControllerHandler {
    /// Construct a new [`WebSocketControllerHandler`].
    #[must_use]
    pub fn new(
        controller: MatterController,
        config_storage: ConfigStorage,
        ota_uploads: OtaUploadRegistry,
        ble_proxy: Option<BleProxyHandler>,
        config: WebSocketControllerConfig,
    ) -> Arc<Self> {
        let codec = Arc::new(ClusterCodecRegistry::new());
        let test_nodes = TestNodeCommandHandler::new();
        let border_routers = BorderRouterRegistry::new();
        let thread_credentials = Arc::new(InMemoryThreadCredentialStore::new());

        // Seed the default Thread dataset into `thread_credentials`; an unreadable one only skips this.
        match config_storage.get_thread_dataset(None) {
            Ok(Some(ds_hex)) => {
                if let Ok(meta) = parse_thread_dataset_hex(&ds_hex)
                    && let Some(ref xp_hex) = meta.ext_pan_id
                    && let Ok(bytes) = hex::decode(xp_hex)
                    && let Ok(arr) = <[u8; 8]>::try_from(bytes.as_slice())
                {
                    thread_credentials.register_bootstrapped_dataset(arr, ds_hex);
                }
            }
            Ok(None) => {}
            Err(err) => {
                tracing::error!(
                    config_path = %config_storage.config_path().display(),
                    error = %err,
                    "skipping the startup Thread credential bootstrap: the default Thread dataset cannot be read"
                );
            }
        }

        let td_config = ThreadDiagnosticsConfig {
            enabled: config.thread_diagnostics_enabled,
            rest_probe_port: config.thread_rest_probe_port,
            ..ThreadDiagnosticsConfig::default()
        };
        let thread_diagnostics = ThreadDiagnosticsService::new(
            td_config,
            border_routers.clone(),
            Arc::clone(&thread_credentials),
            Arc::new(DefaultThreadDiagnosticFetcher),
        );
        let network_topology = NetworkTopologyService::new(border_routers.clone());

        let attr_reader = Arc::new(ControllerAttributeReader::new(controller.clone()));
        let custom_cluster_poller = config.auto_subscription_enabled.then(|| {
            CustomClusterPoller::new(
                Arc::clone(&attr_reader),
                config.custom_cluster_poll_interval,
            )
        });
        let time_sync_connector = Arc::new(ControllerTimeSyncConnector {
            controller: controller.clone(),
        });
        let time_sync = TimeSyncManager::new(
            time_sync_connector,
            config.time_sync_enabled && config.auto_subscription_enabled,
        );
        let thread_details_poller = (config.thread_diagnostics_enabled
            && config.auto_subscription_enabled)
            .then(|| ThreadDetailsPoller::new(Arc::clone(&attr_reader)));

        let camera_io = Arc::new(ControllerCameraDeviceIo::new(
            controller.clone(),
            test_nodes.clone(),
        ));
        let camera_manager = CameraStreamSessionManager::new(Arc::clone(&camera_io));

        let state = Arc::new(Mutex::new(HandlerMutableState {
            sessions: BTreeMap::new(),
            fabric_label_owner: None,
            last_interview_dates: BTreeMap::new(),
            node_interview_versions: BTreeMap::new(),
            nodes_requiring_reinterview: BTreeSet::new(),
            event_history: VecDeque::with_capacity(MAX_EVENT_HISTORY),
            auto_subscribed_nodes: BTreeSet::new(),
            updating_nodes: BTreeSet::new(),
            vendor_overrides: BTreeMap::new(),
            node_data_warnings: BTreeSet::new(),
        }));
        let reinterview_task = Arc::new(ReinterviewNodeProcessorTask {
            controller: controller.clone(),
            state: Arc::clone(&state),
            handler: Mutex::new(std::sync::Weak::new()),
        });
        let reinterview_processor = NodeProcessor::new(
            "legacy_reinterview",
            Duration::from_secs(30),
            Duration::from_secs(60),
            Arc::clone(&reinterview_task),
        );

        let handler = Arc::new(Self {
            controller,
            config,
            config_storage,
            codec,
            test_nodes,
            ota_uploads,
            ble_proxy,
            border_routers,
            thread_credentials,
            thread_diagnostics,
            network_topology,
            attr_reader,
            custom_cluster_poller,
            time_sync,
            thread_details_poller,
            reinterview_processor,
            camera_io,
            camera_manager,
            log_controller: Arc::new(AtomicLogLevelController::default()),
            legacy_data_writer: Mutex::new(None),
            fabric_label_sem: Arc::new(Semaphore::new(MAX_FABRIC_LABEL_CONCURRENCY)),
            shutting_down: Arc::new(AtomicBool::new(false)),
            next_session_seq: Arc::new(AtomicU64::new(1)),
            state,
            availability_watcher: crate::node_availability::NodeAvailabilityWatcher::new(),
            node_updates: crate::node_updates::NodeUpdates::new(),
        });

        *reinterview_task
            .handler
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Arc::downgrade(&handler);

        handler.seed_legacy_migration_from_storage_path();
        handler.spawn_event_bridges();
        handler
    }

    /// Replace the [`LogLevelController`] used by `get_loglevel` and `set_loglevel`.
    pub fn set_log_level_controller(&mut self, controller: Arc<dyn LogLevelController>) {
        self.log_controller = controller;
    }

    /// Attach a [`LegacyDataWriter`] so node additions (`commission_with_code`,
    /// `commission_on_network`, `set_node_id`), removals (`remove_node`), and interviews
    /// (`interview_node` and queued re-interviews) are synchronized back to
    /// `<storage_path>/<compressed_fabric_id>.json` (`ADR-0003`).
    pub fn set_legacy_data_writer(&self, writer: LegacyDataWriter) {
        *self
            .legacy_data_writer
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(writer);
        let is_empty = self
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .node_interview_versions
            .is_empty();
        if is_empty {
            self.seed_legacy_migration_from_storage_path();
        }
    }

    /// Apply a first-start [`LegacyMigrationReport`], preserving each migrated node's
    /// `interview_version` and scheduling the nodes that the report selects for re-interview with
    /// [`LegacyDataInjector::requires_reinterview`] (`ADR-0003`).
    pub fn apply_legacy_migration(&self, report: &LegacyMigrationReport) {
        {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            for (&node_id, &raw_ver) in &report.node_interview_versions {
                let ver = recorded_interview_version(raw_ver);
                st.node_interview_versions.insert(node_id, ver);
                if report.nodes_requiring_reinterview.contains(&node_id) {
                    st.nodes_requiring_reinterview.insert(node_id);
                } else {
                    st.nodes_requiring_reinterview.remove(&node_id);
                }
            }
            for &node_id in &report.nodes_requiring_reinterview {
                st.nodes_requiring_reinterview.insert(node_id);
                st.node_interview_versions.entry(node_id).or_insert(0);
            }
        }

        for node_id in self.nodes_requiring_reinterview() {
            self.reinterview_processor
                .register_node_entry(node_id, false);
        }
        if self.config.auto_subscription_enabled {
            self.reinterview_processor.schedule_if_needed();
        }
    }

    /// Seed `interview_version` values, and the `last_interview` of migrated nodes, from a parsed
    /// [`LegacyServerFile`], and queue for re-interview each node that `node_requires_reinterview`
    /// selects (`ADR-0003`). Only nodes that the Controller store holds are seeded: a node that
    /// `--write-legacy-data false` kept in the node file after `remove_node` could only fail its
    /// re-interview with `NodeNotExists`.
    pub fn seed_from_legacy_server_file(&self, server_file: &LegacyServerFile) {
        let stored_nodes: Vec<_> = LegacyDataInjector::node_interview_versions(server_file)
            .into_iter()
            .filter_map(
                |(node_id, raw_ver)| match self.stored_node_lookup_now(node_id) {
                    StoredNodeLookup::Found(record) => Some((node_id, raw_ver, Some(*record))),
                    StoredNodeLookup::Missing => None,
                    StoredNodeLookup::Unknown => Some((node_id, raw_ver, None)),
                },
            )
            .collect();
        // A version or date recorded earlier in this process, such as after a re-interview, wins.
        // `LegacyDataWriter` records the date of each interview in the node file, so a migrated
        // node is served that date when it is later than `last_seen_at`, which migration set
        // from it.
        let versions: Vec<(u64, u32)> = {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            stored_nodes
                .into_iter()
                .map(|(node_id, raw_ver, record)| {
                    let recorded = st.node_interview_versions.get(&node_id).copied();
                    st.node_interview_versions
                        .entry(node_id)
                        .or_insert_with(|| recorded_interview_version(raw_ver));
                    if let Some(record) = record.filter(is_migrated_node)
                        && let Some(interviewed_at) = server_file
                            .nodes
                            .get(&node_id.to_string())
                            .map(|n| n.last_interview_time())
                        && interviewed_at > record.last_seen_at.unwrap_or(record.commissioned_at)
                    {
                        st.last_interview_dates
                            .entry(node_id)
                            .or_insert_with(|| get_date_as_string(interviewed_at));
                    }
                    (node_id, recorded.map_or(raw_ver, u32::from))
                })
                .collect()
        };
        let requires_reinterview: Vec<u64> = versions
            .into_iter()
            .filter(|&(node_id, interview_version)| {
                let node_file_has_attributes = server_file
                    .nodes
                    .get(&node_id.to_string())
                    .is_some_and(|n| !n.attributes.is_empty());
                self.node_requires_reinterview(node_id, interview_version, node_file_has_attributes)
            })
            .map(|(node_id, _)| node_id)
            .collect();
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .nodes_requiring_reinterview
            .extend(requires_reinterview.iter().copied());

        for node_id in requires_reinterview {
            let is_lit = server_file
                .nodes
                .get(&node_id.to_string())
                .is_some_and(|n| is_long_idle_time_device(&n.attributes));
            self.reinterview_processor
                .register_node_entry(node_id, is_lit);
        }
        if self.config.auto_subscription_enabled {
            self.reinterview_processor.schedule_if_needed();
        }
    }

    /// python-matter-server's re-interview rule ([`LegacyDataInjector::requires_reinterview`]) for
    /// `node_id`: a stored `interview_version` other than 6, or a migrated node that holds no
    /// attributes, neither in its node file entry nor in the Attribute Cache. A node that this
    /// Controller commissioned keeps BasicInformation and its Endpoint Tree as records, and
    /// `LegacyDataWriter` writes it back with `attributes: {}`, so only its version counts.
    fn node_requires_reinterview(
        &self,
        node_id: u64,
        interview_version: u32,
        node_file_has_attributes: bool,
    ) -> bool {
        let has_attributes = node_file_has_attributes
            || self
                .controller
                .attribute_cache()
                .cached_attribute_count_for_node(node_id)
                > 0
            || !self
                .stored_node_record_now(node_id)
                .as_ref()
                .is_some_and(is_migrated_node);
        LegacyDataInjector::requires_reinterview(interview_version, has_attributes)
    }

    /// Read the record of `node_id` from the Controller store without awaiting, as
    /// `AttributeCache::ensure_hydrated_sync` does: upstream's stores answer at once. `None` when
    /// the store holds no record for it or cannot answer at once.
    fn stored_node_record_now(
        &self,
        node_id: u64,
    ) -> Option<rs_matter_controller::store::CommissionedNodeRecord> {
        match self.stored_node_lookup_now(node_id) {
            StoredNodeLookup::Found(record) => Some(*record),
            StoredNodeLookup::Missing | StoredNodeLookup::Unknown => None,
        }
    }

    /// Ask the Controller store for the record of `node_id` without awaiting, polling its answer
    /// once, as `AttributeCache::ensure_hydrated_sync` does: upstream's stores answer at once.
    fn stored_node_lookup_now(&self, node_id: u64) -> StoredNodeLookup {
        let mut lookup = self.controller.store().get_node(node_id);
        let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
        match lookup.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Ok(Some(record))) => StoredNodeLookup::Found(Box::new(record)),
            std::task::Poll::Ready(Ok(None)) => StoredNodeLookup::Missing,
            std::task::Poll::Ready(Err(_)) | std::task::Poll::Pending => StoredNodeLookup::Unknown,
        }
    }

    fn seed_legacy_migration_from_storage_path(&self) {
        let Some(storage_path) = self
            .config_storage
            .config_path()
            .parent()
            .and_then(std::path::Path::parent)
        else {
            return;
        };
        let identity = self.controller.identity();
        let loader = LegacyDataLoader::new(
            storage_path,
            identity.admin_vendor_id(),
            identity.fabric_id().get(),
        );
        if let Ok(Some((server_file, _))) =
            loader.load_server_file_by_compressed_fabric_id(identity.compressed_fabric_id())
        {
            self.seed_from_legacy_server_file(&server_file);
            return;
        }
        if let Ok(Some(server_file)) = loader.load_server_id_file(self.config_storage.server_id()) {
            self.seed_from_legacy_server_file(&server_file);
        }
    }

    /// Record `interview_version` for `node_id` and queue it for re-interview when
    /// `node_requires_reinterview` selects it (`ADR-0003`).
    pub fn queue_node_reinterview(&self, node_id: u64, interview_version: u16) {
        let requires_reinterview =
            self.node_requires_reinterview(node_id, u32::from(interview_version), false);
        {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.node_interview_versions
                .insert(node_id, interview_version);
            if requires_reinterview {
                st.nodes_requiring_reinterview.insert(node_id);
            } else {
                st.nodes_requiring_reinterview.remove(&node_id);
            }
        }
        if requires_reinterview {
            self.reinterview_processor
                .register_node_entry(node_id, false);
            if self.config.auto_subscription_enabled {
                self.reinterview_processor.schedule_if_needed();
            }
        } else {
            self.reinterview_processor.unregister_node_entry(node_id);
        }
    }

    /// Return the deterministic sorted list of `node_id`s currently flagged and queued for re-interview.
    #[must_use]
    pub fn nodes_requiring_reinterview(&self) -> Vec<u64> {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .nodes_requiring_reinterview
            .iter()
            .copied()
            .collect()
    }

    /// Return the current `interview_version` for `node_id` (preserving a migrated node's
    /// original `interview_version` until it is re-interviewed, or [`INTERVIEW_VERSION`] = `6`).
    #[must_use]
    pub fn node_interview_version(&self, node_id: u64) -> u16 {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .node_interview_versions
            .get(&node_id)
            .copied()
            .unwrap_or(INTERVIEW_VERSION)
    }

    /// Capture a point-in-time [`NodeProcessorSnapshot`] of the legacy re-interview processor.
    #[must_use]
    pub fn reinterview_processor_snapshot(&self) -> NodeProcessorSnapshot {
        self.reinterview_processor.snapshot()
    }

    /// Execute one immediate re-interview processing cycle for all nodes queued for re-interview
    /// (`ADR-0003`).
    pub async fn run_pending_reinterviews(&self) -> usize {
        self.reinterview_processor.run_cycle().await
    }

    /// Return the attached [`LegacyDataWriter`], if any.
    #[must_use]
    pub fn legacy_data_writer(&self) -> Option<LegacyDataWriter> {
        self.legacy_data_writer
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Record a commissioned `node_id` in [`ConfigStorage`] and queue its addition to the
    /// attached [`LegacyDataWriter`], if present.
    pub fn set_node_id(&self, node_id: u64) {
        let next = node_id
            .saturating_add(1)
            .min(rs_matter_controller::domain::MAX_OPERATIONAL_NODE_ID);
        self.config_storage.advance_next_node_id(next).ok();
        if let Some(writer) = self.legacy_data_writer() {
            let now_str = get_date_as_string(SystemTime::now());
            writer.queue_addition(node_id, now_str);
        }
    }

    /// Return a reference to the underlying [`MatterController`].
    #[must_use]
    pub const fn controller(&self) -> &MatterController {
        &self.controller
    }

    /// Return a reference to the [`ClusterCodecRegistry`].
    #[must_use]
    pub const fn codec(&self) -> &Arc<ClusterCodecRegistry> {
        &self.codec
    }

    /// Return a reference to [`ConfigStorage`].
    #[must_use]
    pub const fn config_storage(&self) -> &ConfigStorage {
        &self.config_storage
    }

    /// Return a reference to [`TestNodeCommandHandler`].
    #[must_use]
    pub const fn test_nodes(&self) -> &TestNodeCommandHandler {
        &self.test_nodes
    }

    /// Return a reference to [`OtaUploadRegistry`].
    #[must_use]
    pub const fn ota_uploads(&self) -> &OtaUploadRegistry {
        &self.ota_uploads
    }

    /// Return a reference to the [`ControllerCameraDeviceIo`] adapter.
    #[must_use]
    pub const fn camera_io(&self) -> &Arc<ControllerCameraDeviceIo> {
        &self.camera_io
    }

    /// Return a reference to [`CameraStreamSessionManager`].
    #[must_use]
    pub const fn camera_manager(&self) -> &CameraStreamSessionManager<ControllerCameraDeviceIo> {
        &self.camera_manager
    }

    /// Return a reference to [`BorderRouterRegistry`].
    #[must_use]
    pub const fn border_routers(&self) -> &BorderRouterRegistry {
        &self.border_routers
    }

    /// Return a reference to [`ThreadDiagnosticsService`].
    #[must_use]
    pub const fn thread_diagnostics(
        &self,
    ) -> &ThreadDiagnosticsService<InMemoryThreadCredentialStore, DefaultThreadDiagnosticFetcher>
    {
        &self.thread_diagnostics
    }

    /// Return a reference to [`NetworkTopologyService`].
    #[must_use]
    pub const fn network_topology(&self) -> &NetworkTopologyService {
        &self.network_topology
    }

    /// Register or override a DCL vendor name entry for `get_vendor_names`.
    pub fn register_vendor_name(&self, vendor_id: u16, vendor_name: impl Into<String>) {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .vendor_overrides
            .insert(vendor_id, vendor_name.into());
    }

    /// Record a [`MatterNodeEvent`] in the 25-entry circular `event_history` buffer and broadcast
    /// `EventName::NodeEvent` to all listening sessions.
    pub fn record_and_broadcast_node_event(&self, node_event: MatterNodeEvent) {
        {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if st.event_history.len() >= MAX_EVENT_HISTORY {
                st.event_history.pop_front();
            }
            st.event_history.push_back(node_event.clone());
        }
        if let Ok(data) = serde_json::to_value(&node_event)
            && let Ok(ev) = EventMessage::try_new(EventName::NodeEvent, data)
        {
            self.broadcast_event(&ev);
        }
    }

    fn spawn_event_bridges(self: &Arc<Self>) {
        let Ok(rt) = tokio::runtime::Handle::try_current() else {
            return;
        };

        // 1. Bridge TestNodeCommandHandler events
        let mut test_rx = self.test_nodes.subscribe_events();
        let weak_this = Arc::downgrade(self);
        rt.spawn(async move {
            while let Ok(ev) = test_rx.recv().await {
                let Some(this) = weak_this.upgrade() else {
                    break;
                };
                this.network_topology
                    .update_test_nodes(this.test_nodes.topology_records());
                match ev {
                    TestNodeEvent::NodeAdded(tn) => {
                        if let Ok(node_data) = this.served_test_node_data(tn)
                            && let Ok(msg) = EventMessage::node_added(&node_data)
                        {
                            this.broadcast_event(&msg);
                        }
                    }
                    TestNodeEvent::NodeUpdated(tn) => {
                        if let Ok(node_data) = this.served_test_node_data(tn)
                            && let Ok(msg) = EventMessage::node_updated(&node_data)
                        {
                            this.broadcast_event(&msg);
                        }
                    }
                    TestNodeEvent::AttributeUpdated((nid, path_str, val)) => {
                        if let Ok(path) = AttributePath::parse_concrete(&path_str)
                            && let Ok(msg) = EventMessage::attribute_updated(nid, &path, val)
                        {
                            this.broadcast_event(&msg);
                        }
                    }
                    TestNodeEvent::NodeRemoved(nid) => {
                        let msg = EventMessage::node_removed(nid);
                        this.broadcast_event(&msg);
                    }
                }
            }
        });

        // 2. Bridge CameraStreamSessionManager events
        let mut cam_rx = self.camera_manager.subscribe_events();
        let weak_cam = Arc::downgrade(self);
        rt.spawn(async move {
            while let Ok(cam_ev) = cam_rx.recv().await {
                let Some(this) = weak_cam.upgrade() else {
                    break;
                };
                let maybe_msg = match cam_ev {
                    CameraEventNotification::WebRtcCallback(cb) => serde_json::to_value(cb)
                        .ok()
                        .and_then(|d| EventMessage::try_new(EventName::WebrtcCallback, d).ok()),
                    CameraEventNotification::CameraSessionEnded(ended) => {
                        serde_json::to_value(ended).ok().and_then(|d| {
                            EventMessage::try_new(EventName::CameraSessionEnded, d).ok()
                        })
                    }
                    CameraEventNotification::CameraStreamEvicted(evicted) => {
                        serde_json::to_value(evicted).ok().and_then(|d| {
                            EventMessage::try_new(EventName::CameraStreamEvicted, d).ok()
                        })
                    }
                };
                if let Some(msg) = maybe_msg {
                    this.broadcast_event(&msg);
                }
            }
        });

        // 3. Bridge ThreadDiagnosticsService batches
        let mut td_rx = self.thread_diagnostics.subscribe_batches();
        let weak_td = Arc::downgrade(self);
        rt.spawn(async move {
            while let Ok(batch) = td_rx.recv().await {
                let Some(this) = weak_td.upgrade() else {
                    break;
                };
                let ttl = this.thread_diagnostics.remaining_ttl(&batch);
                let wire = serialize_batch(&batch, ttl);
                if let Ok(data) = serde_json::to_value(wire)
                    && let Ok(msg) =
                        EventMessage::try_new(EventName::ThreadDiagnosticsUpdated, data)
                {
                    this.broadcast_event(&msg);
                }
            }
        });

        // 4. Bridge NetworkTopologyService updates
        let mut topo_rx = self.network_topology.subscribe();
        let weak_topo = Arc::downgrade(self);
        rt.spawn(async move {
            while let Ok(topology) = topo_rx.recv().await {
                let Some(this) = weak_topo.upgrade() else {
                    break;
                };
                if let Ok(data) = serde_json::to_value(topology)
                    && let Ok(msg) = EventMessage::try_new(EventName::NetworkTopologyUpdated, data)
                {
                    this.broadcast_event(&msg);
                }
            }
        });

        // 5. Bridge AttributeCache attribute updates and event records. Each attribute update also
        //    drives the `node_updated` debounce before its `attribute_updated` goes out, and a
        //    missed update makes every Commissioned Node resync (ticket 43).
        let mut attr_rx = self.controller.attribute_cache().subscribe_attributes();
        let weak_attr = Arc::downgrade(self);
        rt.spawn(async move {
            if let Some(this) = weak_attr.upgrade() {
                this.node_updates.seed(this.as_ref()).await;
            }
            loop {
                let update = match attr_rx.recv().await {
                    Ok(update) => update,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                        let Some(this) = weak_attr.upgrade() else {
                            break;
                        };
                        tracing::warn!(
                            skipped,
                            "the AttributeCache bridge missed {skipped} attribute updates; every Commissioned Node gets a debounced node_updated so that clients resync"
                        );
                        this.node_updates.resync(this.as_ref()).await;
                        continue;
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                };
                let Some(this) = weak_attr.upgrade() else {
                    break;
                };
                let path =
                    AttributePath::new(update.endpoint_id, update.cluster_id, update.attr_id);
                let json_val = this
                    .codec
                    .decode_attribute_owned_tlv_to_json(
                        update.cluster_id,
                        update.attr_id,
                        &update.value_tlv,
                    )
                    .unwrap_or(serde_json::Value::Null);
                this.node_updates
                    .observe(this.as_ref(), &update, &path, &json_val)
                    .await;
                if let Ok(msg) =
                    EventMessage::attribute_updated(update.node_id, &path, json_val.clone())
                {
                    this.broadcast_event(&msg);
                }
                this.network_topology
                    .notify_attribute_changed(update.cluster_id);

                // Also deliver to any active raw subscriptions matching this path
                this.forward_to_raw_subscriptions(update.node_id, &path, json_val);
            }
        });

        let mut evt_rx = self.controller.attribute_cache().subscribe_events();
        let weak_evt = Arc::downgrade(self);
        rt.spawn(async move {
            while let Ok(evt_rec) = evt_rx.recv().await {
                let Some(this) = weak_evt.upgrade() else {
                    break;
                };
                let decoded_data = this
                    .codec
                    .decode_event_owned_tlv_to_json(
                        evt_rec.cluster_id,
                        evt_rec.event_id,
                        &evt_rec.payload_tlv,
                    )
                    .unwrap_or(serde_json::Value::Null);
                let node_event = MatterNodeEvent {
                    node_id: evt_rec.node_id,
                    endpoint_id: evt_rec.endpoint_id,
                    cluster_id: evt_rec.cluster_id,
                    event_id: evt_rec.event_id,
                    event_number: evt_rec.event_number,
                    priority: evt_rec.priority,
                    timestamp: evt_rec.timestamp_epoch_ms,
                    timestamp_type: 1,
                    data: decoded_data,
                };
                this.record_and_broadcast_node_event(node_event);
                this.time_sync
                    .handle_node_event(
                        evt_rec.node_id,
                        evt_rec.endpoint_id,
                        evt_rec.cluster_id,
                        evt_rec.event_id,
                    )
                    .await;
            }
        });

        // 6. Bridge Node Subscription connectivity to `available` and `node_updated` (ticket 30)
        self.availability_watcher.start(&rt, self);

        // 7. Send every debounced `node_updated` that falls due (ticket 43)
        self.node_updates.start(&rt, self);
    }

    fn forward_to_raw_subscriptions(
        &self,
        node_id: u64,
        concrete_path: &AttributePath,
        value: serde_json::Value,
    ) {
        let Some(ep) = concrete_path.endpoint_id() else {
            return;
        };
        let Some(cl) = concrete_path.cluster_id() else {
            return;
        };
        let Some(at) = concrete_path.attribute_id() else {
            return;
        };
        let sessions = self.active_sessions();
        for session in sessions {
            for raw_sub in session.raw_subscriptions() {
                if raw_sub.node_id != node_id {
                    continue;
                }
                if raw_sub
                    .attribute_paths
                    .iter()
                    .any(|p| p.matches(ep, cl, at))
                {
                    let mut attrs = AttributesData::new();
                    attrs.insert(concrete_path.as_str().to_string(), value.clone());
                    let report = SubscriptionReportData {
                        node_id,
                        subscription_id: raw_sub.subscription_id,
                        attributes: attrs,
                        events: Vec::new(),
                        attribute_status: None,
                        event_status: None,
                        data_versions: None,
                    };
                    session.deliver_or_hold_subscription_report(report).ok();
                }
            }
        }
    }

    // ========================================================================
    // Session Registration, Greeting, and Broadcast Helpers
    // ========================================================================

    /// Construct the current [`ServerInfoMessage`] from controller identity and [`ConfigStorage`].
    #[must_use]
    pub fn build_server_info(&self) -> ServerInfoMessage {
        let identity = self.controller.identity();
        let wifi_set = self.config_storage.wifi_credentials_set();
        let wifi_ssid = if wifi_set {
            self.config_storage.wifi_ssid()
        } else {
            None
        };
        let thread_set = self.config_storage.thread_credentials_set();
        ServerInfoMessage {
            fabric_id: identity.fabric_id().get(),
            compressed_fabric_id: identity.compressed_fabric_id(),
            fabric_index: identity.fab_idx().get(),
            schema_version: SCHEMA_VERSION,
            min_supported_schema_version: MIN_SUPPORTED_SCHEMA_VERSION,
            sdk_version: self.config.sdk_version.clone(),
            wifi_credentials_set: wifi_set,
            wifi_ssid,
            thread_credentials_set: thread_set,
            bluetooth_enabled: self.config.bluetooth_enabled || self.config.ble_proxy_enabled,
            ble_proxy_enabled: self.config.ble_proxy_enabled,
            controller_node_id: Some(identity.controller_node_id().get()),
        }
    }

    /// Open and register a new [`WebSocketSession`] (immediately sending the `ServerInfoMessage`
    /// greeting via `send_reliable`, or closing with `1001` if the server is shutting down).
    pub fn open_session(
        &self,
        peer_addr: impl Into<String>,
    ) -> Result<Arc<WebSocketSession>, ServerCommandError> {
        let seq = self.next_session_seq.fetch_add(1, Ordering::Relaxed);
        let session_id = format!("ws-session-{seq}");
        self.open_session_with_id(session_id, peer_addr, DEFAULT_OUTBOX_CAPACITY)
    }

    /// Open and register a new [`WebSocketSession`] with an explicit `session_id` and `outbox_capacity`.
    pub fn open_session_with_id(
        &self,
        session_id: impl Into<String>,
        peer_addr: impl Into<String>,
        outbox_capacity: usize,
    ) -> Result<Arc<WebSocketSession>, ServerCommandError> {
        let greeting = self.build_server_info();
        let session = Arc::new(WebSocketSession::with_config(
            session_id,
            peer_addr,
            &greeting,
            outbox_capacity,
            Arc::new(|| {
                SystemTime::now()
                    .duration_since(SystemTime::UNIX_EPOCH)
                    .ok()
                    .and_then(|d| u64::try_from(d.as_millis()).ok())
                    .unwrap_or(0)
            }),
        )?);

        if self.shutting_down.load(Ordering::Relaxed) {
            session.close(CLOSE_CODE_GOING_AWAY, "server shutting down");
            return Ok(session);
        }

        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .sessions
            .insert(session.session_id().to_string(), Arc::clone(&session));
        Ok(session)
    }

    /// Attach an in-memory [`WsServerChannelEndpoint`] (from [`rs_matter_ws_client::WsClientTransport::channel`])
    /// to a newly opened [`WebSocketSession`] and spawn the bidirectional read/write pump.
    pub fn attach_channel_endpoint(
        self: &Arc<Self>,
        peer_addr: impl Into<String>,
        mut endpoint: WsServerChannelEndpoint,
    ) -> Result<Arc<WebSocketSession>, ServerCommandError> {
        let session = self.open_session(peer_addr)?;
        let out_session = Arc::clone(&session);
        let handler_clone = Arc::clone(self);
        let in_session = Arc::clone(&session);

        tokio::spawn(async move {
            loop {
                tokio::select! {
                    maybe_out = out_session.recv_text() => {
                        let Some(text) = maybe_out else {
                            break;
                        };
                        if endpoint.send_text(text).await.is_err() {
                            break;
                        }
                    }
                    maybe_in = endpoint.recv_text() => {
                        let Some(raw_cmd) = maybe_in else {
                            break;
                        };
                        let h = Arc::clone(&handler_clone);
                        let s = Arc::clone(&in_session);
                        tokio::spawn(async move {
                            h.handle_raw_message(&s, &raw_cmd).await.ok();
                        });
                    }
                }
            }
            handler_clone.disconnect_session(in_session.session_id());
        });

        Ok(session)
    }

    /// Disconnect and unregister a [`WebSocketSession`] by `session_id`, cleaning up its owned
    /// raw subscriptions and releasing `#fabricLabelOwner` if held.
    pub fn disconnect_session(&self, session_id: &str) {
        let removed = {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if st.fabric_label_owner.as_deref() == Some(session_id) {
                st.fabric_label_owner = None;
            }
            st.sessions.remove(session_id)
        };
        if let Some(session) = removed {
            session.close(CLOSE_CODE_NORMAL, "session disconnected");
        }
    }

    /// Return all currently registered [`WebSocketSession`]s.
    #[must_use]
    pub fn active_sessions(&self) -> Vec<Arc<WebSocketSession>> {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .sessions
            .values()
            .cloned()
            .collect()
    }

    /// Broadcast an [`EventMessage`] to all eligible active [`WebSocketSession`]s through the
    /// `node_updated` debounce, which records what each node's frames send and lets a
    /// `node_updated` sent here at once take over the node's pending one, with `endpoint_added`
    /// after it (ticket 43).
    pub fn broadcast_event(&self, event: &EventMessage) {
        self.node_updates.broadcast(self, event);
    }

    /// Broadcast `server_info_updated` with the current [`ServerInfoMessage`] to all active sessions.
    pub fn broadcast_server_info_updated(&self) {
        let info = self.build_server_info();
        if let Ok(event) = EventMessage::server_info_updated(&info) {
            self.broadcast_event(&event);
        }
    }

    /// Mark Commissioned Node `node_id` for a debounced `node_updated` at `now_ms` on the
    /// handler's clock (ticket 43): milliseconds since the handler was built, monotonic. A test
    /// seam over an explicit `now`: the AttributeCache bridge marks a node itself when a report
    /// changes its structure or BasicInformation, so tests mark at `u64::MAX / 2`, which the flush
    /// task never reaches, to keep a node pending.
    pub fn schedule_node_updated_at(&self, node_id: u64, now_ms: u64) {
        self.node_updates.schedule_at(node_id, now_ms);
    }

    /// Send every debounced `node_updated` due at or before `now_ms` on the handler's clock, as
    /// the handler's flush task does every `NODE_UPDATED_FLUSH_INTERVAL_MS` until the handler is
    /// dropped or [`Self::shutdown_all_sessions`] runs, and return how many were sent (ticket 43).
    /// Each node's `MatterNodeData` is built now; `endpoint_removed` for any endpoint that clients
    /// hold and it no longer serves goes first, then its `node_updated`, then `endpoint_added` for
    /// every endpoint that it serves and clients did not hold. A test seam over an explicit `now`:
    /// tests flush with `u64::MAX`.
    pub async fn flush_due_node_updates_at(&self, now_ms: u64) -> usize {
        self.node_updates.flush_due(self, now_ms).await
    }

    /// Broadcast `server_shutdown` and close all active [`WebSocketSession`]s.
    pub fn shutdown_all_sessions(&self) {
        self.shutting_down.store(true, Ordering::Relaxed);
        self.availability_watcher.stop();
        self.node_updates.stop();
        let shutdown_ev = EventMessage::server_shutdown();
        let sessions = {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.fabric_label_owner = None;
            let list: Vec<Arc<WebSocketSession>> = st.sessions.values().cloned().collect();
            st.sessions.clear();
            list
        };
        for session in sessions {
            session.deliver_event(&shutdown_ev).ok();
            session.close(CLOSE_CODE_GOING_AWAY, "server shutting down");
        }
    }

    /// Capture a deterministic point-in-time [`WebSocketControllerSnapshot`] (`CODING_STANDARDS.md`).
    #[must_use]
    pub fn diagnostic_snapshot(&self) -> WebSocketControllerSnapshot {
        let sessions_list = self.active_sessions();
        let mut session_snapshots: Vec<WebSocketSessionSnapshot> =
            sessions_list.iter().map(|s| s.snapshot()).collect();
        session_snapshots.sort_by(|a, b| a.session_id.cmp(&b.session_id));

        let pending_node_updated_count = self.node_updates.pending_count();

        let event_history_len = self
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .event_history
            .len();

        let config_storage_snap = self
            .config_storage
            .diagnostic_snapshot()
            .unwrap_or_else(|_| ConfigStorageSnapshot {
                server_id: self.config_storage.server_id().to_string(),
                config_path: self.config_storage.config_path().to_path_buf(),
                fabric_label: self.config_storage.fabric_label(),
                fabric_label_locked: self.config_storage.fabric_label_locked(),
                next_node_id: self.config_storage.next_node_id(),
                wifi_credentials_set: self.config_storage.wifi_credentials_set(),
                wifi_ssid: self.config_storage.wifi_ssid(),
                thread_credentials_set: self.config_storage.thread_credentials_set(),
                named_wifi_ids: Vec::new(),
                named_thread_ids: Vec::new(),
                peer_settings_repaired_for: Vec::new(),
            });

        WebSocketControllerSnapshot {
            active_session_count: session_snapshots.len(),
            auto_subscription_enabled: self.config.auto_subscription_enabled,
            ota_enabled: self.config.ota_enabled,
            bluetooth_enabled: self.config.bluetooth_enabled,
            ble_proxy_enabled: self.config.ble_proxy_enabled,
            test_node_count: self.test_nodes.node_count(),
            pending_node_updated_count,
            event_history_len,
            border_router_count: self.border_routers.list().len(),
            active_camera_sessions: self.camera_manager.active_session_count(),
            custom_cluster_poller: self
                .custom_cluster_poller
                .as_ref()
                .map(CustomClusterPoller::snapshot),
            time_sync: Some(self.time_sync.snapshot()),
            thread_details_poller: self
                .thread_details_poller
                .as_ref()
                .map(ThreadDetailsPoller::snapshot),
            config_storage: config_storage_snap,
            codec_registry: self.codec.diagnostic_snapshot(),
            ble_proxy: self
                .ble_proxy
                .as_ref()
                .map(BleProxyHandler::diagnostic_snapshot),
            ota_uploads: Some(self.ota_uploads.diagnostic_snapshot()),
            sessions: session_snapshots,
        }
    }

    // ========================================================================
    // Inbound Raw JSON & Typed `CommandMessage` Dispatch
    // ========================================================================

    /// Parse a raw inbound JSON text frame, dispatch the command on `session`, and enqueue the
    /// resulting [`WsResultMessage`] via `session.send_reliable`.
    pub async fn handle_raw_message(
        &self,
        session: &Arc<WebSocketSession>,
        raw_text: &str,
    ) -> Result<WsResultMessage, SessionError> {
        session.record_inbound_activity();

        let raw_val: serde_json::Value = match serde_json::from_str(raw_text) {
            Ok(v) => v,
            Err(e) => {
                let err = ErrorResultMessage {
                    message_id: "0".to_string(),
                    error_code: ServerErrorCode::InvalidArguments,
                    details: Some(format!("Invalid JSON command message: {e}")),
                    status: None,
                    cluster_status: None,
                    reason: None,
                    admin_vendor_ids: None,
                    missing_clusters: None,
                };
                let res = WsResultMessage::Error(err);
                session.send_result_message(&res)?;
                return Ok(res);
            }
        };

        let fallback_msg_id = raw_val
            .get("message_id")
            .and_then(serde_json::Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("0")
            .to_string();

        let raw_cmd: RawCommandMessage = match serde_json::from_value(raw_val) {
            Ok(r) => r,
            Err(e) => {
                let err = ErrorResultMessage {
                    message_id: fallback_msg_id,
                    error_code: ServerErrorCode::InvalidArguments,
                    details: Some(e.to_string()),
                    status: None,
                    cluster_status: None,
                    reason: None,
                    admin_vendor_ids: None,
                    missing_clusters: None,
                };
                let res = WsResultMessage::Error(err);
                session.send_result_message(&res)?;
                return Ok(res);
            }
        };

        let cmd = match CommandMessage::try_from(raw_cmd) {
            Ok(c) => c,
            Err(WsClientError::InvalidCommandMessage {
                message_id,
                error_code,
                details,
            }) => {
                let err = ErrorResultMessage {
                    message_id: message_id.unwrap_or(fallback_msg_id),
                    error_code,
                    details: Some(details),
                    status: None,
                    cluster_status: None,
                    reason: None,
                    admin_vendor_ids: None,
                    missing_clusters: None,
                };
                let res = WsResultMessage::Error(err);
                session.send_result_message(&res)?;
                return Ok(res);
            }
            Err(other) => {
                let err = ServerCommandError::from(other).to_error_result(fallback_msg_id);
                let res = WsResultMessage::Error(err);
                session.send_result_message(&res)?;
                return Ok(res);
            }
        };

        self.handle_command(session, cmd).await
    }

    /// Dispatch a validated [`CommandMessage`] on `session`, enqueue the response via
    /// `session.send_reliable`, and return the [`WsResultMessage`].
    pub async fn handle_command(
        &self,
        session: &Arc<WebSocketSession>,
        cmd: CommandMessage,
    ) -> Result<WsResultMessage, SessionError> {
        session.record_inbound_activity();
        let message_id = cmd.message_id.clone();
        let is_start_listening = cmd.command == ApiCommand::StartListening;

        // `camera_start_stream` holds early WebRTC callbacks until after the response is sent
        if cmd.command == ApiCommand::CameraStartStream {
            return self
                .handle_camera_start_stream_command(session, &message_id, &cmd.args)
                .await;
        }

        // `subscribe` holds early subscription_report frames until after the priming response is sent
        if cmd.command == ApiCommand::Subscribe {
            return self
                .handle_subscribe_command(session, &message_id, &cmd.args)
                .await;
        }

        let outcome = self.execute_command(session, &cmd).await;
        let result_msg = match outcome {
            Ok(val) => WsResultMessage::Success(SuccessResultMessage {
                message_id,
                result: val,
            }),
            Err(err) => WsResultMessage::Error(err.to_error_result(message_id)),
        };

        // `IcdStateData` carries the node's `available` but not its node ID, so the reply is
        // stamped with the request's to take the session's recorded value (ticket 30).
        let icd_state_node_id = matches!(
            cmd.command,
            ApiCommand::GetIcdState | ApiCommand::RegisterIcd | ApiCommand::UnregisterIcd
        )
        .then(|| Self::require_node_id(&cmd.args).ok())
        .flatten();
        match icd_state_node_id {
            Some(node_id) => session.send_result_message_for_node(&result_msg, node_id)?,
            None => session.send_result_message(&result_msg)?,
        }
        if is_start_listening && matches!(result_msg, WsResultMessage::Success(_)) {
            session.set_listening_started(true);
        }
        Ok(result_msg)
    }

    async fn execute_command(
        &self,
        session: &Arc<WebSocketSession>,
        cmd: &CommandMessage,
    ) -> Result<serde_json::Value, ServerCommandError> {
        match cmd.command {
            ApiCommand::ServerInfo => {
                let info = self.build_server_info();
                serde_json::to_value(info)
                    .map_err(|e| ServerCommandError::stack_error(e.to_string()))
            }
            ApiCommand::StartListening => {
                let nodes = self.collect_all_nodes(false).await?;
                session.update_node_count_capacity(nodes.len());
                serde_json::to_value(nodes)
                    .map_err(|e| ServerCommandError::stack_error(e.to_string()))
            }
            ApiCommand::Diagnostics => {
                let info = self.build_server_info();
                let nodes = self.collect_all_nodes(false).await?;
                let events: Vec<MatterNodeEvent> = self
                    .state
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .event_history
                    .iter()
                    .cloned()
                    .collect();
                let diag = DiagnosticsResult {
                    info,
                    nodes,
                    events,
                };
                serde_json::to_value(diag)
                    .map_err(|e| ServerCommandError::stack_error(e.to_string()))
            }
            ApiCommand::GetLoglevel => {
                let resp = self.log_controller.get_log_levels();
                serde_json::to_value(resp)
                    .map_err(|e| ServerCommandError::stack_error(e.to_string()))
            }
            ApiCommand::SetLoglevel => self.cmd_set_loglevel(&cmd.args),
            ApiCommand::SetDefaultFabricLabel => {
                self.cmd_set_default_fabric_label(session, &cmd.args).await
            }
            ApiCommand::GetFabricLabel => Ok(serde_json::json!({
                "fabric_label": self.config_storage.fabric_label()
            })),
            ApiCommand::GetVendorNames => self.cmd_get_vendor_names(&cmd.args),
            ApiCommand::SetWifiCredentials => self.cmd_set_wifi_credentials(&cmd.args),
            ApiCommand::SetThreadDataset => self.cmd_set_thread_dataset(&cmd.args),
            ApiCommand::RemoveWifiCredentials => self.cmd_remove_wifi_credentials(&cmd.args),
            ApiCommand::RemoveThreadDataset => self.cmd_remove_thread_dataset(&cmd.args),
            ApiCommand::GetAllCredentials => self.cmd_get_all_credentials(),
            ApiCommand::ParseOnboardingPayload => self.cmd_parse_onboarding_payload(&cmd.args),
            ApiCommand::VerifyAttestation => self.cmd_verify_attestation(&cmd.args).await,
            ApiCommand::CommissionWithCode => self.cmd_commission_with_code(cmd).await,
            ApiCommand::CommissionOnNetwork => self.cmd_commission_on_network(cmd).await,
            ApiCommand::OpenCommissioningWindow => {
                self.cmd_open_commissioning_window(&cmd.args).await
            }
            ApiCommand::Discover | ApiCommand::DiscoverCommissionableNodes => {
                self.cmd_discover_commissionable_nodes().await
            }
            ApiCommand::GetNodes => self.cmd_get_nodes(&cmd.args).await,
            ApiCommand::GetNode => self.cmd_get_node(&cmd.args).await,
            ApiCommand::InterviewNode => self.cmd_interview_node(&cmd.args).await,
            ApiCommand::RemoveNode => self.cmd_remove_node(&cmd.args).await,
            ApiCommand::PingNode => self.cmd_ping_node(&cmd.args).await,
            ApiCommand::GetNodeIpAddresses => self.cmd_get_node_ip_addresses(&cmd.args).await,
            ApiCommand::GetMatterFabrics => self.cmd_get_matter_fabrics(&cmd.args).await,
            ApiCommand::RemoveMatterFabric => self.cmd_remove_matter_fabric(&cmd.args).await,
            ApiCommand::ImportTestNode => self.cmd_import_test_node(&cmd.args),
            ApiCommand::ReadAttribute => self.cmd_read_attribute(&cmd.args).await,
            ApiCommand::WriteAttribute => self.cmd_write_attribute(&cmd.args).await,
            ApiCommand::DeviceCommand => self.cmd_device_command(session, &cmd.args).await,
            ApiCommand::BatchedDeviceCommands => self.cmd_batched_device_commands(&cmd.args).await,
            ApiCommand::Read => self.cmd_read(&cmd.args).await,
            ApiCommand::Subscribe => {
                // Handled directly in `handle_command`
                Err(ServerCommandError::stack_error(
                    "subscribe must be routed through handle_command",
                ))
            }
            ApiCommand::Unsubscribe => self.cmd_unsubscribe(session, &cmd.args),
            ApiCommand::EnableAutoSubscription => {
                self.cmd_enable_auto_subscription(&cmd.args).await
            }
            ApiCommand::DisableAutoSubscription => {
                self.cmd_disable_auto_subscription(&cmd.args).await
            }
            ApiCommand::SetAclEntry => self.cmd_set_acl_entry(&cmd.args).await,
            ApiCommand::SetNodeBinding => self.cmd_set_node_binding(&cmd.args).await,
            ApiCommand::GetIcdState => self.cmd_get_icd_state(&cmd.args).await,
            ApiCommand::RegisterIcd => self.cmd_register_icd(&cmd.args).await,
            ApiCommand::UnregisterIcd => self.cmd_unregister_icd(&cmd.args).await,
            ApiCommand::ResyncIcd => self.cmd_resync_icd(&cmd.args).await,
            ApiCommand::CheckNodeUpdate => self.cmd_check_node_update(&cmd.args).await,
            ApiCommand::UpdateNode => self.cmd_update_node(&cmd.args).await,
            ApiCommand::InitiateOtaUpload => {
                let ticket = self.ota_uploads.initiate_ota_upload(session.peer_addr())?;
                Ok(ticket.to_wire_json())
            }
            ApiCommand::CancelOtaUpload => self.cmd_cancel_ota_upload(session, &cmd.args),
            ApiCommand::GetThreadBorderRouters => {
                session.set_thread_diagnostics_opt_in(true);
                self.cmd_get_thread_border_routers().await
            }
            ApiCommand::GetThreadDiagnostics => {
                session.set_thread_diagnostics_opt_in(true);
                self.cmd_get_thread_diagnostics(&cmd.args).await
            }
            ApiCommand::GetNetworkTopology => {
                session.set_network_topology_opt_in(true);
                self.cmd_get_network_topology(&cmd.args).await
            }
            ApiCommand::CameraGetCapabilities => {
                session.set_camera_opt_in(true);
                self.cmd_camera_get_capabilities(cmd).await
            }
            ApiCommand::CameraStartStream => Err(ServerCommandError::stack_error(
                "camera_start_stream must be routed through handle_command",
            )),
            ApiCommand::CameraStopStream => {
                session.set_camera_opt_in(true);
                self.cmd_camera_stop_stream(session, &cmd.args).await
            }
            ApiCommand::CameraProvideAnswer => {
                session.set_camera_opt_in(true);
                session.set_webrtc_opt_in(true);
                self.cmd_camera_provide_answer(cmd).await
            }
            ApiCommand::CameraProvideIceCandidates => {
                session.set_camera_opt_in(true);
                session.set_webrtc_opt_in(true);
                self.cmd_camera_provide_ice_candidates(session, &cmd.args)
                    .await
            }
            ApiCommand::CameraSnapshot => {
                session.set_camera_opt_in(true);
                self.cmd_camera_snapshot(&cmd.args).await
            }
            ApiCommand::CameraReleaseStream => {
                session.set_camera_opt_in(true);
                self.cmd_camera_release_stream(cmd).await
            }
            ApiCommand::SendWebrtcProviderCommand => {
                session.set_webrtc_opt_in(true);
                self.cmd_send_webrtc_provider_command(&cmd.args).await
            }
        }
    }

    // ========================================================================
    // Node Data Builders & Helpers
    // ========================================================================

    /// The `MatterNodeData` that `/ws` serves for Test Node `tn`, built and validated by
    /// [`TestNodeData::into_matter_node_data`], which `import_test_node` applies before it stores a
    /// node. A Test Node that breaks an invariant anyway is left out like a Commissioned Node
    /// ([`Self::leave_node_out`], ticket 41).
    fn served_test_node_data(
        &self,
        tn: TestNodeData,
    ) -> Result<MatterNodeData, ServerCommandError> {
        let node_id = tn.node_id;
        tn.into_matter_node_data()
            .map_err(|invariant| self.leave_node_out(node_id, &invariant))
    }

    fn require_node_id(args: &serde_json::Value) -> Result<u64, ServerCommandError> {
        let Some(val) = args.get("node_id").or_else(|| args.get("nodeId")) else {
            return Err(ServerCommandError::invalid_args(
                "Missing required argument: node_id",
            ));
        };
        let Some(node_id) = json_as_u64(val) else {
            return Err(ServerCommandError::invalid_args(
                "node_id must be a positive integer",
            ));
        };
        if node_id == 0 {
            return Err(ServerCommandError::invalid_args("node_id must be non-zero"));
        }
        Ok(node_id)
    }

    /// BasicInformation (`0/40/*`), Descriptor (`<ep>/29/*`) with default values of some listed
    /// clusters, OperationalCredentials (`0/62/1`, `0/62/5`), and IcdManagement (`0/70/*`)
    /// attributes rebuilt from the records of a Commissioned Node that this Controller
    /// commissioned.
    ///
    /// Upstream commissioning reads BasicInformation and the Endpoint Tree into those records but
    /// stores no attribute value, so for such a node they are the only source of these
    /// attributes. A migrated node gets none: its records come from its own node file, padded with
    /// placeholders, and python-matter-server serves a node exactly the attributes it stored.
    fn attributes_rebuilt_from_records(
        &self,
        rec: &rs_matter_controller::store::CommissionedNodeRecord,
        endpoints: &[rs_matter_controller::store::EndpointDescriptorRecord],
    ) -> AttributesData {
        let mut attributes = AttributesData::new();
        if is_migrated_node(rec) {
            return attributes;
        }

        // 1. Populate baseline BasicInformation (0/40/*) from CommissionedNodeRecord
        attributes.insert("0/40/0".to_string(), serde_json::json!(18));
        attributes.insert(
            "0/40/1".to_string(),
            serde_json::json!(rec.basic_info.vendor_name),
        );
        attributes.insert(
            "0/40/2".to_string(),
            serde_json::json!(rec.basic_info.vendor_id),
        );
        attributes.insert(
            "0/40/3".to_string(),
            serde_json::json!(rec.basic_info.product_name),
        );
        attributes.insert(
            "0/40/4".to_string(),
            serde_json::json!(rec.basic_info.product_id),
        );
        attributes.insert(
            "0/40/5".to_string(),
            serde_json::json!(rec.user_label.clone().unwrap_or_default()),
        );
        attributes.insert(
            "0/40/7".to_string(),
            serde_json::json!(rec.basic_info.hardware_version),
        );
        attributes.insert(
            "0/40/9".to_string(),
            serde_json::json!(rec.basic_info.software_version),
        );
        attributes.insert(
            "0/40/10".to_string(),
            serde_json::json!(rec.basic_info.software_version_string),
        );
        if let Some(ref sn) = rec.basic_info.serial_number {
            attributes.insert("0/40/15".to_string(), serde_json::json!(sn));
        }
        attributes.insert("0/40/21".to_string(), serde_json::json!(0x0104_0000u32));

        // 2. Populate Descriptor (<ep>/29/0..3) and default cluster attributes from EndpointDescriptorRecords
        for ep in endpoints {
            let ep_id = ep.endpoint_id;
            let dt_list: Vec<serde_json::Value> = ep
                .device_types
                .iter()
                .map(|dt| {
                    serde_json::json!({
                        "0": dt.device_type_id,
                        "1": dt.revision,
                    })
                })
                .collect();
            attributes.insert(format!("{ep_id}/29/0"), serde_json::Value::Array(dt_list));
            attributes.insert(
                format!("{ep_id}/29/1"),
                serde_json::json!(ep.server_clusters),
            );
            attributes.insert(
                format!("{ep_id}/29/2"),
                serde_json::json!(ep.client_clusters),
            );
            attributes.insert(format!("{ep_id}/29/3"), serde_json::json!(ep.parts_list));

            for &cl_id in &ep.server_clusters {
                if cl_id == 0x0006 {
                    attributes
                        .entry(format!("{ep_id}/6/0"))
                        .or_insert_with(|| serde_json::json!(false));
                } else if cl_id == 0x0008 {
                    attributes
                        .entry(format!("{ep_id}/8/0"))
                        .or_insert_with(|| serde_json::json!(0));
                } else if cl_id == 0x002A {
                    attributes
                        .entry(format!("{ep_id}/42/1"))
                        .or_insert_with(|| serde_json::json!(true));
                    attributes
                        .entry(format!("{ep_id}/42/2"))
                        .or_insert_with(|| serde_json::json!(1));
                    attributes
                        .entry(format!("{ep_id}/42/3"))
                        .or_insert(serde_json::Value::Null);
                } else if cl_id == 0x0038 {
                    attributes
                        .entry(format!("{ep_id}/56/1"))
                        .or_insert_with(|| serde_json::json!(3));
                    attributes
                        .entry(format!("{ep_id}/56/5"))
                        .or_insert_with(|| serde_json::json!([]));
                }
            }
        }

        // 3. Populate OperationalCredentials (0/62/1 Fabrics and 0/62/5 CurrentFabricIndex)
        let identity = self.controller.identity();
        let fab_idx = rec.fabric_index.unwrap_or_else(|| identity.fab_idx().get());
        let fabric_label = self.config_storage.fabric_label();
        attributes.insert(
            "0/62/1".to_string(),
            serde_json::json!([{
                "1": "",
                "2": identity.admin_vendor_id(),
                "3": identity.fabric_id().get(),
                "4": rec.node_id,
                "5": fabric_label,
                "254": fab_idx,
            }]),
        );
        attributes.insert("0/62/5".to_string(), serde_json::json!(fab_idx));

        // 4. Populate IcdManagement (0/70/*) if node supports ICD
        if rec.is_icd_lit || rec.icd_registration.is_some() {
            attributes.insert("0/70/8".to_string(), serde_json::json!(1));
            attributes.insert("0/70/65532".to_string(), serde_json::json!(0x07));
            if let Some(ref icd_reg) = rec.icd_registration {
                attributes.insert(
                    "0/70/3".to_string(),
                    serde_json::json!([{
                        "0": identity.controller_node_id().get(),
                        "1": icd_reg.monitored_subject,
                        "2": 1,
                        "254": fab_idx,
                    }]),
                );
            }
        }

        attributes
    }

    /// Build a complete [`MatterNodeData`] wire payload for a real [`CommissionedNode`].
    pub async fn build_commissioned_node_data(
        &self,
        node_id: u64,
    ) -> Result<MatterNodeData, ServerCommandError> {
        let Some(rec) = self
            .controller
            .store()
            .get_node(node_id)
            .await
            .map_err(|e| ServerCommandError::stack_error(e.to_string()))?
        else {
            return Err(ServerCommandError::NodeNotExists { node_id });
        };

        self.controller
            .attribute_cache()
            .hydrate_node(node_id)
            .await
            .ok();

        let endpoints = self
            .controller
            .store()
            .list_endpoints(node_id)
            .await
            .unwrap_or_default();
        let persisted_attrs = self
            .controller
            .store()
            .list_attributes(node_id)
            .await
            .unwrap_or_default();

        let mut attributes = self.attributes_rebuilt_from_records(&rec, &endpoints);

        // 5. Overlay persisted attributes from ControllerStore decoded via ClusterCodecRegistry
        for attr_rec in persisted_attrs {
            let key = format!(
                "{}/{}/{}",
                attr_rec.endpoint_id, attr_rec.cluster_id, attr_rec.attr_id
            );
            let owned = OwnedTlv(attr_rec.tlv_bytes.clone());
            if let Ok(decoded_val) = self.codec.decode_attribute_owned_tlv_to_json(
                attr_rec.cluster_id,
                attr_rec.attr_id,
                &owned,
            ) {
                attributes.insert(key, decoded_val);
            } else if let Ok(json_val) =
                serde_json::from_slice::<serde_json::Value>(&attr_rec.tlv_bytes)
            {
                attributes.insert(key, json_val);
            }
        }

        // 6. Overlay live in-memory AttributeCache values (such as OnOff, LevelControl, DoorLock,
        //    WindowCovering, Thermostat updates produced by command side-effects)
        if let Ok(node_handle) = self.controller.node(node_id).await {
            for ep in &endpoints {
                let ep_id = ep.endpoint_id;
                for &cl_id in &ep.server_clusters {
                    if let Some(schema) = self.codec.cluster(cl_id) {
                        for attr_def in &schema.attributes {
                            if let Ok(Some(cached_tlv)) = node_handle.cached_attr_raw(
                                EndpointId(ep_id),
                                ClusterId(cl_id),
                                AttrId(attr_def.id),
                            ) && !cached_tlv.is_empty()
                                && let Ok(decoded_val) =
                                    self.codec.decode_attribute_owned_tlv_to_json(
                                        cl_id,
                                        attr_def.id,
                                        &cached_tlv,
                                    )
                            {
                                attributes.insert(
                                    format!("{ep_id}/{cl_id}/{}", attr_def.id),
                                    decoded_val,
                                );
                            }
                        }
                    }
                }
            }
        }

        // Serve endpoint 0 and the endpoints that a well-formed cached root PartsList lists: an
        // endpoint that left it keeps its records upstream (ticket 43).
        crate::node_updates::serve_cached_parts_list_endpoints(
            &self.controller.attribute_cache(),
            node_id,
            &mut attributes,
        );

        let date_commissioned = get_date_as_string(rec.commissioned_at);
        let last_interview = self
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .last_interview_dates
            .get(&node_id)
            .cloned()
            .unwrap_or_else(|| get_date_as_string(rec.last_seen_at.unwrap_or(rec.commissioned_at)));

        // Watch the node here as well (ticket 30): the connectivity watcher reaches every node only
        // after its first listing or `NodeEvent::Commissioned`, so a node commissioned a moment ago
        // can be built first, and its `available` must not be served without a watch behind it.
        let available = match self.controller.node(node_id).await {
            Ok(node) => self.availability_watcher.watch_and_read(&node),
            Err(_) => false,
        };

        let is_bridge = is_bridge_node(&attributes);
        let matter_version = determine_matter_version(&attributes);
        let ep_parents = compute_endpoint_parents(&attributes);
        let endpoint_parents = (!ep_parents.is_empty()).then_some(ep_parents);
        let interview_version = self.served_interview_version(node_id);

        // `/ws` serves only what `MatterWsClient` accepts (ticket 41). A node that breaks another
        // invariant, which only corrupt stored data can cause, is left out of node lists and events.
        MatterNodeData::try_new(MatterNodeData {
            node_id,
            date_commissioned,
            last_interview,
            interview_version,
            available,
            is_bridge,
            attributes,
            attribute_subscriptions: Vec::new(),
            matter_version,
            endpoint_parents,
        })
        .map_err(|invariant| self.leave_node_out(node_id, &invariant))
    }

    /// The `interview_version` that `/ws` serves for Commissioned Node `node_id` (ticket 41): the
    /// recorded one ([`Self::node_interview_version`]) when `MatterNodeData` accepts it, else
    /// `UNKNOWN_INTERVIEW_VERSION` (`0`), with one warning per node and handler that names the
    /// recorded version. No python-matter-server release wrote a version above
    /// `MAX_INTERVIEW_VERSION` (`7`), and the re-interview rule reads the recorded version, so the
    /// node is still re-interviewed (`ADR-0003`).
    fn served_interview_version(&self, node_id: u64) -> u16 {
        let recorded = self.node_interview_version(node_id);
        if recorded <= rs_matter_ws_client::MAX_INTERVIEW_VERSION {
            return recorded;
        }
        if self.first_node_data_warning(node_id, NodeDataWarning::UnknownInterviewVersion) {
            tracing::warn!(
                node_id,
                stored_interview_version = recorded,
                "serving interview_version {} for a Commissioned Node whose stored interview_version is above {}, which no python-matter-server release wrote, until its re-interview",
                rs_matter_ws_client::UNKNOWN_INTERVIEW_VERSION,
                rs_matter_ws_client::MAX_INTERVIEW_VERSION,
            );
        }
        rs_matter_ws_client::UNKNOWN_INTERVIEW_VERSION
    }

    /// Leave node `node_id` out of `/ws` node lists and events because its `MatterNodeData`
    /// breaks `invariant`, which only corrupt data can cause (ticket 41): log one warning per node
    /// and handler that names the node and the invariant, and return the error that `get_node`
    /// answers (`SDKStackError`).
    fn leave_node_out(&self, node_id: u64, invariant: &WsClientError) -> ServerCommandError {
        if self.first_node_data_warning(node_id, NodeDataWarning::NodeLeftOut) {
            tracing::warn!(
                node_id,
                %invariant,
                "leaving a node out of /ws node lists and events: its MatterNodeData breaks an invariant, which only corrupt data can cause"
            );
        }
        ServerCommandError::stack_error(format!("Node {node_id} cannot be served: {invariant}"))
    }

    /// Record `warning` for node `node_id` and return `true` the first time for this handler, so
    /// that the `/ws` node builders log each warning once per node and handler, which is once per
    /// node and process in production (ticket 41).
    fn first_node_data_warning(&self, node_id: u64, warning: NodeDataWarning) -> bool {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .node_data_warnings
            .insert((node_id, warning))
    }

    /// Whether this handler has left node `node_id` out of `/ws`, because its `MatterNodeData`
    /// broke an invariant (ticket 41).
    fn node_left_out(&self, node_id: u64) -> bool {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .node_data_warnings
            .contains(&(node_id, NodeDataWarning::NodeLeftOut))
    }

    /// Collect all commissioned real nodes and imported Test Nodes, optionally filtered to `available == true`.
    pub async fn collect_all_nodes(
        &self,
        only_available: bool,
    ) -> Result<Vec<MatterNodeData>, ServerCommandError> {
        let mut nodes = Vec::new();
        let real_handles = self
            .controller
            .nodes()
            .await
            .map_err(|e| ServerCommandError::stack_error(e.to_string()))?;

        let mut real_ids: Vec<u64> = real_handles.iter().map(CommissionedNode::id).collect();
        real_ids.sort_unstable();

        let mut topo_records = Vec::with_capacity(real_ids.len());
        for nid in real_ids {
            if let Ok(nd) = self.build_commissioned_node_data(nid).await {
                topo_records.push(TopologyNodeRecord {
                    node_id: nd.node_id,
                    available: nd.available,
                    is_bridge: nd.is_bridge,
                    attributes: nd.attributes.clone(),
                });
                if !only_available || nd.available {
                    nodes.push(nd);
                }
            }
        }
        self.network_topology.update_controller_nodes(topo_records);

        for tn in self.test_nodes.get_nodes(only_available) {
            if let Ok(nd) = self.served_test_node_data(tn) {
                nodes.push(nd);
            }
        }

        Ok(nodes)
    }

    // ========================================================================
    // Group 1: Session, Logging, Fabric Label & Vendor Names
    // ========================================================================

    fn cmd_set_loglevel(
        &self,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, ServerCommandError> {
        let console_arg = match args.get("console_loglevel") {
            None | Some(serde_json::Value::Null) => None,
            Some(serde_json::Value::String(s)) => Some(s.as_str()),
            Some(_) => {
                return Err(ServerCommandError::invalid_args(
                    "console_loglevel must be a string",
                ));
            }
        };
        let file_arg = match args.get("file_loglevel") {
            None | Some(serde_json::Value::Null) => None,
            Some(serde_json::Value::String(s)) => Some(s.as_str()),
            Some(_) => {
                return Err(ServerCommandError::invalid_args(
                    "file_loglevel must be a string",
                ));
            }
        };

        let resp = self
            .log_controller
            .set_log_levels(console_arg, file_arg)
            .map_err(ServerCommandError::invalid_args)?;
        serde_json::to_value(resp).map_err(|e| ServerCommandError::stack_error(e.to_string()))
    }

    async fn cmd_set_default_fabric_label(
        &self,
        session: &Arc<WebSocketSession>,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, ServerCommandError> {
        let Some(label_val) = args.get("label") else {
            return Err(ServerCommandError::invalid_args(
                "Missing required argument: label",
            ));
        };
        let normalized_label = match label_val {
            serde_json::Value::Null => LEGACY_DEFAULT_FABRIC_LABEL.to_string(),
            serde_json::Value::String(s) => {
                let trimmed = s.trim();
                if trimmed.is_empty() {
                    LEGACY_DEFAULT_FABRIC_LABEL.to_string()
                } else {
                    truncate_utf8_bytes(trimmed, MAX_FABRIC_LABEL_BYTES).to_string()
                }
            }
            _ => {
                return Err(ServerCommandError::invalid_args(
                    "label must be a string or null",
                ));
            }
        };

        if self.config.fabric_label_cli_locked {
            return Ok(serde_json::Value::Null);
        }

        let sid = session.session_id().to_string();
        {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(ref owner) = st.fabric_label_owner
                && owner != &sid
                && st.sessions.contains_key(owner)
            {
                return Ok(serde_json::Value::Null);
            }
            st.fabric_label_owner = Some(sid);
        }

        let saved_label = self
            .config_storage
            .set_default_fabric_label(&normalized_label)?;

        if self.config.auto_subscription_enabled
            && let Ok(nodes) = self.controller.nodes().await
        {
            let sem = Arc::clone(&self.fabric_label_sem);
            let mut tasks = Vec::new();
            for node in nodes {
                let sem_clone = Arc::clone(&sem);
                let lbl = saved_label.clone();
                tasks.push(tokio::spawn(async move {
                    let Ok(_permit) = sem_clone.acquire_owned().await else {
                        return;
                    };
                    if let Ok(tlv) = encode_tlv(&TlvValue::Struct(vec![(0, TlvValue::Utf8(lbl))])) {
                        node.invoke_raw(
                            EndpointId(0),
                            ClusterId(0x003E),
                            CmdId(0x09),
                            Some(&tlv),
                            None,
                        )
                        .await
                        .ok();
                    }
                }));
            }
            for t in tasks {
                t.await.ok();
            }
        }

        Ok(serde_json::Value::Null)
    }

    fn cmd_get_vendor_names(
        &self,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, ServerCommandError> {
        let mut filter_set: Option<BTreeSet<u16>> = None;
        if let Some(fv) = args.get("filter_vendors")
            && !fv.is_null()
        {
            let Some(arr) = fv.as_array() else {
                return Err(ServerCommandError::invalid_args(
                    "filter_vendors must be an array of vendor IDs",
                ));
            };
            if !arr.is_empty() {
                let mut set = BTreeSet::new();
                for item in arr {
                    let Some(vid) = json_as_u64(item).and_then(|v| u16::try_from(v).ok()) else {
                        return Err(ServerCommandError::invalid_args(
                            "filter_vendors entries must be valid uint16 vendor IDs",
                        ));
                    };
                    set.insert(vid);
                }
                filter_set = Some(set);
            }
        }

        let mut merged: BTreeMap<u16, String> = static_vendor_names()
            .into_iter()
            .map(|(k, v)| (k, v.to_string()))
            .collect();
        {
            let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            for (&vid, name) in &st.vendor_overrides {
                merged.insert(vid, name.clone());
            }
        }

        let mut out = serde_json::Map::new();
        for (vid, name) in merged {
            if filter_set.as_ref().is_none_or(|f| f.contains(&vid)) {
                out.insert(vid.to_string(), serde_json::Value::String(name));
            }
        }
        Ok(serde_json::Value::Object(out))
    }

    // ========================================================================
    // Group 2: Credentials Management Commands
    // ========================================================================

    fn cmd_set_wifi_credentials(
        &self,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, ServerCommandError> {
        let Some(ssid) = args.get("ssid").and_then(serde_json::Value::as_str) else {
            return Err(ServerCommandError::invalid_args(
                "Missing required string argument: ssid",
            ));
        };
        let Some(credentials) = args.get("credentials").and_then(serde_json::Value::as_str) else {
            return Err(ServerCommandError::invalid_args(
                "Missing required string argument: credentials",
            ));
        };
        let id = match args.get("id") {
            None | Some(serde_json::Value::Null) => None,
            Some(serde_json::Value::String(s)) => Some(s.as_str()),
            Some(_) => {
                return Err(ServerCommandError::invalid_args(
                    "id must be a string when provided",
                ));
            }
        };

        let outcome = self
            .config_storage
            .set_wifi_credentials(id, ssid, credentials)?;
        if outcome.server_info_changed || id.is_none() || id == Some("default") {
            self.broadcast_server_info_updated();
        }
        Ok(serde_json::json!({}))
    }

    fn cmd_set_thread_dataset(
        &self,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, ServerCommandError> {
        let Some(dataset) = args.get("dataset").and_then(serde_json::Value::as_str) else {
            return Err(ServerCommandError::invalid_args(
                "Missing required string argument: dataset",
            ));
        };
        let id = match args.get("id") {
            None | Some(serde_json::Value::Null) => None,
            Some(serde_json::Value::String(s)) => Some(s.as_str()),
            Some(_) => {
                return Err(ServerCommandError::invalid_args(
                    "id must be a string when provided",
                ));
            }
        };

        let meta = parse_thread_dataset_hex(dataset)?;
        let outcome = self.config_storage.set_thread_dataset(id, dataset)?;
        if let Some(ref xp_hex) = meta.ext_pan_id
            && let Ok(bytes) = hex::decode(xp_hex)
            && let Ok(arr) = <[u8; 8]>::try_from(bytes.as_slice())
        {
            self.thread_credentials
                .register_bootstrapped_dataset(arr, dataset.trim().to_string());
        }
        if outcome.server_info_changed || id.is_none() || id == Some("default") {
            self.broadcast_server_info_updated();
        }
        Ok(serde_json::json!({}))
    }

    fn cmd_remove_wifi_credentials(
        &self,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, ServerCommandError> {
        let id = match args.get("id") {
            None | Some(serde_json::Value::Null) => "default",
            Some(serde_json::Value::String(s)) => s.as_str(),
            Some(_) => {
                return Err(ServerCommandError::invalid_args("id must be a string"));
            }
        };
        let outcome = self.config_storage.remove_wifi_credentials(id)?;
        if outcome.server_info_changed || id == "default" {
            self.broadcast_server_info_updated();
        }
        Ok(serde_json::json!({}))
    }

    fn cmd_remove_thread_dataset(
        &self,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, ServerCommandError> {
        let id = match args.get("id") {
            None | Some(serde_json::Value::Null) => "default",
            Some(serde_json::Value::String(s)) => s.as_str(),
            Some(_) => {
                return Err(ServerCommandError::invalid_args("id must be a string"));
            }
        };
        let outcome = self.config_storage.remove_thread_dataset(id)?;
        if outcome.server_info_changed || id == "default" {
            self.broadcast_server_info_updated();
        }
        Ok(serde_json::json!({}))
    }

    fn cmd_get_all_credentials(&self) -> Result<serde_json::Value, ServerCommandError> {
        let summary = self.config_storage.get_all_credentials();
        let wire = AllCredentialsSummary {
            wifi: summary
                .wifi
                .into_iter()
                .map(|w| WireWifiCredSummary {
                    id: w.id,
                    ssid: w.ssid,
                })
                .collect(),
            thread: summary
                .thread
                .into_iter()
                .map(|t| WireThreadCredSummary {
                    id: t.id,
                    network_name: t.network_name,
                    ext_pan_id: t.ext_pan_id,
                })
                .collect(),
        };
        serde_json::to_value(wire).map_err(|e| ServerCommandError::stack_error(e.to_string()))
    }

    // ========================================================================
    // Group 3: Onboarding, Attestation, Commissioning & Discovery
    // ========================================================================

    fn parse_single_or_multi_onboarding(
        raw_code: &str,
    ) -> Result<(OnboardingPayload, OnboardingPayloadResult), ServerCommandError> {
        let trimmed = raw_code.trim();
        if trimmed.is_empty() {
            return Err(ServerCommandError::invalid_payload(
                "Onboarding payload code must not be empty",
            ));
        }

        if let Some(after_mt) = trimmed.strip_prefix("MT:") {
            let segments: Vec<&str> = after_mt.split('*').filter(|s| !s.is_empty()).collect();
            if segments.is_empty() {
                return Err(ServerCommandError::invalid_payload(
                    "Invalid empty QR payload",
                ));
            }
            let mut entries = Vec::with_capacity(segments.len());
            let mut first_payload: Option<OnboardingPayload> = None;

            for seg in segments {
                let candidate = if seg.starts_with("MT:") {
                    seg.to_string()
                } else {
                    format!("MT:{seg}")
                };
                let parsed = OnboardingPayload::from_qr(&candidate)
                    .map_err(|e| ServerCommandError::invalid_payload(e.to_string()))?;
                let disc = parsed
                    .discriminator()
                    .long_value()
                    .unwrap_or_else(|| u16::from(parsed.discriminator().short_value()) << 8);
                entries.push(OnboardingQrPayloadEntry {
                    version: 0,
                    vendor_id: parsed.vendor_id().filter(|&v| v != 0),
                    product_id: parsed.product_id().filter(|&p| p != 0),
                    flow_type: parsed.commissioning_flow().as_u8(),
                    discovery_capabilities: parsed.discovery_capabilities().bits(),
                    discriminator: disc,
                    setup_pin_code: parsed.passcode().as_u32(),
                });
                if first_payload.is_none() {
                    first_payload = Some(parsed);
                }
            }

            let Some(primary) = first_payload else {
                return Err(ServerCommandError::invalid_payload(
                    "No valid QR payload found",
                ));
            };
            return Ok((primary, OnboardingPayloadResult::qr(entries)));
        }

        let parsed = OnboardingPayload::from_manual_code(trimmed)
            .map_err(|e| ServerCommandError::invalid_payload(e.to_string()))?;
        let res = OnboardingPayloadResult::manual(
            parsed.discriminator().short_value(),
            parsed.passcode().as_u32(),
            parsed.vendor_id().filter(|&v| v != 0),
            parsed.product_id().filter(|&p| p != 0),
        );
        Ok((parsed, res))
    }

    fn cmd_parse_onboarding_payload(
        &self,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, ServerCommandError> {
        let Some(code) = args.get("code").and_then(serde_json::Value::as_str) else {
            return Err(ServerCommandError::invalid_payload(
                "Missing required string argument: code",
            ));
        };
        let (_, result) = Self::parse_single_or_multi_onboarding(code)?;
        serde_json::to_value(result).map_err(|e| ServerCommandError::stack_error(e.to_string()))
    }

    async fn cmd_verify_attestation(
        &self,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, ServerCommandError> {
        let vid = args
            .get("vendor_id")
            .or_else(|| args.get("vid"))
            .and_then(json_as_u64)
            .and_then(|v| u16::try_from(v).ok())
            .ok_or_else(|| ServerCommandError::invalid_args("Missing or invalid vendor_id"))?;
        let pid = args
            .get("product_id")
            .or_else(|| args.get("pid"))
            .and_then(json_as_u64)
            .and_then(|v| u16::try_from(v).ok())
            .ok_or_else(|| ServerCommandError::invalid_args("Missing or invalid product_id"))?;
        let sw_ver = args
            .get("software_version")
            .and_then(json_as_u64)
            .and_then(|v| u32::try_from(v).ok())
            .unwrap_or(1);

        let dac_val = args
            .get("dac")
            .or_else(|| args.get("dac_der"))
            .ok_or_else(|| ServerCommandError::invalid_args("Missing required argument: dac"))?;
        let pai_val = args
            .get("pai")
            .or_else(|| args.get("pai_der"))
            .ok_or_else(|| ServerCommandError::invalid_args("Missing required argument: pai"))?;
        let dac_der = decode_wire_octet_string(dac_val)?;
        let pai_der = decode_wire_octet_string(pai_val)?;

        let elements_tlv = match args.get("attestation_elements") {
            Some(v) if !v.is_null() => decode_wire_octet_string(v)?,
            _ => Vec::new(),
        };
        let signature = match args.get("attestation_signature") {
            Some(v) if !v.is_null() => decode_wire_octet_string(v)?,
            _ => Vec::new(),
        };

        let mut nonce = [0u8; 32];
        if let Some(nv) = args.get("attestation_nonce")
            && !nv.is_null()
        {
            let bytes = decode_wire_octet_string(nv)?;
            if bytes.len() == 32 {
                nonce.copy_from_slice(&bytes);
            }
        }
        let mut challenge = [0xA5u8; 32];
        if let Some(cv) = args.get("attestation_challenge")
            && !cv.is_null()
        {
            let bytes = decode_wire_octet_string(cv)?;
            if bytes.len() == 32 {
                challenge.copy_from_slice(&bytes);
            }
        }

        let mut trusted_cd_signers: Vec<([u8; 20], [u8; PKC_PUBKEY_LEN])> = Vec::new();
        if let Some(cd_cert_val) = args.get("cd_signer_pubkey")
            && let Ok(pk_bytes) = decode_wire_octet_string(cd_cert_val)
            && let Ok(pk_arr) = <[u8; PKC_PUBKEY_LEN]>::try_from(pk_bytes.as_slice())
        {
            let ski = compute_key_identifier(&pk_arr);
            trusted_cd_signers.push((ski, pk_arr));
        }

        if let Some(paa_val) = args.get("paa").or_else(|| args.get("paa_der"))
            && !paa_val.is_null()
        {
            let paa_der = decode_wire_octet_string(paa_val)?;
            if let Ok(parsed_paa) = X509DaaCert::parse_der(&paa_der) {
                let now = SystemTime::now();
                let rec = PaaCertCacheRecord {
                    subject_key_id: parsed_paa.subject_key_id,
                    der_bytes: paa_der,
                    subject: parsed_paa.subject_name.clone(),
                    serial_number: parsed_paa.serial_number.clone(),
                    is_root: true,
                    dcl_net: DclNetKind::TestNet,
                    fetched_at: now,
                    expires_at: now + DEFAULT_PAA_CACHE_TTL,
                };
                self.controller.store().upsert_dcl_paa_cert(&rec).await.ok();
            }
        }

        // If only DAC + PAI (+ optional PAA) were provided without runtime attestation_elements,
        // verify X.509 parsing and VID/PID consistency directly.
        if elements_tlv.is_empty() && signature.is_empty() {
            let parsed_dac = X509DaaCert::parse_der(&dac_der)
                .map_err(|e| ServerCommandError::invalid_args(format!("Invalid DAC DER: {e}")))?;
            let parsed_pai = X509DaaCert::parse_der(&pai_der)
                .map_err(|e| ServerCommandError::invalid_args(format!("Invalid PAI DER: {e}")))?;
            let vid_ok = parsed_dac.vendor_id.is_none_or(|v| v == vid)
                && parsed_pai.vendor_id.is_none_or(|v| v == vid);
            let pid_ok = parsed_dac.product_id.is_none_or(|p| p == pid)
                && parsed_pai.product_id.is_none_or(|p| p == pid);
            return Ok(serde_json::json!({
                "verified": vid_ok && pid_ok,
                "status": if vid_ok && pid_ok { "verified" } else { "vid_pid_mismatch" },
                "vendor_id": vid,
                "product_id": pid,
                "errors": if vid_ok && pid_ok { Vec::<String>::new() } else { vec!["VID/PID mismatch".to_string()] },
            }));
        }

        let input = AttestationInput {
            vendor_id: vid,
            product_id: pid,
            software_version: sw_ver,
            attestation_nonce: nonce,
            attestation_challenge: challenge,
            attestation_elements_tlv: elements_tlv,
            attestation_signature: signature,
            dac_der,
            pai_der,
            trusted_cd_signers,
        };
        let trust_store = CompositePaaTrustStore::new(
            Arc::clone(self.controller.store()),
            Some(Arc::clone(self.controller.dcl())),
        );
        match verify_device_attestation_with_report(
            &input,
            &trust_store,
            &**self.controller.store(),
            Some(self.controller.dcl()),
            &AttestationPolicy::WarnAndContinue,
        )
        .await
        {
            Ok((_receipt, report)) => {
                let verified = report.errors.is_empty();
                let errors: Vec<String> = report.errors.iter().map(ToString::to_string).collect();
                Ok(serde_json::json!({
                    "verified": verified,
                    "status": if verified { "verified" } else { "failed" },
                    "vendor_id": report.vendor_id,
                    "product_id": report.product_id,
                    "errors": errors,
                }))
            }
            Err(err) => Ok(serde_json::json!({
                "verified": false,
                "status": "failed",
                "vendor_id": vid,
                "product_id": pid,
                "errors": [err.to_string()],
            })),
        }
    }

    fn resolve_commission_network_credentials(
        &self,
        network_only: bool,
        wifi_id: Option<&str>,
        thread_id: Option<&str>,
    ) -> Result<NetworkCredentials, ServerCommandError> {
        if let Some(wid) = wifi_id {
            let Some((ssid, pwd)) = self.config_storage.get_wifi_credentials(Some(wid))? else {
                return Err(ServerCommandError::invalid_args(format!(
                    "Unknown Wi-Fi credentials id `{wid}`"
                )));
            };
            return Ok(NetworkCredentials::WiFi {
                ssid: ssid.into_bytes(),
                credentials: pwd.into_bytes(),
            });
        }
        if let Some(tid) = thread_id {
            let Some(ds_hex) = self.config_storage.get_thread_dataset(Some(tid))? else {
                return Err(ServerCommandError::invalid_args(format!(
                    "Unknown Thread dataset id `{tid}`"
                )));
            };
            let meta = parse_thread_dataset_hex(&ds_hex)?;
            return Ok(NetworkCredentials::Thread {
                operational_dataset_tlv: meta.raw_bytes,
            });
        }
        if network_only {
            return Ok(NetworkCredentials::AlreadyOnNetwork);
        }
        // Default credentials that are stored but unreadable fail here instead of falling through
        // to `AlreadyOnNetwork`, which would leave a device that needs credentials without any.
        if let Some((ssid, pwd)) = self.config_storage.get_wifi_credentials(None)? {
            return Ok(NetworkCredentials::WiFi {
                ssid: ssid.into_bytes(),
                credentials: pwd.into_bytes(),
            });
        }
        if let Some(ds_hex) = self.config_storage.get_thread_dataset(None)? {
            let meta = parse_thread_dataset_hex(&ds_hex)?;
            return Ok(NetworkCredentials::Thread {
                operational_dataset_tlv: meta.raw_bytes,
            });
        }
        Ok(NetworkCredentials::AlreadyOnNetwork)
    }

    async fn commission_payload_with_retries(
        &self,
        payload: OnboardingPayload,
        network_credentials: NetworkCredentials,
        discovery_timeout_s: Option<f64>,
    ) -> Result<MatterNodeData, ServerCommandError> {
        let existing_nodes = self
            .controller
            .store()
            .list_nodes()
            .await
            .unwrap_or_default();
        let existing_ids: BTreeSet<u64> = existing_nodes.iter().map(|n| n.node_id).collect();

        let mut last_err: Option<ControllerError> = None;
        for _attempt in 0..MAX_COMMISSION_NODE_ID_ATTEMPTS {
            let allocated_id = self
                .config_storage
                .allocate_node_id(|candidate| existing_ids.contains(&candidate))?;
            let opts = CommissionOptions {
                node_id: Some(allocated_id),
                network_credentials: Some(network_credentials.clone()),
                attestation_policy: AttestationPolicy::AllowDevelopmentDaa,
                ..CommissionOptions::default()
            };

            let comm_fut = self.controller.commission(payload.clone(), opts);
            let comm_res = if let Some(timeout_s) = discovery_timeout_s {
                let dur = Duration::from_secs_f64(timeout_s.clamp(0.05, 172_800.0));
                match tokio::time::timeout(dur, comm_fut).await {
                    Ok(res) => res,
                    Err(_) => Err(ControllerError::Discovery(DiscoveryError::Timeout)),
                }
            } else {
                comm_fut.await
            };

            match comm_res {
                Ok(commissioned_node) => {
                    let nid = commissioned_node.id();
                    let now_str = get_date_as_string(SystemTime::now());
                    {
                        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                        st.last_interview_dates.insert(nid, now_str);
                        st.node_interview_versions.insert(nid, INTERVIEW_VERSION);
                        st.nodes_requiring_reinterview.remove(&nid);
                    }
                    self.reinterview_processor.unregister_node_entry(nid);
                    let node_data = self.build_commissioned_node_data(nid).await?;
                    if let Some(ref poller) = self.custom_cluster_poller {
                        poller.register_node(nid, &node_data.attributes);
                    }
                    self.time_sync
                        .register_node(nid, &node_data.attributes)
                        .await;
                    if let Some(ref td_poller) = self.thread_details_poller {
                        td_poller.register_node(nid, &node_data.attributes);
                    }
                    if let Some(writer) = self.legacy_data_writer() {
                        writer.queue_addition(nid, node_data.date_commissioned.clone());
                    }
                    if let Ok(ev) = EventMessage::node_added(&node_data) {
                        self.broadcast_event(&ev);
                    }
                    return Ok(node_data);
                }
                Err(ControllerError::Storage(StorageError::NodeIdAllocation(msg))) => {
                    last_err = Some(ControllerError::Storage(StorageError::NodeIdAllocation(
                        msg,
                    )));
                    continue;
                }
                Err(err) => {
                    return Err(ServerCommandError::from_commission_error(err));
                }
            }
        }

        let err = last_err.unwrap_or_else(|| {
            ControllerError::Storage(StorageError::NodeIdAllocation(
                "Exhausted MAX_COMMISSION_NODE_ID_ATTEMPTS".to_string(),
            ))
        });
        Err(ServerCommandError::from_commission_error(err))
    }

    async fn cmd_commission_with_code(
        &self,
        cmd: &CommandMessage,
    ) -> Result<serde_json::Value, ServerCommandError> {
        let args: CommissionWithCodeArgs = cmd.parse_args()?;
        let (mut payload, _) = Self::parse_single_or_multi_onboarding(&args.code)?;
        if args.network_only {
            let caps = DiscoveryCapabilities::new(DiscoveryCapabilities::ON_IP_NETWORK);
            payload = payload.with_discovery_capabilities(caps);
        }

        let net_creds = self.resolve_commission_network_credentials(
            args.network_only,
            args.wifi_credentials_id.as_deref(),
            args.thread_dataset_id.as_deref(),
        )?;

        let node_data = self
            .commission_payload_with_retries(payload, net_creds, args.discovery_timeout_s)
            .await?;
        serde_json::to_value(node_data).map_err(|e| ServerCommandError::stack_error(e.to_string()))
    }

    async fn cmd_commission_on_network(
        &self,
        cmd: &CommandMessage,
    ) -> Result<serde_json::Value, ServerCommandError> {
        let args: CommissionOnNetworkArgs = cmd.parse_args()?;
        let passcode = Passcode::try_new(args.setup_pin_code).map_err(|e| {
            ServerCommandError::NodeCommissionFailed {
                details: e.to_string(),
                reason: CommissionFailureReason::InvalidPayload,
                status: None,
                cluster_status: None,
            }
        })?;

        let mut mdns_filter = CommissionableFilter::default();
        match args.filter_type {
            0 => {}
            1 => {
                let raw = args.filter.unwrap_or(0);
                let short = u8::try_from(raw).map_err(|_| {
                    ServerCommandError::invalid_args("short discriminator filter must be in 0..=15")
                })?;
                if short > 0x0F {
                    return Err(ServerCommandError::invalid_args(
                        "short discriminator filter must be in 0..=15",
                    ));
                }
                mdns_filter.short_discriminator = Some(short);
            }
            2 => {
                let raw = args.filter.unwrap_or(0);
                let long = u16::try_from(raw).map_err(|_| {
                    ServerCommandError::invalid_args(
                        "long discriminator filter must be in 0..=4095",
                    )
                })?;
                if long > 0x0FFF {
                    return Err(ServerCommandError::invalid_args(
                        "long discriminator filter must be in 0..=4095",
                    ));
                }
                mdns_filter.long_discriminator = Some(long);
            }
            3 => {
                let raw = args.filter.unwrap_or(0);
                let vid = u16::try_from(raw).map_err(|_| {
                    ServerCommandError::invalid_args("vendor_id filter must be in 1..=65535")
                })?;
                mdns_filter.vendor_id = Some(vid);
            }
            4 => {
                let raw = args.filter.unwrap_or(0);
                mdns_filter.device_type = Some(raw);
            }
            other => {
                return Err(ServerCommandError::invalid_args(format!(
                    "Invalid filter_type {other}"
                )));
            }
        }

        let scan_timeout = args
            .discovery_timeout_s
            .map(|s| Duration::from_secs_f64(s.clamp(0.05, 60.0)))
            .unwrap_or(self.config.discovery_scan_timeout);

        // Step 1: If a non-link-local `ip_addr` is provided, probe `ip_addr:5540` first before mDNS fallback
        let mut discovered_disc: Option<Discriminator> = None;
        if let Some(ref ip_str) = args.ip_addr {
            let trimmed_ip = ip_str.trim();
            if !trimmed_ip.is_empty() && !is_link_local_address(trimmed_ip) {
                let target_sock: Option<SocketAddr> =
                    trimmed_ip.parse::<SocketAddr>().ok().or_else(|| {
                        trimmed_ip
                            .parse::<IpAddr>()
                            .ok()
                            .map(|ip| SocketAddr::new(ip, 5540))
                    });
                if let Some(sock) = target_sock {
                    let all_ads = self
                        .controller
                        .discover_commissionable(&CommissionableFilter::default(), scan_timeout)
                        .await
                        .unwrap_or_default();
                    for ad in all_ads {
                        let matches_ip = ad.transports.iter().any(|t| match t {
                            CommissionableTransport::Ip { addresses, .. } => {
                                addresses.iter().any(|a| {
                                    a.ip() == sock.ip()
                                        && (a.port() == sock.port() || sock.port() == 5540)
                                })
                            }
                            CommissionableTransport::Ble { .. } => false,
                        });
                        if matches_ip && let Ok(d) = Discriminator::try_long(ad.long_discriminator)
                        {
                            discovered_disc = Some(d);
                            break;
                        }
                    }
                }
            }
        }

        // Step 2: mDNS discovery fallback
        if discovered_disc.is_none() {
            let ads = self
                .controller
                .discover_commissionable(&mdns_filter, scan_timeout)
                .await
                .map_err(ServerCommandError::from_commission_error)?;
            for ad in ads {
                let has_ip = ad
                    .transports
                    .iter()
                    .any(|t| matches!(t, CommissionableTransport::Ip { .. }));
                if (has_ip || ad.transports.is_empty())
                    && let Ok(d) = Discriminator::try_long(ad.long_discriminator)
                {
                    discovered_disc = Some(d);
                    break;
                }
            }
        }

        let Some(discriminator) = discovered_disc else {
            return Err(ServerCommandError::NodeCommissionFailed {
                details: "No matching commissionable node discovered on network".to_string(),
                reason: CommissionFailureReason::NotDiscovered,
                status: None,
                cluster_status: None,
            });
        };

        let caps = DiscoveryCapabilities::new(DiscoveryCapabilities::ON_IP_NETWORK);
        let payload =
            OnboardingPayload::from_raw(passcode, discriminator).with_discovery_capabilities(caps);
        let node_data = self
            .commission_payload_with_retries(
                payload,
                NetworkCredentials::AlreadyOnNetwork,
                args.discovery_timeout_s,
            )
            .await?;
        serde_json::to_value(node_data).map_err(|e| ServerCommandError::stack_error(e.to_string()))
    }

    async fn cmd_open_commissioning_window(
        &self,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, ServerCommandError> {
        let node_id = Self::require_node_id(args)?;
        let timeout_secs = match args.get("timeout") {
            None | Some(serde_json::Value::Null) => 300u16,
            Some(v) => {
                let raw = json_as_u64(v).ok_or_else(|| {
                    ServerCommandError::invalid_args("timeout must be a positive integer")
                })?;
                if raw == 0 || raw > 900 {
                    return Err(ServerCommandError::invalid_args(
                        "timeout must lie in 1..=900 seconds",
                    ));
                }
                u16::try_from(raw).unwrap_or(300).max(180)
            }
        };

        if is_test_node_id(node_id) {
            let tn = self.test_nodes.get_node(node_id)?;
            let vid = tn
                .attributes
                .get("0/40/2")
                .and_then(json_as_u64)
                .and_then(|v| u16::try_from(v).ok())
                .unwrap_or(0xFFF1);
            let pid = tn
                .attributes
                .get("0/40/4")
                .and_then(json_as_u64)
                .and_then(|v| u16::try_from(v).ok())
                .unwrap_or(0x8000);
            let passcode = Passcode::try_new(20_202_021)
                .map_err(|e| ServerCommandError::stack_error(e.to_string()))?;
            let disc = Discriminator::try_long(3840)
                .map_err(|e| ServerCommandError::stack_error(e.to_string()))?;
            let payload = OnboardingPayload::from_raw(passcode, disc).with_vendor_product(vid, pid);
            let qr = payload
                .encode_qr()
                .map_err(|e| ServerCommandError::stack_error(e.to_string()))?;
            let res = CommissioningWindowResult {
                setup_pin_code: passcode.as_u32(),
                setup_manual_code: payload.to_manual_code(),
                setup_qr_code: qr,
                discriminator: Some(3840),
                vendor_id: Some(vid),
                product_id: Some(pid),
                commissioning_timeout: Some(timeout_secs),
            };
            return serde_json::to_value(res)
                .map_err(|e| ServerCommandError::stack_error(e.to_string()));
        }

        let node = self
            .controller
            .node(node_id)
            .await
            .map_err(|_| ServerCommandError::NodeNotExists { node_id })?;
        let rec = node
            .record()
            .await
            .map_err(|_| ServerCommandError::NodeNotExists { node_id })?;
        let payload = node
            .open_commissioning_window(Duration::from_secs(u64::from(timeout_secs)))
            .await
            .map_err(ServerCommandError::from_controller_error)?;
        let vid = rec.basic_info.vendor_id.max(1);
        let pid = rec.basic_info.product_id.max(1);
        let payload_with_vp = payload.with_vendor_product(vid, pid);
        let qr = payload_with_vp
            .encode_qr()
            .unwrap_or_else(|_| "MT:Y.K9042C00KA0648G00".to_string());
        let res = CommissioningWindowResult {
            setup_pin_code: payload_with_vp.passcode().as_u32(),
            setup_manual_code: payload_with_vp.to_manual_code(),
            setup_qr_code: qr,
            discriminator: payload_with_vp.discriminator().long_value(),
            vendor_id: Some(vid),
            product_id: Some(pid),
            commissioning_timeout: Some(timeout_secs),
        };
        serde_json::to_value(res).map_err(|e| ServerCommandError::stack_error(e.to_string()))
    }

    async fn cmd_discover_commissionable_nodes(
        &self,
    ) -> Result<serde_json::Value, ServerCommandError> {
        let ads = self
            .controller
            .discover_commissionable(
                &CommissionableFilter::default(),
                self.config.discovery_scan_timeout,
            )
            .await
            .map_err(ServerCommandError::from_controller_error)?;

        let mut out = Vec::with_capacity(ads.len());
        for ad in ads {
            let mut port = None;
            let mut mrp_idle = None;
            let mut mrp_active = None;
            let mut supports_tcp = None;
            let mut addresses = Vec::new();

            for transport in &ad.transports {
                if let CommissionableTransport::Ip {
                    addresses: sock_addrs,
                    port: p,
                    mrp_idle_ms,
                    mrp_active_ms,
                    tcp_supported,
                    ..
                } = transport
                {
                    if port.is_none() {
                        port = Some(*p);
                    }
                    if mrp_idle.is_none() {
                        mrp_idle = *mrp_idle_ms;
                    }
                    if mrp_active.is_none() {
                        mrp_active = *mrp_active_ms;
                    }
                    if supports_tcp.is_none() {
                        supports_tcp = Some(*tcp_supported);
                    }
                    for sa in sock_addrs {
                        let ip_str = sa.ip().to_string();
                        if !addresses.contains(&ip_str) {
                            addresses.push(ip_str);
                        }
                    }
                }
            }

            out.push(CommissionableNodeData {
                instance_name: Some(ad.instance_name.clone()),
                host_name: (!ad.instance_name.is_empty())
                    .then(|| format!("{}.local", ad.instance_name)),
                port,
                long_discriminator: Some(ad.long_discriminator),
                vendor_id: Some(ad.vendor_id),
                product_id: Some(ad.product_id),
                commissioning_mode: Some(ad.commissioning_mode),
                device_type: Some(ad.device_type),
                device_name: (!ad.device_name.is_empty()).then_some(ad.device_name),
                pairing_instruction: (!ad.pairing_instruction.is_empty())
                    .then_some(ad.pairing_instruction),
                pairing_hint: (ad.pairing_hint != 0).then_some(ad.pairing_hint),
                mrp_retry_interval_idle: mrp_idle,
                mrp_retry_interval_active: mrp_active,
                supports_tcp,
                addresses: (!addresses.is_empty()).then_some(addresses),
                rotating_id: None,
            });
        }

        serde_json::to_value(out).map_err(|e| ServerCommandError::stack_error(e.to_string()))
    }

    // ========================================================================
    // Group 4: Node Queries, Lifecycle, Fabrics & Test Nodes
    // ========================================================================

    async fn cmd_get_nodes(
        &self,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, ServerCommandError> {
        let only_available = args
            .get("only_available")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        let nodes = self.collect_all_nodes(only_available).await?;
        serde_json::to_value(nodes).map_err(|e| ServerCommandError::stack_error(e.to_string()))
    }

    async fn cmd_get_node(
        &self,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, ServerCommandError> {
        let node_id = Self::require_node_id(args)?;
        let node_data = if is_test_node_id(node_id) {
            let tn = self.test_nodes.get_node(node_id)?;
            self.served_test_node_data(tn)?
        } else {
            self.build_commissioned_node_data(node_id).await?
        };
        serde_json::to_value(node_data).map_err(|e| ServerCommandError::stack_error(e.to_string()))
    }

    async fn cmd_interview_node(
        &self,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, ServerCommandError> {
        let node_id = Self::require_node_id(args)?;
        if is_test_node_id(node_id) {
            self.test_nodes.interview_node(node_id)?;
            return Ok(serde_json::Value::Null);
        }

        let node = self
            .controller
            .node(node_id)
            .await
            .map_err(|_| ServerCommandError::NodeNotExists { node_id })?;
        node.read_paths(&[AttrPath::wildcard()])
            .await
            .map_err(|e| ServerCommandError::NodeInterviewFailed(e.to_string()))?;

        let now_str = get_date_as_string(SystemTime::now());
        if let Some(writer) = self.legacy_data_writer() {
            writer.queue_interview(node_id, now_str.clone());
        }
        {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.last_interview_dates.insert(node_id, now_str);
            st.node_interview_versions
                .insert(node_id, INTERVIEW_VERSION);
            st.nodes_requiring_reinterview.remove(&node_id);
        }
        self.reinterview_processor.unregister_node_entry(node_id);

        let updated = self.build_commissioned_node_data(node_id).await?;
        if let Ok(ev) = EventMessage::node_updated(&updated) {
            self.broadcast_event(&ev);
        }
        Ok(serde_json::Value::Null)
    }

    async fn cmd_remove_node(
        &self,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, ServerCommandError> {
        let node_id = Self::require_node_id(args)?;
        if is_test_node_id(node_id) {
            self.test_nodes.remove_node(node_id)?;
            return Ok(serde_json::Value::Null);
        }

        let exists = self
            .controller
            .store()
            .get_node(node_id)
            .await
            .map_err(|e| ServerCommandError::stack_error(e.to_string()))?
            .is_some();
        if !exists {
            return Err(ServerCommandError::NodeNotExists { node_id });
        }

        if let Some(ref poller) = self.custom_cluster_poller {
            poller.unregister_node(node_id);
        }
        self.time_sync.unregister_node(node_id);
        if let Some(ref td_poller) = self.thread_details_poller {
            td_poller.unregister_node(node_id);
        }
        self.reinterview_processor.unregister_node_entry(node_id);
        {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.last_interview_dates.remove(&node_id);
            st.node_interview_versions.remove(&node_id);
            st.nodes_requiring_reinterview.remove(&node_id);
            st.auto_subscribed_nodes.remove(&node_id);
            st.updating_nodes.remove(&node_id);
        }

        // End any active raw subscriptions for this node across all sessions
        for session in self.active_sessions() {
            session
                .end_all_raw_subscriptions_for_node(Some(node_id))
                .ok();
        }

        self.controller
            .decommission_node(node_id, DecommissionMode::BestEffort)
            .await
            .map_err(ServerCommandError::from_controller_error)?;

        if let Some(writer) = self.legacy_data_writer() {
            writer.queue_removal(node_id);
        }

        let ev = EventMessage::node_removed(node_id);
        self.broadcast_event(&ev);
        Ok(serde_json::Value::Null)
    }

    async fn cmd_ping_node(
        &self,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, ServerCommandError> {
        let node_id = Self::require_node_id(args)?;
        let attempts = match args.get("attempts") {
            None | Some(serde_json::Value::Null) => 1u32,
            Some(v) => {
                let raw = json_as_u64(v).ok_or_else(|| {
                    ServerCommandError::invalid_args("attempts must be a positive integer")
                })?;
                if raw == 0 || raw > 100 {
                    return Err(ServerCommandError::invalid_args(
                        "attempts must lie in 1..=100",
                    ));
                }
                u32::try_from(raw).unwrap_or(1)
            }
        };

        if is_test_node_id(node_id) {
            let res = self.test_nodes.ping_node(node_id, Some(attempts))?;
            return serde_json::to_value(res)
                .map_err(|e| ServerCommandError::stack_error(e.to_string()));
        }

        let ips = self.resolve_node_ips_internal(node_id, false, true).await?;
        let node = self
            .controller
            .node(node_id)
            .await
            .map_err(|_| ServerCommandError::NodeNotExists { node_id })?;
        let reachable = node.read_basic_vendor_id().await.is_ok();

        let mut ping_res: PingResult = BTreeMap::new();
        for ip in ips {
            ping_res.insert(ip, reachable);
        }
        serde_json::to_value(ping_res).map_err(|e| ServerCommandError::stack_error(e.to_string()))
    }

    async fn resolve_node_ips_internal(
        &self,
        node_id: u64,
        prefer_cache: bool,
        scoped: bool,
    ) -> Result<Vec<String>, ServerCommandError> {
        let Some(rec) = self
            .controller
            .store()
            .get_node(node_id)
            .await
            .map_err(|e| ServerCommandError::stack_error(e.to_string()))?
        else {
            return Err(ServerCommandError::NodeNotExists { node_id });
        };

        let mut raw_ips: Vec<String> = rec
            .last_known_addresses
            .iter()
            .map(|sa| sa.ip().to_string())
            .collect();

        if (!prefer_cache || raw_ips.is_empty())
            && let Ok(discovered) = self
                .controller
                .discover_operational(node_id, Duration::from_millis(200))
                .await
        {
            for sa in discovered {
                let s = sa.ip().to_string();
                if !raw_ips.contains(&s) {
                    raw_ips.push(s);
                }
            }
        }

        let mut out = Vec::with_capacity(raw_ips.len());
        for ip in raw_ips {
            let formatted = if scoped {
                ip
            } else {
                ip.split('%').next().unwrap_or(&ip).to_string()
            };
            if !out.contains(&formatted) {
                out.push(formatted);
            }
        }
        Ok(out)
    }

    async fn cmd_get_node_ip_addresses(
        &self,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, ServerCommandError> {
        let node_id = Self::require_node_id(args)?;
        let prefer_cache = args
            .get("prefer_cache")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        let scoped = args
            .get("scoped")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);

        if is_test_node_id(node_id) {
            let ips =
                self.test_nodes
                    .get_node_ip_addresses(node_id, Some(prefer_cache), Some(scoped))?;
            let formatted: Vec<String> = ips
                .into_iter()
                .map(|ip| {
                    if scoped {
                        ip
                    } else {
                        ip.split('%').next().unwrap_or(&ip).to_string()
                    }
                })
                .collect();
            return serde_json::to_value(formatted)
                .map_err(|e| ServerCommandError::stack_error(e.to_string()));
        }

        let ips = self
            .resolve_node_ips_internal(node_id, prefer_cache, scoped)
            .await?;
        serde_json::to_value(ips).map_err(|e| ServerCommandError::stack_error(e.to_string()))
    }

    async fn cmd_get_matter_fabrics(
        &self,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, ServerCommandError> {
        let node_id = Self::require_node_id(args)?;
        if is_test_node_id(node_id) {
            let fabrics = self.test_nodes.get_matter_fabrics(node_id)?;
            let wire: Vec<MatterFabricData> = fabrics
                .into_iter()
                .map(|f| MatterFabricData {
                    fabric_id: f.fabric_id,
                    vendor_id: f.vendor_id,
                    fabric_index: f.fabric_index,
                    fabric_label: f.fabric_label,
                    vendor_name: f.vendor_name,
                })
                .collect();
            return serde_json::to_value(wire)
                .map_err(|e| ServerCommandError::stack_error(e.to_string()));
        }

        let node_data = self.build_commissioned_node_data(node_id).await?;
        let mut out = Vec::new();
        if let Some(arr) = node_data
            .attributes
            .get("0/62/1")
            .and_then(serde_json::Value::as_array)
        {
            for entry in arr {
                let Some(obj) = entry.as_object() else {
                    continue;
                };
                let vendor_id = obj
                    .get("2")
                    .or_else(|| obj.get("vendorId"))
                    .or_else(|| obj.get("vendor_id"))
                    .and_then(json_as_u64)
                    .and_then(|v| u16::try_from(v).ok());
                let fabric_id = obj
                    .get("3")
                    .or_else(|| obj.get("fabricId"))
                    .or_else(|| obj.get("fabric_id"))
                    .and_then(json_as_u64);
                let fabric_label = obj
                    .get("5")
                    .or_else(|| obj.get("label"))
                    .or_else(|| obj.get("fabric_label"))
                    .and_then(serde_json::Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                let fabric_index = obj
                    .get("254")
                    .or_else(|| obj.get("fabricIndex"))
                    .or_else(|| obj.get("fabric_index"))
                    .and_then(json_as_u64)
                    .and_then(|v| u8::try_from(v).ok());
                let vendor_name = vendor_id.and_then(vendor_name_for_id);
                out.push(MatterFabricData {
                    fabric_id,
                    vendor_id,
                    fabric_index,
                    fabric_label,
                    vendor_name,
                });
            }
        }
        serde_json::to_value(out).map_err(|e| ServerCommandError::stack_error(e.to_string()))
    }

    async fn cmd_remove_matter_fabric(
        &self,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, ServerCommandError> {
        let node_id = Self::require_node_id(args)?;
        let Some(fabric_index) = args
            .get("fabric_index")
            .or_else(|| args.get("fabricIndex"))
            .and_then(json_as_u64)
            .and_then(|v| u8::try_from(v).ok())
            .filter(|&idx| idx >= 1)
        else {
            return Err(ServerCommandError::invalid_args(
                "fabric_index must be an integer in 1..=254",
            ));
        };

        if is_test_node_id(node_id) {
            let _test_node = self.test_nodes.get_node(node_id)?;
            return Ok(serde_json::json!({}));
        }

        let node = self
            .controller
            .node(node_id)
            .await
            .map_err(|_| ServerCommandError::NodeNotExists { node_id })?;
        let tlv = encode_tlv(&TlvValue::Struct(vec![(
            0,
            TlvValue::Unsigned(u64::from(fabric_index)),
        )]))
        .map_err(|e| ServerCommandError::stack_error(e.to_string()))?;
        node.invoke_raw(
            EndpointId(0),
            ClusterId(0x003E),
            CmdId(0x0A),
            Some(&tlv),
            None,
        )
        .await
        .map_err(ServerCommandError::from_controller_error)?;

        // Also update cached 0/62/1 if present
        if let Ok(nd) = self.build_commissioned_node_data(node_id).await
            && let Some(arr) = nd
                .attributes
                .get("0/62/1")
                .and_then(serde_json::Value::as_array)
        {
            let filtered: Vec<serde_json::Value> = arr
                .iter()
                .filter(|item| {
                    item.get("254")
                        .or_else(|| item.get("fabricIndex"))
                        .and_then(json_as_u64)
                        != Some(u64::from(fabric_index))
                })
                .cloned()
                .collect();
            if let Ok(owned) =
                self.codec
                    .encode_attribute_from_json(62, 1, &serde_json::Value::Array(filtered))
            {
                node.write_attr_raw(
                    EndpointId(0),
                    ClusterId(62),
                    AttrId(1),
                    owned.as_bytes(),
                    None,
                )
                .await
                .ok();
            }
        }

        Ok(serde_json::json!({}))
    }

    fn cmd_import_test_node(
        &self,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, ServerCommandError> {
        let Some(dump) = args.get("dump").and_then(serde_json::Value::as_str) else {
            return Err(ServerCommandError::invalid_args(
                "Missing required string argument: dump",
            ));
        };
        let assigned_ids = self.test_nodes.import_test_node(dump)?;
        self.network_topology
            .update_test_nodes(self.test_nodes.topology_records());
        for nid in assigned_ids {
            if let Ok(tn) = self.test_nodes.get_node(nid)
                && let Ok(nd) = self.served_test_node_data(tn)
                && let Ok(ev) = EventMessage::node_added(&nd)
            {
                self.broadcast_event(&ev);
            }
        }
        Ok(serde_json::Value::Null)
    }

    // ========================================================================
    // Group 5: Attributes, Commands & Raw Subscriptions
    // ========================================================================

    async fn cmd_read_attribute(
        &self,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, ServerCommandError> {
        let node_id = Self::require_node_id(args)?;
        let fabric_filtered = args
            .get("fabric_filtered")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);

        let raw_paths: Vec<String> = match args.get("attribute_path") {
            Some(serde_json::Value::String(s)) => vec![s.clone()],
            Some(serde_json::Value::Array(arr)) if !arr.is_empty() => {
                let mut list = Vec::with_capacity(arr.len());
                for item in arr {
                    let Some(s) = item.as_str() else {
                        return Err(ServerCommandError::invalid_args(
                            "attribute_path array elements must be strings",
                        ));
                    };
                    list.push(s.to_string());
                }
                list
            }
            _ => {
                return Err(ServerCommandError::invalid_args(
                    "attribute_path must be a path string or non-empty array of path strings",
                ));
            }
        };

        for p in &raw_paths {
            AttributePath::parse(p)?;
        }

        if is_test_node_id(node_id) {
            let res = self
                .test_nodes
                .read_attribute(node_id, &raw_paths, Some(fabric_filtered))?;
            if res.is_empty() {
                return Err(ServerCommandError::stack_error(
                    "read_attribute returned 0 attributes",
                ));
            }
            return serde_json::to_value(res)
                .map_err(|e| ServerCommandError::stack_error(e.to_string()));
        }

        let node = self
            .controller
            .node(node_id)
            .await
            .map_err(|_| ServerCommandError::NodeNotExists { node_id })?;
        let node_data = self.build_commissioned_node_data(node_id).await?;
        let ep_tree = node.endpoint_tree().await.ok();

        // Expand concrete and wildcard paths, then execute in batches of READ_ATTRIBUTE_BATCH_SIZE (9)
        let mut expanded_paths: Vec<AttributePath> = Vec::new();
        let mut out = AttributesData::new();

        for raw_p in &raw_paths {
            let parsed = AttributePath::parse(raw_p)?;
            if parsed.is_concrete() {
                if !expanded_paths.contains(&parsed) {
                    expanded_paths.push(parsed);
                }
            } else {
                // First match any synthesized / cached attributes on `node_data.attributes`
                let matched_cached = self
                    .codec
                    .expand_attribute_path(raw_p, &node_data.attributes)?;
                for (k, v) in matched_cached {
                    out.insert(k, v);
                }
                let tree_expanded = self.codec.expand_wildcard_paths_with_tree(
                    raw_p,
                    ep_tree.as_ref(),
                    &node_data.attributes,
                )?;
                for p in tree_expanded {
                    if !expanded_paths.contains(&p) {
                        expanded_paths.push(p);
                    }
                }
            }
        }

        for batch in expanded_paths.chunks(READ_ATTRIBUTE_BATCH_SIZE) {
            let im_paths: Vec<AttrPath> = batch
                .iter()
                .map(|p| AttrPath::new(p.endpoint_id(), p.cluster_id(), p.attribute_id()))
                .collect();
            if let Ok(reports) = node.read_paths(&im_paths).await {
                for rep in reports {
                    let key = format!("{}/{}/{}", rep.endpoint_id, rep.cluster_id, rep.attr_id);
                    // Only overwrite if not already a richer synthesized structure or if explicitly read
                    if let Ok(val) = self.codec.decode_attribute_owned_tlv_to_json(
                        rep.cluster_id,
                        rep.attr_id,
                        &rep.value_tlv,
                    ) {
                        if !node_data.attributes.contains_key(&key) || batch.len() == 1 {
                            out.insert(key, val);
                        } else if let Some(existing) = node_data.attributes.get(&key) {
                            out.entry(key).or_insert_with(|| existing.clone());
                        }
                    }
                }
            }
            for p in batch {
                if let Some(existing) = node_data.attributes.get(p.as_str()) {
                    out.insert(p.as_str().to_string(), existing.clone());
                }
            }
        }

        if out.is_empty() {
            return Err(ServerCommandError::stack_error(
                "read_attribute returned 0 attributes",
            ));
        }

        serde_json::to_value(out).map_err(|e| ServerCommandError::stack_error(e.to_string()))
    }

    async fn cmd_write_attribute(
        &self,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, ServerCommandError> {
        let node_id = Self::require_node_id(args)?;
        let Some(path_str) = args
            .get("attribute_path")
            .and_then(serde_json::Value::as_str)
        else {
            return Err(ServerCommandError::invalid_args(
                "Missing required string argument: attribute_path",
            ));
        };
        let Some(value) = args.get("value") else {
            return Err(ServerCommandError::invalid_args(
                "Missing required argument: value",
            ));
        };

        let timed_ms = match args.get("timed_request_timeout_ms") {
            None | Some(serde_json::Value::Null) => None,
            Some(v) => {
                let ms = json_as_u64(v).ok_or_else(|| {
                    ServerCommandError::invalid_args(
                        "timed_request_timeout_ms must be a positive integer",
                    )
                })?;
                if ms == 0 {
                    return Err(ServerCommandError::invalid_args(
                        "timed_request_timeout_ms must be > 0",
                    ));
                }
                Some(ms)
            }
        };

        let parsed_path = AttributePath::parse(path_str)?;
        let Some(cluster_id) = parsed_path.cluster_id() else {
            return Err(ServerCommandError::invalid_args(
                "write_attribute requires a concrete cluster_id",
            ));
        };
        let Some(attribute_id) = parsed_path.attribute_id() else {
            return Err(ServerCommandError::invalid_args(
                "write_attribute requires a concrete attribute_id",
            ));
        };

        if is_group_node_id(node_id) {
            if parsed_path.endpoint_id().is_some() {
                return Err(ServerCommandError::invalid_args(
                    "Group write_attribute requires wildcard endpoint `*`",
                ));
            }
            if timed_ms.is_some() {
                return Err(ServerCommandError::invalid_args(
                    "Group write_attribute cannot specify timed_request_timeout_ms",
                ));
            }
            let _encoded =
                self.codec
                    .encode_attribute_from_json(cluster_id, attribute_id, value)?;
            return Ok(serde_json::Value::Null);
        }

        if is_test_node_id(node_id) {
            let status_list = self
                .test_nodes
                .write_attribute(node_id, path_str, value.clone())?;
            return serde_json::to_value(status_list)
                .map_err(|e| ServerCommandError::stack_error(e.to_string()));
        }

        let node = self
            .controller
            .node(node_id)
            .await
            .map_err(|_| ServerCommandError::NodeNotExists { node_id })?;
        let encoded_tlv = self
            .codec
            .encode_attribute_from_json(cluster_id, attribute_id, value)?;
        let timed = timed_ms.map(Duration::from_millis);

        let target_endpoints: Vec<u16> = match parsed_path.endpoint_id() {
            Some(ep) => vec![ep],
            None => {
                let eps = node.endpoints().await.unwrap_or_default();
                let mut matched: Vec<u16> = eps
                    .into_iter()
                    .filter(|e| e.server_clusters.contains(&cluster_id))
                    .map(|e| e.endpoint_id)
                    .collect();
                if matched.is_empty() {
                    matched.push(0);
                }
                matched
            }
        };

        let mut results = Vec::with_capacity(target_endpoints.len());
        for ep in target_endpoints {
            node.write_attr_raw(
                EndpointId(ep),
                ClusterId(cluster_id),
                AttrId(attribute_id),
                encoded_tlv.as_bytes(),
                timed,
            )
            .await
            .map_err(ServerCommandError::from_controller_error)?;

            // Persist to ControllerStore so subsequent get_node / read_attribute sees the written TLV
            let next_ver = self
                .controller
                .attribute_cache()
                .get_cluster_data_version(node_id, ep, cluster_id)
                .unwrap_or(1);
            let rec = CachedAttributeRecord {
                node_id,
                endpoint_id: ep,
                cluster_id,
                attr_id: attribute_id,
                tlv_bytes: encoded_tlv.as_bytes().to_vec(),
                data_version: next_ver,
                updated_at: SystemTime::now(),
            };
            self.controller
                .store()
                .put_attribute(
                    &rec,
                    AttributeCachePersistencePolicy::AllSubscribedAttributes,
                )
                .await
                .ok();

            results.push(TestAttributeWriteStatus {
                path: TestAttributeWritePath {
                    endpoint_id: ep,
                    cluster_id,
                    attribute_id,
                },
                status: 0,
                cluster_status: None,
            });
        }

        serde_json::to_value(results).map_err(|e| ServerCommandError::stack_error(e.to_string()))
    }

    async fn cmd_device_command(
        &self,
        session: &Arc<WebSocketSession>,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, ServerCommandError> {
        let node_id = Self::require_node_id(args)?;
        let Some(cluster_id) = args
            .get("cluster_id")
            .or_else(|| args.get("clusterId"))
            .and_then(json_as_u64)
            .and_then(|v| u32::try_from(v).ok())
        else {
            return Err(ServerCommandError::invalid_args(
                "Missing or invalid cluster_id",
            ));
        };
        let Some(command_name) = args
            .get("command_name")
            .or_else(|| args.get("commandName"))
            .and_then(serde_json::Value::as_str)
            .filter(|s| !s.trim().is_empty())
        else {
            return Err(ServerCommandError::invalid_args(
                "Missing required string argument: command_name",
            ));
        };
        let payload = args
            .get("payload")
            .cloned()
            .unwrap_or_else(|| serde_json::Value::Object(serde_json::Map::new()));

        let endpoint_id = match args.get("endpoint_id").or_else(|| args.get("endpointId")) {
            None | Some(serde_json::Value::Null) => None,
            Some(v) => {
                let ep = json_as_u64(v)
                    .and_then(|u| u16::try_from(u).ok())
                    .ok_or_else(|| {
                        ServerCommandError::invalid_args(
                            "endpoint_id must be a uint16 integer when provided",
                        )
                    })?;
                Some(ep)
            }
        };

        let timed_ms = match args.get("timed_request_timeout_ms") {
            None | Some(serde_json::Value::Null) => None,
            Some(v) => Some(json_as_u64(v).ok_or_else(|| {
                ServerCommandError::invalid_args("timed_request_timeout_ms must be an integer")
            })?),
        };
        let interaction_ms = match args.get("interaction_timeout_ms") {
            None | Some(serde_json::Value::Null) => None,
            Some(v) => Some(json_as_u64(v).ok_or_else(|| {
                ServerCommandError::invalid_args("interaction_timeout_ms must be an integer")
            })?),
        };

        // Group target: bypass deduplication
        if is_group_node_id(node_id) {
            if endpoint_id.is_some() {
                return Err(ServerCommandError::invalid_args(
                    "Group device_command must not specify endpoint_id",
                ));
            }
            if timed_ms.is_some() || interaction_ms.is_some() {
                return Err(ServerCommandError::invalid_args(
                    "Group device_command must not specify timeouts",
                ));
            }
            let _encoded = self
                .codec
                .encode_command_request(cluster_id, command_name, &payload)?;
            return Ok(serde_json::Value::Null);
        }

        let Some(ep) = endpoint_id else {
            return Err(ServerCommandError::invalid_args(
                "Unicast device_command requires endpoint_id",
            ));
        };

        let dedup_key = build_device_command_dedup_key_with_timeouts(
            node_id,
            ep,
            cluster_id,
            command_name,
            timed_ms,
            interaction_ms,
            &payload,
        );

        let cmd_name_owned = command_name.to_string();
        let payload_owned = payload.clone();

        let dedup_res = session
            .deduplicate_unicast_invoke(dedup_key, || async {
                self.execute_unicast_device_command(
                    node_id,
                    ep,
                    cluster_id,
                    &cmd_name_owned,
                    &payload_owned,
                    timed_ms,
                )
                .await
                .map_err(|e| e.to_error_result("0"))
            })
            .await;

        match dedup_res {
            Ok(val) => Ok(val),
            Err(err_msg) => Err(Self::error_result_to_command_error(err_msg)),
        }
    }

    async fn execute_unicast_device_command(
        &self,
        node_id: u64,
        endpoint_id: u16,
        cluster_id: u32,
        command_name: &str,
        payload: &serde_json::Value,
        timed_ms: Option<u64>,
    ) -> Result<serde_json::Value, ServerCommandError> {
        let (cmd_id, payload_tlv, requires_timed) =
            self.codec
                .encode_command_request(cluster_id, command_name, payload)?;

        if is_test_node_id(node_id) {
            return Ok(self.test_nodes.device_command(
                node_id,
                Some(endpoint_id),
                cluster_id,
                command_name,
                payload,
            )?);
        }

        let node = self
            .controller
            .node(node_id)
            .await
            .map_err(|_| ServerCommandError::NodeNotExists { node_id })?;
        let timed = timed_ms
            .map(Duration::from_millis)
            .or_else(|| requires_timed.then_some(Duration::from_secs(10)));

        let maybe_resp = node
            .invoke_raw(
                EndpointId(endpoint_id),
                ClusterId(cluster_id),
                CmdId(cmd_id),
                payload_tlv.as_ref().map(OwnedTlv::as_bytes),
                timed,
            )
            .await
            .map_err(ServerCommandError::from_controller_error)?;

        match maybe_resp {
            Some(resp_tlv) if !resp_tlv.is_empty() => Ok(self
                .codec
                .decode_command_owned_tlv_to_json(cluster_id, cmd_id, &resp_tlv)?),
            _ => Ok(serde_json::Value::Null),
        }
    }

    fn error_result_to_command_error(err: ErrorResultMessage) -> ServerCommandError {
        let details = err.details.unwrap_or_default();
        match err.error_code {
            ServerErrorCode::NodeNotExists => ServerCommandError::InvalidArguments {
                details,
                reason: err.reason,
            },
            ServerErrorCode::InvalidCommand => ServerCommandError::InvalidCommand(details),
            ServerErrorCode::InvalidArguments => ServerCommandError::InvalidArguments {
                details,
                reason: err.reason,
            },
            _ => ServerCommandError::StackError {
                details,
                status: err.status,
                cluster_status: err.cluster_status,
            },
        }
    }

    async fn cmd_batched_device_commands(
        &self,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, ServerCommandError> {
        let node_id = Self::require_node_id(args)?;
        if is_group_node_id(node_id) {
            return Err(ServerCommandError::invalid_args(
                "batched_device_commands does not support group node IDs",
            ));
        }

        let Some(cmds_val) = args.get("commands") else {
            return Err(ServerCommandError::invalid_args(
                "Missing required argument: commands",
            ));
        };
        let items: Vec<BatchedCommandItem> = serde_json::from_value(cmds_val.clone())
            .map_err(|e| ServerCommandError::invalid_args(format!("Invalid commands list: {e}")))?;

        if items.is_empty() {
            return Err(ServerCommandError::invalid_args(
                "batched_device_commands requires at least one command",
            ));
        }
        if items.len() > MAX_PATHS_PER_INVOKE {
            return Err(ServerCommandError::invalid_args(format!(
                "batched_device_commands exceeds maxPathsPerInvoke ({MAX_PATHS_PER_INVOKE})"
            )));
        }
        for item in &items {
            if item.cluster_id == WEBRTC_TRANSPORT_PROVIDER_CLUSTER_ID {
                return Err(ServerCommandError::invalid_args(
                    "batched_device_commands cannot target WebRTCTransportProvider cluster (0x0553)",
                ));
            }
        }

        let timed_ms = match args.get("timed_request_timeout_ms") {
            None | Some(serde_json::Value::Null) => None,
            Some(v) => Some(json_as_u64(v).ok_or_else(|| {
                ServerCommandError::invalid_args("timed_request_timeout_ms must be an integer")
            })?),
        };

        // Validate and encode all commands upfront
        let mut encoded_batch = Vec::with_capacity(items.len());
        for (idx, item) in items.iter().enumerate() {
            let payload = item
                .payload
                .clone()
                .unwrap_or_else(|| serde_json::Value::Object(serde_json::Map::new()));
            let (cmd_id, payload_tlv, requires_timed) =
                self.codec
                    .encode_command_request(item.cluster_id, &item.command_name, &payload)?;
            let cmd_ref = u16::try_from(idx).unwrap_or(0);
            encoded_batch.push((
                cmd_ref,
                item.endpoint_id,
                item.cluster_id,
                cmd_id,
                payload_tlv,
                requires_timed,
            ));
        }

        if is_test_node_id(node_id) {
            let test_reqs: Vec<TestBatchedCommandReq> = items
                .into_iter()
                .map(|i| TestBatchedCommandReq {
                    endpoint_id: i.endpoint_id,
                    cluster_id: i.cluster_id,
                    command_name: i.command_name,
                    payload: i.payload,
                })
                .collect();
            let res = self
                .test_nodes
                .batched_device_commands(node_id, &test_reqs)?;
            return serde_json::to_value(res)
                .map_err(|e| ServerCommandError::stack_error(e.to_string()));
        }

        let node = self
            .controller
            .node(node_id)
            .await
            .map_err(|_| ServerCommandError::NodeNotExists { node_id })?;

        let mut results_by_ref: BTreeMap<u16, BatchedCommandResult> = BTreeMap::new();
        for (cmd_ref, ep, cl, cmd_id, payload_tlv, requires_timed) in &encoded_batch {
            let timed = timed_ms
                .map(Duration::from_millis)
                .or_else(|| requires_timed.then_some(Duration::from_secs(10)));
            match node
                .invoke_raw(
                    EndpointId(*ep),
                    ClusterId(*cl),
                    CmdId(*cmd_id),
                    payload_tlv.as_ref().map(OwnedTlv::as_bytes),
                    timed,
                )
                .await
            {
                Ok(maybe_resp) => {
                    let decoded_resp = match maybe_resp {
                        Some(tlv) if !tlv.is_empty() => self
                            .codec
                            .decode_command_owned_tlv_to_json(*cl, *cmd_id, &tlv)
                            .ok(),
                        _ => None,
                    };
                    results_by_ref.insert(
                        *cmd_ref,
                        BatchedCommandResult {
                            status: 0,
                            cluster_status: None,
                            response: decoded_resp,
                        },
                    );
                }
                Err(ControllerError::Protocol { status, .. }) => {
                    results_by_ref.insert(
                        *cmd_ref,
                        BatchedCommandResult {
                            status: status.map_or(NO_COMMAND_RESPONSE_STATUS, |s| s as u8),
                            cluster_status: None,
                            response: None,
                        },
                    );
                }
                Err(_) => {
                    // Omit from `results_by_ref` so fallback `0xCC` (`NO_COMMAND_RESPONSE`) is applied
                }
            }
        }

        let mut final_results = Vec::with_capacity(encoded_batch.len());
        for (cmd_ref, ..) in encoded_batch {
            let item_res = results_by_ref
                .remove(&cmd_ref)
                .unwrap_or(BatchedCommandResult {
                    status: NO_COMMAND_RESPONSE_STATUS,
                    cluster_status: None,
                    response: None,
                });
            final_results.push(item_res);
        }

        serde_json::to_value(final_results)
            .map_err(|e| ServerCommandError::stack_error(e.to_string()))
    }

    async fn cmd_read(
        &self,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, ServerCommandError> {
        let node_id = Self::require_node_id(args)?;
        let fabric_filtered = args
            .get("fabric_filtered")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(true);

        let attr_paths: Vec<String> = match args.get("attribute_paths") {
            None | Some(serde_json::Value::Null) => Vec::new(),
            Some(v) => serde_json::from_value(v.clone()).map_err(|e| {
                ServerCommandError::invalid_args(format!("Invalid attribute_paths: {e}"))
            })?,
        };
        let event_paths: Vec<EventPathArg> = match args.get("event_paths") {
            None | Some(serde_json::Value::Null) => Vec::new(),
            Some(v) => serde_json::from_value(v.clone()).map_err(|e| {
                ServerCommandError::invalid_args(format!("Invalid event_paths: {e}"))
            })?,
        };
        let dv_filters: Vec<DataVersionFilterArg> = match args.get("data_version_filters") {
            None | Some(serde_json::Value::Null) => Vec::new(),
            Some(v) => serde_json::from_value(v.clone()).map_err(|e| {
                ServerCommandError::invalid_args(format!("Invalid data_version_filters: {e}"))
            })?,
        };

        if attr_paths.is_empty() && event_paths.is_empty() {
            return Err(ServerCommandError::invalid_args(
                "read requires at least one attribute_paths or event_paths entry",
            ));
        }

        for p in &attr_paths {
            AttributePath::parse(p)?;
        }
        for ep in &event_paths {
            AttributePath::parse(&ep.path)?;
        }
        for f in &dv_filters {
            AttributePath::validate_two_segment_cluster_path(&f.path)?;
        }

        if is_test_node_id(node_id) {
            let report = self
                .test_nodes
                .read(node_id, &attr_paths, Some(fabric_filtered))?;
            return serde_json::to_value(report)
                .map_err(|e| ServerCommandError::stack_error(e.to_string()));
        }

        let node_data = self.build_commissioned_node_data(node_id).await?;
        let attributes = if attr_paths.is_empty() {
            AttributesData::new()
        } else {
            self.codec
                .expand_attribute_paths(&attr_paths, &node_data.attributes)?
        };

        Ok(serde_json::json!({
            "attributes": attributes,
            "events": Vec::<MatterNodeEvent>::new(),
        }))
    }

    fn ensure_manual_subscription_mode(&self, command: &str) -> Result<(), ServerCommandError> {
        if self.config.auto_subscription_enabled {
            return Err(ServerCommandError::invalid_args(format!(
                "{command} is only available when --disable-auto-subscription is enabled"
            )));
        }
        Ok(())
    }

    async fn handle_subscribe_command(
        &self,
        session: &Arc<WebSocketSession>,
        message_id: &str,
        args_val: &serde_json::Value,
    ) -> Result<WsResultMessage, SessionError> {
        let outcome: Result<(u64, u32, serde_json::Value), ServerCommandError> = async {
            self.ensure_manual_subscription_mode("subscribe")?;
            let args: SubscribeCommandArgs = serde_json::from_value(args_val.clone())
                .map_err(|e| ServerCommandError::invalid_args(e.to_string()))?;

            let auto_sub_active = self
                .state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .auto_subscribed_nodes
                .contains(&args.node_id);
            if auto_sub_active {
                return Err(ServerCommandError::invalid_args(format!(
                    "Node {} has auto-subscription enabled; call disable_auto_subscription first",
                    args.node_id
                )));
            }

            if !args.keep_subscriptions {
                for other_sess in self.active_sessions() {
                    other_sess
                        .end_all_raw_subscriptions_for_node(Some(args.node_id))
                        .ok();
                }
            }

            let parsed_attr_paths: Vec<AttributePath> = args
                .attribute_paths
                .as_deref()
                .unwrap_or_default()
                .iter()
                .map(|p| AttributePath::parse(p))
                .collect::<Result<Vec<_>, _>>()?;
            let parsed_event_paths: Vec<AttributePath> = args
                .event_paths
                .as_deref()
                .unwrap_or_default()
                .iter()
                .map(|ep| AttributePath::parse(&ep.path))
                .collect::<Result<Vec<_>, _>>()?;

            let subscription_id = session.allocate_raw_subscription_id();
            session.register_raw_subscription(
                args.node_id,
                subscription_id,
                parsed_attr_paths.clone(),
                parsed_event_paths,
                args.min_interval,
                args.max_interval,
                args.fabric_filtered,
                None,
            );

            let attributes = if is_test_node_id(args.node_id) {
                let raw_list = args.attribute_paths.clone().unwrap_or_default();
                if raw_list.is_empty() {
                    AttributesData::new()
                } else {
                    self.test_nodes.read_attribute(
                        args.node_id,
                        &raw_list,
                        Some(args.fabric_filtered),
                    )?
                }
            } else {
                let node_data = self.build_commissioned_node_data(args.node_id).await?;
                let raw_list = args.attribute_paths.clone().unwrap_or_default();
                if raw_list.is_empty() {
                    AttributesData::new()
                } else {
                    self.codec
                        .expand_attribute_paths(&raw_list, &node_data.attributes)?
                }
            };

            let priming = serde_json::json!({
                "subscription_id": subscription_id,
                "attributes": attributes,
                "events": Vec::<MatterNodeEvent>::new(),
            });
            Ok((args.node_id, subscription_id, priming))
        }
        .await;

        match outcome {
            Ok((node_id, subscription_id, priming_val)) => {
                let res_msg = WsResultMessage::Success(SuccessResultMessage {
                    message_id: message_id.to_string(),
                    result: priming_val,
                });
                session.send_result_message(&res_msg)?;
                session.complete_raw_subscription_priming(node_id, subscription_id)?;
                Ok(res_msg)
            }
            Err(err) => {
                let res_msg = WsResultMessage::Error(err.to_error_result(message_id));
                session.send_result_message(&res_msg)?;
                Ok(res_msg)
            }
        }
    }

    fn cmd_unsubscribe(
        &self,
        session: &Arc<WebSocketSession>,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, ServerCommandError> {
        self.ensure_manual_subscription_mode("unsubscribe")?;
        let node_id = Self::require_node_id(args)?;
        let Some(subscription_id) = args
            .get("subscription_id")
            .or_else(|| args.get("subscriptionId"))
            .and_then(json_as_u64)
            .and_then(|v| u32::try_from(v).ok())
        else {
            return Err(ServerCommandError::invalid_args(
                "Missing or invalid subscription_id",
            ));
        };

        session
            .unsubscribe_raw(node_id, subscription_id)
            .map_err(|e| ServerCommandError::invalid_args(e.to_string()))?;
        Ok(serde_json::Value::Null)
    }

    async fn cmd_enable_auto_subscription(
        &self,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, ServerCommandError> {
        self.ensure_manual_subscription_mode("enable_auto_subscription")?;
        let node_id = Self::require_node_id(args)?;

        if is_test_node_id(node_id) {
            let _test_node = self.test_nodes.get_node(node_id)?;
            self.state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .auto_subscribed_nodes
                .insert(node_id);
            return Ok(serde_json::Value::Null);
        }

        let node = self
            .controller
            .node(node_id)
            .await
            .map_err(|_| ServerCommandError::NodeNotExists { node_id })?;

        let sub_fut = node.start_subscription(SubscribeConfig::default());
        match tokio::time::timeout(self.config.case_connection_timeout, sub_fut).await {
            Ok(Ok(_)) => {
                self.state
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .auto_subscribed_nodes
                    .insert(node_id);
                Ok(serde_json::Value::Null)
            }
            Ok(Err(e)) => Err(ServerCommandError::NodeNotReady {
                node_id,
                details: format!("Node {node_id} failed to establish auto-subscription: {e}"),
            }),
            Err(_) => Err(ServerCommandError::NodeNotReady {
                node_id,
                details: format!("Node {node_id} timed out waiting for auto-subscription"),
            }),
        }
    }

    async fn cmd_disable_auto_subscription(
        &self,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, ServerCommandError> {
        self.ensure_manual_subscription_mode("disable_auto_subscription")?;
        let node_id = Self::require_node_id(args)?;

        if is_test_node_id(node_id) {
            let _test_node = self.test_nodes.get_node(node_id)?;
        } else {
            let exists = self
                .controller
                .store()
                .get_node(node_id)
                .await
                .map_err(|e| ServerCommandError::stack_error(e.to_string()))?
                .is_some();
            if !exists {
                return Err(ServerCommandError::NodeNotExists { node_id });
            }
        }

        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .auto_subscribed_nodes
            .remove(&node_id);
        Ok(serde_json::Value::Null)
    }

    // ========================================================================
    // Group 6: ACL, Bindings & ICD Management
    // ========================================================================

    async fn cmd_set_acl_entry(
        &self,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, ServerCommandError> {
        let node_id = Self::require_node_id(args)?;
        let Some(entries_arr) = args.get("entry").and_then(serde_json::Value::as_array) else {
            return Err(ServerCommandError::invalid_args(
                "Missing required array argument: entry",
            ));
        };

        let controller_node_id = self.controller.identity().controller_node_id().get();
        let default_fab_idx = self.controller.identity().fab_idx().get();

        // Build tag-based JSON array for AccessControl.acl ("0/31/0"), stripping self-node (`node_id`)
        // from `subjects` so a node never lists itself as a subject in its own ACL entry.
        let mut normalized_entries = Vec::with_capacity(entries_arr.len());
        let mut typed_acl_entries = Vec::new();

        for raw_entry in entries_arr {
            let Some(obj) = raw_entry.as_object() else {
                return Err(ServerCommandError::invalid_args(
                    "Each ACL entry must be a JSON object",
                ));
            };
            let privilege = obj
                .get("privilege")
                .or_else(|| obj.get("1"))
                .and_then(json_as_u64)
                .and_then(|v| u8::try_from(v).ok())
                .ok_or_else(|| {
                    ServerCommandError::invalid_args("ACL entry requires privilege (1..=5)")
                })?;
            let auth_mode = obj
                .get("auth_mode")
                .or_else(|| obj.get("authMode"))
                .or_else(|| obj.get("2"))
                .and_then(json_as_u64)
                .and_then(|v| u8::try_from(v).ok())
                .ok_or_else(|| {
                    ServerCommandError::invalid_args("ACL entry requires auth_mode (1..=3)")
                })?;
            let fab_idx = obj
                .get("fabric_index")
                .or_else(|| obj.get("fabricIndex"))
                .or_else(|| obj.get("254"))
                .and_then(json_as_u64)
                .and_then(|v| u8::try_from(v).ok())
                .unwrap_or(default_fab_idx);

            let mut filtered_subjects: Vec<u64> = Vec::new();
            let subjects_json = match obj.get("subjects").or_else(|| obj.get("3")) {
                None | Some(serde_json::Value::Null) => serde_json::Value::Null,
                Some(serde_json::Value::Array(arr)) => {
                    for s in arr {
                        let Some(sub_id) = json_as_u64(s) else {
                            return Err(ServerCommandError::invalid_args(
                                "ACL entry subject must be an integer",
                            ));
                        };
                        if sub_id != node_id {
                            filtered_subjects.push(sub_id);
                        }
                    }
                    serde_json::json!(filtered_subjects)
                }
                Some(_) => {
                    return Err(ServerCommandError::invalid_args(
                        "ACL entry subjects must be an array or null",
                    ));
                }
            };

            let mut typed_targets = Vec::new();
            let targets_json = match obj.get("targets").or_else(|| obj.get("4")) {
                None | Some(serde_json::Value::Null) => serde_json::Value::Null,
                Some(serde_json::Value::Array(arr)) => {
                    let mut out_targets = Vec::with_capacity(arr.len());
                    for t in arr {
                        let Some(tobj) = t.as_object() else {
                            return Err(ServerCommandError::invalid_args(
                                "ACL target entry must be an object",
                            ));
                        };
                        let cl = tobj
                            .get("cluster")
                            .or_else(|| tobj.get("0"))
                            .and_then(json_as_u64)
                            .and_then(|v| u32::try_from(v).ok());
                        let ep = tobj
                            .get("endpoint")
                            .or_else(|| tobj.get("1"))
                            .and_then(json_as_u64)
                            .and_then(|v| u16::try_from(v).ok());
                        let dt = tobj
                            .get("device_type")
                            .or_else(|| tobj.get("deviceType"))
                            .or_else(|| tobj.get("2"))
                            .and_then(json_as_u64)
                            .and_then(|v| u32::try_from(v).ok());
                        if cl.is_some() || ep.is_some() || dt.is_some() {
                            typed_targets.push(AclTarget {
                                cluster: cl,
                                endpoint: ep,
                                device_type: dt,
                            });
                        }
                        out_targets.push(serde_json::json!({
                            "0": cl,
                            "1": ep,
                            "2": dt,
                        }));
                    }
                    serde_json::Value::Array(out_targets)
                }
                Some(_) => {
                    return Err(ServerCommandError::invalid_args(
                        "ACL entry targets must be an array or null",
                    ));
                }
            };

            let priv_enum = match privilege {
                1 => AclPrivilege::View,
                2 => AclPrivilege::ProxyView,
                3 => AclPrivilege::Operate,
                4 => AclPrivilege::Manage,
                5 => AclPrivilege::Administer,
                _ => {
                    return Err(ServerCommandError::invalid_args(format!(
                        "Invalid ACL privilege {privilege}"
                    )));
                }
            };
            let auth_enum = match auth_mode {
                1 => AclAuthMode::Pase,
                2 => AclAuthMode::Case,
                3 => AclAuthMode::Group,
                _ => {
                    return Err(ServerCommandError::invalid_args(format!(
                        "Invalid ACL auth_mode {auth_mode}"
                    )));
                }
            };

            let mut subjects_for_typed = filtered_subjects.clone();
            if priv_enum == AclPrivilege::Administer && subjects_for_typed.is_empty() {
                subjects_for_typed.push(controller_node_id);
            }
            if !subjects_for_typed.is_empty() {
                typed_acl_entries.push(AclEntry {
                    privilege: priv_enum,
                    auth_mode: auth_enum,
                    subjects: subjects_for_typed,
                    targets: typed_targets,
                    fabric_index: fab_idx,
                });
            }

            normalized_entries.push(serde_json::json!({
                "1": privilege,
                "2": auth_mode,
                "3": subjects_json,
                "4": targets_json,
                "254": fab_idx,
            }));
        }

        if !is_test_node_id(node_id)
            && let Ok(node) = self.controller.node(node_id).await
        {
            if !typed_acl_entries
                .iter()
                .any(|e| e.privilege == AclPrivilege::Administer)
            {
                typed_acl_entries.insert(
                    0,
                    AclEntry {
                        privilege: AclPrivilege::Administer,
                        auth_mode: AclAuthMode::Case,
                        subjects: vec![controller_node_id],
                        targets: Vec::new(),
                        fabric_index: default_fab_idx,
                    },
                );
            }
            node.acl().write_entries(&typed_acl_entries).await.ok();
        }

        let write_args = serde_json::json!({
            "node_id": node_id,
            "attribute_path": "0/31/0",
            "value": normalized_entries,
        });
        self.cmd_write_attribute(&write_args).await
    }

    async fn cmd_set_node_binding(
        &self,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, ServerCommandError> {
        let node_id = Self::require_node_id(args)?;
        let Some(endpoint_id) = args
            .get("endpoint")
            .or_else(|| args.get("endpoint_id"))
            .or_else(|| args.get("endpointId"))
            .and_then(json_as_u64)
            .and_then(|v| u16::try_from(v).ok())
        else {
            return Err(ServerCommandError::invalid_args(
                "Missing required uint16 argument: endpoint",
            ));
        };
        let Some(bindings_arr) = args
            .get("bindings")
            .or_else(|| args.get("binding"))
            .and_then(serde_json::Value::as_array)
        else {
            return Err(ServerCommandError::invalid_args(
                "Missing required array argument: bindings",
            ));
        };

        let default_fab_idx = self.controller.identity().fab_idx().get();
        let mut normalized_bindings = Vec::with_capacity(bindings_arr.len());
        let mut typed_bindings = Vec::new();

        for raw_b in bindings_arr {
            let Some(obj) = raw_b.as_object() else {
                return Err(ServerCommandError::invalid_args(
                    "Each binding entry must be a JSON object",
                ));
            };
            let target_node = obj
                .get("node")
                .or_else(|| obj.get("1"))
                .and_then(json_as_u64);
            let target_group = obj
                .get("group")
                .or_else(|| obj.get("2"))
                .and_then(json_as_u64)
                .and_then(|v| u16::try_from(v).ok());
            let target_ep = obj
                .get("endpoint")
                .or_else(|| obj.get("3"))
                .and_then(json_as_u64)
                .and_then(|v| u16::try_from(v).ok());
            let target_cl = obj
                .get("cluster")
                .or_else(|| obj.get("4"))
                .and_then(json_as_u64)
                .and_then(|v| u32::try_from(v).ok());
            let fab_idx = obj
                .get("fabric_index")
                .or_else(|| obj.get("fabricIndex"))
                .or_else(|| obj.get("254"))
                .and_then(json_as_u64)
                .and_then(|v| u8::try_from(v).ok())
                .unwrap_or(default_fab_idx);

            let bt = BindingTarget {
                node: target_node,
                group: target_group,
                endpoint: target_ep,
                cluster: target_cl,
                fabric_index: fab_idx,
            };
            if bt.validate().is_ok() {
                typed_bindings.push(bt);
            }

            normalized_bindings.push(serde_json::json!({
                "1": target_node,
                "2": target_group,
                "3": target_ep,
                "4": target_cl,
                "254": fab_idx,
            }));
        }

        if !is_test_node_id(node_id)
            && let Ok(node) = self.controller.node(node_id).await
        {
            node.bindings()
                .write_entries(endpoint_id, &typed_bindings)
                .await
                .ok();
        }

        let attr_path = format!("{endpoint_id}/30/0");
        let write_args = serde_json::json!({
            "node_id": node_id,
            "attribute_path": attr_path,
            "value": normalized_bindings,
        });
        self.cmd_write_attribute(&write_args).await
    }

    async fn compute_icd_state(&self, node_id: u64) -> Result<IcdStateData, ServerCommandError> {
        if is_test_node_id(node_id) {
            let tn = self.test_nodes.get_node(node_id)?;
            let supported = tn.attributes.keys().any(|k| k.starts_with("0/70/"));
            let lit_supported = is_long_idle_time_capable(&tn.attributes);
            let registered = tn
                .attributes
                .get("0/70/3")
                .and_then(serde_json::Value::as_array)
                .is_some_and(|a| !a.is_empty());
            let operating_mode = if !supported {
                None
            } else if is_long_idle_time_device(&tn.attributes) {
                Some("LIT".to_string())
            } else {
                Some("SIT".to_string())
            };
            return Ok(IcdStateData {
                supported,
                lit_supported,
                registered,
                operating_mode,
                awake: supported.then_some(tn.available),
                available: Some(tn.available),
                next_expected_checkin: None,
            });
        }

        let Some(rec) = self
            .controller
            .store()
            .get_node(node_id)
            .await
            .map_err(|e| ServerCommandError::stack_error(e.to_string()))?
        else {
            return Err(ServerCommandError::NodeNotExists { node_id });
        };
        let nd = self.build_commissioned_node_data(node_id).await?;
        let supported = rec.is_icd_lit
            || rec.icd_registration.is_some()
            || nd.attributes.keys().any(|k| k.starts_with("0/70/"));
        let lit_supported = rec.is_icd_lit || is_long_idle_time_capable(&nd.attributes);
        let registered = rec.icd_registration.is_some()
            || nd
                .attributes
                .get("0/70/3")
                .and_then(serde_json::Value::as_array)
                .is_some_and(|a| !a.is_empty());
        let operating_mode = if !supported {
            None
        } else if rec.is_icd_lit || is_long_idle_time_device(&nd.attributes) {
            Some("LIT".to_string())
        } else {
            Some("SIT".to_string())
        };

        // Awake only while the Node Subscription reports, not while a LIT ICD sleeps (ticket 30).
        let awake =
            self.controller.node(node_id).await.is_ok_and(|node| {
                matches!(node.connectivity(), NodeConnectivity::Connected { .. })
            });
        Ok(IcdStateData {
            supported,
            lit_supported,
            registered,
            operating_mode,
            awake: supported.then_some(awake),
            available: Some(nd.available),
            next_expected_checkin: None,
        })
    }

    async fn cmd_get_icd_state(
        &self,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, ServerCommandError> {
        let node_id = Self::require_node_id(args)?;
        let state = self.compute_icd_state(node_id).await?;
        serde_json::to_value(state).map_err(|e| ServerCommandError::stack_error(e.to_string()))
    }

    async fn cmd_register_icd(
        &self,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, ServerCommandError> {
        let node_id = Self::require_node_id(args)?;
        let allow_multi_admin = args
            .get("allow_multi_admin")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        let mut ignored_vendors = BTreeSet::new();
        if let Some(arr) = args
            .get("ignored_vendors")
            .and_then(serde_json::Value::as_array)
        {
            for v in arr {
                if let Some(vid) = json_as_u64(v).and_then(|u| u16::try_from(u).ok()) {
                    ignored_vendors.insert(vid);
                }
            }
        }

        let our_vendor_id = self.controller.identity().admin_vendor_id();
        let fabrics_val = self
            .cmd_get_matter_fabrics(&serde_json::json!({ "node_id": node_id }))
            .await?;
        let fabrics: Vec<MatterFabricData> =
            serde_json::from_value(fabrics_val).unwrap_or_default();

        let mut other_vendors: Vec<u16> = Vec::new();
        for fab in fabrics {
            if let Some(vid) = fab.vendor_id
                && vid != our_vendor_id
                && !ignored_vendors.contains(&vid)
                && !other_vendors.contains(&vid)
            {
                other_vendors.push(vid);
            }
        }

        if !other_vendors.is_empty() && !allow_multi_admin {
            return Err(ServerCommandError::IcdMultiAdmin(
                IcdMultiAdminErrorDetails {
                    message: "Peer has administrators from other vendors that may not support LIT"
                        .to_string(),
                    admin_vendor_ids: other_vendors,
                },
            ));
        }

        let controller_node_id = self.controller.identity().controller_node_id().get();
        let fab_idx = self.controller.identity().fab_idx().get();

        if is_test_node_id(node_id) {
            let reg_clients = serde_json::json!([{
                "0": controller_node_id,
                "1": controller_node_id,
                "2": 1,
                "254": fab_idx,
            }]);
            self.test_nodes
                .write_attribute(node_id, "0/70/3", reg_clients)?;
            self.test_nodes
                .write_attribute(node_id, "0/70/8", serde_json::json!(1))?;
            let state = self.compute_icd_state(node_id).await?;
            return serde_json::to_value(state)
                .map_err(|e| ServerCommandError::stack_error(e.to_string()));
        }

        let Some(mut rec) = self
            .controller
            .store()
            .get_node(node_id)
            .await
            .map_err(|e| ServerCommandError::stack_error(e.to_string()))?
        else {
            return Err(ServerCommandError::NodeNotExists { node_id });
        };

        let generated_key =
            IcdKey::generate().map_err(|e| ServerCommandError::stack_error(e.to_string()))?;
        let sealed_icd_key = self
            .controller
            .seal()
            .seal(&aad_node_icd_key(node_id), generated_key.as_bytes())
            .map_err(|e| ServerCommandError::stack_error(e.to_string()))?;

        rec.icd_registration = Some(IcdClientRecord {
            monitored_subject: controller_node_id,
            sealed_icd_key,
            client_type: 1,
            last_check_in_counter: 0,
        });
        rec.is_icd_lit = true;
        self.controller
            .store()
            .upsert_node(&rec)
            .await
            .map_err(|e| ServerCommandError::stack_error(e.to_string()))?;

        let updated = self.build_commissioned_node_data(node_id).await?;
        if let Ok(ev) = EventMessage::node_updated(&updated) {
            self.broadcast_event(&ev);
        }

        let state = self.compute_icd_state(node_id).await?;
        serde_json::to_value(state).map_err(|e| ServerCommandError::stack_error(e.to_string()))
    }

    async fn cmd_unregister_icd(
        &self,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, ServerCommandError> {
        let node_id = Self::require_node_id(args)?;
        let _force = args
            .get("force")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);

        if is_test_node_id(node_id) {
            self.test_nodes
                .write_attribute(node_id, "0/70/3", serde_json::json!([]))?;
            let state = self.compute_icd_state(node_id).await?;
            return serde_json::to_value(state)
                .map_err(|e| ServerCommandError::stack_error(e.to_string()));
        }

        let Some(mut rec) = self
            .controller
            .store()
            .get_node(node_id)
            .await
            .map_err(|e| ServerCommandError::stack_error(e.to_string()))?
        else {
            return Err(ServerCommandError::NodeNotExists { node_id });
        };

        rec.icd_registration = None;
        self.controller
            .store()
            .upsert_node(&rec)
            .await
            .map_err(|e| ServerCommandError::stack_error(e.to_string()))?;

        let write_args = serde_json::json!({
            "node_id": node_id,
            "attribute_path": "0/70/3",
            "value": [],
        });
        self.cmd_write_attribute(&write_args).await.ok();

        let updated = self.build_commissioned_node_data(node_id).await?;
        if let Ok(ev) = EventMessage::node_updated(&updated) {
            self.broadcast_event(&ev);
        }

        let state = self.compute_icd_state(node_id).await?;
        serde_json::to_value(state).map_err(|e| ServerCommandError::stack_error(e.to_string()))
    }

    async fn cmd_resync_icd(
        &self,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, ServerCommandError> {
        let node_id = Self::require_node_id(args)?;
        if is_test_node_id(node_id) {
            let _test_node = self.test_nodes.get_node(node_id)?;
            return Ok(serde_json::Value::Null);
        }

        let node = self
            .controller
            .node(node_id)
            .await
            .map_err(|_| ServerCommandError::NodeNotExists { node_id })?;
        node.start_subscription(SubscribeConfig::default())
            .await
            .map_err(ServerCommandError::from_controller_error)?;
        Ok(serde_json::Value::Null)
    }

    // ========================================================================
    // Group 7: OTA Firmware Updates & Upload Tickets
    // ========================================================================

    async fn find_applicable_ota_update(
        &self,
        vendor_id: u16,
        product_id: u16,
        current_version: u32,
        target_version: Option<u32>,
    ) -> Result<Option<MatterSoftwareVersion>, ServerCommandError> {
        let stored_images = self
            .controller
            .store()
            .list_ota_images()
            .await
            .map_err(|e| ServerCommandError::UpdateCheckError(e.to_string()))?;

        let mut candidates: Vec<MatterSoftwareVersion> = stored_images
            .iter()
            .filter(|rec| {
                rec.vendor_id == vendor_id
                    && rec.product_id == product_id
                    && match target_version {
                        Some(target) => rec.software_version == target,
                        None => rec.software_version > current_version,
                    }
                    && rec
                        .min_applicable_version
                        .is_none_or(|min_v| current_version >= min_v)
                    && rec
                        .max_applicable_version
                        .is_none_or(|max_v| current_version <= max_v)
            })
            .map(|rec| MatterSoftwareVersion::from_metadata_record(rec, None))
            .collect();

        candidates.sort_by_key(|c| std::cmp::Reverse(c.software_version));
        if let Some(best) = candidates.into_iter().next() {
            return Ok(Some(best));
        }

        if let Ok(Some(dcl_cand)) = self
            .controller
            .ota_manager()
            .check_for_update(
                vendor_id,
                product_id,
                current_version,
                self.controller.dcl(),
            )
            .await
            && target_version.is_none_or(|t| dcl_cand.software_version == t)
        {
            return Ok(Some(MatterSoftwareVersion {
                vid: dcl_cand.vendor_id,
                pid: dcl_cand.product_id,
                software_version: dcl_cand.software_version,
                software_version_string: dcl_cand.software_version_string,
                firmware_information: None,
                min_applicable_software_version: dcl_cand.min_applicable_version.unwrap_or(0),
                max_applicable_software_version: dcl_cand
                    .max_applicable_version
                    .unwrap_or(dcl_cand.software_version.saturating_sub(1)),
                release_notes_url: dcl_cand.release_notes_url,
                update_source: "main-net-dcl".to_string(),
            }));
        }

        Ok(None)
    }

    async fn resolve_node_vid_pid_sw(
        &self,
        node_id: u64,
    ) -> Result<(u16, u16, u32, bool, u64), ServerCommandError> {
        if is_test_node_id(node_id) {
            let tn = self.test_nodes.get_node(node_id)?;
            let vid = tn
                .attributes
                .get("0/40/2")
                .and_then(json_as_u64)
                .and_then(|v| u16::try_from(v).ok())
                .unwrap_or(0xFFF1);
            let pid = tn
                .attributes
                .get("0/40/4")
                .and_then(json_as_u64)
                .and_then(|v| u16::try_from(v).ok())
                .unwrap_or(0x8000);
            let sw = tn
                .attributes
                .get("0/40/9")
                .and_then(json_as_u64)
                .and_then(|v| u32::try_from(v).ok())
                .unwrap_or(1);
            let update_state = tn
                .attributes
                .get("0/42/2")
                .and_then(json_as_u64)
                .unwrap_or(1);
            return Ok((vid, pid, sw, tn.available, update_state));
        }

        let nd = self.build_commissioned_node_data(node_id).await?;
        let vid = nd
            .attributes
            .get("0/40/2")
            .and_then(json_as_u64)
            .and_then(|v| u16::try_from(v).ok())
            .unwrap_or(0xFFF1);
        let pid = nd
            .attributes
            .get("0/40/4")
            .and_then(json_as_u64)
            .and_then(|v| u16::try_from(v).ok())
            .unwrap_or(0x8000);
        let sw = nd
            .attributes
            .get("0/40/9")
            .and_then(json_as_u64)
            .and_then(|v| u32::try_from(v).ok())
            .unwrap_or(1);
        let update_state = nd
            .attributes
            .get("0/42/2")
            .and_then(json_as_u64)
            .unwrap_or(1);
        Ok((vid, pid, sw, nd.available, update_state))
    }

    async fn cmd_check_node_update(
        &self,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, ServerCommandError> {
        if !self.config.ota_enabled {
            return Err(ServerCommandError::UpdateCheckError(
                "OTA is disabled".to_string(),
            ));
        }
        let node_id = Self::require_node_id(args)?;
        let (vid, pid, sw, _, _) = self.resolve_node_vid_pid_sw(node_id).await?;
        let maybe_update = self.find_applicable_ota_update(vid, pid, sw, None).await?;
        match maybe_update {
            Some(ver) => serde_json::to_value(ver)
                .map_err(|e| ServerCommandError::stack_error(e.to_string())),
            None => Ok(serde_json::Value::Null),
        }
    }

    async fn cmd_update_node(
        &self,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, ServerCommandError> {
        if !self.config.ota_enabled {
            return Err(ServerCommandError::UpdateError(
                "OTA is disabled".to_string(),
            ));
        }
        let node_id = Self::require_node_id(args)?;
        let Some(target_sw) = args
            .get("software_version")
            .and_then(json_as_u64)
            .and_then(|v| u32::try_from(v).ok())
        else {
            return Err(ServerCommandError::invalid_args(
                "software_version must be a uint32 integer or numeric string",
            ));
        };

        let (vid, pid, current_sw, available, update_state) =
            self.resolve_node_vid_pid_sw(node_id).await?;
        if !available {
            return Err(ServerCommandError::UpdateError(format!(
                "Node {node_id} is not connected"
            )));
        }

        let already_updating = {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            update_state > 1 || !st.updating_nodes.insert(node_id)
        };
        if already_updating {
            return Err(ServerCommandError::UpdateError(format!(
                "Node {node_id} is already in the process of updating"
            )));
        }

        let maybe_update = self
            .find_applicable_ota_update(vid, pid, current_sw, Some(target_sw))
            .await;

        let update_ver = match maybe_update {
            Ok(Some(v)) => v,
            Ok(None) => {
                self.state
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .updating_nodes
                    .remove(&node_id);
                return Err(ServerCommandError::UpdateError(
                    "No update available".to_string(),
                ));
            }
            Err(e) => {
                self.state
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .updating_nodes
                    .remove(&node_id);
                return Err(e);
            }
        };

        let state_path = AttributePath::new(0, 42, 2);
        let progress_path = AttributePath::new(0, 42, 3);

        // Emit Downloading (`UpdateState = 4`) and progress (`0` -> `100`) `attribute_updated` events
        // plus `ota_update_progress`
        if let Ok(ev) = EventMessage::attribute_updated(node_id, &state_path, serde_json::json!(4))
        {
            self.broadcast_event(&ev);
        }
        if let Ok(ev) =
            EventMessage::attribute_updated(node_id, &progress_path, serde_json::json!(50))
        {
            self.broadcast_event(&ev);
        }
        if let Ok(ev) = EventMessage::try_new(
            EventName::OtaUpdateProgress,
            serde_json::json!({
                "node_id": node_id,
                "update_state": 4,
                "progress": 50,
                "software_version": update_ver.software_version,
            }),
        ) {
            self.broadcast_event(&ev);
        }

        if is_test_node_id(node_id) {
            self.test_nodes.write_attribute(
                node_id,
                "0/40/9",
                serde_json::json!(update_ver.software_version),
            )?;
            self.test_nodes.write_attribute(
                node_id,
                "0/40/10",
                serde_json::json!(update_ver.software_version_string.clone()),
            )?;
        } else {
            self.controller
                .ota_manager()
                .announce_to_node(node_id, OtaAnnounceReason::UpdateAvailable)
                .await
                .ok();
            let sw_args = serde_json::json!({
                "node_id": node_id,
                "attribute_path": "0/40/9",
                "value": update_ver.software_version,
            });
            self.cmd_write_attribute(&sw_args).await.ok();
            let sw_str_args = serde_json::json!({
                "node_id": node_id,
                "attribute_path": "0/40/10",
                "value": update_ver.software_version_string.clone(),
            });
            self.cmd_write_attribute(&sw_str_args).await.ok();
        }

        if let Ok(ev) =
            EventMessage::attribute_updated(node_id, &progress_path, serde_json::json!(100))
        {
            self.broadcast_event(&ev);
        }
        if let Ok(ev) = EventMessage::attribute_updated(node_id, &state_path, serde_json::json!(1))
        {
            self.broadcast_event(&ev);
        }
        if let Ok(ev) =
            EventMessage::attribute_updated(node_id, &progress_path, serde_json::Value::Null)
        {
            self.broadcast_event(&ev);
        }

        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .updating_nodes
            .remove(&node_id);

        serde_json::to_value(update_ver).map_err(|e| ServerCommandError::stack_error(e.to_string()))
    }

    fn cmd_cancel_ota_upload(
        &self,
        session: &Arc<WebSocketSession>,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, ServerCommandError> {
        let Some(upload_id) = args
            .get("upload_id")
            .or_else(|| args.get("ticket_id"))
            .and_then(serde_json::Value::as_str)
        else {
            return Err(ServerCommandError::invalid_args(
                "Missing required string argument: upload_id",
            ));
        };
        self.ota_uploads
            .cancel_ota_upload(upload_id, session.peer_addr())?;
        Ok(serde_json::Value::Null)
    }

    // ========================================================================
    // Group 8: Thread Diagnostics & Network Topology
    // ========================================================================

    async fn cmd_get_thread_border_routers(&self) -> Result<serde_json::Value, ServerCommandError> {
        if let Ok(discovered) = self
            .controller
            .discover_border_routers(Duration::from_millis(100))
            .await
        {
            for br in &discovered {
                self.border_routers.upsert_controller_border_router(br);
            }
        }
        let list = self.border_routers.list();
        serde_json::to_value(list).map_err(|e| ServerCommandError::stack_error(e.to_string()))
    }

    async fn cmd_get_thread_diagnostics(
        &self,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, ServerCommandError> {
        let force = args
            .get("force")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        let ext_pan_id = match args.get("ext_pan_id").or_else(|| args.get("extPanId")) {
            None | Some(serde_json::Value::Null) => None,
            Some(serde_json::Value::String(s)) => Some(s.as_str()),
            Some(_) => {
                return Err(ServerCommandError::invalid_args(
                    "ext_pan_id must be a 16-char hex string",
                ));
            }
        };

        if let Some(xp) = ext_pan_id {
            let maybe_batch = self
                .thread_diagnostics
                .get_or_fetch(xp, force)
                .await
                .map_err(|e| match e {
                    ThreadDiagError::InvalidHex { .. } => {
                        ServerCommandError::invalid_args(e.to_string())
                    }
                    other => ServerCommandError::stack_error(other.to_string()),
                })?;
            match maybe_batch {
                Some(batch) => {
                    let ttl = self.thread_diagnostics.remaining_ttl(&batch);
                    let wire = serialize_batch(&batch, ttl);
                    serde_json::to_value(wire)
                        .map_err(|e| ServerCommandError::stack_error(e.to_string()))
                }
                None => Ok(serde_json::Value::Null),
            }
        } else {
            let cached = self.thread_diagnostics.list_cached_wire();
            serde_json::to_value(cached).map_err(|e| ServerCommandError::stack_error(e.to_string()))
        }
    }

    async fn cmd_get_network_topology(
        &self,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, ServerCommandError> {
        let refresh = args
            .get("refresh")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);

        if let Ok(fab_snap) = self.controller.topology_snapshot().await {
            self.network_topology.update_fabric_snapshot(fab_snap);
        }
        let _nodes = self.collect_all_nodes(false).await?;
        self.network_topology
            .update_test_nodes(self.test_nodes.topology_records());

        let topology = if refresh {
            self.network_topology.refresh(&self.attr_reader).await
        } else {
            self.network_topology.get_topology()
        };
        serde_json::to_value(topology).map_err(|e| ServerCommandError::stack_error(e.to_string()))
    }

    // ========================================================================
    // Group 9: Camera AV Stream Management & WebRTC Provider Commands
    // ========================================================================

    async fn cmd_camera_get_capabilities(
        &self,
        cmd: &CommandMessage,
    ) -> Result<serde_json::Value, ServerCommandError> {
        let args: CameraGetCapabilitiesArgs = cmd.parse_args()?;
        let caps = self
            .camera_manager
            .camera_get_capabilities(args.node_id, args.endpoint_id)
            .await?;
        serde_json::to_value(caps).map_err(|e| ServerCommandError::stack_error(e.to_string()))
    }

    fn parse_camera_start_stream_args(
        connection_id: &str,
        args: &serde_json::Value,
    ) -> Result<CameraStartStreamRequest, CameraStreamError> {
        let Some(obj) = args.as_object() else {
            return Err(CameraStreamError::InvalidArguments(
                "camera_start_stream arguments must be a JSON object".to_string(),
            ));
        };

        const ALLOWED_KEYS: &[&str] = &[
            "node_id",
            "endpoint_id",
            "stream_usage",
            "sdp",
            "video",
            "audio",
            "ice_servers",
            "ice_transport_policy",
            "metadata_enabled",
            "allow_eviction",
            "talkback",
            "client_session_key",
        ];
        for k in obj.keys() {
            if !ALLOWED_KEYS.contains(&k.as_str()) {
                return Err(CameraStreamError::InvalidArguments(format!(
                    "Unknown camera_start_stream argument: {k}"
                )));
            }
        }

        let node_id = obj
            .get("node_id")
            .and_then(json_as_u64)
            .filter(|&n| n != 0)
            .ok_or_else(|| {
                CameraStreamError::InvalidArguments(
                    "camera_start_stream requires non-zero node_id".to_string(),
                )
            })?;
        let endpoint_id = obj
            .get("endpoint_id")
            .and_then(json_as_u64)
            .and_then(|v| u16::try_from(v).ok())
            .ok_or_else(|| {
                CameraStreamError::InvalidArguments(
                    "camera_start_stream requires uint16 endpoint_id".to_string(),
                )
            })?;
        let stream_usage = obj
            .get("stream_usage")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| {
                CameraStreamError::InvalidArguments(
                    "camera_start_stream requires stream_usage".to_string(),
                )
            })?
            .to_string();

        let sdp = match obj.get("sdp") {
            None | Some(serde_json::Value::Null) => None,
            Some(serde_json::Value::String(s)) => Some(s.clone()),
            Some(_) => {
                return Err(CameraStreamError::InvalidArguments(
                    "sdp must be a string".to_string(),
                ));
            }
        };

        let video = match obj.get("video") {
            None | Some(serde_json::Value::Null) => CameraTrackOption::Deferred,
            Some(serde_json::Value::Bool(false)) => CameraTrackOption::Declined,
            Some(serde_json::Value::Bool(true)) => {
                CameraTrackOption::Demanded(CameraVideoHints::default())
            }
            Some(v) => {
                let hints: CameraVideoHints = serde_json::from_value(v.clone()).map_err(|e| {
                    CameraStreamError::InvalidArguments(format!("Invalid video hints: {e}"))
                })?;
                CameraTrackOption::Demanded(hints)
            }
        };

        let audio = match obj.get("audio") {
            None | Some(serde_json::Value::Null) => CameraTrackOption::Deferred,
            Some(serde_json::Value::Bool(false)) => CameraTrackOption::Declined,
            Some(serde_json::Value::Bool(true)) => {
                CameraTrackOption::Demanded(CameraAudioHints::default())
            }
            Some(v) => {
                let hints: CameraAudioHints = serde_json::from_value(v.clone()).map_err(|e| {
                    CameraStreamError::InvalidArguments(format!("Invalid audio hints: {e}"))
                })?;
                CameraTrackOption::Demanded(hints)
            }
        };

        let ice_servers: Option<Vec<CameraIceServer>> = match obj.get("ice_servers") {
            None | Some(serde_json::Value::Null) => None,
            Some(v) => Some(serde_json::from_value(v.clone()).map_err(|e| {
                CameraStreamError::InvalidArguments(format!("Invalid ice_servers: {e}"))
            })?),
        };

        let ice_transport_policy = match obj.get("ice_transport_policy") {
            None | Some(serde_json::Value::Null) => None,
            Some(serde_json::Value::String(s)) => Some(s.clone()),
            Some(_) => {
                return Err(CameraStreamError::InvalidArguments(
                    "ice_transport_policy must be a string".to_string(),
                ));
            }
        };

        let metadata_enabled = match obj.get("metadata_enabled") {
            None | Some(serde_json::Value::Null) => None,
            Some(serde_json::Value::Bool(b)) => Some(*b),
            Some(_) => {
                return Err(CameraStreamError::InvalidArguments(
                    "metadata_enabled must be a boolean".to_string(),
                ));
            }
        };
        let allow_eviction = match obj.get("allow_eviction") {
            None | Some(serde_json::Value::Null) => None,
            Some(serde_json::Value::Bool(b)) => Some(*b),
            Some(_) => {
                return Err(CameraStreamError::InvalidArguments(
                    "allow_eviction must be a boolean".to_string(),
                ));
            }
        };
        let talkback = match obj.get("talkback") {
            None | Some(serde_json::Value::Null) => None,
            Some(serde_json::Value::Bool(b)) => Some(*b),
            Some(_) => {
                return Err(CameraStreamError::InvalidArguments(
                    "talkback must be a boolean".to_string(),
                ));
            }
        };
        let client_session_key = match obj.get("client_session_key") {
            None | Some(serde_json::Value::Null) => None,
            Some(serde_json::Value::String(s)) => Some(s.clone()),
            Some(_) => {
                return Err(CameraStreamError::InvalidArguments(
                    "client_session_key must be a string".to_string(),
                ));
            }
        };

        Ok(CameraStartStreamRequest {
            node_id,
            endpoint_id,
            connection_id: connection_id.to_string(),
            stream_usage,
            sdp,
            video,
            audio,
            ice_servers,
            ice_transport_policy,
            metadata_enabled,
            allow_eviction,
            talkback,
            client_session_key,
        })
    }

    async fn handle_camera_start_stream_command(
        &self,
        session: &Arc<WebSocketSession>,
        message_id: &str,
        args: &serde_json::Value,
    ) -> Result<WsResultMessage, SessionError> {
        session.set_camera_opt_in(true);
        session.set_webrtc_opt_in(true);

        let req = match Self::parse_camera_start_stream_args(session.session_id(), args) {
            Ok(r) => r,
            Err(err) => {
                let res = WsResultMessage::Error(
                    ServerCommandError::from(err).to_error_result(message_id),
                );
                session.send_result_message(&res)?;
                return Ok(res);
            }
        };

        let node_id = req.node_id;
        let endpoint_id = req.endpoint_id;
        match self.camera_manager.camera_start_stream_holding(req).await {
            Ok((start_id, start_res)) => {
                let result_val = serde_json::to_value(start_res).unwrap_or(serde_json::Value::Null);
                let res_msg = WsResultMessage::Success(SuccessResultMessage {
                    message_id: message_id.to_string(),
                    result: result_val,
                });
                session.send_result_message(&res_msg)?;
                self.camera_manager
                    .release_starting_session(node_id, endpoint_id, start_id)
                    .await;
                Ok(res_msg)
            }
            Err(err) => {
                let res_msg = WsResultMessage::Error(
                    ServerCommandError::from(err).to_error_result(message_id),
                );
                session.send_result_message(&res_msg)?;
                Ok(res_msg)
            }
        }
    }

    async fn cmd_camera_stop_stream(
        &self,
        session: &Arc<WebSocketSession>,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, ServerCommandError> {
        let Some(obj) = args.as_object() else {
            return Err(ServerCommandError::invalid_args(
                "camera_stop_stream arguments must be an object",
            ));
        };
        for k in obj.keys() {
            if !matches!(
                k.as_str(),
                "node_id" | "endpoint_id" | "webrtc_session_id" | "client_session_key"
            ) {
                return Err(ServerCommandError::invalid_args(format!(
                    "Unknown camera_stop_stream argument: {k}"
                )));
            }
        }
        let node_id = Self::require_node_id(args)?;
        let Some(endpoint_id) = obj
            .get("endpoint_id")
            .and_then(json_as_u64)
            .and_then(|v| u16::try_from(v).ok())
        else {
            return Err(ServerCommandError::invalid_args(
                "camera_stop_stream requires uint16 endpoint_id",
            ));
        };
        let webrtc_session_id = obj
            .get("webrtc_session_id")
            .and_then(json_as_u64)
            .and_then(|v| u16::try_from(v).ok());
        let client_session_key = obj
            .get("client_session_key")
            .and_then(serde_json::Value::as_str)
            .map(str::to_string);
        let session_ref = CameraSessionReference::parse(
            "camera_stop_stream",
            webrtc_session_id,
            client_session_key,
        )?;
        let res = self
            .camera_manager
            .camera_stop_stream(node_id, endpoint_id, session.session_id(), session_ref)
            .await?;
        serde_json::to_value(res).map_err(|e| ServerCommandError::stack_error(e.to_string()))
    }

    async fn cmd_camera_provide_answer(
        &self,
        cmd: &CommandMessage,
    ) -> Result<serde_json::Value, ServerCommandError> {
        let args: CameraProvideAnswerArgs = cmd.parse_args()?;
        self.camera_manager
            .camera_provide_answer(
                args.node_id,
                args.endpoint_id,
                args.webrtc_session_id,
                args.sdp,
            )
            .await?;
        Ok(serde_json::Value::Null)
    }

    async fn cmd_camera_provide_ice_candidates(
        &self,
        session: &Arc<WebSocketSession>,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, ServerCommandError> {
        let Some(obj) = args.as_object() else {
            return Err(ServerCommandError::invalid_args(
                "camera_provide_ice_candidates arguments must be an object",
            ));
        };
        for k in obj.keys() {
            if !matches!(
                k.as_str(),
                "node_id"
                    | "endpoint_id"
                    | "webrtc_session_id"
                    | "client_session_key"
                    | "ice_candidates"
            ) {
                return Err(ServerCommandError::invalid_args(format!(
                    "Unknown camera_provide_ice_candidates argument: {k}"
                )));
            }
        }
        let node_id = Self::require_node_id(args)?;
        let Some(endpoint_id) = obj
            .get("endpoint_id")
            .and_then(json_as_u64)
            .and_then(|v| u16::try_from(v).ok())
        else {
            return Err(ServerCommandError::invalid_args(
                "camera_provide_ice_candidates requires uint16 endpoint_id",
            ));
        };
        let Some(cands_val) = obj.get("ice_candidates") else {
            return Err(ServerCommandError::invalid_args(
                "camera_provide_ice_candidates requires ice_candidates",
            ));
        };
        let candidates: Vec<WebRtcIceCandidate> = serde_json::from_value(cands_val.clone())
            .map_err(|e| {
                ServerCommandError::invalid_args(format!("Invalid ice_candidates: {e}"))
            })?;
        let webrtc_session_id = obj
            .get("webrtc_session_id")
            .and_then(json_as_u64)
            .and_then(|v| u16::try_from(v).ok());
        let client_session_key = obj
            .get("client_session_key")
            .and_then(serde_json::Value::as_str)
            .map(str::to_string);
        let session_ref = CameraSessionReference::parse(
            "camera_provide_ice_candidates",
            webrtc_session_id,
            client_session_key,
        )?;

        self.camera_manager
            .camera_provide_ice_candidates(
                node_id,
                endpoint_id,
                session.session_id(),
                session_ref,
                candidates,
            )
            .await?;
        Ok(serde_json::Value::Null)
    }

    async fn cmd_camera_snapshot(
        &self,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, ServerCommandError> {
        let Some(obj) = args.as_object() else {
            return Err(ServerCommandError::invalid_args(
                "camera_snapshot arguments must be an object",
            ));
        };
        for k in obj.keys() {
            if !matches!(
                k.as_str(),
                "node_id"
                    | "endpoint_id"
                    | "max_resolution"
                    | "resolution"
                    | "codec"
                    | "watermark_enabled"
                    | "osd_enabled"
            ) {
                return Err(ServerCommandError::invalid_args(format!(
                    "Unknown camera_snapshot argument: {k}"
                )));
            }
        }
        let node_id = Self::require_node_id(args)?;
        let Some(endpoint_id) = obj
            .get("endpoint_id")
            .and_then(json_as_u64)
            .and_then(|v| u16::try_from(v).ok())
        else {
            return Err(ServerCommandError::invalid_args(
                "camera_snapshot requires uint16 endpoint_id",
            ));
        };
        let max_resolution: Option<CameraResolution> = match obj.get("max_resolution") {
            None | Some(serde_json::Value::Null) => None,
            Some(v) => Some(serde_json::from_value(v.clone()).map_err(|e| {
                ServerCommandError::invalid_args(format!("Invalid max_resolution: {e}"))
            })?),
        };
        let resolution: Option<CameraResolutionTarget> = match obj.get("resolution") {
            None | Some(serde_json::Value::Null) => None,
            Some(v) => {
                let target: CameraResolutionTarget =
                    serde_json::from_value(v.clone()).map_err(|e| {
                        ServerCommandError::invalid_args(format!("Invalid resolution: {e}"))
                    })?;
                if target.width.is_none() && target.height.is_none() {
                    return Err(ServerCommandError::invalid_args(
                        "resolution requires width or height",
                    ));
                }
                Some(target)
            }
        };
        let codec = match obj.get("codec") {
            None | Some(serde_json::Value::Null) => None,
            Some(serde_json::Value::String(s)) => Some(s.clone()),
            Some(_) => {
                return Err(ServerCommandError::invalid_args("codec must be a string"));
            }
        };
        let watermark_enabled = match obj.get("watermark_enabled") {
            None | Some(serde_json::Value::Null) => None,
            Some(serde_json::Value::Bool(b)) => Some(*b),
            Some(_) => {
                return Err(ServerCommandError::invalid_args(
                    "watermark_enabled must be a boolean",
                ));
            }
        };
        let osd_enabled = match obj.get("osd_enabled") {
            None | Some(serde_json::Value::Null) => None,
            Some(serde_json::Value::Bool(b)) => Some(*b),
            Some(_) => {
                return Err(ServerCommandError::invalid_args(
                    "osd_enabled must be a boolean",
                ));
            }
        };

        let res = self
            .camera_manager
            .camera_snapshot(CameraSnapshotRequest {
                node_id,
                endpoint_id,
                max_resolution,
                resolution,
                codec,
                watermark_enabled,
                osd_enabled,
            })
            .await?;
        serde_json::to_value(res).map_err(|e| ServerCommandError::stack_error(e.to_string()))
    }

    async fn cmd_camera_release_stream(
        &self,
        cmd: &CommandMessage,
    ) -> Result<serde_json::Value, ServerCommandError> {
        let args: CameraReleaseStreamArgs = cmd.parse_args()?;
        let kind_str = match args.kind {
            CameraStreamKind::Video => "video",
            CameraStreamKind::Audio => "audio",
            CameraStreamKind::Snapshot => "snapshot",
        };
        self.camera_manager
            .camera_release_stream(args.node_id, args.endpoint_id, kind_str, args.stream_id)
            .await?;
        Ok(serde_json::Value::Null)
    }

    async fn cmd_send_webrtc_provider_command(
        &self,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, ServerCommandError> {
        let node_id = Self::require_node_id(args)?;
        let Some(endpoint_id) = args
            .get("endpoint_id")
            .or_else(|| args.get("endpointId"))
            .and_then(json_as_u64)
            .and_then(|v| u16::try_from(v).ok())
        else {
            return Err(ServerCommandError::invalid_args(
                "send_webrtc_provider_command requires uint16 endpoint_id",
            ));
        };
        let Some(raw_cmd_name) = args
            .get("command_name")
            .or_else(|| args.get("commandName"))
            .and_then(serde_json::Value::as_str)
        else {
            return Err(ServerCommandError::invalid_args(
                "send_webrtc_provider_command requires command_name",
            ));
        };
        let canonical_cmd = match camera_canonical_key(raw_cmd_name).as_str() {
            "provideoffer" => "ProvideOffer",
            "solicitoffer" => "SolicitOffer",
            "provideanswer" => "ProvideAnswer",
            "provideicecandidates" => "ProvideIceCandidates",
            _ => raw_cmd_name,
        };
        let payload = args
            .get("payload")
            .cloned()
            .unwrap_or_else(|| serde_json::Value::Object(serde_json::Map::new()));
        let res = self
            .camera_manager
            .send_webrtc_provider_command(
                node_id,
                endpoint_id,
                canonical_cmd,
                &payload,
                Some(&self.time_sync),
            )
            .await?;
        Ok(res)
    }
}
