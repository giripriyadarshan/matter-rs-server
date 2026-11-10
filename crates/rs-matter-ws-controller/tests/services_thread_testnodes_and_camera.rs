#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rs_matter_controller::topology::{
    FabricTopologySnapshot, ThreadLinkKind, ThreadNodeSummary, ThreadPartitionGraph,
    ThreadRadioLink, ThreadRoutingRole,
};
use rs_matter_ws_controller::camera::{
    AUDIO_CODEC_OPUS, AllocatedAudioStream, AllocatedSnapshotStream, AllocatedVideoStream,
    AudioAllocateEnvelope, CAMERA_AV_STREAM_MANAGEMENT_CLUSTER_ID, CameraDeviceIo,
    CameraEndpointState, CameraEventNotification, CameraFeatures, CameraMicrophoneCapabilities,
    CameraPrivacyState, CameraRateDistortionPoint, CameraResolution, CameraResolutionTarget,
    CameraSessionEndedData, CameraSessionReference, CameraSnapshotCapability,
    CameraSnapshotRequest, CameraStartStreamRequest, CameraStreamError, CameraStreamSessionManager,
    CameraTrackOption, CameraVideoHints, CapturedSnapshotFrame, DeviceWebRtcSession,
    ICE_CANDIDATES_BYTE_BUDGET, IM_STATUS_DYNAMIC_CONSTRAINT_ERROR, IM_STATUS_INVALID_IN_STATE,
    IM_STATUS_NOT_FOUND, IM_STATUS_RESOURCE_EXHAUSTED, IMAGE_CODEC_JPEG, MAX_QUEUED_ICE_CANDIDATES,
    STREAM_USAGE_LIVE_VIEW, STREAM_USAGE_RECORDING, SnapshotAllocateEnvelope, VIDEO_CODEC_H264,
    VideoAllocateEnvelope, WebRtcCallbackData, WebRtcIceCandidate,
    answer_within_offered_directions, batch_ice_candidates, h264_profile_level_id_limits,
    h265_level_id_limits, parse_sdp_video_constraints, requested_snapshot_resolution,
    without_talkback,
};
use rs_matter_ws_controller::http_client::{
    OutboundHttpClient, OutboundHttpClientError, build_outbound_http_client,
};
use rs_matter_ws_controller::services::{
    AttributesData, BoxServiceFuture, CustomClusterPoller, DstOffsetEntry, EVE_ATTR_CURRENT,
    EVE_ATTR_VOLTAGE, EVE_ATTR_WATT, EVE_ATTR_WATT_ACCUMULATED, EVE_CLUSTER_ID,
    MATTER_EPOCH_OFFSET_US, NodeAttributeReader, NodeProcessor, NodeProcessorTask, ServiceError,
    SetDstOffsetRequest, SetTimeZoneRequest, SetTimeZoneResponse, SetUtcTimeRequest, SyncTrigger,
    TimeSyncConnector, TimeSyncInvokers, TimeSyncManager, TimeZonePlanLimits, VENDOR_ID_EVE,
    check_polled_attributes, effective_poll_interval, find_transition_instant_with,
    is_long_idle_time_capable, is_long_idle_time_device, next_offset_change_ms, push_node_time,
    resync_delay, startup_delay, time_zone_plan, time_zone_plan_with,
};
use rs_matter_ws_controller::test_nodes::{
    LEGACY_TEST_NODE_MIN, TEST_NODE_START, TestBatchedCommandReq, TestNodeCommandHandler,
    TestNodeError, TestNodeEvent, is_test_node_id,
};
use rs_matter_ws_controller::thread_diag::{
    BorderRouterEntry, BorderRouterMdnsAdvertisement, BorderRouterRegistry, BorderRouterSource,
    DefaultThreadDiagnosticFetcher, DetectedNetworkType, InMemoryThreadCredentialStore,
    NetworkTopologyService, OtbrDiagnosticsApi, OtbrKeyFormat, OtbrRestCapability,
    REGISTRY_MAX_ENTRIES, ThreadCredentialStore, ThreadDetailsPoller, ThreadDiagChildEntry,
    ThreadDiagError, ThreadDiagMode, ThreadDiagUnknownTlv, ThreadDiagnosticsConfig,
    ThreadDiagnosticsPartialReason, ThreadDiagnosticsService, ThreadDiagnosticsTransportSource,
    TopologyNodeRecord, derive_xa_from_trel_instance, fetch_otbr_active_dataset,
    get_network_type_from_attributes, hash_topology, probe_otbr_rest, rank_border_routers,
    serialize_batch, sort_border_router_addresses, thread_detail_paths,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tracing::instrument::WithSubscriber;

#[test]
fn lit_icd_classification_checks_operating_mode_feature_map_and_spec_version() {
    let mut attrs = AttributesData::new();
    attrs.insert("0/70/8".to_string(), serde_json::json!(1));
    attrs.insert("0/70/65532".to_string(), serde_json::json!(0x04));
    attrs.insert("0/40/21".to_string(), serde_json::json!(0x0104_0000));

    assert!(is_long_idle_time_capable(&attrs));
    assert!(is_long_idle_time_device(&attrs));

    // SIT mode (OperatingMode == 0) is capable but not operating as LIT
    attrs.insert("0/70/8".to_string(), serde_json::json!(0));
    assert!(is_long_idle_time_capable(&attrs));
    assert!(!is_long_idle_time_device(&attrs));

    // Restore OperatingMode = 1, clear bit 2 (0x04) in FeatureMap
    attrs.insert("0/70/8".to_string(), serde_json::json!(1));
    attrs.insert("0/70/65532".to_string(), serde_json::json!(0x03));
    assert!(!is_long_idle_time_capable(&attrs));
    assert!(!is_long_idle_time_device(&attrs));

    // FeatureMap bit 2 set, but SpecificationVersion < 1.4.0 (0x0103_0000)
    attrs.insert("0/70/65532".to_string(), serde_json::json!(0x04));
    attrs.insert("0/40/21".to_string(), serde_json::json!(0x0103_0000));
    assert!(!is_long_idle_time_capable(&attrs));
    assert!(!is_long_idle_time_device(&attrs));
}

struct RecordingProcessorTask {
    serial_order: Mutex<Vec<(u64, Instant)>>,
    lit_started: Mutex<Vec<u64>>,
    lit_hold: Duration,
}

impl NodeProcessorTask for RecordingProcessorTask {
    fn should_process(&self, _node_id: u64) -> bool {
        true
    }

    fn process_node<'a>(&'a self, node_id: u64) -> BoxServiceFuture<'a, ()> {
        Box::pin(async move {
            if node_id >= 100 {
                self.lit_started
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push(node_id);
                if !self.lit_hold.is_zero() {
                    tokio::time::sleep(self.lit_hold).await;
                }
            } else {
                self.serial_order
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push((node_id, Instant::now()));
            }
        })
    }
}

#[tokio::test]
async fn node_processor_serial_pacing_lit_batching_and_reset_on_last_unregister() {
    let task = Arc::new(RecordingProcessorTask {
        serial_order: Mutex::new(Vec::new()),
        lit_started: Mutex::new(Vec::new()),
        lit_hold: Duration::from_millis(120),
    });

    let initial_delay = Duration::from_secs(30);
    let target_interval = Duration::from_secs(60);
    let inter_node_delay = Duration::from_millis(40);

    let processor = NodeProcessor::with_inter_node_delay(
        "test-node-processor",
        initial_delay,
        target_interval,
        inter_node_delay,
        Arc::clone(&task),
    );

    assert_eq!(processor.snapshot().current_interval_ms, 30_000);

    // Register 2 non-LIT nodes (1, 2) and 2 LIT nodes (101, 102)
    assert!(processor.register_node_entry(1, false));
    assert!(processor.register_node_entry(101, true));
    assert!(processor.register_node_entry(2, false));
    assert!(processor.register_node_entry(102, true));

    let processed = processor.run_cycle().await;
    assert_eq!(processed, 2);

    // Verify non-LIT nodes ran serially with inter_node_delay spacing
    {
        let serial = task.serial_order.lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(serial.len(), 2);
        assert_eq!(serial[0].0, 1);
        assert_eq!(serial[1].0, 2);
        assert!(serial[1].1.duration_since(serial[0].1) >= Duration::from_millis(30));
    }

    // While the first LIT batch (120ms) is still running, run a second cycle and verify LIT batch is not stacked
    tokio::time::sleep(Duration::from_millis(15)).await;
    let processed_second = processor.run_cycle().await;
    assert_eq!(processed_second, 2);
    assert_eq!(processor.snapshot().skipped_lit_batches, 1);

    // Wait for the first LIT batch to finish
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert!(!processor.snapshot().lit_batch_running);
    {
        let lit = task.lit_started.lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(lit.len(), 2);
        assert!(lit.contains(&101));
        assert!(lit.contains(&102));
    }

    // Unregistering all nodes resets current_interval_ms back to initial_delay (30_000 ms)
    assert_eq!(processor.snapshot().current_interval_ms, 60_000);
    processor.unregister_node_entry(1);
    processor.unregister_node_entry(2);
    processor.unregister_node_entry(101);
    processor.unregister_node_entry(102);
    assert_eq!(processor.snapshot().registered_node_count, 0);
    assert_eq!(processor.snapshot().current_interval_ms, 30_000);

    processor.stop().await;
}

struct InMemoryAttributeReader {
    connected: Mutex<BTreeSet<u64>>,
    node_values: Mutex<BTreeMap<u64, AttributesData>>,
    reads_recorded: Mutex<Vec<(u64, Vec<String>, bool)>>,
}

impl NodeAttributeReader for InMemoryAttributeReader {
    fn handle_read_attributes<'a>(
        &'a self,
        node_id: u64,
        attribute_paths: &'a [String],
        fabric_filtered: bool,
    ) -> BoxServiceFuture<'a, Result<AttributesData, ServiceError>> {
        Box::pin(async move {
            self.reads_recorded
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push((node_id, attribute_paths.to_vec(), fabric_filtered));
            let guard = self.node_values.lock().unwrap_or_else(|e| e.into_inner());
            let mut out = AttributesData::new();
            if let Some(map) = guard.get(&node_id) {
                for p in attribute_paths {
                    if let Some(v) = map.get(p) {
                        out.insert(p.clone(), v.clone());
                    }
                }
            }
            Ok(out)
        })
    }

    fn node_connected(&self, node_id: u64) -> bool {
        self.connected
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(&node_id)
    }
}

