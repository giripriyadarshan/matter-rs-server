#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use rs_matter_controller::authority::{
    AuthorityTopology, CertValidity, SelfManagedAuthorityConfig,
};
use rs_matter_controller::controller::{MatterController, MatterControllerBuilder};
use rs_matter_controller::domain::Passcode;
use rs_matter_controller::rs_matter::ota::{OtaDigestType, OtaImageHeader};
use rs_matter_controller::seal::{PlaintextSeal, SecretSeal};
use rs_matter_controller::store::{MemoryControllerStore, MemoryOtaBlobStore, compute_ota_digest};
use rs_matter_controller::virtual_net::{VirtualCommissionableDevice, VirtualFabricNetwork};
use rs_matter_ws_client::{
    ApiCommand, AttributePath, CommandMessage, CommissionFailureReason, EventMessage, EventName,
    INTERVIEW_VERSION, MIN_SUPPORTED_SCHEMA_VERSION, MatterNodeData, MatterNodeEvent,
    MatterWsClient, SCHEMA_VERSION, ServerErrorCode, ServerInfoMessage, SubscriptionReportData,
    TEST_NODE_START, WsClientTransport, WsResultMessage,
};
use rs_matter_ws_controller::{
    BackpressureMode, CLOSE_CODE_STALL_OR_OVERFLOW, ConfigStorage, DEFAULT_OUTBOX_CAPACITY,
    FLUSH_TIMEOUT_MS, HIGH_WATER_CEILING_BYTES, HIGH_WATER_FLOOR_BYTES, MAX_UNANSWERED_PINGS,
    NODE_UPDATED_DEBOUNCE_MS, NODE_UPDATED_MAX_DEFERRAL_MS, OtaUploadConfig, OtaUploadRegistry,
    PING_INTERVAL_MS, WebSocketControllerConfig, WebSocketControllerHandler,
    WebSocketControllerSnapshot, WebSocketSession, WsOutboundFrame, build_device_command_dedup_key,
    compute_outbox_capacity,
};

use support::ScopedScratchDir as TempTestDir;

fn sample_server_info() -> ServerInfoMessage {
    ServerInfoMessage {
        fabric_id: 1,
        compressed_fabric_id: 0x1122_3344_5566_7788,
        fabric_index: 1,
        schema_version: SCHEMA_VERSION,
        min_supported_schema_version: MIN_SUPPORTED_SCHEMA_VERSION,
        sdk_version: "matter-server/0.1.0 (rs-matter-controller/0.1.0)".to_string(),
        wifi_credentials_set: false,
        wifi_ssid: None,
        thread_credentials_set: false,
        bluetooth_enabled: false,
        ble_proxy_enabled: false,
        controller_node_id: Some(112_233),
    }
}

fn sample_node_data(node_id: u64, on_off: bool) -> MatterNodeData {
    let mut attributes = std::collections::BTreeMap::new();
    attributes.insert("0/40/1".to_string(), serde_json::json!("TestVendor"));
    attributes.insert("1/6/0".to_string(), serde_json::json!(on_off));
    MatterNodeData {
        node_id,
        date_commissioned: "2026-01-01T00:00:00.000000".to_string(),
        last_interview: "2026-01-01T00:00:00.000000".to_string(),
        interview_version: INTERVIEW_VERSION,
        available: true,
        is_bridge: false,
        attributes,
        attribute_subscriptions: Vec::new(),
        matter_version: Some("1.4.0".to_string()),
        endpoint_parents: None,
    }
}

async fn build_test_controller_and_handler(
    temp_dir: &TempTestDir,
    mut cfg: WebSocketControllerConfig,
) -> (
    Arc<VirtualFabricNetwork>,
    MatterController,
    Arc<WebSocketControllerHandler>,
) {
    cfg.discovery_scan_timeout = Duration::from_millis(80);
    let vnet = Arc::new(VirtualFabricNetwork::new());
    let store = Arc::new(MemoryControllerStore::new());
    let seal: Arc<dyn SecretSeal> = Arc::new(PlaintextSeal);
    let ota_blobs = Arc::new(MemoryOtaBlobStore::new());

    let auth_cfg = SelfManagedAuthorityConfig::try_new(
        1u64,
        112_233u64,
        1u8,
        0xFFF1,
        Vec::new(),
        AuthorityTopology::DirectRoot,
        CertValidity::default(),
    )
    .expect("valid SelfManagedAuthorityConfig");

    let controller = MatterControllerBuilder::new(store, Arc::clone(&seal))
        .with_self_managed_authority(auth_cfg)
        .with_virtual_network(Arc::clone(&vnet))
        .with_ota_blob_store(ota_blobs)
        .build()
        .await
        .expect("build MatterController");

    let config_storage =
        ConfigStorage::open_with_seal(temp_dir.path(), "server-1-fff1", seal).expect("open config");
    let ota_uploads = OtaUploadRegistry::new(
        temp_dir.path(),
        OtaUploadConfig::default().with_ota_enabled(cfg.ota_enabled),
    );

    let handler =
        WebSocketControllerHandler::new(controller.clone(), config_storage, ota_uploads, None, cfg);
    (vnet, controller, handler)
}

#[test]
fn websocket_session_greeting_listening_gate_and_opt_in_filters() {
    let info = sample_server_info();
    let session =
        WebSocketSession::new("sess-1", "127.0.0.1:54321", &info).expect("create session");

    assert_eq!(session.session_id(), "sess-1");
    assert_eq!(session.peer_addr(), "loopback");
    assert!(!session.listening_started());
    assert_eq!(session.backpressure_mode(), BackpressureMode::Direct);

    // 1. Greeting is immediately enqueued on connection
    let first_text = session.try_recv_text().expect("greeting text frame");
    let parsed_greeting: ServerInfoMessage =
        serde_json::from_str(&first_text).expect("valid ServerInfoMessage greeting");
    assert_eq!(parsed_greeting, info);

    // 2. Node and attribute events are gated before `start_listening`
    let node = sample_node_data(1, false);
    let node_added_ev = EventMessage::node_added(&node).expect("node_added");
    let attr_ev = EventMessage::attribute_updated(
        1,
        &AttributePath::new(1, 6, 0),
        serde_json::Value::Bool(true),
    )
    .expect("attribute_updated");
    assert!(!session.deliver_event(&node_added_ev).expect("deliver"));
    assert!(!session.deliver_event(&attr_ev).expect("deliver"));
    assert!(session.try_recv_text().is_none());

    // 3. `server_info_updated` is delivered even before `start_listening`
    let info_ev = EventMessage::server_info_updated(&info).expect("server_info_updated");
    assert!(session.deliver_event(&info_ev).expect("deliver"));
    let recv_info_ev: EventMessage =
        serde_json::from_str(&session.try_recv_text().expect("frame")).expect("parse event");
    assert_eq!(recv_info_ev.event, EventName::ServerInfoUpdated);

    // 4. Enable `start_listening` gate and verify events flow
    session.set_listening_started(true);
    assert!(session.listening_started());
    assert!(session.deliver_event(&node_added_ev).expect("deliver"));
    assert!(session.deliver_event(&attr_ev).expect("deliver"));
    let ev1: EventMessage =
        serde_json::from_str(&session.try_recv_text().expect("ev1")).expect("parse");
    let ev2: EventMessage =
        serde_json::from_str(&session.try_recv_text().expect("ev2")).expect("parse");
    assert_eq!(ev1.event, EventName::NodeAdded);
    assert_eq!(ev2.event, EventName::AttributeUpdated);

    // 5. Opt-in events (`thread_diagnostics_updated`, `network_topology_updated`, `webrtc_callback`, `camera_session_ended`)
    let topo_ev = EventMessage::try_new(
        EventName::NetworkTopologyUpdated,
        serde_json::json!({"collected_at": 1, "nodes": [], "connections": []}),
    )
    .expect("topo event");
    assert!(
        !session
            .deliver_event(&topo_ev)
            .expect("gated before opt-in")
    );
    session.set_network_topology_opt_in(true);
    assert!(
        session
            .deliver_event(&topo_ev)
            .expect("delivered after opt-in")
    );
    let recv_topo: EventMessage =
        serde_json::from_str(&session.try_recv_text().expect("topo")).expect("parse");
    assert_eq!(recv_topo.event, EventName::NetworkTopologyUpdated);
}

