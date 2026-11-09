//! WebSocket session multiplexing, cluster codec registry, legacy migration, BLE proxy, and background services for Matter Controller Server.

pub mod ble_proxy;
pub mod camera;
pub mod codec;
pub mod config;
pub mod custom_clusters;
pub mod handler;
pub mod legacy;
pub mod loaders;
pub mod ota_upload;
pub mod services;
pub mod session;
pub mod test_nodes;
pub mod thread_diag;

pub use crate::ble_proxy::{
    BinaryFrameOpcode, BleBtpFrame, BleCharacteristicInfo, BleDeviceDiscoveredData,
    BleHelloMessage, BleHelloResponseMessage, BleProxyConnection, BleProxyError, BleProxyErrorCode,
    BleProxyHandler, BleProxyHubSnapshot, BleServiceInfo, BleStartScanArgs,
    InFlightCommandSnapshot, PeripheralOwner, PeripheralOwnerSnapshot, WebSocketBleGattConnection,
    WebSocketBleProxy,
};
pub use crate::camera::{
    AllocatedAudioStream, AllocatedSnapshotStream, AllocatedVideoStream, AudioAllocateEnvelope,
    CameraAllocatedAudioStreamWire, CameraAllocatedSnapshotStreamWire, CameraAllocatedStreamsWire,
    CameraAllocatedVideoStreamWire, CameraAudioCapabilitiesWire, CameraAudioHints,
    CameraCapabilitiesResult, CameraDeviceIo, CameraEndpointState, CameraEventNotification,
    CameraExhaustedAllocatedEntry, CameraFeatures, CameraIceServer, CameraLimitsWire,
    CameraMicrophoneCapabilities, CameraNotSupportedErrorDetails, CameraPrivacyModeErrorDetails,
    CameraPrivacyState, CameraRangePair, CameraRateDistortionPoint, CameraRateDistortionPointWire,
    CameraResolution, CameraResolutionTarget, CameraResourceExhaustedErrorDetails,
    CameraSessionEndedData, CameraSessionReference, CameraSnapshotCapabilitiesWire,
    CameraSnapshotCapability, CameraSnapshotCapabilityWire, CameraSnapshotRequest,
    CameraSnapshotResult, CameraStartStreamAudioResult, CameraStartStreamRequest,
    CameraStartStreamResult, CameraStartStreamVideoResult, CameraStopStreamResult,
    CameraStreamBoundDetail, CameraStreamError, CameraStreamEvictedData,
    CameraStreamInUseErrorDetails, CameraStreamIncompatibleErrorDetails,
    CameraStreamSessionManager, CameraTrackOption, CameraVideoCapabilitiesWire, CameraVideoHints,
    CameraWebRtcSessionWire, CapturedSnapshotFrame, CodecLevelLimits, DeviceWebRtcSession,
    MediaDisposition, SdpVideoConstraints, SendingAudioSection, SnapshotAllocateEnvelope,
    StartingSessionSignalling, VideoAllocateEnvelope, VideoBudgetNarrowing, WebRtcCallbackData,
    WebRtcIceCandidate,
};
pub use crate::codec::{
    canonical_key, compute_endpoint_parents, decode_tlv_unmodeled, decode_wire_octet_string,
    determine_matter_version, encode_json_unmodeled, expand_wildcard_attribute_path,
    expand_wildcard_attribute_paths, get_date_as_string, is_bridge_node, matching_attribute_paths,
    matter_name_to_property_field, matter_name_to_wire_field, standard_cluster_schemas,
    ClusterCodecRegistry, ClusterCodecRegistrySnapshot, CodecError, FIELD_NAME_OVERRIDES,
    MATTER_EPOCH_OFFSET_S, MATTER_EPOCH_OFFSET_US,
};
pub use crate::config::{
    parse_thread_dataset_hex, truncate_utf8_bytes, CertContextGroupKeySet, ConfigStorage,
    ConfigStorageError, ConfigStorageSnapshot, CredentialChangeOutcome, CredentialsSummary,
    NamedCredentialEntry, ServerConfigRecord, ServerIdResolver, ThreadCredentialSummary,
    ThreadDatasetMetadata, WifiCredentialSummary, DEFAULT_FABRIC_LABEL, DEFAULT_SERVER_ID,
    LEGACY_DEFAULT_FABRIC_LABEL,
};
pub use crate::custom_clusters::{
    all_custom_cluster_schemas, custom_cluster_extensions, ClusterFieldSchema, ClusterFieldType,
    CustomAttributeDef, CustomClusterSchema, CustomCommandDef, CustomEventDef,
};
pub use crate::handler::{
    classify_commission_failure, is_group_node_id, normalize_log_level_str, static_vendor_names,
    vendor_name_for_id, AtomicLogLevelController, ControllerCameraDeviceIo, LogLevelController,
    ServerCommandError, WebSocketControllerConfig, WebSocketControllerHandler,
    WebSocketControllerSnapshot, DEFAULT_CASE_CONNECTION_TIMEOUT_MS,
    DEFAULT_DISCOVERY_SCAN_TIMEOUT_MS, DEFAULT_PING_TIMEOUT_MS, MAX_COMMISSION_NODE_ID_ATTEMPTS,
    MAX_EVENT_HISTORY, MAX_FABRIC_LABEL_CONCURRENCY, MAX_PATHS_PER_INVOKE,
    NO_COMMAND_RESPONSE_STATUS, READ_ATTRIBUTE_BATCH_SIZE,
};
pub use crate::legacy::{
    ChipCaCredentialSet, ChipConfigData, ChipFabricEntry, ChipFabricIndexList, ChipFabricMetadata,
    ChipGroupKeyEntry, ChipGroupKeySet, ChipKeypair, ChipLastKnownGoodTime,
    ChipSessionResumptionDetails, ChipSessionResumptionEntry, LegacyDataInjector, LegacyDataLoader,
    LegacyDataWriter, LegacyMigrationError, LegacyMigrationReport, LegacyNodeData,
    LegacyServerFile, LegacyVendorInfo, ResolvedChipFabricConfig, CHIP_DEFAULT_IPK,
    DEFAULT_DEBOUNCE_DELAY, LEGACY_INTERVIEW_VERSION,
};
pub use crate::loaders::{
    import_certificates, import_certificates_dir, import_ota_provider_dir, load_revocation_sets,
    load_revocation_sets_dir, CertificateImportReport, OtaImportReport, OtaImportTarget,
    RevocationLoadReport, StartupLoaderError,
};
pub use crate::ota_upload::{
    is_valid_upload_id, normalize_peer, normalize_peer_ip, MatterSoftwareVersion,
    OtaHttpUploadResponse, OtaUploadConfig, OtaUploadError, OtaUploadRegistry,
    OtaUploadRegistrySnapshot, OtaUploadTicket, DEFAULT_OTA_UPLOAD_MAX_IN_FLIGHT,
    DEFAULT_OTA_UPLOAD_MAX_SIZE_MB, DEFAULT_OTA_UPLOAD_TTL_SECS, OTA_UPLOADS_SUBDIR,
    OTA_UPLOAD_ERROR_CODE, RESERVATION_TTL,
};
pub use crate::services::{
    check_polled_attributes, effective_poll_interval, is_long_idle_time_capable,
    is_long_idle_time_device, push_node_time, resync_delay, startup_delay, time_zone_plan,
    time_zone_plan_with, AttributesData, BoxServiceFuture, ControllerAttributeReader,
    ControllerNodeTimeInvokers, CustomClusterPoller, DstOffsetEntry, DstWindow,
    NodeAttributeReader, NodeProcessor, NodeProcessorSnapshot, NodeProcessorTask, OffsetSegment,
    PolledAttributeUpdate, ServiceError, SetDstOffsetRequest, SetTimeZoneRequest,
    SetTimeZoneResponse, SetUtcTimeRequest, StandardOffsetRegime, SyncTrigger, TimeSyncConnector,
    TimeSyncInvokers, TimeSyncManager, TimeZoneEntry, TimeZonePlan, TimeZonePlanLimits,
};
pub use crate::session::{
    build_device_command_dedup_key, build_device_command_dedup_key_with_timeouts,
    canonical_json_string, compute_outbox_capacity, normalize_coalesce_key, BackpressureMode,
    InFlightInvokeLeader, RawSubscriptionEntry, SessionError, WebSocketSession,
    WebSocketSessionSnapshot, WsOutboundFrame, CLOSE_CODE_GOING_AWAY, CLOSE_CODE_NORMAL,
    CLOSE_CODE_STALL_OR_OVERFLOW, DEFAULT_OUTBOX_CAPACITY, FLUSH_TIMEOUT_MS,
    HIGH_WATER_CEILING_BYTES, HIGH_WATER_FLOOR_BYTES, MAX_UNANSWERED_PINGS,
    MIN_DYNAMIC_OUTBOX_CAPACITY, NODE_UPDATED_DEBOUNCE_MS, NODE_UPDATED_MAX_DEFERRAL_MS,
    OUTBOX_ENTRIES_PER_NODE, PING_INTERVAL_MS,
};
pub use crate::test_nodes::{
    is_test_node_id, TestAttributeWritePath, TestAttributeWriteStatus, TestBatchedCommandReq,
    TestBatchedCommandRes, TestInteractionReport, TestMatterFabricData, TestNodeCommandHandler,
    TestNodeData, TestNodeError, TestNodeEvent, DEFAULT_TEST_NODE_TIMESTAMP, LEGACY_TEST_NODE_MIN,
    TEST_NODE_INTERVIEW_VERSION, TEST_NODE_START,
};
pub use crate::thread_diag::{
    derive_xa_from_trel_instance, fetch_otbr_active_dataset, get_network_type_from_attributes,
    hash_topology, probe_otbr_rest, rank_border_routers, serialize_batch,
    sort_border_router_addresses, thread_detail_paths, BorderRouterEntry,
    BorderRouterMdnsAdvertisement, BorderRouterRegistry, BorderRouterRegistryEvent,
    BorderRouterSource, DefaultThreadDiagnosticFetcher, DetectedNetworkType,
    InMemoryThreadCredentialStore, NetworkTopology, NetworkTopologyConnection, NetworkTopologyNode,
    NetworkTopologyService, OtbrDiagnosticsApi, OtbrKeyFormat, OtbrRestCapability,
    ThreadCredentialStore, ThreadDetailsPoller, ThreadDiagChildEntry, ThreadDiagError,
    ThreadDiagMleCounters, ThreadDiagMode, ThreadDiagRoute64Entry, ThreadDiagUnknownTlv,
    ThreadDiagUnknownTlvWire, ThreadDiagnosticFetcher, ThreadDiagnosticResponse,
    ThreadDiagnosticsBatch, ThreadDiagnosticsBatchWire, ThreadDiagnosticsConfig,
    ThreadDiagnosticsNodeWire, ThreadDiagnosticsPartialReason, ThreadDiagnosticsService,
    ThreadDiagnosticsTransportSource, TopologyDirectionInfo, TopologyNodeRecord,
};