#[tokio::test]
async fn custom_cluster_poller_polls_eve_energy_when_standard_epm_absent() {
    assert_eq!(
        effective_poll_interval(Duration::from_secs(10)),
        Duration::from_secs(60)
    );

    let mut eve_attrs = AttributesData::new();
    eve_attrs.insert("0/40/2".to_string(), serde_json::json!(VENDOR_ID_EVE));
    let watt_path = format!("1/{EVE_CLUSTER_ID}/{EVE_ATTR_WATT}");
    let watt_acc_path = format!("1/{EVE_CLUSTER_ID}/{EVE_ATTR_WATT_ACCUMULATED}");
    let voltage_path = format!("1/{EVE_CLUSTER_ID}/{EVE_ATTR_VOLTAGE}");
    let current_path = format!("1/{EVE_CLUSTER_ID}/{EVE_ATTR_CURRENT}");
    eve_attrs.insert(watt_path.clone(), serde_json::json!(42.5));
    eve_attrs.insert(watt_acc_path.clone(), serde_json::json!(120.0));
    eve_attrs.insert(voltage_path.clone(), serde_json::json!(230.1));
    eve_attrs.insert(current_path.clone(), serde_json::json!(0.18));

    let detected = check_polled_attributes(&eve_attrs);
    assert_eq!(detected.len(), 4);
    assert!(detected.contains(&watt_path));
    assert!(detected.contains(&watt_acc_path));
    assert!(detected.contains(&voltage_path));
    assert!(detected.contains(&current_path));

    // When standard ElectricalPowerMeasurement (cluster 144 / 0x0090) is present, Eve polling is skipped
    let mut eve_with_epm = eve_attrs.clone();
    eve_with_epm.insert("2/144/8".to_string(), serde_json::json!(42500));
    assert!(check_polled_attributes(&eve_with_epm).is_empty());

    // When vendor ID is not Eve (4874), Eve polling is skipped
    let mut non_eve = eve_attrs.clone();
    non_eve.insert("0/40/2".to_string(), serde_json::json!(4447));
    assert!(check_polled_attributes(&non_eve).is_empty());

    let mut connected = BTreeSet::new();
    connected.insert(10);
    let mut node_values = BTreeMap::new();
    node_values.insert(10, eve_attrs.clone());

    let reader = Arc::new(InMemoryAttributeReader {
        connected: Mutex::new(connected),
        node_values: Mutex::new(node_values),
        reads_recorded: Mutex::new(Vec::new()),
    });

    let poller = CustomClusterPoller::with_delays(
        Arc::clone(&reader),
        Duration::from_secs(30),
        Duration::from_secs(60),
        Duration::ZERO,
    );
    let mut rx = poller.subscribe_attribute_updates();

    poller.register_node(10, &eve_attrs);
    let count = poller.run_cycle().await;
    assert_eq!(count, 1);

    let reads = reader
        .reads_recorded
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    assert_eq!(reads.len(), 1);
    assert_eq!(reads[0].0, 10);
    assert_eq!(reads[0].1.len(), 4);
    assert!(reads[0].2); // fabric_filtered = true

    let mut updates = Vec::new();
    while let Ok(u) = rx.try_recv() {
        updates.push(u);
    }
    assert_eq!(updates.len(), 4);
    poller.stop().await;
}

struct RecordingTimeInvokers {
    utc_calls: Mutex<Vec<SetUtcTimeRequest>>,
    tz_calls: Mutex<Vec<SetTimeZoneRequest>>,
    dst_calls: Mutex<Vec<SetDstOffsetRequest>>,
    dst_offset_required: bool,
}

impl TimeSyncInvokers for RecordingTimeInvokers {
    fn set_utc_time<'a>(
        &'a self,
        req: SetUtcTimeRequest,
    ) -> BoxServiceFuture<'a, Result<(), ServiceError>> {
        Box::pin(async move {
            self.utc_calls
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(req);
            Ok(())
        })
    }

    fn set_time_zone<'a>(
        &'a self,
        req: SetTimeZoneRequest,
    ) -> BoxServiceFuture<'a, Result<Option<SetTimeZoneResponse>, ServiceError>> {
        Box::pin(async move {
            self.tz_calls
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(req);
            Ok(Some(SetTimeZoneResponse {
                dst_offset_required: self.dst_offset_required,
            }))
        })
    }

    fn set_dst_offset<'a>(
        &'a self,
        req: SetDstOffsetRequest,
    ) -> BoxServiceFuture<'a, Result<(), ServiceError>> {
        Box::pin(async move {
            self.dst_calls
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(req);
            Ok(())
        })
    }
}

#[tokio::test]
async fn time_sync_manager_iana_transition_scanning_and_push_node_time() {
    // 1. Verify binary search find_transition_instant_with to exact millisecond precision
    let exact_transition_ms: i64 = 1_711_846_800_000;
    let found = find_transition_instant_with(
        &|ms| if ms < exact_transition_ms { 3600 } else { 7200 },
        exact_transition_ms - 86_400_000,
        exact_transition_ms + 86_400_000,
    );
    assert_eq!(found, exact_transition_ms);

    // 2. Verify seasonal DST zone plan ("Europe/Berlin") around 2026-01-15T00:00:00Z
    let jan_2026_ms: i64 = 1_768_435_200_000;
    let berlin_plan = time_zone_plan(
        "Europe/Berlin",
        jan_2026_ms,
        TimeZonePlanLimits {
            max_regimes: 2,
            max_windows: 2,
        },
    );
    assert_eq!(berlin_plan.regimes.len(), 1);
    assert_eq!(berlin_plan.regimes[0].offset_seconds, 3600);
    assert_eq!(berlin_plan.regimes[0].valid_from_ms, None);
    assert!(!berlin_plan.dst_windows.is_empty());
    assert_eq!(berlin_plan.dst_windows[0].offset_seconds, 3600);
    assert!(next_offset_change_ms(&berlin_plan, jan_2026_ms).is_some());

    // 3. Verify permanent offset change decomposition (e.g. +3600 shifting permanently to +7200)
    let perm_transition_ms = jan_2026_ms + 30 * 86_400_000;
    let perm_plan = time_zone_plan_with(
        &|ms| if ms < perm_transition_ms { 3600 } else { 7200 },
        jan_2026_ms,
        TimeZonePlanLimits {
            max_regimes: 2,
            max_windows: 2,
        },
    );
    assert_eq!(perm_plan.regimes.len(), 2);
    assert_eq!(perm_plan.regimes[0].offset_seconds, 3600);
    assert_eq!(perm_plan.regimes[0].valid_from_ms, None);
    assert_eq!(perm_plan.regimes[1].offset_seconds, 7200);
    assert_eq!(perm_plan.regimes[1].valid_from_ms, Some(perm_transition_ms));
    assert!(perm_plan.dst_windows.is_empty());

    // 4. Verify push_node_time on a node with TimeZone feature in a no-DST zone ("UTC")
    // emits the single permanent { offset: 0, validStarting: MATTER_EPOCH_OFFSET_US, validUntil: None } entry
    let mut attrs = AttributesData::new();
    attrs.insert("0/56/1".to_string(), serde_json::json!(3));
    attrs.insert("0/56/5".to_string(), serde_json::json!([]));
    attrs.insert("0/56/10".to_string(), serde_json::json!(2));
    attrs.insert("0/56/11".to_string(), serde_json::json!(2));

    let invokers = RecordingTimeInvokers {
        utc_calls: Mutex::new(Vec::new()),
        tz_calls: Mutex::new(Vec::new()),
        dst_calls: Mutex::new(Vec::new()),
        dst_offset_required: true,
    };

    push_node_time(&invokers, &attrs, jan_2026_ms, "UTC")
        .await
        .expect("push_node_time should succeed");

    let utc_calls = invokers.utc_calls.lock().unwrap_or_else(|e| e.into_inner());
    assert_eq!(utc_calls.len(), 1);
    assert_eq!(
        utc_calls[0].utc_time_matter_us,
        ((jan_2026_ms * 1000) - MATTER_EPOCH_OFFSET_US) as u64
    );
    assert_eq!(utc_calls[0].granularity, 3);
    assert_eq!(utc_calls[0].time_source, 1);

    let dst_calls = invokers.dst_calls.lock().unwrap_or_else(|e| e.into_inner());
    assert_eq!(dst_calls.len(), 1);
    assert_eq!(
        dst_calls[0].dst_offset,
        vec![DstOffsetEntry {
            offset: 0,
            valid_starting: MATTER_EPOCH_OFFSET_US,
            valid_starting_matter_us: 0,
            valid_until: None,
            valid_until_matter_us: None,
        }]
    );
}

struct MockTimeSyncConnector {
    sync_count: AtomicUsize,
    node_count: usize,
}

impl TimeSyncConnector for MockTimeSyncConnector {
    fn sync_time<'a>(&'a self, _node_id: u64) -> BoxServiceFuture<'a, Result<(), ServiceError>> {
        Box::pin(async move {
            self.sync_count.fetch_add(1, Ordering::SeqCst);
            Ok(())
        })
    }

    fn node_connected(&self, _node_id: u64) -> bool {
        true
    }

    fn commissioned_node_count(&self) -> usize {
        self.node_count
    }
}

#[tokio::test]
async fn time_sync_manager_triggers_cooldowns_and_webrtc_invalid_in_state_retry() {
    // 1. Startup delay scaling: 3m (180s) + 10s * node_count
    assert_eq!(startup_delay(0), Duration::from_secs(180));
    assert_eq!(startup_delay(6), Duration::from_secs(240));

    // 2. Resync delay acceleration when DST change is within 24h
    let now_ms = 1_700_000_000_000i64;
    assert_eq!(resync_delay(now_ms, None), Duration::from_secs(86_400));
    let change_in_2h = now_ms + 2 * 3_600_000;
    assert_eq!(
        resync_delay(now_ms, Some(change_in_2h)),
        Duration::from_secs(2 * 3600 + 60)
    );

    let clock = Arc::new(AtomicI64::new(now_ms));
    let clock_clone = Arc::clone(&clock);
    let connector = Arc::new(MockTimeSyncConnector {
        sync_count: AtomicUsize::new(0),
        node_count: 5,
    });

    let mgr = TimeSyncManager::with_clock_and_lookup(
        Arc::clone(&connector),
        true,
        Arc::new(move || clock_clone.load(Ordering::SeqCst)),
        Arc::new(|_| None),
        Duration::ZERO,
    );

    let mut attrs = AttributesData::new();
    attrs.insert("0/56/1".to_string(), serde_json::json!(3));

    // Register during startup window: sets next cycle delay to 3m + 5*10s = 230_000ms and defers immediate sync
    mgr.register_node(42, &attrs).await;
    assert_eq!(mgr.snapshot().current_interval_ms, 230_000);
    assert_eq!(connector.sync_count.load(Ordering::SeqCst), 0);

    // First periodic cycle completes startup window and syncs node 42
    assert_eq!(mgr.run_cycle().await, 1);
    assert!(mgr.is_startup_complete());
    assert_eq!(connector.sync_count.load(Ordering::SeqCst), 1);

    // Reconnect trigger within 1m RECENT_SYNC_GUARD is suppressed
    clock.fetch_add(10_000, Ordering::SeqCst);
    assert!(!mgr.sync_node(42, SyncTrigger::Reconnect).await);

    // Reactive timeFailure event (0/56/3) bypasses RECENT_SYNC_GUARD!
    assert!(mgr.handle_node_event(42, 0, 56, 3).await);
    assert_eq!(connector.sync_count.load(Ordering::SeqCst), 2);

    // Second timeFailure within 1m cooldown is suppressed, then succeeds after 61s
    clock.fetch_add(30_000, Ordering::SeqCst);
    assert!(!mgr.handle_node_event(42, 0, 56, 3).await);
    clock.fetch_add(31_000, Ordering::SeqCst);
    assert!(mgr.handle_node_event(42, 0, 56, 3).await);
    assert_eq!(connector.sync_count.load(Ordering::SeqCst), 3);

    // On-demand WebRTC retry when SDP contains turns: or stuns: and status is INVALID_IN_STATE (0xCB)
    assert!(
        !mgr.sync_before_webrtc_retry(
            42,
            "v=0\r\na=candidate:1 1 UDP 123 192.0.2.1 3478 typ host\r\n",
            Some(IM_STATUS_INVALID_IN_STATE)
        )
        .await
    );
    assert!(
        mgr.sync_before_webrtc_retry(
            42,
            "v=0\r\na=ice-uri:turns:turn.example.org:5349\r\n",
            Some(IM_STATUS_INVALID_IN_STATE)
        )
        .await
    );
    assert_eq!(connector.sync_count.load(Ordering::SeqCst), 4);

    mgr.stop().await;
}