#[test]
fn websocket_session_adaptive_backpressure_pinned_droppable_coalescing_and_overflow() {
    let info = sample_server_info();
    let session =
        WebSocketSession::with_config("sess-bp", "127.0.0.1", &info, 4, Arc::new(|| 1_000))
            .expect("create session");
    let _greeting = session.try_recv_text().expect("consume greeting");
    session.set_listening_started(true);

    // Large reliable frame (800 KiB) ratchets `high_water_bytes` to `min(50 MiB, 2 * frame_bytes)`
    // so a large `start_listening` dump does not self-trip backpressure
    let large_payload = "x".repeat(800 * 1024);
    session
        .send_reliable(large_payload)
        .expect("send large reliable");
    let snap_after_large = session.snapshot();
    assert!(snap_after_large.high_water_bytes >= 1_600 * 1024);
    assert!(snap_after_large.high_water_bytes <= HIGH_WATER_CEILING_BYTES);
    assert_eq!(snap_after_large.backpressure_mode, BackpressureMode::Direct);
    let _ = session.try_recv_text().expect("drain large frame");

    // Transition to `Queued` mode when buffered bytes exceed `high_water_bytes`
    session.set_buffered_bytes(snap_after_large.high_water_bytes + 1024);
    assert_eq!(session.backpressure_mode(), BackpressureMode::Queued);

    // Outbox capacity is 4:
    // 1. Enqueue 1 pinned event (`node_added`)
    // 2. Enqueue 2 droppable events (`node_event` #1 and #2)
    // 3. Enqueue 1 coalescable event (`attr:1:1/6/0` = false)
    let node_added = EventMessage::node_added(&sample_node_data(1, false)).expect("node_added");
    session
        .deliver_event(&node_added)
        .expect("enqueue pinned node_added");

    let make_node_event = |num: u64| {
        EventMessage::try_new(
            EventName::NodeEvent,
            serde_json::to_value(MatterNodeEvent {
                node_id: 1,
                endpoint_id: 1,
                cluster_id: 6,
                event_id: 0,
                event_number: num,
                priority: 1,
                timestamp: 1000 + num,
                timestamp_type: 1,
                data: serde_json::json!({"seq": num}),
            })
            .expect("node event json"),
        )
        .expect("EventMessage")
    };
    session
        .deliver_event(&make_node_event(1))
        .expect("droppable 1");
    session
        .deliver_event(&make_node_event(2))
        .expect("droppable 2");

    let attr_false = EventMessage::attribute_updated(
        1,
        &AttributePath::new(1, 6, 0),
        serde_json::Value::Bool(false),
    )
    .expect("attr false");
    session
        .deliver_event(&attr_false)
        .expect("coalescable attr false");

    assert_eq!(session.snapshot().outbox_len, 4);

    // Updating the same coalescable key (`attr:1:1/6/0` = true) replaces in place without growing outbox
    let attr_true = EventMessage::attribute_updated(
        1,
        &AttributePath::new(1, 6, 0),
        serde_json::Value::Bool(true),
    )
    .expect("attr true");
    session
        .deliver_event(&attr_true)
        .expect("coalescable attr true");
    let snap_coal = session.snapshot();
    assert_eq!(snap_coal.outbox_len, 4);
    assert_eq!(snap_coal.coalesced_event_count, 1);

    // Enqueueing a 3rd droppable event when outbox is at capacity (4) evicts the oldest droppable (#1)
    session
        .deliver_event(&make_node_event(3))
        .expect("droppable 3");
    let snap_drop = session.snapshot();
    assert_eq!(snap_drop.outbox_len, 4);
    assert_eq!(snap_drop.dropped_event_count, 1);

    // `send_reliable` (`server_info_updated`) still bypasses the outbox while in `Queued` mode
    let info_updated = EventMessage::server_info_updated(&info).expect("server_info_updated");
    session
        .deliver_event(&info_updated)
        .expect("reliable server_info_updated");

    // Resume `Direct` mode and verify frame ordering:
    // 1. Reliable `server_info_updated`
    // 2. Pinned `node_added`
    // 3. Remaining droppable `node_event` #2
    // 4. Coalesced `attribute_updated` with latest value `true` (in its original position!)
    // 5. Newly added droppable `node_event` #3
    session.resume_direct_mode();
    assert_eq!(session.backpressure_mode(), BackpressureMode::Direct);

    let drained: Vec<EventMessage> = session
        .drain_outbound_texts()
        .into_iter()
        .map(|s| serde_json::from_str::<EventMessage>(&s).expect("parse EventMessage"))
        .collect();
    assert_eq!(drained.len(), 5);
    assert_eq!(drained[0].event, EventName::ServerInfoUpdated);
    assert_eq!(drained[1].event, EventName::NodeAdded);
    assert_eq!(drained[2].event, EventName::NodeEvent);
    assert_eq!(drained[2].data["event_number"], serde_json::json!(2));
    assert_eq!(drained[3].event, EventName::AttributeUpdated);
    assert_eq!(drained[3].data, serde_json::json!([1, "1/6/0", true]));
    assert_eq!(drained[4].event, EventName::NodeEvent);
    assert_eq!(drained[4].data["event_number"], serde_json::json!(3));

    // Pinned overflow closes the session with 1011
    session.enter_queued_mode();
    for i in 0..4 {
        let rm = EventMessage::node_removed(10 + i);
        session.deliver_event(&rm).expect("pinned fit");
    }
    let overflow_rm = EventMessage::node_removed(99);
    let err = session
        .deliver_event(&overflow_rm)
        .expect_err("5th pinned event must overflow capacity 4");
    assert!(matches!(
        err,
        rs_matter_ws_controller::SessionError::PinnedOutboxOverflow { .. }
    ));
    assert!(session.is_closed());
    assert_eq!(session.close_code(), Some(CLOSE_CODE_STALL_OR_OVERFLOW));
}

#[test]
fn node_updated_debounce_max_deferral_and_endpoint_added_pre_flush_ordering() {
    // The debounce belongs to `WebSocketControllerHandler` (ticket 43): `NodeUpdatedDebounce` is
    // its state over an explicit clock, so these instants are exact.
    let mut debounce = rs_matter_ws_controller::handler::NodeUpdatedDebounce::new();

    // Mark node 1 at t = 10_000ms (due at 12_000ms, max deferral at 20_000ms)
    assert!(debounce.mark(1, 10_000));
    assert_eq!(debounce.pending_count(), 1);
    assert_eq!(
        debounce.due_at_ms(1),
        Some(10_000 + NODE_UPDATED_DEBOUNCE_MS)
    );

    // At t = 11_500ms (< 2000ms debounce), nothing is due yet
    assert!(debounce.take_due(11_500).is_empty());

    // Another update arrives at t = 11_500ms -> pushes due_at to 13_500ms
    assert!(!debounce.mark(1, 11_500));
    assert!(debounce.take_due(12_500).is_empty());

    // Keep updating every 1500ms until the 10-second max deferral ceiling (t = 20_000ms) is reached
    for t in [14_000u64, 15_500, 17_000, 18_500, 19_500] {
        assert!(!debounce.mark(1, t));
    }
    assert_eq!(
        debounce.due_at_ms(1),
        Some(10_000 + NODE_UPDATED_MAX_DEFERRAL_MS)
    );
    assert!(debounce.take_due(19_999).is_empty());
    assert_eq!(debounce.take_due(20_000), vec![1]);
    assert_eq!(debounce.pending_count(), 0);

    // The handler builds the due `node_updated` when it sends it, and a session that still queues
    // an earlier one coalesces them latest-wins, so the client receives the latest data once.
    let info = sample_server_info();
    let session = WebSocketSession::with_config(
        "sess-debounce",
        "loopback",
        &info,
        DEFAULT_OUTBOX_CAPACITY,
        Arc::new(|| 20_000),
    )
    .expect("create session");
    let _ = session.try_recv_text().expect("greeting");
    session.set_listening_started(true);
    session.enter_queued_mode();
    for on_off in [false, true] {
        session
            .deliver_event(
                &EventMessage::node_updated(&sample_node_data(1, on_off)).expect("node_updated"),
            )
            .expect("deliver node_updated");
    }
    session.resume_direct_mode();
    let flushed: Vec<EventMessage> = session
        .drain_outbound_texts()
        .into_iter()
        .map(|s| serde_json::from_str(&s).expect("parse"))
        .collect();
    assert_eq!(flushed.len(), 1);
    assert_eq!(flushed[0].event, EventName::NodeUpdated);
    assert_eq!(
        flushed[0].data["attributes"]["1/6/0"],
        serde_json::json!(true)
    );

    // Now verify `endpoint_added` follows the `node_updated` of its node: a `node_updated` that
    // the handler sends at once takes over a pending one, due or not, and a session that still
    // queues the node's `node_updated` sends it BEFORE `endpoint_added`
    assert!(debounce.mark(2, 30_000));
    assert_eq!(debounce.pending_count(), 1);
    assert!(debounce.take(2));
    assert_eq!(debounce.pending_count(), 0);

    session.enter_queued_mode();
    session
        .deliver_event(
            &EventMessage::node_updated(&sample_node_data(2, true)).expect("node_updated"),
        )
        .expect("deliver node_updated");
    let ep_added = EventMessage::try_new(
        EventName::EndpointAdded,
        serde_json::json!({"node_id": 2, "endpoint_id": 3}),
    )
    .expect("endpoint_added");
    session
        .deliver_event(&ep_added)
        .expect("deliver endpoint_added");
    session.resume_direct_mode();

    let frames: Vec<EventMessage> = session
        .drain_outbound_texts()
        .into_iter()
        .map(|s| serde_json::from_str(&s).expect("parse"))
        .collect();
    assert_eq!(frames.len(), 2);
    assert_eq!(frames[0].event, EventName::NodeUpdated);
    assert_eq!(frames[0].data["node_id"], serde_json::json!(2));
    assert_eq!(frames[1].event, EventName::EndpointAdded);
    assert_eq!(frames[1].data["node_id"], serde_json::json!(2));
    assert_eq!(frames[1].data["endpoint_id"], serde_json::json!(3));
}