#[test]
fn border_router_registry_merges_meshcop_and_trel_derives_xa_and_ranks_by_sb() {
    assert_eq!(
        derive_xa_from_trel_instance("aabbccddeeff0011._trel._udp.local"),
        Some("AABBCCDDEEFF0011".to_string())
    );
    assert_eq!(
        derive_xa_from_trel_instance("not-hex._trel._udp.local"),
        None
    );

    let sorted = sort_border_router_addresses(&[
        "fe80::1".to_string(),
        "fd00::1".to_string(),
        "2001:db8::1".to_string(),
        "192.168.1.10".to_string(),
    ]);
    assert_eq!(
        sorted,
        vec![
            "192.168.1.10".to_string(),
            "2001:db8::1".to_string(),
            "fd00::1".to_string(),
            "fe80::1".to_string(),
        ]
    );

    let reg = BorderRouterRegistry::new();

    // 1. Ingest _trel._udp without TXT `xa` (derives xa from instance name)
    let mut trel_txt = BTreeMap::new();
    trel_txt.insert("xp".to_string(), b"1122334455667788".to_vec());
    let trel_entry = reg
        .upsert_advertisement(BorderRouterMdnsAdvertisement {
            instance_name: "aabbccddeeff0011._trel._udp.local".to_string(),
            source: Some(BorderRouterSource::Trel),
            srv_target: Some("trel-host.local.".to_string()),
            srv_port: Some(49155),
            addresses: vec!["fe80::2".to_string(), "192.168.1.20".to_string()],
            txt: trel_txt,
        })
        .expect("TREL advertisement should be ingested");

    assert_eq!(trel_entry.ext_address_hex, "AABBCCDDEEFF0011");
    assert_eq!(trel_entry.trel_port, Some(49155));
    assert_eq!(
        trel_entry.extended_pan_id_hex,
        Some("1122334455667788".to_string())
    );
    assert_eq!(trel_entry.sources, vec![BorderRouterSource::Trel]);

    // 2. Ingest _meshcop._udp for the same `xa` -> _meshcop takes precedence for shared fields
    let mut meshcop_txt = BTreeMap::new();
    meshcop_txt.insert("xa".to_string(), b"aabbccddeeff0011".to_vec());
    meshcop_txt.insert("xp".to_string(), b"deadbeefcafefeed".to_vec());
    meshcop_txt.insert("nn".to_string(), b"HomeThread".to_vec());
    meshcop_txt.insert("vn".to_string(), b"OpenThread".to_vec());
    // sb with bit 7 (BBR Active = 0x80) and bit 8 (BBR Primary = 0x100) -> 0x00000180
    meshcop_txt.insert("sb".to_string(), vec![0x00, 0x00, 0x01, 0x80]);

    let merged = reg
        .upsert_advertisement(BorderRouterMdnsAdvertisement {
            instance_name: "OpenThread BR._meshcop._udp.local".to_string(),
            source: Some(BorderRouterSource::Meshcop),
            srv_target: Some("meshcop-host.local.".to_string()),
            srv_port: Some(49154),
            addresses: vec!["fe80::1".to_string(), "192.168.1.10".to_string()],
            txt: meshcop_txt,
        })
        .expect("MeshCoP advertisement should merge");

    assert_eq!(merged.ext_address_hex, "AABBCCDDEEFF0011");
    assert_eq!(
        merged.extended_pan_id_hex,
        Some("DEADBEEFCAFEFEED".to_string())
    );
    assert_eq!(merged.hostname, Some("meshcop-host.local.".to_string()));
    assert_eq!(merged.meshcop_port, Some(49154));
    assert_eq!(merged.trel_port, Some(49155));
    assert_eq!(
        merged.sources,
        vec![BorderRouterSource::Meshcop, BorderRouterSource::Trel]
    );

    // 3. Test ranking by `_meshcop` `sb` state bitmap
    let mut br_secondary = merged.clone();
    br_secondary.ext_address_hex = "0000000000000001".to_string();
    br_secondary.state_bitmap_hex = Some("00000080".to_string()); // BBR Active only (+2 + 1 link-local = 3)

    let mut br_link_local_only = merged.clone();
    br_link_local_only.ext_address_hex = "0000000000000000".to_string();
    br_link_local_only.addresses = vec!["fe80::99".to_string()]; // undialable -> excluded

    let ranked = rank_border_routers(&[br_link_local_only, br_secondary, merged]);
    assert_eq!(ranked.len(), 2);
    assert_eq!(ranked[0].ext_address_hex, "AABBCCDDEEFF0011"); // score +4 + 1 = 5
    assert_eq!(ranked[1].ext_address_hex, "0000000000000001"); // score +2 + 1 = 3

    // 4. Verify REGISTRY_MAX_ENTRIES = 256 cap
    for idx in 0..260u16 {
        let mut txt = BTreeMap::new();
        txt.insert("xa".to_string(), format!("{idx:016X}").into_bytes());
        reg.upsert_advertisement(BorderRouterMdnsAdvertisement {
            instance_name: format!("br-{idx}._meshcop._udp.local"),
            source: Some(BorderRouterSource::Meshcop),
            srv_target: None,
            srv_port: Some(49154),
            addresses: vec!["192.168.1.50".to_string()],
            txt,
        });
    }
    assert_eq!(reg.list().len(), REGISTRY_MAX_ENTRIES);
}

#[tokio::test]
async fn thread_diagnostics_service_probes_mock_otbr_8081_bootstraps_dataset_and_serializes_batch()
{
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind ephemeral mock OTBR port");
    let port = listener.local_addr().expect("local_addr").port();

    let server_handle = tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            tokio::spawn(async move {
                let mut buf = [0u8; 2048];
                let n = stream.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let first_line = req.lines().next().unwrap_or("");
                let (status, content_type, body) = if first_line
                    .starts_with("GET /node/dataset/active ")
                {
                    (
                        "200 OK",
                        "text/plain",
                        "0E080000000000010000000300000F35060004001FFFE0",
                    )
                } else if first_line.starts_with("GET /node ") {
                    (
                        "200 OK",
                        "application/json",
                        r#"{"NetworkName":"OpenThread-Mock","ExtPanId":"deadbeefcafefeed","BaId":"00112233445566778899aabbccddeeff"}"#,
                    )
                } else if first_line.starts_with("GET /api/diagnostics ") {
                    (
                        "200 OK",
                        "application/json",
                        r#"[{"extAddress":"aabbccddeeff0011","rloc16":1024,"mode":{"rxOnWhenIdle":true,"fullThreadDevice":true,"fullNetworkData":true},"vendorName":"OpenThread"}]"#,
                    )
                } else {
                    ("404 Not Found", "application/json", "{}")
                };
                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(resp.as_bytes()).await.ok();
            });
        }
    });

    // 1. Direct OTBR REST probe + active dataset fetch through one factory-built client
    let http = build_outbound_http_client().expect("outbound HTTP client factory");
    let cap = probe_otbr_rest(&http, "127.0.0.1", port, Duration::from_secs(3))
        .await
        .expect("probe_otbr_rest should detect mock OTBR");
    assert_eq!(cap.key_format, OtbrKeyFormat::Pascal);
    assert_eq!(cap.diagnostics_api, OtbrDiagnosticsApi::Collection);
    assert_eq!(cap.network_name, "OpenThread-Mock");
    assert_eq!(
        cap.ext_pan_id,
        [0xde, 0xad, 0xbe, 0xef, 0xca, 0xfe, 0xfe, 0xed]
    );

    let active_hex = fetch_otbr_active_dataset(&http, &cap.base_url, Duration::from_secs(3))
        .await
        .expect("fetch_otbr_active_dataset")
        .expect("dataset present");
    assert_eq!(active_hex, "0E080000000000010000000300000F35060004001FFFE0");

    // 2. Full ThreadDiagnosticsService flow: probes BR on custom port, bootstraps credentials, and fetches REST diagnostics
    let ThreadDiagnosticsWithMockOtbr {
        svc, cred_store, ..
    } = ThreadDiagnosticsWithMockOtbr::new(ThreadDiagnosticsConfig {
        rest_probe_port: port,
        ..ThreadDiagnosticsConfig::default()
    });

    let batch = svc
        .get_or_fetch("deadbeefcafefeed", false)
        .await
        .expect("get_or_fetch")
        .expect("batch returned");
    assert_eq!(batch.source, ThreadDiagnosticsTransportSource::OtbrRest);
    assert_eq!(batch.partial_reason, None);
    assert_eq!(batch.nodes.len(), 1);

    // Verify active dataset was automatically bootstrapped into cred_store
    assert_eq!(
        cred_store.get_credentials(&[0xde, 0xad, 0xbe, 0xef, 0xca, 0xfe, 0xfe, 0xed]),
        Some("0E080000000000010000000300000F35060004001FFFE0".to_string())
    );

    // 3. Verify serialize_batch formatting (extPanIdHex uppercase, mode.ftd, unknown TLV hex, partialReason, expiresInMs)
    let mut rich_batch = batch.clone();
    rich_batch.partial_reason = Some(ThreadDiagnosticsPartialReason::InProgress);
    rich_batch.nodes[0].child_table = Some(vec![ThreadDiagChildEntry {
        timeout_exponent: 3,
        timeout_seconds: 240,
        incoming_link_quality: 3,
        child_id: 5,
        mode: ThreadDiagMode {
            rx_on_when_idle: false,
            full_thread_device: false,
            full_network_data: true,
        },
    }]);
    rich_batch.nodes[0].unknown = vec![ThreadDiagUnknownTlv {
        tlv_type: 99,
        value: vec![0xab, 0xcd],
    }];

    let wire = serialize_batch(&rich_batch, Some(Duration::from_millis(3_500_000)));
    assert_eq!(wire.ext_pan_id_hex, "DEADBEEFCAFEFEED");
    assert_eq!(
        wire.partial_reason,
        Some(ThreadDiagnosticsPartialReason::InProgress)
    );
    assert_eq!(wire.expires_in_ms, Some(3_500_000));
    assert_eq!(
        wire.nodes[0].ext_mac_address,
        Some("AABBCCDDEEFF0011".to_string())
    );
    assert!(wire.nodes[0].mode.is_some_and(|m| m.ftd));
    assert!(
        wire.nodes[0]
            .child_table
            .as_ref()
            .is_some_and(|ct| !ct[0].mode.ftd)
    );
    assert_eq!(
        wire.nodes[0].unknown.as_ref().expect("unknown")[0].value,
        "ABCD"
    );

    server_handle.abort();
}

const MOCK_EXT_PAN_ID_HEX: &str = "deadbeefcafefeed";
const MOCK_EXT_PAN_ID: [u8; 8] = [0xde, 0xad, 0xbe, 0xef, 0xca, 0xfe, 0xfe, 0xed];
const MOCK_ACTIVE_DATASET_HEX: &str = "0E080000000000010000000300000F35060004001FFFE0";
const MOCK_OTBR_NODE_JSON: &str = r#"{"NetworkName":"OpenThread-Mock","ExtPanId":"deadbeefcafefeed","BaId":"00112233445566778899aabbccddeeff"}"#;
const MOCK_OTBR_DIAGNOSTICS_JSON: &str = r#"[{"extAddress":"aabbccddeeff0011","rloc16":1024,"mode":{"rxOnWhenIdle":true,"fullThreadDevice":true,"fullNetworkData":true},"vendorName":"OpenThread"}]"#;

// The Thread diagnostics probes need a factory-built client, and Phase 1 has no input that makes
// the factory fail, so these pin the factory's typed signature and the `ThreadDiagError` variant
// that carries its error at compile time.
const _: fn() -> Result<OutboundHttpClient, OutboundHttpClientError> = build_outbound_http_client;
const _: fn(OutboundHttpClientError) -> ThreadDiagError = ThreadDiagError::HttpClientUnavailable;
const fn assert_typed_factory_error<
    E: std::error::Error + Clone + PartialEq + Send + Sync + 'static,
>() {
}
const _: () = assert_typed_factory_error::<OutboundHttpClientError>();

/// `_meshcop._udp` advertisement of the loopback mock Thread Border Router (`xp` = [`MOCK_EXT_PAN_ID_HEX`]).
fn mock_otbr_meshcop_advertisement() -> BorderRouterMdnsAdvertisement {
    let mut txt = BTreeMap::new();
    txt.insert("xa".to_string(), b"aabbccddeeff0011".to_vec());
    txt.insert("xp".to_string(), MOCK_EXT_PAN_ID_HEX.as_bytes().to_vec());
    txt.insert("nn".to_string(), b"OpenThread-Mock".to_vec());
    BorderRouterMdnsAdvertisement {
        instance_name: "MockOTBR._meshcop._udp.local".to_string(),
        source: Some(BorderRouterSource::Meshcop),
        srv_target: Some("mock-otbr.local.".to_string()),
        srv_port: Some(49154),
        addresses: vec!["127.0.0.1".to_string()],
        txt,
    }
}