#[test]
fn keepalive_ping_30s_and_flush_watchdog_5m_close_stalled_session_with_1011() {
    assert_eq!(NODE_UPDATED_DEBOUNCE_MS, 2_000);
    assert_eq!(NODE_UPDATED_MAX_DEFERRAL_MS, 10_000);
    assert_eq!(PING_INTERVAL_MS, 30_000);
    assert_eq!(FLUSH_TIMEOUT_MS, 300_000);
    assert_eq!(HIGH_WATER_FLOOR_BYTES, 1024 * 1024);
    assert_eq!(compute_outbox_capacity(10), 1000);
    assert_eq!(compute_outbox_capacity(100), 2000);

    let clock = Arc::new(AtomicU64::new(0));
    let clock_clone = Arc::clone(&clock);
    let info = sample_server_info();
    let session = WebSocketSession::with_config(
        "sess-watchdog",
        "loopback",
        &info,
        DEFAULT_OUTBOX_CAPACITY,
        Arc::new(move || clock_clone.load(Ordering::Relaxed)),
    )
    .expect("create session");
    let _ = session.try_recv_frame().expect("drain greeting");

    // 3 unanswered pings (at 30s, 60s, 90s), then 4th tick closes with 1011
    for i in 1..=MAX_UNANSWERED_PINGS {
        clock.store(u64::from(i) * PING_INTERVAL_MS, Ordering::Relaxed);
        assert!(session.tick_keepalive_ping().expect("ping sent"));
        let frame = session.try_recv_frame().expect("ping frame");
        assert!(matches!(frame, WsOutboundFrame::Ping(_)));
    }
    // Receiving a pong resets unanswered_pings to 0
    session.record_pong();
    assert_eq!(session.snapshot().unanswered_pings, 0);

    // Exhaust all 3 unanswered pings without a pong
    for _ in 0..MAX_UNANSWERED_PINGS {
        assert!(session.tick_keepalive_ping().expect("ping sent"));
        let _ = session.try_recv_frame();
    }
    let ping_err = session
        .tick_keepalive_ping()
        .expect_err("must fail after 3 unanswered pings");
    assert!(matches!(
        ping_err,
        rs_matter_ws_controller::SessionError::PingTimeout { .. }
    ));
    assert_eq!(session.close_code(), Some(CLOSE_CODE_STALL_OR_OVERFLOW));

    // Verify 5-minute flush watchdog closes stalled session with 1011
    let clock2 = Arc::new(AtomicU64::new(1_000));
    let clock2_clone = Arc::clone(&clock2);
    let session2 = WebSocketSession::with_config(
        "sess-flush",
        "loopback",
        &info,
        DEFAULT_OUTBOX_CAPACITY,
        Arc::new(move || clock2_clone.load(Ordering::Relaxed)),
    )
    .expect("create session2");
    // Leave the greeting undrained in `wire_frames` so `flush_started_at_ms` is active at t = 1_000
    clock2.store(1_000 + FLUSH_TIMEOUT_MS - 1, Ordering::Relaxed);
    assert!(!session2.check_flush_watchdog().expect("not expired yet"));
    clock2.store(1_000 + FLUSH_TIMEOUT_MS, Ordering::Relaxed);
    let flush_err = session2
        .check_flush_watchdog()
        .expect_err("must expire at FLUSH_TIMEOUT_MS (300_000ms)");
    assert!(matches!(
        flush_err,
        rs_matter_ws_controller::SessionError::FlushTimeout { .. }
    ));
    assert_eq!(session2.close_code(), Some(CLOSE_CODE_STALL_OR_OVERFLOW));
}

#[tokio::test]
async fn concurrent_unicast_device_command_deduplication_and_group_bypass() {
    let key_a = build_device_command_dedup_key(
        1,
        1,
        8,
        "MoveToLevel",
        &serde_json::json!({"level": 100, "transitionTime": 5}),
    );
    let key_b = build_device_command_dedup_key(
        1,
        1,
        8,
        "move_to_level",
        &serde_json::json!({"transitionTime": 5, "level": 100}),
    );
    assert_eq!(key_a, key_b);

    let info = sample_server_info();
    let session1 = Arc::new(WebSocketSession::new("sess-dedup-1", "loopback", &info).unwrap());
    let session2 = Arc::new(WebSocketSession::new("sess-dedup-2", "loopback", &info).unwrap());

    let invoke_counter = Arc::new(AtomicU64::new(0));

    // Fire 3 concurrent identical invokes on `session1` and 1 on `session2`
    let mut handles = Vec::new();
    for idx in 0..3 {
        let sess = Arc::clone(&session1);
        let counter = Arc::clone(&invoke_counter);
        let key = key_a.clone();
        handles.push(tokio::spawn(async move {
            sess.deduplicate_unicast_invoke(key, || async move {
                counter.fetch_add(1, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(60)).await;
                Ok(serde_json::json!({"leader": idx}))
            })
            .await
        }));
    }

    let sess2 = Arc::clone(&session2);
    let counter2 = Arc::clone(&invoke_counter);
    let key2 = key_a.clone();
    let h_other_session = tokio::spawn(async move {
        sess2
            .deduplicate_unicast_invoke(key2, || async move {
                counter2.fetch_add(1, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(60)).await;
                Ok(serde_json::json!({"session": 2}))
            })
            .await
    });

    let mut results = Vec::new();
    for h in handles {
        results.push(h.await.unwrap().unwrap());
    }
    let other_res = h_other_session.await.unwrap().unwrap();

    // All 3 callers on `session1` shared 1 execution; `session2` ran its own independent execution
    assert_eq!(invoke_counter.load(Ordering::SeqCst), 2);
    assert_eq!(results[0], results[1]);
    assert_eq!(results[1], results[2]);
    assert_eq!(other_res, serde_json::json!({"session": 2}));
    assert_eq!(session1.snapshot().deduplicated_invoke_count, 2);
    assert_eq!(session2.snapshot().deduplicated_invoke_count, 0);
}