/// Collection-API REST capability of the mock OTBR at `base_url`, for `register_rest_capability`.
fn mock_otbr_rest_capability(base_url: String) -> OtbrRestCapability {
    OtbrRestCapability {
        base_url,
        key_format: OtbrKeyFormat::Pascal,
        probed_at: 0,
        network_name: "OpenThread-Mock".to_string(),
        ext_pan_id: MOCK_EXT_PAN_ID,
        diagnostics_api: OtbrDiagnosticsApi::Collection,
    }
}

/// Thread diagnostics service under test, wired to a fresh registry holding the mock OTBR (`br`)
/// and to an initially empty credential store.
struct ThreadDiagnosticsWithMockOtbr {
    svc: ThreadDiagnosticsService,
    br: BorderRouterEntry,
    cred_store: Arc<InMemoryThreadCredentialStore>,
}

impl ThreadDiagnosticsWithMockOtbr {
    /// Build the service as production does: `ThreadDiagnosticsService::new` calls the factory.
    fn new(config: ThreadDiagnosticsConfig) -> Self {
        Self::build(|reg, cred_store| {
            ThreadDiagnosticsService::new(
                config,
                reg,
                cred_store,
                Arc::new(DefaultThreadDiagnosticFetcher),
            )
        })
    }

    /// Build the service from an injected outbound HTTP client factory outcome.
    fn with_http_client(
        config: ThreadDiagnosticsConfig,
        http_client: Result<OutboundHttpClient, OutboundHttpClientError>,
    ) -> Self {
        Self::build(|reg, cred_store| {
            ThreadDiagnosticsService::with_http_client(
                config,
                reg,
                cred_store,
                Arc::new(DefaultThreadDiagnosticFetcher),
                http_client,
                Arc::new(|| 1_000_u64),
            )
        })
    }

    fn build(
        make_svc: impl FnOnce(
            BorderRouterRegistry,
            Arc<InMemoryThreadCredentialStore>,
        ) -> ThreadDiagnosticsService,
    ) -> Self {
        let reg = BorderRouterRegistry::new();
        let br = reg
            .upsert_advertisement(mock_otbr_meshcop_advertisement())
            .expect("mock OTBR advertisement should be ingested");
        let cred_store = Arc::new(InMemoryThreadCredentialStore::new());
        let svc = make_svc(reg, Arc::clone(&cred_store));
        Self {
            svc,
            br,
            cred_store,
        }
    }
}

/// Loopback mock Thread Border Router REST server that keeps HTTP/1.1 connections alive (it never
/// sends `Connection: close`) and records which accepted TCP connection served each request path.
struct KeepAliveOtbrRestServer {
    port: u16,
    accepted_connections: Arc<AtomicUsize>,
    served_requests: Arc<Mutex<Vec<(usize, String)>>>,
    accept_task: tokio::task::JoinHandle<()>,
}

impl KeepAliveOtbrRestServer {
    /// Start the server; `response_delay` maps a request path to how long it waits before answering.
    async fn start(response_delay: fn(&str) -> Duration) -> Self {
        let tcp_listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind ephemeral mock OTBR REST port");
        let port = tcp_listener.local_addr().expect("local_addr").port();
        let accepted_connections = Arc::new(AtomicUsize::new(0));
        let served_requests = Arc::new(Mutex::new(Vec::new()));
        let accept_task = tokio::spawn({
            let accepted_connections = Arc::clone(&accepted_connections);
            let served_requests = Arc::clone(&served_requests);
            async move {
                while let Ok((stream, _)) = tcp_listener.accept().await {
                    let connection_index = accepted_connections.fetch_add(1, Ordering::SeqCst);
                    tokio::spawn(serve_keep_alive_otbr_connection(
                        stream,
                        connection_index,
                        Arc::clone(&served_requests),
                        response_delay,
                    ));
                }
            }
        });
        Self {
            port,
            accepted_connections,
            served_requests,
            accept_task,
        }
    }

    fn base_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    fn accepted_connections(&self) -> usize {
        self.accepted_connections.load(Ordering::SeqCst)
    }

    fn served_requests(&self) -> Vec<(usize, String)> {
        self.served_requests
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
}

impl Drop for KeepAliveOtbrRestServer {
    fn drop(&mut self) {
        self.accept_task.abort();
    }
}

async fn serve_keep_alive_otbr_connection(
    mut stream: TcpStream,
    connection_index: usize,
    served_requests: Arc<Mutex<Vec<(usize, String)>>>,
    response_delay: fn(&str) -> Duration,
) {
    let mut pending = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        while let Some(head_end) = pending.windows(4).position(|w| w == b"\r\n\r\n") {
            let head: Vec<u8> = pending.drain(..head_end + 4).collect();
            let path = String::from_utf8_lossy(&head)
                .split_whitespace()
                .nth(1)
                .unwrap_or_default()
                .to_string();
            served_requests
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push((connection_index, path.clone()));
            let (status, content_type, body) = match path.as_str() {
                "/node" => ("200 OK", "application/json", MOCK_OTBR_NODE_JSON),
                "/api/diagnostics" => ("200 OK", "application/json", MOCK_OTBR_DIAGNOSTICS_JSON),
                "/node/dataset/active" => ("200 OK", "text/plain", MOCK_ACTIVE_DATASET_HEX),
                _ => ("404 Not Found", "application/json", "{}"),
            };
            let delay = response_delay(&path);
            if !delay.is_zero() {
                tokio::time::sleep(delay).await;
            }
            let response = format!(
                "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
            if stream.write_all(response.as_bytes()).await.is_err() {
                return;
            }
        }
        match stream.read(&mut buf).await {
            Ok(0) | Err(_) => return,
            Ok(n) => pending.extend_from_slice(&buf[..n]),
        }
    }
}

#[tokio::test]
async fn thread_diagnostics_service_reuses_one_keep_alive_connection_across_otbr_rest_probes() {
    let mock = KeepAliveOtbrRestServer::start(|_| Duration::ZERO).await;
    let ThreadDiagnosticsWithMockOtbr {
        svc,
        br,
        cred_store,
    } = ThreadDiagnosticsWithMockOtbr::new(ThreadDiagnosticsConfig {
        rest_probe_port: mock.port,
        ..ThreadDiagnosticsConfig::default()
    });

    // 1. Three forced REST probes (`GET /node` + `GET /api/diagnostics` each)
    for _ in 0..3 {
        let cap = svc
            .probe_br_for_rest(&br, true)
            .await
            .expect("probe_br_for_rest")
            .expect("mock OTBR REST capability");
        assert_eq!(cap.diagnostics_api, OtbrDiagnosticsApi::Collection);
    }

    // 2. Dataset bootstrap (`GET /node/dataset/active`) and the default fetcher's REST diagnostics
    //    (`GET /api/diagnostics`) reuse the cached capability and the same client
    let batch = svc
        .get_or_fetch(MOCK_EXT_PAN_ID_HEX, true)
        .await
        .expect("get_or_fetch")
        .expect("batch returned");
    assert_eq!(batch.source, ThreadDiagnosticsTransportSource::OtbrRest);
    assert_eq!(batch.partial_reason, None);
    assert_eq!(batch.nodes.len(), 1);
    assert_eq!(
        cred_store.get_credentials(&MOCK_EXT_PAN_ID),
        Some(MOCK_ACTIVE_DATASET_HEX.to_string())
    );

    // 3. A clone of the service shares its client
    let clone_cap = svc
        .clone()
        .probe_br_for_rest(&br, true)
        .await
        .expect("probe_br_for_rest on clone");
    assert!(clone_cap.is_some());

    let served = mock.served_requests();
    let paths: Vec<&str> = served.iter().map(|(_, path)| path.as_str()).collect();
    assert_eq!(
        paths,
        [
            "/node",
            "/api/diagnostics",
            "/node",
            "/api/diagnostics",
            "/node",
            "/api/diagnostics",
            "/node/dataset/active",
            "/api/diagnostics",
            "/node",
            "/api/diagnostics",
        ]
    );
    assert!(
        served
            .iter()
            .all(|(connection_index, _)| *connection_index == 0),
        "every request must ride the first TCP connection: {served:?}"
    );
    assert_eq!(
        mock.accepted_connections(),
        1,
        "one service instance must reuse one keep-alive TCP connection across probes"
    );
}

#[tokio::test]
async fn otbr_rest_per_request_timeouts_fire_against_delayed_mock_on_one_shared_client() {
    // `/node` and `/api/diagnostics` stall far beyond every timeout below; the dataset answers after 400 ms.
    let mock = KeepAliveOtbrRestServer::start(|path| match path {
        "/node" | "/api/diagnostics" => Duration::from_secs(60),
        "/node/dataset/active" => Duration::from_millis(400),
        _ => Duration::ZERO,
    })
    .await;
    let http = build_outbound_http_client().expect("outbound HTTP client factory");

    // 1. Free-function probe: `GET /node` hits its 200 ms per-request timeout
    let started = Instant::now();
    let cap = probe_otbr_rest(&http, "127.0.0.1", mock.port, Duration::from_millis(200)).await;
    assert_eq!(cap, None);
    assert!(started.elapsed() < Duration::from_secs(5));

    // 2. A 100 ms per-request timeout fires before the 400 ms dataset answer...
    let started = Instant::now();
    let err = fetch_otbr_active_dataset(&http, &mock.base_url(), Duration::from_millis(100))
        .await
        .expect_err("the 100 ms per-request timeout must fire first");
    assert!(
        matches!(err, ThreadDiagError::RestUnreachable(_)),
        "{err:?}"
    );
    assert!(started.elapsed() < Duration::from_secs(5));

    // ...and the same client completes the same request when that request gets a longer timeout
    let active_hex = fetch_otbr_active_dataset(&http, &mock.base_url(), Duration::from_secs(10))
        .await
        .expect("fetch_otbr_active_dataset with a 10 s per-request timeout")
        .expect("dataset present");
    assert_eq!(active_hex, MOCK_ACTIVE_DATASET_HEX);

    // 3. Service probe with `rest_probe_timeout_ms = 200`
    let ThreadDiagnosticsWithMockOtbr {
        svc,
        br,
        cred_store,
    } = ThreadDiagnosticsWithMockOtbr::new(ThreadDiagnosticsConfig {
        rest_probe_port: mock.port,
        rest_probe_timeout_ms: 200,
        window_ms: 100,
        ..ThreadDiagnosticsConfig::default()
    });
    let started = Instant::now();
    let probed = svc
        .probe_br_for_rest(&br, true)
        .await
        .expect("probe_br_for_rest");
    assert_eq!(probed, None);
    assert!(started.elapsed() < Duration::from_secs(5));

    // 4. Default fetcher: `GET /api/diagnostics` stalls until its per-request timeout of
    //    `max(window, 3 s)` fires, which yields a `rest_unreachable` partial batch
    svc.register_rest_capability(
        MOCK_EXT_PAN_ID_HEX,
        mock_otbr_rest_capability(mock.base_url()),
    );
    cred_store.register_bootstrapped_dataset(MOCK_EXT_PAN_ID, MOCK_ACTIVE_DATASET_HEX.to_string());
    let started = Instant::now();
    let batch = svc
        .get_or_fetch(MOCK_EXT_PAN_ID_HEX, true)
        .await
        .expect("get_or_fetch")
        .expect("batch returned");
    let elapsed = started.elapsed();
    assert_eq!(batch.source, ThreadDiagnosticsTransportSource::OtbrRest);
    assert_eq!(
        batch.partial_reason,
        Some(ThreadDiagnosticsPartialReason::RestUnreachable)
    );
    assert!(
        elapsed >= Duration::from_millis(2_900) && elapsed < Duration::from_secs(10),
        "the default fetcher's 3 s per-request timeout must end the stalled request, took {elapsed:?}"
    );
}

/// Records the fields of every `ERROR` event dispatched while it is the default subscriber.
#[derive(Clone, Default)]
struct ErrorEventRecorder {
    events: Arc<Mutex<Vec<String>>>,
}

impl ErrorEventRecorder {
    fn error_events(&self) -> Vec<String> {
        self.events
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
}

struct EventFieldText(String);

impl tracing::field::Visit for EventFieldText {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        self.0.push_str(&format!("{}={value:?} ", field.name()));
    }
}

impl tracing::Subscriber for ErrorEventRecorder {
    fn enabled(&self, _metadata: &tracing::Metadata<'_>) -> bool {
        true
    }