#[tokio::test]
async fn all_44_api_commands_over_virtual_fabric_network_and_test_nodes() {
    let temp = TempTestDir::new("ws-controller-44-cmds");
    let (vnet, controller, handler) =
        build_test_controller_and_handler(&temp, WebSocketControllerConfig::default()).await;

    // Register a VirtualCommissionableDevice on `vnet`
    let passcode = Passcode::try_new(20_202_021).unwrap();
    let mut vdev = VirtualCommissionableDevice::new_with_valid_attestation(
        "MATTER-LIGHT-01",
        3840,
        passcode,
        0xFFF1,
        0x8000,
    );
    vdev.ip_addresses = vec!["192.168.1.55:5540".parse::<SocketAddr>().unwrap()];
    vdev.supports_icd_checkin = true;
    let qr_code = rs_matter_controller::onboarding::OnboardingPayload::from_raw(
        passcode,
        rs_matter_controller::domain::Discriminator::try_long(3840).unwrap(),
    )
    .with_vendor_product(0xFFF1, 0x8000)
    .encode_qr()
    .unwrap();
    let manual_code = rs_matter_controller::onboarding::OnboardingPayload::from_raw(
        passcode,
        rs_matter_controller::domain::Discriminator::try_long(3840).unwrap(),
    )
    .to_manual_code();
    let vdev_attestation = vdev.attestation.clone();
    vnet.add_device(vdev);

    // Connect a `MatterWsClient` to `handler` over an in-memory channel
    let (client_transport, server_endpoint) = WsClientTransport::channel(256);
    let _session = handler
        .attach_channel_endpoint("127.0.0.1:50000", server_endpoint)
        .expect("attach channel endpoint");
    let client = MatterWsClient::connect_with_transport(client_transport)
        .await
        .expect("connect MatterWsClient");

    // 1. Verify initial greeting and `server_info`
    assert_eq!(client.server_info().schema_version, 14);
    let info_res = client
        .send_command(ApiCommand::ServerInfo, None)
        .await
        .expect("server_info");
    assert_eq!(info_res["schema_version"], serde_json::json!(14));

    // 2. `start_listening`
    let initial_nodes = client.start_listening().await.expect("start_listening");
    assert!(initial_nodes.is_empty());
    let mut event_rx = client.subscribe_events();

    // 3. `get_loglevel` / `set_loglevel` (and aliases `get_log_level` / `set_log_level`)
    let log_res = client
        .send_command(ApiCommand::GetLoglevel, None)
        .await
        .expect("get_loglevel");
    assert_eq!(log_res["console_loglevel"], serde_json::json!("info"));
    let updated_log = client
        .send_command(
            ApiCommand::SetLoglevel,
            Some(serde_json::json!({"console_loglevel": "debug", "file_loglevel": "warn"})),
        )
        .await
        .expect("set_loglevel");
    assert_eq!(updated_log["console_loglevel"], serde_json::json!("debug"));
    assert_eq!(updated_log["file_loglevel"], serde_json::json!("warning"));

    // 4. `get_fabric_label` & `set_default_fabric_label`
    let fl_res = client
        .send_command(ApiCommand::GetFabricLabel, None)
        .await
        .expect("get_fabric_label");
    assert_eq!(fl_res["fabric_label"], serde_json::json!("Home"));
    client
        .send_command(
            ApiCommand::SetDefaultFabricLabel,
            Some(serde_json::json!({"label": "SmartHome"})),
        )
        .await
        .expect("set_default_fabric_label");
    let fl_after = client
        .send_command(ApiCommand::GetFabricLabel, None)
        .await
        .expect("get_fabric_label after");
    assert_eq!(fl_after["fabric_label"], serde_json::json!("SmartHome"));

    // 5. `get_vendor_names`
    let vendors = client
        .send_command(
            ApiCommand::GetVendorNames,
            Some(serde_json::json!({"filter_vendors": [4874, 65521]})),
        )
        .await
        .expect("get_vendor_names");
    assert_eq!(vendors["4874"], serde_json::json!("Eve Systems"));
    assert_eq!(vendors["65521"], serde_json::json!("Test Vendor #1"));

    // 6. Credentials commands (`set_wifi_credentials`, `set_thread_dataset`, `get_all_credentials`,
    //    `remove_wifi_credentials`, `remove_thread_dataset`) + `server_info_updated` event
    client
        .send_command(
            ApiCommand::SetWifiCredentials,
            Some(serde_json::json!({"ssid": "MatterWiFi", "credentials": "secret123"})),
        )
        .await
        .expect("set_wifi_credentials");

    let valid_thread_hex = "0e080000000000010000000300000f35060004001fffe002081122334455667788030c4d6174746572546872656164051000112233445566778899aabbccddeeff";
    client
        .send_command(
            ApiCommand::SetThreadDataset,
            Some(serde_json::json!({"dataset": valid_thread_hex})),
        )
        .await
        .expect("set_thread_dataset");

    let all_creds = client
        .send_command(ApiCommand::GetAllCredentials, None)
        .await
        .expect("get_all_credentials");
    assert_eq!(
        all_creds["wifi"][0]["ssid"],
        serde_json::json!("MatterWiFi")
    );
    assert_eq!(
        all_creds["thread"][0]["ext_pan_id"],
        serde_json::json!("1122334455667788")
    );

    client
        .send_command(
            ApiCommand::RemoveWifiCredentials,
            Some(serde_json::json!({"id": "default"})),
        )
        .await
        .expect("remove_wifi_credentials");
    client
        .send_command(
            ApiCommand::RemoveThreadDataset,
            Some(serde_json::json!({"id": "default"})),
        )
        .await
        .expect("remove_thread_dataset");

    // 7. `parse_onboarding_payload` (QR, manual, and invalid payload error) & `verify_attestation`
    let parsed_qr = client
        .send_command(
            ApiCommand::ParseOnboardingPayload,
            Some(serde_json::json!({"code": qr_code})),
        )
        .await
        .expect("parse_onboarding_payload qr");
    assert_eq!(parsed_qr["type"], serde_json::json!("qr"));
    assert_eq!(parsed_qr["discriminator"], serde_json::json!(3840));

    let parsed_manual = client
        .send_command(
            ApiCommand::ParseOnboardingPayload,
            Some(serde_json::json!({"code": manual_code})),
        )
        .await
        .expect("parse_onboarding_payload manual");
    assert_eq!(parsed_manual["type"], serde_json::json!("manual"));

    let bad_payload_err = client
        .send_command(
            ApiCommand::ParseOnboardingPayload,
            Some(serde_json::json!({"code": "NOT-A-VALID-CODE"})),
        )
        .await
        .expect_err("invalid onboarding code must fail");
    if let rs_matter_ws_client::WsClientError::ServerError(err_msg) = bad_payload_err {
        assert_eq!(err_msg.error_code, ServerErrorCode::InvalidArguments);
        assert_eq!(
            err_msg.reason,
            Some(CommissionFailureReason::InvalidPayload)
        );
    } else {
        panic!("expected ServerError");
    }

    let verify_att = client
        .send_command(
            ApiCommand::VerifyAttestation,
            Some(serde_json::json!({
                "vendor_id": 0xFFF1,
                "product_id": 0x8000,
                "dac": format!("hex:{}", hex::encode(&vdev_attestation.dac_der)),
                "pai": format!("hex:{}", hex::encode(&vdev_attestation.pai_der)),
                "paa": format!("hex:{}", hex::encode(&vdev_attestation.paa_der)),
            })),
        )
        .await
        .expect("verify_attestation");
    assert_eq!(verify_att["verified"], serde_json::json!(true));

    // 8. `discover` & `discover_commissionable_nodes`
    let discovered = client
        .send_command(ApiCommand::DiscoverCommissionableNodes, None)
        .await
        .expect("discover_commissionable_nodes");
    assert_eq!(discovered.as_array().unwrap().len(), 1);
    let discovered_alias = client
        .send_command(ApiCommand::Discover, None)
        .await
        .expect("discover alias");
    assert_eq!(discovered_alias.as_array().unwrap().len(), 1);

    // 9. `commission_with_code` (and verify failure mapping when target not found)
    let comm_node_val = client
        .send_command(
            ApiCommand::CommissionWithCode,
            Some(serde_json::json!({"code": qr_code, "network_only": true})),
        )
        .await
        .expect("commission_with_code");
    let commissioned_node_id = comm_node_val["node_id"].as_u64().expect("node_id");
    assert_eq!(commissioned_node_id, 1);

    // Register a second VirtualCommissionableDevice and commission via `commission_on_network` with direct `ip_addr`
    let mut vdev2 = VirtualCommissionableDevice::new_with_valid_attestation(
        "MATTER-PLUG-02",
        2500,
        passcode,
        0xFFF1,
        0x8001,
    );
    vdev2.ip_addresses = vec!["192.168.1.56:5540".parse::<SocketAddr>().unwrap()];
    vnet.add_device(vdev2);

    let comm_net_val = client
        .send_command(
            ApiCommand::CommissionOnNetwork,
            Some(serde_json::json!({
                "setup_pin_code": 20_202_021,
                "filter_type": 2,
                "filter": 2500,
                "ip_addr": "192.168.1.56"
            })),
        )
        .await
        .expect("commission_on_network");
    assert_eq!(comm_net_val["node_id"], serde_json::json!(2));

    // Commissioning non-existent discriminator fails with `NodeCommissionFailed` (1) + `NotDiscovered`
    let comm_fail = client
        .send_command(
            ApiCommand::CommissionOnNetwork,
            Some(serde_json::json!({
                "setup_pin_code": 20_202_021,
                "filter_type": 2,
                "filter": 4094,
                "discovery_timeout_s": 0.1
            })),
        )
        .await
        .expect_err("commission non-existent node must fail");
    if let rs_matter_ws_client::WsClientError::ServerError(err_msg) = comm_fail {
        assert_eq!(err_msg.error_code, ServerErrorCode::NodeCommissionFailed);
        assert_eq!(err_msg.reason, Some(CommissionFailureReason::NotDiscovered));
    } else {
        panic!("expected ServerError");
    }

    // 10. `get_nodes` (`only_available`), `get_node`, `interview_node`, `ping_node`, `get_node_ip_addresses`, `open_commissioning_window`
    let nodes_val = client
        .send_command(
            ApiCommand::GetNodes,
            Some(serde_json::json!({"only_available": true})),
        )
        .await
        .expect("get_nodes");
    assert_eq!(nodes_val.as_array().unwrap().len(), 2);

    let node1_val = client
        .send_command(ApiCommand::GetNode, Some(serde_json::json!({"node_id": 1})))
        .await
        .expect("get_node");
    assert_eq!(node1_val["node_id"], serde_json::json!(1));

    client
        .send_command(
            ApiCommand::InterviewNode,
            Some(serde_json::json!({"node_id": 1})),
        )
        .await
        .expect("interview_node");

    let ping_val = client
        .send_command(
            ApiCommand::PingNode,
            Some(serde_json::json!({"node_id": 1, "attempts": 1})),
        )
        .await
        .expect("ping_node");
    assert_eq!(ping_val["192.168.1.55"], serde_json::json!(true));

    let ips_val = client
        .send_command(
            ApiCommand::GetNodeIpAddresses,
            Some(serde_json::json!({"node_id": 1, "prefer_cache": true, "scoped": false})),
        )
        .await
        .expect("get_node_ip_addresses");
    assert_eq!(ips_val, serde_json::json!(["192.168.1.55"]));

    let cw_val = client
        .send_command(
            ApiCommand::OpenCommissioningWindow,
            Some(serde_json::json!({"node_id": 1, "timeout": 300})),
        )
        .await
        .expect("open_commissioning_window");
    assert!(cw_val["setup_qr_code"].as_str().unwrap().starts_with("MT:"));

    // 11. `read_attribute` (batched in groups of 9 + wildcard expansion), `write_attribute`, `device_command`, `batched_device_commands`, `read`
    let mut ten_paths: Vec<String> = (1..=10).map(|attr_id| format!("0/40/{attr_id}")).collect();
    ten_paths.push("1/6/*".to_string());
    let read_attrs = client
        .send_command(
            ApiCommand::ReadAttribute,
            Some(serde_json::json!({
                "node_id": 1,
                "attribute_path": ten_paths,
                "fabric_filtered": false
            })),
        )
        .await
        .expect("read_attribute batched");
    assert_eq!(read_attrs["0/40/1"], serde_json::json!("TestVendor"));
    assert_eq!(read_attrs["1/6/0"], serde_json::json!(false));

    let write_res = client
        .send_command(
            ApiCommand::WriteAttribute,
            Some(serde_json::json!({
                "node_id": 1,
                "attribute_path": "0/40/5",
                "value": "Kitchen Light"
            })),
        )
        .await
        .expect("write_attribute");
    assert_eq!(write_res[0]["Status"], serde_json::json!(0));

    // Wildcard endpoint write_attribute (`*/6/0`)
    let wildcard_write = client
        .send_command(
            ApiCommand::WriteAttribute,
            Some(serde_json::json!({
                "node_id": 1,
                "attribute_path": "*/6/0",
                "value": true
            })),
        )
        .await
        .expect("wildcard write_attribute");
    assert_eq!(
        wildcard_write[0]["Path"]["EndpointId"],
        serde_json::json!(1)
    );

    // Group node write_attribute (`0xFFFF_FFFF_FFFF_0001`)
    let group_write = client
        .send_command(
            ApiCommand::WriteAttribute,
            Some(serde_json::json!({
                "node_id": 0xFFFF_FFFF_FFFF_0001u64,
                "attribute_path": "*/6/0",
                "value": false
            })),
        )
        .await
        .expect("group write_attribute");
    assert!(group_write.is_null());

    // `device_command` (`OnOff::On`)
    let cmd_res = client
        .send_command(
            ApiCommand::DeviceCommand,
            Some(serde_json::json!({
                "node_id": 1,
                "endpoint_id": 1,
                "cluster_id": 6,
                "command_name": "On",
                "payload": {}
            })),
        )
        .await
        .expect("device_command");
    assert!(cmd_res.is_null());

    // `batched_device_commands`
    let batch_res = client
        .send_command(
            ApiCommand::BatchedDeviceCommands,
            Some(serde_json::json!({
                "node_id": 1,
                "commands": [
                    {"endpoint_id": 1, "cluster_id": 6, "command_name": "Toggle"},
                    {"endpoint_id": 1, "cluster_id": 8, "command_name": "MoveToLevel", "payload": {"level": 128, "transitionTime": 0, "optionsMask": 0, "optionsOverride": 0}}
                ]
            })),
        )
        .await
        .expect("batched_device_commands");
    assert_eq!(batch_res.as_array().unwrap().len(), 2);
    assert_eq!(batch_res[0]["status"], serde_json::json!(0));
    assert_eq!(batch_res[1]["status"], serde_json::json!(0));

    // `read` raw interaction
    let raw_read = client
        .send_command(
            ApiCommand::Read,
            Some(serde_json::json!({
                "node_id": 1,
                "attribute_paths": ["1/6/0", "1/8/0"]
            })),
        )
        .await
        .expect("raw read");
    assert_eq!(raw_read["attributes"]["1/8/0"], serde_json::json!(128));

    // 12. `set_acl_entry` (strips self-node `1` from `subjects`) & `set_node_binding`
    let acl_res = client
        .send_command(
            ApiCommand::SetAclEntry,
            Some(serde_json::json!({
                "node_id": 1,
                "entry": [{
                    "privilege": 5,
                    "auth_mode": 2,
                    "subjects": [112_233, 1],
                    "targets": null
                }]
            })),
        )
        .await
        .expect("set_acl_entry");
    assert_eq!(acl_res[0]["Status"], serde_json::json!(0));
    let acl_read = client
        .send_command(
            ApiCommand::ReadAttribute,
            Some(serde_json::json!({"node_id": 1, "attribute_path": "0/31/0"})),
        )
        .await
        .expect("read acl");
    assert_eq!(acl_read["0/31/0"][0]["3"], serde_json::json!([112_233]));

    let bind_res = client
        .send_command(
            ApiCommand::SetNodeBinding,
            Some(serde_json::json!({
                "node_id": 1,
                "endpoint": 1,
                "bindings": [{"node": 2, "endpoint": 1, "cluster": 6}]
            })),
        )
        .await
        .expect("set_node_binding");
    assert_eq!(bind_res[0]["Path"]["EndpointId"], serde_json::json!(1));
    assert_eq!(bind_res[0]["Path"]["ClusterId"], serde_json::json!(30));

    // 13. `get_matter_fabrics`, `remove_matter_fabric`, `get_icd_state`, `register_icd` (with multi-admin check), `unregister_icd`, `resync_icd`
    // Add a second fabric from another vendor (0x1349 Apple) on node 1 to test `IcdMultiAdmin` (100)
    client
        .send_command(
            ApiCommand::WriteAttribute,
            Some(serde_json::json!({
                "node_id": 1,
                "attribute_path": "0/62/1",
                "value": [
                    {"1": "", "2": 0xFFF1, "3": 1, "4": 1, "5": "SmartHome", "254": 1},
                    {"1": "", "2": 0x1349, "3": 2, "4": 1, "5": "AppleHome", "254": 2}
                ]
            })),
        )
        .await
        .expect("seed second fabric");

    let fabrics = client
        .send_command(
            ApiCommand::GetMatterFabrics,
            Some(serde_json::json!({"node_id": 1})),
        )
        .await
        .expect("get_matter_fabrics");
    assert_eq!(fabrics.as_array().unwrap().len(), 2);

    let icd_err = client
        .send_command(
            ApiCommand::RegisterIcd,
            Some(serde_json::json!({"node_id": 1})),
        )
        .await
        .expect_err("register_icd without allow_multi_admin must return IcdMultiAdmin (100)");
    if let rs_matter_ws_client::WsClientError::ServerError(err_msg) = icd_err {
        assert_eq!(err_msg.error_code, ServerErrorCode::IcdMultiAdmin);
        assert_eq!(err_msg.admin_vendor_ids, Some(vec![0x1349]));
    } else {
        panic!("expected ServerError::IcdMultiAdmin");
    }

    let icd_ok = client
        .send_command(
            ApiCommand::RegisterIcd,
            Some(serde_json::json!({"node_id": 1, "allow_multi_admin": true})),
        )
        .await
        .expect("register_icd with allow_multi_admin: true");
    assert_eq!(icd_ok["registered"], serde_json::json!(true));

    let icd_state = client
        .send_command(
            ApiCommand::GetIcdState,
            Some(serde_json::json!({"node_id": 1})),
        )
        .await
        .expect("get_icd_state");
    assert_eq!(icd_state["registered"], serde_json::json!(true));

    let icd_unreg = client
        .send_command(
            ApiCommand::UnregisterIcd,
            Some(serde_json::json!({"node_id": 1})),
        )
        .await
        .expect("unregister_icd");
    assert_eq!(icd_unreg["registered"], serde_json::json!(false));

    client
        .send_command(
            ApiCommand::ResyncIcd,
            Some(serde_json::json!({"node_id": 1})),
        )
        .await
        .expect("resync_icd");

    client
        .send_command(
            ApiCommand::RemoveMatterFabric,
            Some(serde_json::json!({"node_id": 1, "fabric_index": 2})),
        )
        .await
        .expect("remove_matter_fabric");

    // 14. OTA commands: `initiate_ota_upload` / `reserve_ota_upload`, `cancel_ota_upload`, `check_node_update`, `update_node`
    let ticket_val = client
        .send_command(ApiCommand::InitiateOtaUpload, None)
        .await
        .expect("initiate_ota_upload");
    let upload_id = ticket_val["upload_id"].as_str().unwrap().to_string();
    assert_eq!(upload_id.len(), 32);
    assert_eq!(ticket_val["expires_in"], serde_json::json!(60));

    client
        .send_command(
            ApiCommand::CancelOtaUpload,
            Some(serde_json::json!({"upload_id": upload_id})),
        )
        .await
        .expect("cancel_ota_upload");

    // Seed an OTA image in `controller.ota_manager()` for (0xFFF1, 0x8000, software_version = 2)
    let ota_payload = b"firmware-v2-payload";
    let payload_digest =
        compute_ota_digest(OtaDigestType::Sha256, ota_payload).expect("payload digest");
    let ota_bytes = OtaImageHeader::build_image(
        0xFFF1,
        0x8000,
        2,
        "2.0.0",
        Some(1),
        Some(1),
        None,
        OtaDigestType::Sha256,
        &payload_digest,
        ota_payload,
    )
    .expect("build valid OTA image");
    controller
        .ota_manager()
        .import_local_image_bytes(&ota_bytes)
        .await
        .expect("import local OTA image");

    let check_ota = client
        .send_command(
            ApiCommand::CheckNodeUpdate,
            Some(serde_json::json!({"node_id": 1})),
        )
        .await
        .expect("check_node_update");
    assert_eq!(check_ota["software_version"], serde_json::json!(2));
    assert_eq!(check_ota["update_source"], serde_json::json!("local"));

    let applied_ota = client
        .send_command(
            ApiCommand::UpdateNode,
            Some(serde_json::json!({"node_id": 1, "software_version": 2})),
        )
        .await
        .expect("update_node");
    assert_eq!(
        applied_ota["software_version_string"],
        serde_json::json!("2.0.0")
    );

    // 15. `import_test_node` (assigning `TEST_NODE_START = 0xffff_fffe_0000_0000`)
    let dump_json = serde_json::json!({
        "data": {
            "node": {
                "node_id": 900_001,
                "available": true,
                "attributes": {
                    "0/40/1": "SyntheticVendor",
                    "0/40/2": 65521,
                    "1/29/0": [{"0": 256, "1": 2}],
                    "1/29/1": [6, 1361, 1363],
                    "1/6/0": false
                }
            }
        }
    });
    client
        .send_command(
            ApiCommand::ImportTestNode,
            Some(serde_json::json!({"dump": dump_json.to_string()})),
        )
        .await
        .expect("import_test_node");

    let test_node_val = client
        .send_command(
            ApiCommand::GetNode,
            Some(serde_json::json!({"node_id": TEST_NODE_START})),
        )
        .await
        .expect("get imported test node");
    assert_eq!(
        test_node_val["attributes"]["0/40/1"],
        serde_json::json!("SyntheticVendor")
    );

    // 16. Thread & Topology commands (`get_thread_border_routers`, `get_thread_diagnostics`, `get_network_topology`)
    let brs = client
        .send_command(ApiCommand::GetThreadBorderRouters, None)
        .await
        .expect("get_thread_border_routers");
    assert!(brs.is_array());

    let td = client
        .send_command(ApiCommand::GetThreadDiagnostics, None)
        .await
        .expect("get_thread_diagnostics");
    assert!(td.is_array());

    let topo = client
        .send_command(
            ApiCommand::GetNetworkTopology,
            Some(serde_json::json!({"refresh": true})),
        )
        .await
        .expect("get_network_topology");
    assert!(topo["nodes"].as_array().unwrap().len() >= 3);

    // 17. Camera commands (`camera_get_capabilities`, `camera_start_stream`, `camera_provide_answer`,
    //     `camera_provide_ice_candidates`, `camera_snapshot`, `camera_stop_stream`, `camera_release_stream`,
    //     `send_webrtc_provider_command`) on the imported camera-capable test node (`TEST_NODE_START`, endpoint 1)
    let cam_caps = client
        .send_command(
            ApiCommand::CameraGetCapabilities,
            Some(serde_json::json!({"node_id": TEST_NODE_START, "endpoint_id": 1})),
        )
        .await
        .expect("camera_get_capabilities");
    assert_eq!(cam_caps["video"]["codecs"], serde_json::json!(["H264"]));

    let start_stream = client
        .send_command(
            ApiCommand::CameraStartStream,
            Some(serde_json::json!({
                "node_id": TEST_NODE_START,
                "endpoint_id": 1,
                "stream_usage": "LiveView",
                "client_session_key": "cam-key-1"
            })),
        )
        .await
        .expect("camera_start_stream");
    let webrtc_session_id = start_stream["webrtc_session_id"].as_u64().unwrap();
    let video_stream_id = start_stream["video"]["stream_id"].as_u64().unwrap();

    client
        .send_command(
            ApiCommand::CameraProvideAnswer,
            Some(serde_json::json!({
                "node_id": TEST_NODE_START,
                "endpoint_id": 1,
                "webrtc_session_id": webrtc_session_id,
                "sdp": "v=0\r\nm=video 9 UDP/TLS/RTP/SAVPF 96\r\na=recvonly\r\n"
            })),
        )
        .await
        .expect("camera_provide_answer");

    client
        .send_command(
            ApiCommand::CameraProvideIceCandidates,
            Some(serde_json::json!({
                "node_id": TEST_NODE_START,
                "endpoint_id": 1,
                "client_session_key": "cam-key-1",
                "ice_candidates": [{"candidate": "candidate:1 1 UDP 2130706431 192.168.1.10 50000 typ host", "sdpMid": "0", "sdpMLineIndex": 0}]
            })),
        )
        .await
        .expect("camera_provide_ice_candidates");

    let snap_img = client
        .send_command(
            ApiCommand::CameraSnapshot,
            Some(serde_json::json!({
                "node_id": TEST_NODE_START,
                "endpoint_id": 1,
                "codec": "JPEG"
            })),
        )
        .await
        .expect("camera_snapshot");
    assert_eq!(snap_img["codec"], serde_json::json!("JPEG"));
    assert!(!snap_img["data"].as_str().unwrap().is_empty());

    let stop_stream = client
        .send_command(
            ApiCommand::CameraStopStream,
            Some(serde_json::json!({
                "node_id": TEST_NODE_START,
                "endpoint_id": 1,
                "webrtc_session_id": webrtc_session_id
            })),
        )
        .await
        .expect("camera_stop_stream");
    assert_eq!(stop_stream["ended"], serde_json::json!(true));

    client
        .send_command(
            ApiCommand::CameraReleaseStream,
            Some(serde_json::json!({
                "node_id": TEST_NODE_START,
                "endpoint_id": 1,
                "kind": "video",
                "stream_id": video_stream_id
            })),
        )
        .await
        .expect("camera_release_stream");

    let raw_webrtc = client
        .send_command(
            ApiCommand::SendWebrtcProviderCommand,
            Some(serde_json::json!({
                "node_id": TEST_NODE_START,
                "endpoint_id": 1,
                "command_name": "SolicitOffer",
                "payload": {"streamUsage": 3, "videoStreams": [1]}
            })),
        )
        .await
        .expect("send_webrtc_provider_command");
    assert!(raw_webrtc["webRtcSessionId"].as_u64().is_some());

    // 18. Calling `subscribe` when `--disable-auto-subscription` is false returns `InvalidArguments`
    let sub_wrong_mode = client
        .send_command(
            ApiCommand::Subscribe,
            Some(serde_json::json!({
                "node_id": 1,
                "attribute_paths": ["1/6/0"],
                "min_interval": 1,
                "max_interval": 30
            })),
        )
        .await
        .expect_err("subscribe must fail when auto_subscription_enabled is true");
    assert_eq!(
        sub_wrong_mode.server_error_code(),
        ServerErrorCode::InvalidArguments
    );

    // 19. `diagnostics` & `remove_node`
    let diag = client
        .send_command(ApiCommand::Diagnostics, None)
        .await
        .expect("diagnostics");
    assert_eq!(diag["nodes"].as_array().unwrap().len(), 3);

    client
        .send_command(
            ApiCommand::RemoveNode,
            Some(serde_json::json!({"node_id": 2})),
        )
        .await
        .expect("remove_node");

    // Verify we received events on `event_rx`
    let first_ev = tokio::time::timeout(Duration::from_secs(1), event_rx.recv())
        .await
        .expect("timeout")
        .expect("event");
    assert!(matches!(
        first_ev.event,
        EventName::ServerInfoUpdated | EventName::NodeAdded
    ));

    // 20. Validate `WebSocketControllerSnapshot` and `WebSocketSessionSnapshot` serde round-trip
    let controller_snap = handler.diagnostic_snapshot();
    controller_snap
        .validate()
        .expect("valid controller snapshot");
    let snap_json = serde_json::to_string(&controller_snap).expect("serialize snapshot");
    let round_trip: WebSocketControllerSnapshot =
        serde_json::from_str(&snap_json).expect("deserialize snapshot");
    assert_eq!(round_trip, controller_snap);

    controller.shutdown();
}