    fn new_span(&self, _span: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }

    fn record(&self, _span: &tracing::span::Id, _values: &tracing::span::Record<'_>) {}

    fn record_follows_from(&self, _span: &tracing::span::Id, _follows: &tracing::span::Id) {}

    fn event(&self, event: &tracing::Event<'_>) {
        if *event.metadata().level() == tracing::Level::ERROR {
            let mut text = EventFieldText(String::new());
            event.record(&mut text);
            self.events
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(text.0);
        }
    }

    fn enter(&self, _span: &tracing::span::Id) {}

    fn exit(&self, _span: &tracing::span::Id) {}
}

#[tokio::test]
async fn thread_diagnostics_service_factory_failure_logs_once_and_every_probe_returns_typed_error()
{
    let injected =
        OutboundHttpClientError::Build("injected TLS backend initialization failure".to_string());
    let recorder = ErrorEventRecorder::default();
    let carries_injected = |err: &ThreadDiagError| matches!(err, ThreadDiagError::HttpClientUnavailable(inner) if *inner == injected);

    async {
        let ThreadDiagnosticsWithMockOtbr {
            svc,
            br,
            cred_store,
        } = ThreadDiagnosticsWithMockOtbr::with_http_client(
            ThreadDiagnosticsConfig {
                // Nothing listens here; a probe that reached the network would fail differently.
                rest_probe_port: 9,
                ..ThreadDiagnosticsConfig::default()
            },
            Err(injected.clone()),
        );
        assert_eq!(recorder.error_events().len(), 1);

        // 1. REST probe, twice: a failed factory never turns into a silent `None`
        for _ in 0..2 {
            let err = svc
                .probe_br_for_rest(&br, false)
                .await
                .expect_err("REST probe must report the factory error");
            assert!(carries_injected(&err), "{err:?}");
        }

        // 2. A diagnostics request starts with the REST probe
        let err = svc
            .get_or_fetch(MOCK_EXT_PAN_ID_HEX, false)
            .await
            .expect_err("get_or_fetch must report the factory error");
        assert!(carries_injected(&err), "{err:?}");

        // 3. With a seeded capability the probe is skipped and the dataset bootstrap reports it
        svc.register_rest_capability(
            MOCK_EXT_PAN_ID_HEX,
            mock_otbr_rest_capability("http://127.0.0.1:9".to_string()),
        );
        let err = svc
            .get_or_fetch(MOCK_EXT_PAN_ID_HEX, true)
            .await
            .expect_err("dataset bootstrap must report the factory error");
        assert!(carries_injected(&err), "{err:?}");

        // 4. With credentials the bootstrap is skipped and the default fetcher's REST diagnostics
        //    request reports it (after MeshCoP fails)
        cred_store
            .register_bootstrapped_dataset(MOCK_EXT_PAN_ID, MOCK_ACTIVE_DATASET_HEX.to_string());
        let err = svc
            .get_or_fetch(MOCK_EXT_PAN_ID_HEX, true)
            .await
            .expect_err("REST diagnostics must report the factory error");
        assert!(carries_injected(&err), "{err:?}");
        assert!(
            err.to_string()
                .contains("injected TLS backend initialization failure"),
            "{err}"
        );
    }
    .with_subscriber(recorder.clone())
    .await;

    let events = recorder.error_events();
    assert_eq!(
        events.len(),
        1,
        "construction logs the factory failure once and probes add no error logs: {events:?}"
    );
    assert!(
        events[0].contains("injected TLS backend initialization failure"),
        "{events:?}"
    );
}

#[tokio::test]
async fn thread_details_poller_and_network_topology_service_sha256_deduplication_and_refresh() {
    let mut thread_attrs = AttributesData::new();
    thread_attrs.insert("0/49/65532".to_string(), serde_json::json!(2)); // Thread bit
    thread_attrs.insert("0/53/1".to_string(), serde_json::json!(5)); // Router
    thread_attrs.insert("0/53/7".to_string(), serde_json::json!([]));
    thread_attrs.insert("0/53/8".to_string(), serde_json::json!([]));

    assert_eq!(
        get_network_type_from_attributes(&thread_attrs),
        DetectedNetworkType::Thread
    );
    assert_eq!(
        thread_detail_paths(&thread_attrs),
        vec![
            "0/53/1".to_string(),
            "0/53/7".to_string(),
            "0/53/8".to_string()
        ]
    );

    let reader = Arc::new(InMemoryAttributeReader {
        connected: Mutex::new(BTreeSet::from([1])),
        node_values: Mutex::new(BTreeMap::from([(1, thread_attrs.clone())])),
        reads_recorded: Mutex::new(Vec::new()),
    });
    let details_poller = ThreadDetailsPoller::new(Arc::clone(&reader));
    assert_eq!(details_poller.snapshot().current_interval_ms, 360_000); // 6m initial delay
    details_poller.register_node(1, &thread_attrs);
    assert_eq!(details_poller.run_cycle().await, 1);
    assert_eq!(details_poller.snapshot().current_interval_ms, 86_400_000); // 24h interval
    details_poller.stop().await;

    // NetworkTopologyService: combines FabricTopologySnapshot, BorderRouterRegistry, and TestNodeCommandHandler
    let br_reg = BorderRouterRegistry::new();
    let topo_svc = NetworkTopologyService::new(br_reg);
    let mut topo_rx = topo_svc.subscribe();

    let snap = FabricTopologySnapshot {
        discovered_border_router_count: 0,
        diagnosed_node_count: 2,
        thread_partitions: vec![ThreadPartitionGraph {
            extended_pan_id: [0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88],
            network_name: Some("ThreadMesh".to_string()),
            channel: Some(15),
            pan_id: Some(0x1234),
            border_routers: Vec::new(),
            border_router_commissioned_nodes: BTreeMap::new(),
            nodes: vec![
                ThreadNodeSummary {
                    node_id: 1,
                    routing_role: ThreadRoutingRole::Leader,
                    rloc16: 0x0400,
                    router_id: 1,
                    ext_address: Some(0xAABB_CCDD_EEFF_0001),
                    is_border_router: false,
                },
                ThreadNodeSummary {
                    node_id: 2,
                    routing_role: ThreadRoutingRole::Router,
                    rloc16: 0x0800,
                    router_id: 2,
                    ext_address: Some(0xAABB_CCDD_EEFF_0002),
                    is_border_router: false,
                },
            ],
            border_router_links: Vec::new(),
            radio_links: vec![ThreadRadioLink {
                from_node_id: 1,
                to_node_id: 2,
                kind: ThreadLinkKind::RouterToRouter,
                from_rloc16: 0x0400,
                to_rloc16: 0x0800,
                lqi: 3,
                average_rssi: Some(-55),
                last_rssi: Some(-54),
                path_cost: Some(1),
                lqi_in: Some(3),
                lqi_out: Some(3),
            }],
        }],
        wifi_attachments: Vec::new(),
        ethernet_attachments: Vec::new(),
    };

    topo_svc.update_fabric_snapshot(snap);
    topo_svc.update_test_nodes(vec![TopologyNodeRecord {
        node_id: TEST_NODE_START,
        available: true,
        is_bridge: false,
        attributes: thread_attrs.clone(),
    }]);

    let (first_topo, emitted_first) = topo_svc.rebuild_and_emit_if_changed();
    assert!(emitted_first);
    assert_eq!(first_topo.nodes.len(), 3);
    assert_eq!(first_topo.connections.len(), 1);
    assert!(topo_rx.try_recv().is_ok());

    // Rebuilding when nothing changed produces the same SHA-256 hash and does NOT re-emit
    let (second_topo, emitted_second) = topo_svc.rebuild_and_emit_if_changed();
    assert!(!emitted_second);
    assert_eq!(hash_topology(&first_topo), hash_topology(&second_topo));
    assert!(topo_rx.try_recv().is_err());

    // Refresh reads THREAD_REFRESH_PATHS on online controller nodes (skipping Test Nodes)
    topo_svc.update_controller_nodes(vec![TopologyNodeRecord {
        node_id: 1,
        available: true,
        is_bridge: false,
        attributes: thread_attrs,
    }]);
    let refreshed = topo_svc.refresh(&reader).await;
    assert_eq!(refreshed.nodes.len(), 3);
    topo_svc.stop();
}

struct ReadAbortGuard {
    completed: bool,
    aborted_reads: Arc<AtomicUsize>,
}

impl Drop for ReadAbortGuard {
    fn drop(&mut self) {
        if !self.completed {
            self.aborted_reads.fetch_add(1, Ordering::SeqCst);
        }
    }
}

struct SlowNodeAttributeReader {
    hold_duration: Duration,
    started_reads: Arc<AtomicUsize>,
    aborted_reads: Arc<AtomicUsize>,
    completed_reads: Arc<AtomicUsize>,
}

impl NodeAttributeReader for SlowNodeAttributeReader {
    fn handle_read_attributes<'a>(
        &'a self,
        _node_id: u64,
        _attribute_paths: &'a [String],
        _fabric_filtered: bool,
    ) -> BoxServiceFuture<'a, Result<AttributesData, ServiceError>> {
        Box::pin(async move {
            self.started_reads.fetch_add(1, Ordering::SeqCst);
            let mut abort_guard = ReadAbortGuard {
                completed: false,
                aborted_reads: Arc::clone(&self.aborted_reads),
            };
            tokio::time::sleep(self.hold_duration).await;
            abort_guard.completed = true;
            self.completed_reads.fetch_add(1, Ordering::SeqCst);
            Ok(AttributesData::new())
        })
    }

    fn node_connected(&self, _node_id: u64) -> bool {
        true
    }
}

#[tokio::test]
async fn network_topology_service_refresh_aborts_slow_node_read_tasks_on_timeout() {
    let mut thread_attrs = AttributesData::new();
    thread_attrs.insert("0/49/65532".to_string(), serde_json::json!(2));

    let started_reads = Arc::new(AtomicUsize::new(0));
    let aborted_reads = Arc::new(AtomicUsize::new(0));
    let completed_reads = Arc::new(AtomicUsize::new(0));

    let reader = Arc::new(SlowNodeAttributeReader {
        hold_duration: Duration::from_millis(250),
        started_reads: Arc::clone(&started_reads),
        aborted_reads: Arc::clone(&aborted_reads),
        completed_reads: Arc::clone(&completed_reads),
    });

    let topo_svc = NetworkTopologyService::with_config(
        BorderRouterRegistry::new(),
        Duration::from_secs(2),
        Duration::from_millis(30),
        4,
        Arc::new(|| 1_700_000_000_000),
    );
    topo_svc.update_controller_nodes(vec![
        TopologyNodeRecord {
            node_id: 1,
            available: true,
            is_bridge: false,
            attributes: thread_attrs.clone(),
        },
        TopologyNodeRecord {
            node_id: 2,
            available: true,
            is_bridge: false,
            attributes: thread_attrs,
        },
    ]);

    let topology = topo_svc.refresh(&reader).await;
    assert_eq!(topology.nodes.len(), 2);
    tokio::task::yield_now().await;

    assert_eq!(started_reads.load(Ordering::SeqCst), 2);
    assert_eq!(aborted_reads.load(Ordering::SeqCst), 2);
    assert_eq!(completed_reads.load(Ordering::SeqCst), 0);

    // Wait past the slow read duration to confirm detached tasks do not complete in the background.
    tokio::time::sleep(Duration::from_millis(260)).await;
    assert_eq!(completed_reads.load(Ordering::SeqCst), 0);

    topo_svc.stop();
}

#[test]
fn test_node_command_handler_imports_dumps_and_serves_all_in_memory_commands() {
    assert_eq!(TEST_NODE_START, 0xffff_fffe_0000_0000);
    assert_eq!(LEGACY_TEST_NODE_MIN, 900_000);
    assert!(!is_test_node_id(899_999));
    assert!(is_test_node_id(900_000));
    assert!(is_test_node_id(TEST_NODE_START));

    let handler = TestNodeCommandHandler::new();
    let mut rx = handler.subscribe_events();

    let dump_json = r#"{
        "data": {
            "server": {
                "nodes": {
                    "1": {
                        "node_id": 1,
                        "date_commissioned": "2025-01-01T12:00:00.000000",
                        "last_interview": "2025-01-02T12:00:00.000000",
                        "interview_version": 6,
                        "available": true,
                        "is_bridge": false,
                        "attributes": {
                            "0/40/1": "Eve Systems",
                            "0/40/2": 4874,
                            "0/40/21": 17039360,
                            "0/62/1": [
                                {"1": "AA==", "2": 4874, "3": 1, "4": 55, "5": "HomeAssistant", "254": 1}
                            ],
                            "1/6/0": true
                        }
                    }
                }
            }
        }
    }"#;

    let ids = handler
        .import_test_node(dump_json)
        .expect("import_test_node should succeed");
    assert_eq!(ids, vec![TEST_NODE_START]);

    // Verify node_added event was broadcast
    match rx.try_recv().expect("node_added event") {
        TestNodeEvent::NodeAdded(node) => {
            assert_eq!(node.node_id, TEST_NODE_START);
            assert_eq!(node.matter_version, Some("1.4.0".to_string()));
        }
        other => panic!("unexpected event: {other:?}"),
    }

    assert_eq!(handler.get_nodes(true).len(), 1);
    let node = handler.get_node(TEST_NODE_START).expect("get_node");
    assert_eq!(
        node.attributes.get("0/40/1"),
        Some(&serde_json::json!("Eve Systems"))
    );

    // Wildcard read_attribute ("0/40/*")
    let wildcard_attrs = handler
        .read_attribute(TEST_NODE_START, &["0/40/*".to_string()], Some(false))
        .expect("read_attribute wildcard");
    assert_eq!(wildcard_attrs.len(), 3);
    assert!(wildcard_attrs.contains_key("0/40/1"));
    assert!(wildcard_attrs.contains_key("0/40/2"));
    assert!(wildcard_attrs.contains_key("0/40/21"));

    // write_attribute rejects wildcard endpoint "*" and updates concrete path
    assert!(matches!(
        handler.write_attribute(TEST_NODE_START, "*/6/0", serde_json::json!(false)),
        Err(TestNodeError::InvalidArguments(_))
    ));
    let write_res = handler
        .write_attribute(TEST_NODE_START, "1/6/0", serde_json::json!(false))
        .expect("write_attribute concrete");
    assert_eq!(write_res[0].status, 0);
    assert_eq!(write_res[0].path.endpoint_id, 1);

    // Verify attribute_updated and node_updated events were emitted
    assert!(matches!(
        rx.try_recv().expect("attribute_updated"),
        TestNodeEvent::AttributeUpdated((id, ref path, _)) if id == TEST_NODE_START && path == "1/6/0"
    ));
    assert!(matches!(
        rx.try_recv().expect("node_updated"),
        TestNodeEvent::NodeUpdated(ref n) if n.node_id == TEST_NODE_START
    ));

    // interview_node, device_command, batched_device_commands, read, ping_node, get_node_ip_addresses, get_matter_fabrics
    handler
        .interview_node(TEST_NODE_START)
        .expect("interview_node");
    assert!(matches!(
        rx.try_recv().expect("node_updated after interview"),
        TestNodeEvent::NodeUpdated(_)
    ));

    assert_eq!(
        handler
            .device_command(
                TEST_NODE_START,
                Some(1),
                6,
                "Toggle",
                &serde_json::json!({})
            )
            .expect("device_command"),
        serde_json::Value::Null
    );

    let batch_res = handler
        .batched_device_commands(
            TEST_NODE_START,
            &[TestBatchedCommandReq {
                endpoint_id: 1,
                cluster_id: 6,
                command_name: "On".to_string(),
                payload: None,
            }],
        )
        .expect("batched_device_commands");
    assert_eq!(batch_res.len(), 1);
    assert_eq!(batch_res[0].status, 0);

    let report = handler
        .read(TEST_NODE_START, &["1/6/0".to_string()], Some(true))
        .expect("read");
    assert_eq!(
        report.attributes.get("1/6/0"),
        Some(&serde_json::json!(false))
    );

    let ping = handler
        .ping_node(TEST_NODE_START, Some(1))
        .expect("ping_node");
    assert_eq!(ping.get("0.0.0.0"), Some(&true));
    assert_eq!(ping.get("::1"), Some(&true));

    let ips = handler
        .get_node_ip_addresses(TEST_NODE_START, Some(false), Some(false))
        .expect("get_node_ip_addresses");
    assert_eq!(ips, vec!["0.0.0.0".to_string(), "::1".to_string()]);

    let fabrics = handler
        .get_matter_fabrics(TEST_NODE_START)
        .expect("get_matter_fabrics");
    assert_eq!(fabrics.len(), 1);
    assert_eq!(fabrics[0].vendor_id, Some(4874));
    assert_eq!(fabrics[0].vendor_name, Some("Eve Systems".to_string()));
    assert_eq!(fabrics[0].fabric_label, Some("HomeAssistant".to_string()));

    // remove_node emits node_removed and subsequent get_node fails with NodeNotExists (code 5)
    handler.remove_node(TEST_NODE_START).expect("remove_node");
    assert_eq!(
        rx.try_recv().expect("node_removed"),
        TestNodeEvent::NodeRemoved(TEST_NODE_START)
    );
    let err = handler.get_node(TEST_NODE_START).expect_err("removed");
    assert_eq!(err.error_code(), 5);
}

#[derive(Default)]
struct MockCameraIo {
    missing_clusters: Mutex<Vec<u32>>,
    state: Mutex<Option<CameraEndpointState>>,
    sessions: Mutex<Vec<DeviceWebRtcSession>>,
    next_video_id: AtomicUsize,
    next_audio_id: AtomicUsize,
    next_snapshot_id: AtomicUsize,
    fail_video_allocate_status: Mutex<Option<u8>>,
    fail_video_allocate_until_evicted: AtomicUsize,
    deallocate_in_use_stream_id: Mutex<Option<u16>>,
    webrtc_invokes: Mutex<Vec<(String, serde_json::Map<String, serde_json::Value>)>>,
    fail_first_provide_offer_invalid_state: Mutex<bool>,
}

impl CameraDeviceIo for MockCameraIo {
    fn missing_camera_clusters<'a>(
        &'a self,
        _node_id: u64,
        _endpoint_id: u16,
    ) -> BoxServiceFuture<'a, Result<Vec<u32>, CameraStreamError>> {
        Box::pin(async move {
            Ok(self
                .missing_clusters
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone())
        })
    }

    fn read_camera_state<'a>(
        &'a self,
        _node_id: u64,
        _endpoint_id: u16,
    ) -> BoxServiceFuture<'a, Result<Option<CameraEndpointState>, CameraStreamError>> {
        Box::pin(async move { Ok(self.state.lock().unwrap_or_else(|e| e.into_inner()).clone()) })
    }

    fn read_webrtc_sessions<'a>(
        &'a self,
        _node_id: u64,
        _endpoint_id: u16,
    ) -> BoxServiceFuture<'a, Result<Option<Vec<DeviceWebRtcSession>>, CameraStreamError>> {
        Box::pin(async move {
            Ok(Some(
                self.sessions
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .clone(),
            ))
        })
    }

    fn allocate_video_stream<'a>(
        &'a self,
        _node_id: u64,
        _endpoint_id: u16,
        envelope: VideoAllocateEnvelope,
    ) -> BoxServiceFuture<'a, Result<u16, CameraStreamError>> {
        Box::pin(async move {
            if self
                .fail_video_allocate_until_evicted
                .load(Ordering::SeqCst)
                > 0
            {
                return Err(CameraStreamError::StackError {
                    message: "RESOURCE_EXHAUSTED".to_string(),
                    status: Some(IM_STATUS_RESOURCE_EXHAUSTED),
                    cluster_status: None,
                });
            }
            if let Some(code) = *self
                .fail_video_allocate_status
                .lock()
                .unwrap_or_else(|e| e.into_inner())
            {
                return Err(CameraStreamError::StackError {
                    message: "video allocate failed".to_string(),
                    status: Some(code),
                    cluster_status: None,
                });
            }
            let id = (self.next_video_id.fetch_add(1, Ordering::SeqCst) + 1) as u16;
            if let Some(ref mut st) = *self.state.lock().unwrap_or_else(|e| e.into_inner()) {
                st.allocated_video_streams.push(AllocatedVideoStream {
                    video_stream_id: id,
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
            Ok(id)
        })
    }

    fn deallocate_video_stream<'a>(
        &'a self,
        _node_id: u64,
        _endpoint_id: u16,
        stream_id: u16,
    ) -> BoxServiceFuture<'a, Result<(), CameraStreamError>> {
        Box::pin(async move {
            if *self
                .deallocate_in_use_stream_id
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                == Some(stream_id)
            {
                return Err(CameraStreamError::StackError {
                    message: "INVALID_IN_STATE".to_string(),
                    status: Some(IM_STATUS_INVALID_IN_STATE),
                    cluster_status: None,
                });
            }
            let prev = self
                .fail_video_allocate_until_evicted
                .load(Ordering::SeqCst);
            if prev > 0 {
                self.fail_video_allocate_until_evicted
                    .store(prev - 1, Ordering::SeqCst);
            }
            if let Some(ref mut st) = *self.state.lock().unwrap_or_else(|e| e.into_inner()) {
                st.allocated_video_streams
                    .retain(|s| s.video_stream_id != stream_id);
            }
            Ok(())
        })
    }

    fn allocate_audio_stream<'a>(
        &'a self,
        _node_id: u64,
        _endpoint_id: u16,
        envelope: AudioAllocateEnvelope,
    ) -> BoxServiceFuture<'a, Result<u16, CameraStreamError>> {
        Box::pin(async move {
            let id = (self.next_audio_id.fetch_add(1, Ordering::SeqCst) + 1) as u16;
            if let Some(ref mut st) = *self.state.lock().unwrap_or_else(|e| e.into_inner()) {
                st.allocated_audio_streams.push(AllocatedAudioStream {
                    audio_stream_id: id,
                    stream_usage: envelope.stream_usage,
                    audio_codec: envelope.audio_codec,
                    channel_count: envelope.channel_count,
                    sample_rate: envelope.sample_rate,
                    bit_rate: envelope.bit_rate,
                    bit_depth: envelope.bit_depth,
                    reference_count: 0,
                });
            }
            Ok(id)
        })
    }

    fn deallocate_audio_stream<'a>(
        &'a self,
        _node_id: u64,
        _endpoint_id: u16,
        stream_id: u16,
    ) -> BoxServiceFuture<'a, Result<(), CameraStreamError>> {
        Box::pin(async move {
            if let Some(ref mut st) = *self.state.lock().unwrap_or_else(|e| e.into_inner()) {
                st.allocated_audio_streams
                    .retain(|s| s.audio_stream_id != stream_id);
            }
            Ok(())
        })
    }

    fn allocate_snapshot_stream<'a>(
        &'a self,
        _node_id: u64,
        _endpoint_id: u16,
        envelope: SnapshotAllocateEnvelope,
    ) -> BoxServiceFuture<'a, Result<u16, CameraStreamError>> {
        Box::pin(async move {
            let id = (self.next_snapshot_id.fetch_add(1, Ordering::SeqCst) + 1) as u16;
            if let Some(ref mut st) = *self.state.lock().unwrap_or_else(|e| e.into_inner()) {
                st.allocated_snapshot_streams.push(AllocatedSnapshotStream {
                    snapshot_stream_id: id,
                    image_codec: envelope.image_codec,
                    frame_rate: envelope.max_frame_rate,
                    min_resolution: envelope.min_resolution,
                    max_resolution: envelope.max_resolution,
                    quality: envelope.quality,
                    reference_count: 0,
                    encoded_pixels: true,
                    hardware_encoder: false,
                    watermark_enabled: envelope.watermark_enabled,
                    osd_enabled: envelope.osd_enabled,
                });
            }
            Ok(id)
        })
    }

    fn deallocate_snapshot_stream<'a>(
        &'a self,
        _node_id: u64,
        _endpoint_id: u16,
        stream_id: u16,
    ) -> BoxServiceFuture<'a, Result<(), CameraStreamError>> {
        Box::pin(async move {
            if let Some(ref mut st) = *self.state.lock().unwrap_or_else(|e| e.into_inner()) {
                st.allocated_snapshot_streams
                    .retain(|s| s.snapshot_stream_id != stream_id);
            }
            Ok(())
        })
    }

    fn capture_snapshot<'a>(
        &'a self,
        _node_id: u64,
        _endpoint_id: u16,
        _stream_id: u16,
        requested_resolution: CameraResolution,
    ) -> BoxServiceFuture<'a, Result<CapturedSnapshotFrame, CameraStreamError>> {
        Box::pin(async move {
            Ok(CapturedSnapshotFrame {
                data: vec![0xFF, 0xD8, 0xFF, 0xD9],
                image_codec: IMAGE_CODEC_JPEG,
                resolution: requested_resolution,
            })
        })
    }

    fn invoke_webrtc_provider<'a>(
        &'a self,
        _node_id: u64,
        _endpoint_id: u16,
        command_name: &'a str,
        fields: serde_json::Map<String, serde_json::Value>,
    ) -> BoxServiceFuture<'a, Result<serde_json::Value, CameraStreamError>> {
        Box::pin(async move {
            if command_name == "ProvideOffer" {
                let mut fail_first = self
                    .fail_first_provide_offer_invalid_state
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                if *fail_first {
                    *fail_first = false;
                    return Err(CameraStreamError::StackError {
                        message: "INVALID_IN_STATE".to_string(),
                        status: Some(IM_STATUS_INVALID_IN_STATE),
                        cluster_status: None,
                    });
                }
            }
            if command_name == "EndSession"
                && fields
                    .get("webRtcSessionId")
                    .and_then(serde_json::Value::as_u64)
                    == Some(999)
            {
                return Err(CameraStreamError::StackError {
                    message: "NOT_FOUND".to_string(),
                    status: Some(IM_STATUS_NOT_FOUND),
                    cluster_status: None,
                });
            }
            self.webrtc_invokes
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push((command_name.to_string(), fields));
            Ok(serde_json::json!({ "webRtcSessionId": 7 }))
        })
    }
}