#[tokio::test]
async fn disable_auto_subscription_raw_subscribe_unsubscribe_and_session_disconnect_cleanup() {
    let temp = TempTestDir::new("ws-controller-manual-sub");
    let cfg = WebSocketControllerConfig {
        auto_subscription_enabled: false,
        ..WebSocketControllerConfig::default()
    };
    let (_vnet, controller, handler) = build_test_controller_and_handler(&temp, cfg).await;

    let session = handler
        .open_session("127.0.0.1:60000")
        .expect("open session");
    let _greeting = session.try_recv_text().expect("greeting");

    // Import a test node so we can exercise raw `subscribe`, `unsubscribe`, `enable_auto_subscription`, and `disable_auto_subscription`
    let dump = serde_json::json!({
        "data": {
            "node": {
                "node_id": 900_001,
                "available": true,
                "attributes": {
                    "0/40/1": "ManualSubVendor",
                    "1/6/0": false
                }
            }
        }
    });
    handler
        .handle_command(
            &session,
            CommandMessage::try_new(
                "import-1",
                ApiCommand::ImportTestNode,
                Some(serde_json::json!({"dump": dump.to_string()})),
            )
            .unwrap(),
        )
        .await
        .expect("import_test_node");
    let _ = session.try_recv_text();

    // 1. `subscribe` returns priming report + `subscription_id`
    let sub_res = handler
        .handle_command(
            &session,
            CommandMessage::try_new(
                "sub-1",
                ApiCommand::Subscribe,
                Some(serde_json::json!({
                    "node_id": TEST_NODE_START,
                    "attribute_paths": ["1/6/*"],
                    "min_interval": 0,
                    "max_interval": 60
                })),
            )
            .unwrap(),
        )
        .await
        .expect("subscribe");
    let sub_id = match sub_res {
        WsResultMessage::Success(s) => {
            assert_eq!(s.result["attributes"]["1/6/0"], serde_json::json!(false));
            u32::try_from(s.result["subscription_id"].as_u64().unwrap()).unwrap()
        }
        WsResultMessage::Error(e) => panic!("unexpected subscribe error: {e:?}"),
    };
    let _ = session.try_recv_text();
    assert!(session.owns_raw_subscription(TEST_NODE_START, sub_id));

    // Deliver a `subscription_report` even though `start_listening` was never called on `session`
    session
        .deliver_or_hold_subscription_report(SubscriptionReportData {
            node_id: TEST_NODE_START,
            subscription_id: sub_id,
            attributes: {
                let mut m = std::collections::BTreeMap::new();
                m.insert("1/6/0".to_string(), serde_json::json!(true));
                m
            },
            events: Vec::new(),
            attribute_status: None,
            event_status: None,
            data_versions: None,
        })
        .expect("deliver subscription_report");
    let report_frame: EventMessage =
        serde_json::from_str(&session.try_recv_text().expect("subscription_report"))
            .expect("parse");
    assert_eq!(report_frame.event, EventName::SubscriptionReport);

    // 2. `unsubscribe` removes the raw subscription without emitting `subscription_ended`
    let unsub_res = handler
        .handle_command(
            &session,
            CommandMessage::try_new(
                "unsub-1",
                ApiCommand::Unsubscribe,
                Some(serde_json::json!({
                    "node_id": TEST_NODE_START,
                    "subscription_id": sub_id
                })),
            )
            .unwrap(),
        )
        .await
        .expect("unsubscribe");
    assert!(matches!(unsub_res, WsResultMessage::Success(_)));
    let _ = session.try_recv_text();
    assert!(!session.owns_raw_subscription(TEST_NODE_START, sub_id));
    assert!(session.try_recv_text().is_none());

    // 3. `enable_auto_subscription` & `disable_auto_subscription`
    let en_res = handler
        .handle_command(
            &session,
            CommandMessage::try_new(
                "en-auto-1",
                ApiCommand::EnableAutoSubscription,
                Some(serde_json::json!({"node_id": TEST_NODE_START})),
            )
            .unwrap(),
        )
        .await
        .expect("enable_auto_subscription");
    assert!(matches!(en_res, WsResultMessage::Success(_)));
    let _ = session.try_recv_text();

    let dis_res = handler
        .handle_command(
            &session,
            CommandMessage::try_new(
                "dis-auto-1",
                ApiCommand::DisableAutoSubscription,
                Some(serde_json::json!({"node_id": TEST_NODE_START})),
            )
            .unwrap(),
        )
        .await
        .expect("disable_auto_subscription");
    assert!(matches!(dis_res, WsResultMessage::Success(_)));
    let _ = session.try_recv_text();

    // 4. Open a second raw subscription and verify disconnecting the session cleans it up
    let sub2_res = handler
        .handle_command(
            &session,
            CommandMessage::try_new(
                "sub-2",
                ApiCommand::Subscribe,
                Some(serde_json::json!({
                    "node_id": TEST_NODE_START,
                    "attribute_paths": ["1/6/0"],
                    "min_interval": 1,
                    "max_interval": 30
                })),
            )
            .unwrap(),
        )
        .await
        .expect("subscribe 2");
    assert!(matches!(sub2_res, WsResultMessage::Success(_)));
    assert_eq!(session.snapshot().active_raw_subscriptions.len(), 1);

    handler.disconnect_session(session.session_id());
    assert!(session.snapshot().active_raw_subscriptions.is_empty());
    assert!(session.is_closed());

    controller.shutdown();
}

#[test]
fn endpoint_added_pre_flushes_node_updated_as_pinned_ordered_under_backpressure()
-> Result<(), Box<dyn std::error::Error>> {
    let clock = Arc::new(AtomicU64::new(50_000));
    let clock_clone = Arc::clone(&clock);
    let info = sample_server_info();

    // Case 1: the handler's debounce has just sent `node_updated` for node 2, which a session still
    // queues, when `endpoint_added` arrives under backpressure with an outbox of capacity 2 already
    // holding 1 pinned entry and 1 coalescable entry (ticket 43).
    let session = WebSocketSession::with_config(
        "sess-ep-pinned-1",
        "loopback",
        &info,
        2,
        Arc::new(move || clock_clone.load(Ordering::Relaxed)),
    )?;
    assert!(session.try_recv_text().is_some());
    session.set_listening_started(true);
    session.enter_queued_mode();

    let node1_added = EventMessage::node_added(&sample_node_data(1, false))?;
    session.deliver_event(&node1_added)?;
    let attr1 = EventMessage::attribute_updated(
        1,
        &AttributePath::new(1, 6, 0),
        serde_json::Value::Bool(true),
    )?;
    session.deliver_event(&attr1)?;
    assert_eq!(session.snapshot().outbox_len, 2);
    assert_eq!(session.snapshot().pinned_outbox_count, 1);
    assert_eq!(session.snapshot().coalescable_outbox_count, 1);

    // Debounced `node_updated` for node 2 is queued, then `endpoint_added` for node 2 is delivered.
    // Because outbox capacity is 2 and `node1_added` is pinned, replace the capacity to 3 so
    // `node1_added` + pinned `node_updated(2)` + `endpoint_added(2)` all fit as pinned after evicting `attr1`.
    session.set_outbox_capacity(2);
    // Use capacity 2 without `node1_added`: start a fresh queued session of capacity 2 where slot 0
    // is a coalescable `attr1` and slot 1 the queued `node_updated(2)`, then `endpoint_added(2)` pins
    // `node_updated(2)` in place and enqueues `endpoint_added(2)` as pinned (evicting `attr1`, NEVER
    // evicting `node_updated(2)`).
    let clock2 = Arc::new(AtomicU64::new(60_000));
    let clock2_clone = Arc::clone(&clock2);
    let session_cap2 = WebSocketSession::with_config(
        "sess-ep-pinned-cap2",
        "loopback",
        &info,
        2,
        Arc::new(move || clock2_clone.load(Ordering::Relaxed)),
    )?;
    assert!(session_cap2.try_recv_text().is_some());
    session_cap2.set_listening_started(true);
    session_cap2.enter_queued_mode();

    session_cap2.deliver_event(&attr1)?;
    session_cap2.deliver_event(&EventMessage::node_updated(&sample_node_data(2, true))?)?;
    let ep_added = EventMessage::try_new(
        EventName::EndpointAdded,
        serde_json::json!({"node_id": 2, "endpoint_id": 4}),
    )?;
    session_cap2.deliver_event(&ep_added)?;

    let snap_cap2 = session_cap2.snapshot();
    assert_eq!(snap_cap2.outbox_len, 2);
    assert_eq!(snap_cap2.pinned_outbox_count, 2);
    assert_eq!(snap_cap2.coalescable_outbox_count, 0);
    assert_eq!(snap_cap2.dropped_event_count, 1);

    session_cap2.resume_direct_mode();
    let drained_cap2 = session_cap2.drain_outbound_texts();
    assert_eq!(drained_cap2.len(), 2);
    let ev0: EventMessage = serde_json::from_str(&drained_cap2[0])?;
    let ev1: EventMessage = serde_json::from_str(&drained_cap2[1])?;
    assert_eq!(ev0.event, EventName::NodeUpdated);
    assert_eq!(ev0.data["node_id"], serde_json::json!(2));
    assert_eq!(ev1.event, EventName::EndpointAdded);
    assert_eq!(ev1.data["node_id"], serde_json::json!(2));
    assert_eq!(ev1.data["endpoint_id"], serde_json::json!(4));

    // Case 2: `OutboxEntry::Coalescable` for `node_id` is ALREADY in the queued outbox when
    // `endpoint_added` is delivered; it must be promoted in-place to pinned `Ordered` ahead of
    // `endpoint_added` and never evicted by `evict_for_pinned`.
    let clock3 = Arc::new(AtomicU64::new(70_000));
    let clock3_clone = Arc::clone(&clock3);
    let session_promote = WebSocketSession::with_config(
        "sess-ep-promote",
        "loopback",
        &info,
        2,
        Arc::new(move || clock3_clone.load(Ordering::Relaxed)),
    )?;
    assert!(session_promote.try_recv_text().is_some());
    session_promote.set_listening_started(true);
    session_promote.enter_queued_mode();

    let node2_updated = EventMessage::node_updated(&sample_node_data(2, false))?;
    session_promote.deliver_event(&node2_updated)?;
    session_promote.deliver_event(&attr1)?;
    assert_eq!(session_promote.snapshot().coalescable_outbox_count, 2);
    assert_eq!(session_promote.snapshot().pinned_outbox_count, 0);

    // Deliver a newer `node_updated` for node 2, as the handler's debounce sends it when it falls
    // due, and then `endpoint_added(2)`: the existing `OutboxEntry::Coalescable` for node 2 at
    // index 0 is updated with the latest payload and promoted in-place to `Ordered { pinned: true }`,
    // and `attr1` is evicted to make room for `endpoint_added(2)`.
    session_promote.deliver_event(&EventMessage::node_updated(&sample_node_data(2, true))?)?;
    session_promote.deliver_event(&ep_added)?;

    let snap_promote = session_promote.snapshot();
    assert_eq!(snap_promote.outbox_len, 2);
    assert_eq!(snap_promote.pinned_outbox_count, 2);
    assert_eq!(snap_promote.coalescable_outbox_count, 0);
    assert_eq!(snap_promote.coalesced_event_count, 1);
    assert_eq!(snap_promote.dropped_event_count, 1);

    session_promote.resume_direct_mode();
    let drained_promote = session_promote.drain_outbound_texts();
    assert_eq!(drained_promote.len(), 2);
    let p0: EventMessage = serde_json::from_str(&drained_promote[0])?;
    let p1: EventMessage = serde_json::from_str(&drained_promote[1])?;
    assert_eq!(p0.event, EventName::NodeUpdated);
    assert_eq!(p0.data["node_id"], serde_json::json!(2));
    assert_eq!(p0.data["attributes"]["1/6/0"], serde_json::json!(true));
    assert_eq!(p1.event, EventName::EndpointAdded);
    assert_eq!(p1.data["node_id"], serde_json::json!(2));
    Ok(())
}