fn sample_camera_state() -> CameraEndpointState {
    CameraEndpointState {
        features: CameraFeatures {
            audio: true,
            video: true,
            snapshot: true,
            privacy: true,
            speaker: true,
            watermark: true,
            on_screen_display: true,
            high_dynamic_range: true,
            ..CameraFeatures::default()
        },
        privacy: CameraPrivacyState {
            soft_recording_mode_enabled: Some(false),
            soft_livestream_mode_enabled: Some(false),
            hard_mode_on: Some(false),
        },
        max_concurrent_encoders: Some(2),
        max_encoded_pixel_rate: Some(1920 * 1080 * 30 * 2),
        max_network_bandwidth: Some(10_000_000),
        sensor_resolution: Some(CameraResolution {
            width: 1920,
            height: 1080,
        }),
        max_fps: Some(30),
        max_hdr_fps: Some(30),
        min_viewport_resolution: Some(CameraResolution {
            width: 640,
            height: 360,
        }),
        rate_distortion_trade_off_points: vec![CameraRateDistortionPoint {
            codec: VIDEO_CODEC_H264,
            resolution: CameraResolution {
                width: 1920,
                height: 1080,
            },
            min_bit_rate: 1_500_000,
        }],
        snapshot_capabilities: vec![CameraSnapshotCapability {
            resolution: CameraResolution {
                width: 1920,
                height: 1080,
            },
            max_frame_rate: 5,
            image_codec: IMAGE_CODEC_JPEG,
            requires_encoded_pixels: true,
            requires_hardware_encoder: false,
        }],
        supported_stream_usages: vec![STREAM_USAGE_LIVE_VIEW, STREAM_USAGE_RECORDING],
        stream_usage_priorities: vec![STREAM_USAGE_RECORDING, STREAM_USAGE_LIVE_VIEW],
        allocated_video_streams: Vec::new(),
        allocated_audio_streams: Vec::new(),
        allocated_snapshot_streams: Vec::new(),
        microphone_capabilities: Some(CameraMicrophoneCapabilities {
            supported_codecs: vec![AUDIO_CODEC_OPUS],
            max_number_of_channels: 2,
            supported_sample_rates: vec![48_000],
            supported_bit_depths: vec![16],
        }),
        two_way_talk_support: Some(2), // FullDuplex
        webrtc_provider_cluster_revision: Some(2),
    }
}

#[tokio::test]
async fn camera_capabilities_and_error_codes_102_to_106() {
    let io = Arc::new(MockCameraIo::default());
    let mgr = CameraStreamSessionManager::new(Arc::clone(&io));

    // 1. Error 105 (CameraNotSupported) when 0x0551 is absent
    let err_105 = mgr
        .camera_get_capabilities(1, 1)
        .await
        .expect_err("missing 0x0551 should return 105");
    assert_eq!(err_105.error_code(), 105);
    assert!(
        err_105
            .details_string()
            .contains(&CAMERA_AV_STREAM_MANAGEMENT_CLUSTER_ID.to_string())
    );

    // Populate camera state
    *io.state.lock().unwrap_or_else(|e| e.into_inner()) = Some(sample_camera_state());
    let caps = mgr
        .camera_get_capabilities(1, 1)
        .await
        .expect("camera_get_capabilities");
    assert_eq!(caps.video.codecs, vec!["H264".to_string()]);
    assert_eq!(caps.audio.codecs, vec!["OPUS".to_string()]);
    assert_eq!(
        caps.limits.supported_stream_usages,
        vec!["LiveView".to_string(), "Recording".to_string()]
    );

    // 2. Error 106 (CameraPrivacyMode) when SoftLivestreamPrivacyModeEnabled is true
    io.state
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_mut()
        .expect("state")
        .privacy
        .soft_livestream_mode_enabled = Some(true);
    let err_106 = mgr
        .camera_start_stream(CameraStartStreamRequest {
            node_id: 1,
            endpoint_id: 1,
            connection_id: "conn-1".to_string(),
            stream_usage: "LiveView".to_string(),
            ..CameraStartStreamRequest::default()
        })
        .await
        .expect_err("privacy mode should return 106");
    assert_eq!(err_106.error_code(), 106);
    assert!(
        err_106
            .details_string()
            .contains("soft_livestream_mode_enabled")
    );
    io.state
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_mut()
        .expect("state")
        .privacy
        .soft_livestream_mode_enabled = Some(false);

    // 3. Error 102 (CameraStreamIncompatible) on SDP codec/level mismatch
    let sdp_bad_level = "v=0\r\nm=video 9 UDP/TLS/RTP/SAVPF 96\r\na=sendrecv\r\na=rtpmap:96 H264/90000\r\na=fmtp:96 profile-level-id=42e099\r\n";
    let err_102 = mgr
        .camera_start_stream(CameraStartStreamRequest {
            node_id: 1,
            endpoint_id: 1,
            connection_id: "conn-1".to_string(),
            stream_usage: "LiveView".to_string(),
            sdp: Some(sdp_bad_level.to_string()),
            ..CameraStartStreamRequest::default()
        })
        .await
        .expect_err("unreadable H.264 level should return 102");
    assert_eq!(err_102.error_code(), 102);
    assert!(err_102.details_string().contains("\"reason\":\"level\""));

    // 4. Error 103 (CameraResourceExhausted) when device returns RESOURCE_EXHAUSTED and no stream is evictable
    *io.fail_video_allocate_status
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = Some(IM_STATUS_RESOURCE_EXHAUSTED);
    let err_103 = mgr
        .camera_start_stream(CameraStartStreamRequest {
            node_id: 1,
            endpoint_id: 1,
            connection_id: "conn-1".to_string(),
            stream_usage: "LiveView".to_string(),
            ..CameraStartStreamRequest::default()
        })
        .await
        .expect_err("resource exhausted should return 103");
    assert_eq!(err_103.error_code(), 103);
    *io.fail_video_allocate_status
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = None;

    // 5. Error 104 (CameraStreamInUse) when camera_release_stream hits INVALID_IN_STATE
    io.state
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_mut()
        .expect("state")
        .allocated_video_streams
        .push(AllocatedVideoStream {
            video_stream_id: 5,
            stream_usage: STREAM_USAGE_LIVE_VIEW,
            video_codec: VIDEO_CODEC_H264,
            min_resolution: CameraResolution {
                width: 640,
                height: 360,
            },
            max_resolution: CameraResolution {
                width: 1920,
                height: 1080,
            },
            min_frame_rate: 30,
            max_frame_rate: 30,
            min_bit_rate: 1_500_000,
            max_bit_rate: 4_000_000,
            key_frame_interval: 4000,
            reference_count: 2,
            watermark_enabled: Some(false),
            osd_enabled: Some(false),
        });
    *io.deallocate_in_use_stream_id
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = Some(5);
    let err_104 = mgr
        .camera_release_stream(1, 1, "video", 5)
        .await
        .expect_err("in-use stream should return 104");
    assert_eq!(err_104.error_code(), 104);
    assert!(err_104.details_string().contains("\"reference_count\":2"));
}