#[test]
fn subscription_ended_is_classified_and_delivered_as_reliable()
-> Result<(), Box<dyn std::error::Error>> {
    use rs_matter_ws_controller::session::{DeliveryClass, classify_event};

    let sub_ended_ev = EventMessage::try_new(
        EventName::SubscriptionEnded,
        serde_json::json!({"node_id": 7, "subscription_id": 42}),
    )?;
    assert_eq!(classify_event(&sub_ended_ev), DeliveryClass::Reliable);

    // Create a session in `Queued` mode whose outbox (capacity 1) is completely full with a pinned event.
    let info = sample_server_info();
    let session = WebSocketSession::with_config(
        "sess-sub-ended-reliable",
        "loopback",
        &info,
        1,
        Arc::new(|| 1_000),
    )?;
    assert!(session.try_recv_text().is_some());
    session.set_listening_started(true);
    session.register_raw_subscription(
        7,
        42,
        vec![AttributePath::new(1, 6, 0)],
        Vec::new(),
        1,
        30,
        false,
        None,
    );
    session.enter_queued_mode();

    let pinned_ev = EventMessage::node_added(&sample_node_data(1, false))?;
    session.deliver_event(&pinned_ev)?;
    assert_eq!(session.snapshot().outbox_len, 1);
    assert_eq!(session.snapshot().pinned_outbox_count, 1);

    // Ending the raw subscription unexpectedly emits `subscription_ended` via `send_reliable`,
    // bypassing the full pinned outbox without dropping or overflowing.
    assert!(session.end_raw_subscription_unexpectedly(7, 42)?);
    let snap = session.snapshot();
    assert_eq!(snap.dropped_event_count, 0);
    assert_eq!(snap.outbox_len, 1);
    assert!(!session.is_closed());

    // Because `subscription_ended` went straight to `wire_frames` via `send_reliable`, it is
    // immediately receivable even while the session remains in `Queued` mode.
    let immediate_text = session
        .try_recv_text()
        .ok_or("expected reliable subscription_ended frame")?;
    let immediate_ev: EventMessage = serde_json::from_str(&immediate_text)?;
    assert_eq!(immediate_ev.event, EventName::SubscriptionEnded);
    assert_eq!(
        immediate_ev.data,
        serde_json::json!({"node_id": 7, "subscription_id": 42})
    );
    Ok(())
}

#[tokio::test]
async fn in_flight_dedup_keys_redact_payload_with_sha256_digest()
-> Result<(), Box<dyn std::error::Error>> {
    let secret_pin = "super-secret-pin-987654321";
    let secret_wifi = "top-secret-wifi-passphrase";
    let payload_1 = serde_json::json!({
        "pinCode": secret_pin,
        "wifiCredentials": secret_wifi,
    });
    let payload_2 = serde_json::json!({
        "pinCode": "different-pin-00000000",
        "wifiCredentials": secret_wifi,
    });

    let key_1a = build_device_command_dedup_key(5, 1, 257, "LockDoor", &payload_1);
    let key_1b = build_device_command_dedup_key(
        5,
        1,
        257,
        "lock_door",
        &serde_json::json!({
            "wifiCredentials": secret_wifi,
            "pinCode": secret_pin,
        }),
    );
    let key_2 = build_device_command_dedup_key(5, 1, 257, "LockDoor", &payload_2);

    // In-memory equality compares the full canonical JSON payload
    assert_eq!(key_1a, key_1b);
    assert_ne!(key_1a, key_2);

    let display_1 = key_1a.to_string();
    assert!(display_1.starts_with("5:1:257:lockdoor:sha256:"));
    assert_eq!(
        display_1.len(),
        "5:1:257:lockdoor:sha256:".len() + 64,
        "SHA-256 hex digest must be 64 hex chars"
    );
    assert!(!display_1.contains(secret_pin));
    assert!(!display_1.contains(secret_wifi));

    let info = sample_server_info();
    let session = Arc::new(WebSocketSession::new(
        "sess-dedup-redact",
        "loopback",
        &info,
    )?);
    let started = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());

    let sess_bg = Arc::clone(&session);
    let started_bg = Arc::clone(&started);
    let release_bg = Arc::clone(&release);
    let key_bg = key_1a.clone();
    let handle = tokio::spawn(async move {
        sess_bg
            .deduplicate_unicast_invoke(key_bg, || async move {
                started_bg.notify_one();
                release_bg.notified().await;
                Ok(serde_json::json!({"ok": true}))
            })
            .await
    });

    started.notified().await;

    // Inspect `WebSocketSessionSnapshot` while the command is in flight
    let snap = session.snapshot();
    assert_eq!(snap.in_flight_dedup_keys, vec![display_1]);
    let snap_json = serde_json::to_string(&snap)?;
    assert!(!snap_json.contains(secret_pin));
    assert!(!snap_json.contains(secret_wifi));

    release.notify_one();
    let outcome = handle.await?;
    assert_eq!(outcome, Ok(serde_json::json!({"ok": true})));
    assert!(session.snapshot().in_flight_dedup_keys.is_empty());
    Ok(())
}