#[tokio::test]
async fn camera_start_stream_5_rung_ladder_eviction_and_talkback_sdp_rewriting() {
    // Verify H.264 / HEVC level parsing and SDP talkback / direction helpers
    let l1b = h264_profile_level_id_limits("42100b").expect("H.264 level 1b");
    assert_eq!(l1b.max_bit_rate, Some(128_000));
    let l41 = h264_profile_level_id_limits("640029").expect("H.264 level 4.1");
    assert_eq!(l41.max_pixels, Some(8192 * 256));
    let h265_l4 = h265_level_id_limits("120").expect("H.265 level 4");
    assert_eq!(h265_l4.max_pixels, Some(2_228_224));

    let raw_sdp = "v=0\r\nm=video 9 UDP/TLS/RTP/SAVPF 96\r\na=recvonly\r\na=rtpmap:96 H264/90000\r\na=fmtp:96 profile-level-id=42e01f\r\nm=audio 9 UDP/TLS/RTP/SAVPF 111\r\na=sendrecv\r\na=rtpmap:111 opus/48000/2\r\n";
    let parsed_sdp = parse_sdp_video_constraints(raw_sdp);
    assert_eq!(parsed_sdp.sending_audio_sections.len(), 1);
    let rewritten = without_talkback(raw_sdp, &parsed_sdp.sending_audio_sections);
    assert!(!rewritten.contains("a=sendrecv"));
    assert_eq!(rewritten.matches("a=recvonly").count(), 2);

    let (narrowed_ans, corrected) = answer_within_offered_directions(
        "v=0\r\nm=video 9 UDP/TLS/RTP/SAVPF 96\r\na=sendrecv\r\n",
        "v=0\r\nm=video 9 UDP/TLS/RTP/SAVPF 96\r\na=recvonly\r\n",
    );
    assert_eq!(corrected, vec![0]);
    assert!(narrowed_ans.contains("a=sendonly"));

    let io = Arc::new(MockCameraIo::default());
    *io.state.lock().unwrap_or_else(|e| e.into_inner()) = Some(sample_camera_state());
    let mgr = CameraStreamSessionManager::new(Arc::clone(&io));
    let mut ev_rx = mgr.subscribe_events();

    // Rung 2 (allocated) on first start, then Rung 1 (reused) on second start
    let start_1 = mgr
        .camera_start_stream(CameraStartStreamRequest {
            node_id: 1,
            endpoint_id: 1,
            connection_id: "conn-1".to_string(),
            stream_usage: "LiveView".to_string(),
            sdp: Some(raw_sdp.to_string()),
            talkback: Some(false),
            ..CameraStartStreamRequest::default()
        })
        .await
        .expect("start_1 should allocate");
    assert_eq!(start_1.mode, "provide_offer");
    assert!(!start_1.talkback);
    // Level 3.1 (42e01f) caps 1080p down to 3600 macroblocks = 921600 pixels (1280x720)
    let vid_1 = start_1.video.expect("video result");
    assert_eq!(vid_1.provenance, "allocated");
    assert_eq!(
        vid_1.resolution.max,
        CameraResolution {
            width: 1280,
            height: 720
        }
    );

    let start_2 = mgr
        .camera_start_stream(CameraStartStreamRequest {
            node_id: 1,
            endpoint_id: 1,
            connection_id: "conn-1".to_string(),
            stream_usage: "LiveView".to_string(),
            sdp: Some(raw_sdp.to_string()),
            talkback: Some(false),
            ..CameraStartStreamRequest::default()
        })
        .await
        .expect("start_2 should reuse stream 1");
    assert_eq!(start_2.video.expect("video").provenance, "reused");

    // Rung 4 (eviction): seed an unreferenced stream (id 99), set fail_video_allocate_until_evicted = 1
    {
        let mut st = io.state.lock().unwrap_or_else(|e| e.into_inner());
        let cam = st.as_mut().expect("state");
        cam.allocated_video_streams.clear();
        cam.allocated_video_streams.push(AllocatedVideoStream {
            video_stream_id: 99,
            stream_usage: STREAM_USAGE_LIVE_VIEW,
            video_codec: VIDEO_CODEC_H264,
            min_resolution: CameraResolution {
                width: 640,
                height: 360,
            },
            max_resolution: CameraResolution {
                width: 640,
                height: 360,
            },
            min_frame_rate: 15,
            max_frame_rate: 15,
            min_bit_rate: 500_000,
            max_bit_rate: 1_000_000,
            key_frame_interval: 4000,
            reference_count: 0,
            watermark_enabled: Some(false),
            osd_enabled: Some(false),
        });
    }
    io.fail_video_allocate_until_evicted
        .store(1, Ordering::SeqCst);

    let start_evict = mgr
        .camera_start_stream(CameraStartStreamRequest {
            node_id: 1,
            endpoint_id: 1,
            connection_id: "conn-1".to_string(),
            stream_usage: "Recording".to_string(),
            allow_eviction: Some(true),
            ..CameraStartStreamRequest::default()
        })
        .await
        .expect("start_evict should evict stream 99 and allocate");
    let vid_evict = start_evict.video.expect("video");
    assert_eq!(vid_evict.provenance, "allocated");
    assert_eq!(vid_evict.evicted_stream_ids, Some(vec![99]));

    match ev_rx.try_recv().expect("camera_stream_evicted event") {
        CameraEventNotification::CameraStreamEvicted(ev) => {
            assert_eq!(ev.stream_id, 99);
            assert_eq!(ev.kind, "video");
        }
        other => panic!("unexpected event: {other:?}"),
    }

    // Rung 5 (degraded): when allocation fails with DYNAMIC_CONSTRAINT_ERROR, falls back to existing stream 98 as degraded
    {
        let mut st = io.state.lock().unwrap_or_else(|e| e.into_inner());
        let cam = st.as_mut().expect("state");
        cam.allocated_video_streams.clear();
        cam.allocated_video_streams.push(AllocatedVideoStream {
            video_stream_id: 98,
            stream_usage: STREAM_USAGE_LIVE_VIEW,
            video_codec: VIDEO_CODEC_H264,
            min_resolution: CameraResolution {
                width: 640,
                height: 360,
            },
            max_resolution: CameraResolution {
                width: 640,
                height: 360,
            },
            min_frame_rate: 15,
            max_frame_rate: 15,
            min_bit_rate: 500_000,
            max_bit_rate: 1_000_000,
            key_frame_interval: 4000,
            reference_count: 1,
            watermark_enabled: Some(false),
            osd_enabled: Some(false),
        });
    }
    *io.fail_video_allocate_status
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = Some(IM_STATUS_DYNAMIC_CONSTRAINT_ERROR);

    let start_degraded = mgr
        .camera_start_stream(CameraStartStreamRequest {
            node_id: 1,
            endpoint_id: 1,
            connection_id: "conn-1".to_string(),
            stream_usage: "LiveView".to_string(),
            video: CameraTrackOption::Demanded(CameraVideoHints::default()),
            ..CameraStartStreamRequest::default()
        })
        .await
        .expect("start_degraded should succeed at Rung 5");
    let vid_deg = start_degraded.video.expect("video");
    assert!(vid_deg.degraded);
    assert_eq!(vid_deg.stream_id, 98);
    assert_eq!(vid_deg.provenance, "adopted");

    // Verify camera_snapshot with aspect-ratio-fitted target resolution
    assert_eq!(
        requested_snapshot_resolution(
            CameraResolution {
                width: 1920,
                height: 1080
            },
            Some(CameraResolutionTarget {
                width: Some(640),
                height: None
            })
        ),
        CameraResolution {
            width: 640,
            height: 360
        }
    );
    let snap = mgr
        .camera_snapshot(CameraSnapshotRequest {
            node_id: 1,
            endpoint_id: 1,
            resolution: Some(CameraResolutionTarget {
                width: Some(640),
                height: None,
            }),
            codec: Some("JPEG".to_string()),
            ..CameraSnapshotRequest::default()
        })
        .await
        .expect("camera_snapshot");
    assert_eq!(
        snap.resolution,
        CameraResolution {
            width: 640,
            height: 360
        }
    );
    assert_eq!(snap.codec, "JPEG");
    assert!(!snap.data.is_empty());
}

#[tokio::test]
async fn starting_session_signalling_holds_early_events_and_batches_64_ice_candidates_at_1104_bytes()
 {
    let io = Arc::new(MockCameraIo::default());
    *io.state.lock().unwrap_or_else(|e| e.into_inner()) = Some(sample_camera_state());
    let mgr = CameraStreamSessionManager::new(Arc::clone(&io));
    let mut ev_rx = mgr.subscribe_events();

    let (start_id, start_res) = mgr
        .camera_start_stream_holding(CameraStartStreamRequest {
            node_id: 1,
            endpoint_id: 1,
            connection_id: "conn-1".to_string(),
            stream_usage: "LiveView".to_string(),
            client_session_key: Some("key-alpha".to_string()),
            ..CameraStartStreamRequest::default()
        })
        .await
        .expect("camera_start_stream_holding");
    assert_eq!(start_res.webrtc_session_id, 7);

    // Emit early webrtc_callback and camera_session_ended BEFORE start_id is released -> held!
    mgr.emit_or_hold_session_event(
        1,
        1,
        7,
        CameraEventNotification::WebRtcCallback(WebRtcCallbackData {
            webrtc_session_id: 7,
            node_id: 1,
            endpoint_id: 1,
            fabric_index: 1,
            client_session_key: Some("key-alpha".to_string()),
            event_type: "offer".to_string(),
            data: Some(serde_json::json!({ "sdp": "v=0\r\n" })),
        }),
    );
    mgr.emit_or_hold_session_event(
        1,
        1,
        7,
        CameraEventNotification::CameraSessionEnded(CameraSessionEndedData {
            node_id: 1,
            endpoint_id: 1,
            webrtc_session_id: 7,
            cause: "peer".to_string(),
            reason: Some(1),
            client_session_key: Some("key-alpha".to_string()),
        }),
    );
    assert!(ev_rx.try_recv().is_err());

    // Queue 64 ICE candidates by client_session_key ("key-alpha"), each ~100 bytes so they split across multiple 1104-byte batches
    let candidate_item = WebRtcIceCandidate {
        candidate:
            "candidate:1 1 UDP 2122260223 192.168.1.100 54321 typ host generation 0 ufrag abcd"
                .to_string(),
        sdp_mid: Some("0".to_string()),
        sdp_m_line_index: Some(0),
    };
    let sixty_four = vec![candidate_item.clone(); MAX_QUEUED_ICE_CANDIDATES];
    mgr.camera_provide_ice_candidates(
        1,
        1,
        "conn-1",
        CameraSessionReference::ClientKey("key-alpha".to_string()),
        sixty_four.clone(),
    )
    .await
    .expect("64 queued candidates should succeed");

    // 65th candidate while still starting must fail with InvalidArguments (8)
    let err_65 = mgr
        .camera_provide_ice_candidates(
            1,
            1,
            "conn-1",
            CameraSessionReference::ClientKey("key-alpha".to_string()),
            vec![candidate_item],
        )
        .await
        .expect_err("65th candidate should fail");
    assert_eq!(err_65.error_code(), 8);

    // Check 1104-byte batch splitting math directly
    let batches = batch_ice_candidates(&sixty_four);
    assert!(batches.len() > 1);
    for b in &batches {
        let total_bytes: usize = b.iter().map(WebRtcIceCandidate::estimated_tlv_bytes).sum();
        assert!(total_bytes <= ICE_CANDIDATES_BYTE_BUDGET);
    }

    // Release starting session -> flushes held events in order AND sends batched ProvideIceCandidates invokes
    mgr.release_starting_session(1, 1, start_id).await;
    assert!(matches!(
        ev_rx.try_recv().expect("held webrtc_callback"),
        CameraEventNotification::WebRtcCallback(_)
    ));
    assert!(matches!(
        ev_rx.try_recv().expect("held camera_session_ended"),
        CameraEventNotification::CameraSessionEnded(_)
    ));

    // Verify camera_stop_stream returning { ended: false } on NOT_FOUND (session 999)
    let stop_nf = mgr
        .camera_stop_stream(1, 1, "conn-1", CameraSessionReference::SessionId(999))
        .await
        .expect("stop NOT_FOUND");
    assert!(!stop_nf.ended);

    // Verify send_webrtc_provider_command:
    // - case/separator-insensitive keys (`webrtc_session_id`, `video_streams`)
    // - strips caller `originating_endpoint_id` and injects `1`
    // - cluster revision < 2 reconciles `videoStreams: [1]` -> `videoStreamId: 1`
    // - retries once via TimeSyncManager when `turns:` ProvideOffer fails with INVALID_IN_STATE
    io.state
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_mut()
        .expect("state")
        .webrtc_provider_cluster_revision = Some(1);
    *io.fail_first_provide_offer_invalid_state
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = true;

    let ts_connector = Arc::new(MockTimeSyncConnector {
        sync_count: AtomicUsize::new(0),
        node_count: 1,
    });
    let ts_mgr = TimeSyncManager::new(Arc::clone(&ts_connector), true);

    let resp = mgr
        .send_webrtc_provider_command(
            1,
            1,
            "ProvideOffer",
            &serde_json::json!({
                "webrtc_session_id": null,
                "sdp": "v=0\r\na=ice-uri:turns:turn.example.com:5349\r\n",
                "stream_usage": 3,
                "video_streams": [1],
                "originating_endpoint_id": 99
            }),
            Some(&ts_mgr),
        )
        .await
        .expect("send_webrtc_provider_command should retry after time sync");

    assert_eq!(resp, serde_json::json!({ "webRtcSessionId": 7 }));
    assert_eq!(ts_connector.sync_count.load(Ordering::SeqCst), 1);

    let last_invoke = io
        .webrtc_invokes
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .last()
        .cloned()
        .expect("last invoke");
    assert_eq!(last_invoke.0, "ProvideOffer");
    assert_eq!(
        last_invoke.1.get("originatingEndpointId"),
        Some(&serde_json::json!(1))
    );
    assert_eq!(
        last_invoke.1.get("videoStreamId"),
        Some(&serde_json::json!(1))
    );
    assert!(!last_invoke.1.contains_key("videoStreams"));
}
