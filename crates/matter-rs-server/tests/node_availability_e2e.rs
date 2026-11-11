//! `MatterNodeData.available` follows each Commissioned Node's Node Subscription (ticket 30).
//!
//! Every test starts a Matter Server on a scratch copy of the golden storage set through the
//! primary testing seam (`MatterServer` + `MatterWsClient` + `VirtualFabricNetwork`), so the
//! migrated nodes 5 and 6 exist. At `matter-rs@d7d3ae3`, `MatterControllerBuilder::build()`
//! establishes their Node Subscriptions without contacting a device and runs no liveness timer,
//! so both start `Connected` with no device on the Virtual Fabric Network. The tests therefore
//! drive the Node Subscription through `rs-matter-controller`'s public API:
//! `trigger_liveness_watchdog()` stands for a liveness timeout (a missed report), and
//! `resubscribe_with_backoff()` for a resubscription attempt, which fails while the node cannot
//! be resolved.
//!
//! The expected availability values come from python-matter-server 8.1.2
//! (`home-assistant-libs/python-matter-server@8dd49d5`, `matter_server/server/device_controller.py`):
//! every node starts unavailable (line 219), becomes available once its subscription is set up
//! (lines 1373 and 1387), stays available during the first two resubscription attempts, and
//! becomes unavailable on the third (`NODE_RESUBSCRIBE_ATTEMPTS_UNAVAILABLE = 2` at line 93,
//! compared with a 0-based attempt index at lines 1287-1306).
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use rs_matter_controller::controller::CommissionedNode;
use rs_matter_controller::domain::{Discriminator, Passcode};
use rs_matter_controller::onboarding::OnboardingPayload;
use rs_matter_controller::rs_matter::tlv::TlvValue;
use rs_matter_controller::subscription::{DecodedAttrReport, NodeConnectivity, OwnedTlv};
use rs_matter_controller::virtual_net::{VirtualCommissionableDevice, VirtualFabricNetwork};
use rs_matter_ws_client::{
    ApiCommand, EventMessage, EventName, INTERVIEW_VERSION, MIN_SUPPORTED_SCHEMA_VERSION,
    MatterNodeData, MatterWsClient, SCHEMA_VERSION, ServerErrorCode, ServerInfoMessage,
    SuccessResultMessage, TEST_NODE_START, WsClientError, WsResultMessage,
};
use rs_matter_ws_controller::handler::next_node_availability;
use rs_matter_ws_controller::session::{SessionError, WebSocketSession};
use serde_json::json;
use tokio::sync::broadcast;

use support::{
    CommissionableDeviceBuilder, LocalMatterServer, ScopedScratchDir, SealKey,
    prepare_scratch_storage,
};

/// The migrated golden-storage node that the tests make unreachable.
const NODE_5: u64 = 5;
/// The migrated golden-storage node that stays reachable throughout.
const NODE_6: u64 = 6;

/// How long a test waits for an expected `node_updated`.
const EVENT_TIMEOUT: Duration = Duration::from_secs(5);
/// How long a test waits to be sure that no `node_updated` follows.
const QUIET_WINDOW: Duration = Duration::from_millis(600);

/// Passcode of every Commissionable Node the tests add.
const PASSCODE: u32 = 20_202_021;

async fn start_golden_storage_server(prefix: &str) -> (ScopedScratchDir, LocalMatterServer) {
    let scratch = ScopedScratchDir::new(prefix);
    let storage_dir = prepare_scratch_storage(scratch.path(), SealKey::CommittedRaw);
    let running =
        LocalMatterServer::start(&storage_dir, Arc::new(VirtualFabricNetwork::new())).await;
    (scratch, running)
}

async fn commissioned_node(running: &LocalMatterServer, node_id: u64) -> CommissionedNode {
    running
        .server
        .controller()
        .node(node_id)
        .await
        .unwrap_or_else(|e| panic!("CommissionedNode {node_id}: {e}"))
}

/// The `available` value of every `node_updated` for `node_id` that arrives within `window`.
async fn node_updated_availability_within(
    events: &mut broadcast::Receiver<EventMessage>,
    node_id: u64,
    window: Duration,
) -> Vec<bool> {
    let deadline = tokio::time::Instant::now() + window;
    let mut seen = Vec::new();
    while let Ok(received) = tokio::time::timeout_at(deadline, events.recv()).await {
        let event = received.expect("event stream");
        if event.event == EventName::NodeUpdated && event.data["node_id"] == json!(node_id) {
            seen.push(
                event.data["available"]
                    .as_bool()
                    .expect("node_updated carries a boolean `available`"),
            );
        }
    }
    seen
}

/// The `available` value of the next `node_updated` for `node_id`.
async fn next_node_updated_availability(
    events: &mut broadcast::Receiver<EventMessage>,
    node_id: u64,
) -> bool {
    let deadline = tokio::time::Instant::now() + EVENT_TIMEOUT;
    loop {
        let event = tokio::time::timeout_at(deadline, events.recv())
            .await
            .unwrap_or_else(|_| {
                panic!("no node_updated for node {node_id} within {EVENT_TIMEOUT:?}")
            })
            .expect("event stream");
        if event.event == EventName::NodeUpdated && event.data["node_id"] == json!(node_id) {
            return event.data["available"]
                .as_bool()
                .expect("node_updated carries a boolean `available`");
        }
    }
}

async fn served_availability(client: &MatterWsClient, node_id: u64) -> bool {
    let node = client
        .send_command(ApiCommand::GetNode, Some(json!({ "node_id": node_id })))
        .await
        .expect("get_node");
    node["available"]
        .as_bool()
        .expect("get_node serves a boolean `available`")
}

async fn only_available_node_ids(client: &MatterWsClient) -> Vec<u64> {
    let nodes = client
        .send_command(
            ApiCommand::GetNodes,
            Some(json!({ "only_available": true })),
        )
        .await
        .expect("get_nodes");
    let mut node_ids: Vec<u64> = nodes
        .as_array()
        .expect("get_nodes serves an array")
        .iter()
        .map(|node| node["node_id"].as_u64().expect("node_id"))
        .collect();
    node_ids.sort_unstable();
    node_ids
}

/// Three liveness timeouts in a row: the third resubscription attempt makes a node unavailable.
async fn miss_three_reports(node: &CommissionedNode) {
    for _ in 0..3 {
        node.trigger_liveness_watchdog()
            .await
            .expect("trigger_liveness_watchdog");
    }
}

/// Add a device that answers for golden node 5 on the Fabric of the running server.
fn add_device_for_node_5(running: &LocalMatterServer) {
    let compressed_fabric_id = running
        .server
        .controller()
        .identity()
        .compressed_fabric_id();
    CommissionableDeviceBuilder::new("golden-node-5", 3001, 0x8001)
        .ip_address("192.168.77.5:5540")
        .customize_device(|device| {
            device.pre_commission_for_fabric(compressed_fabric_id, NODE_5);
            device
        })
        .add_to(&running.vnet);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn migrated_node_turns_unavailable_from_the_third_failed_reconnect_and_ota_refuses_it() {
    let (_scratch, running) = start_golden_storage_server("a30-third-reconnect").await;
    let mut events = running.client.subscribe_events();
    let nodes = running
        .client
        .start_listening()
        .await
        .expect("start_listening");
    // Precondition at matter-rs@d7d3ae3: `build()` connected both migrated nodes (ticket 30, U1).
    for node in &nodes {
        assert!(node.available, "node {} starts available", node.node_id);
    }
    let node_5 = commissioned_node(&running, NODE_5).await;

    for attempt in 1..=2 {
        node_5
            .trigger_liveness_watchdog()
            .await
            .expect("trigger_liveness_watchdog");
        assert_eq!(
            node_updated_availability_within(&mut events, NODE_5, QUIET_WINDOW).await,
            Vec::<bool>::new(),
            "reconnect attempt {attempt} keeps node 5 available without a node_updated"
        );
        assert!(served_availability(&running.client, NODE_5).await);
    }

    node_5
        .trigger_liveness_watchdog()
        .await
        .expect("trigger_liveness_watchdog");
    assert!(!next_node_updated_availability(&mut events, NODE_5).await);
    assert_eq!(
        node_updated_availability_within(&mut events, NODE_5, QUIET_WINDOW).await,
        Vec::<bool>::new(),
        "exactly one node_updated announces the change"
    );

    assert!(!served_availability(&running.client, NODE_5).await);
    assert!(served_availability(&running.client, NODE_6).await);
    assert_eq!(only_available_node_ids(&running.client).await, vec![NODE_6]);
    let icd_state = running
        .client
        .send_command(ApiCommand::GetIcdState, Some(json!({ "node_id": NODE_5 })))
        .await
        .expect("get_icd_state");
    assert_eq!(icd_state["available"], json!(false));

    let refused = running
        .client
        .send_command(
            ApiCommand::UpdateNode,
            Some(json!({ "node_id": NODE_5, "software_version": 2 })),
        )
        .await
        .expect_err("update_node refuses an unavailable node");
    let WsClientError::ServerError(refusal) = refused else {
        panic!("expected a server error, got {refused:?}");
    };
    assert_eq!(refusal.error_code, ServerErrorCode::UpdateError);
    assert_eq!(refusal.details.as_deref(), Some("Node 5 is not connected"));

    running.server.stop().await.expect("stop MatterServer");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn migrated_node_is_available_again_only_once_resubscribed_also_after_a_partition() {
    let (_scratch, running) = start_golden_storage_server("a30-resubscribe").await;
    let mut events = running.client.subscribe_events();
    running
        .client
        .start_listening()
        .await
        .expect("start_listening");
    let node_5 = commissioned_node(&running, NODE_5).await;

    miss_three_reports(&node_5).await;
    assert!(!next_node_updated_availability(&mut events, NODE_5).await);

    // No device answers for node 5 yet, so it cannot be resolved.
    assert!(node_5.resubscribe_with_backoff().await.is_err());
    assert_eq!(
        node_updated_availability_within(&mut events, NODE_5, QUIET_WINDOW).await,
        Vec::<bool>::new()
    );
    assert!(!served_availability(&running.client, NODE_5).await);

    add_device_for_node_5(&running);
    node_5
        .resubscribe_with_backoff()
        .await
        .expect("resubscribe once a device answers");
    assert!(next_node_updated_availability(&mut events, NODE_5).await);
    assert_eq!(
        node_updated_availability_within(&mut events, NODE_5, QUIET_WINDOW).await,
        Vec::<bool>::new(),
        "exactly one node_updated announces the change"
    );
    assert_eq!(
        only_available_node_ids(&running.client).await,
        vec![NODE_5, NODE_6]
    );

    running.vnet.inject_partition(NODE_5);
    miss_three_reports(&node_5).await;
    assert!(!next_node_updated_availability(&mut events, NODE_5).await);
    assert!(node_5.resubscribe_with_backoff().await.is_err());
    assert!(!served_availability(&running.client, NODE_5).await);

    running.vnet.heal_partition(NODE_5);
    node_5
        .resubscribe_with_backoff()
        .await
        .expect("resubscribe once the partition heals");
    assert!(next_node_updated_availability(&mut events, NODE_5).await);
    assert_eq!(
        node_updated_availability_within(&mut events, NODE_5, QUIET_WINDOW).await,
        Vec::<bool>::new()
    );
    assert!(served_availability(&running.client, NODE_5).await);

    running.server.stop().await.expect("stop MatterServer");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sleeping_lit_icd_stays_available_and_is_reported_not_awake() {
    let (_scratch, running) = start_golden_storage_server("a30-lit-icd").await;
    let mut events = running.client.subscribe_events();
    running
        .client
        .start_listening()
        .await
        .expect("start_listening");

    let passcode = Passcode::try_new(PASSCODE).expect("passcode");
    let device = VirtualCommissionableDevice::new_with_valid_attestation(
        "lit-icd", 3500, passcode, 0xFFF1, 0x8002,
    )
    .with_ip_address("192.168.77.20:5540".parse().expect("address"))
    .with_icd_support(true);
    running.vnet.add_device(device);
    let qr_code = OnboardingPayload::from_raw(
        passcode,
        Discriminator::try_long(3500).expect("discriminator"),
    )
    .with_vendor_product(0xFFF1, 0x8002)
    .encode_qr()
    .expect("QR Onboarding Payload");
    let commissioned = running
        .client
        .send_command(
            ApiCommand::CommissionWithCode,
            Some(json!({ "code": qr_code, "network_only": true })),
        )
        .await
        .expect("commission the LIT ICD");
    assert_eq!(commissioned["available"], json!(true));
    let icd_node_id = commissioned["node_id"].as_u64().expect("node_id");
    let icd_node = commissioned_node(&running, icd_node_id).await;

    icd_node
        .trigger_liveness_watchdog()
        .await
        .expect("trigger_liveness_watchdog");
    assert_eq!(
        node_updated_availability_within(&mut events, icd_node_id, QUIET_WINDOW).await,
        Vec::<bool>::new(),
        "a LIT ICD between check-ins stays available"
    );
    assert!(served_availability(&running.client, icd_node_id).await);
    let icd_state = running
        .client
        .send_command(
            ApiCommand::GetIcdState,
            Some(json!({ "node_id": icd_node_id })),
        )
        .await
        .expect("get_icd_state");
    assert_eq!(icd_state["available"], json!(true));
    assert_eq!(icd_state["awake"], json!(false));

    running.server.stop().await.expect("stop MatterServer");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn resync_icd_on_an_available_node_sends_no_node_updated() {
    let (_scratch, running) = start_golden_storage_server("a30-resync").await;
    let mut events = running.client.subscribe_events();
    running
        .client
        .start_listening()
        .await
        .expect("start_listening");

    // `resync_icd` re-runs `start_subscription`: `Connecting`, then `Connected` again.
    running
        .client
        .send_command(ApiCommand::ResyncIcd, Some(json!({ "node_id": NODE_5 })))
        .await
        .expect("resync_icd");
    assert_eq!(
        node_updated_availability_within(&mut events, NODE_5, QUIET_WINDOW).await,
        Vec::<bool>::new()
    );
    assert!(served_availability(&running.client, NODE_5).await);

    running.server.stop().await.expect("stop MatterServer");
}

/// Apply, as node 5's Node Subscription would, the reports of a bridge that adds endpoint 2: the
/// root PartsList `[1, 2]` and an On/Off attribute of endpoint 2 (ticket 43).
async fn add_endpoint_2_to_node_5(running: &LocalMatterServer) {
    const DESCRIPTOR: u32 = 0x001D;
    const PARTS_LIST: u32 = 0x0003;
    const ON_OFF: u32 = 0x0006;
    const ON_OFF_ATTRIBUTE: u32 = 0x0000;
    let cache = running.server.controller().attribute_cache();
    for (endpoint_id, cluster_id, attr_id, value_tlv) in [
        (
            0,
            DESCRIPTOR,
            PARTS_LIST,
            OwnedTlv::from_u16_list(&[1, 2]).expect("PartsList TLV"),
        ),
        (
            2,
            ON_OFF,
            ON_OFF_ATTRIBUTE,
            OwnedTlv::from_tlv_value(&TlvValue::Bool(true)).expect("OnOff TLV"),
        ),
    ] {
        cache
            .apply_attribute_report(
                NODE_5,
                DecodedAttrReport {
                    endpoint_id,
                    cluster_id,
                    attr_id,
                    data_version: 2_000,
                    value_tlv,
                },
                None,
            )
            .await
            .expect("apply_attribute_report");
    }
}

/// Wait for the `attribute_updated` of `path` of `node_id`, skipping every other event.
async fn wait_for_attribute_updated(
    events: &mut broadcast::Receiver<EventMessage>,
    node_id: u64,
    path: &str,
) {
    let deadline = tokio::time::Instant::now() + EVENT_TIMEOUT;
    loop {
        let event = tokio::time::timeout_at(deadline, events.recv())
            .await
            .unwrap_or_else(|_| panic!("no attribute_updated of {path} within {EVENT_TIMEOUT:?}"))
            .expect("event stream");
        if event.event == EventName::AttributeUpdated
            && event.data[0] == json!(node_id)
            && event.data[1] == json!(path)
        {
            return;
        }
    }
}

/// The `node_updated`, `endpoint_added`, and `endpoint_removed` events of `node_id` that arrive
/// within `window`.
async fn node_structure_events_within(
    events: &mut broadcast::Receiver<EventMessage>,
    node_id: u64,
    window: Duration,
) -> Vec<EventMessage> {
    let deadline = tokio::time::Instant::now() + window;
    let mut seen = Vec::new();
    while let Ok(received) = tokio::time::timeout_at(deadline, events.recv()).await {
        let event = received.expect("event stream");
        let structure_event = matches!(
            event.event,
            EventName::NodeUpdated | EventName::EndpointAdded | EventName::EndpointRemoved
        );
        if structure_event && event.data["node_id"] == json!(node_id) {
            seen.push(event);
        }
    }
    seen
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_debounced_node_updated_never_delivers_an_older_available_after_a_newer_one() {
    let (_scratch, running) = start_golden_storage_server("a30-debounce-order").await;
    let mut events = running.client.subscribe_events();
    running
        .client
        .start_listening()
        .await
        .expect("start_listening");
    let node_5 = commissioned_node(&running, NODE_5).await;
    let handler = running.server.ws_controller();

    // Reports that add endpoint 2 mark node 5 for a debounced node_updated while it is still
    // available (ticket 43), and a mark at the far end of the handler's clock defers it to its
    // 10 s ceiling, so that only the flush below sends it...
    assert!(served_availability(&running.client, NODE_5).await);
    add_endpoint_2_to_node_5(&running).await;
    wait_for_attribute_updated(&mut events, NODE_5, "2/6/0").await;
    handler.schedule_node_updated_at(NODE_5, u64::MAX / 2);

    // ...it is still pending when node 5 becomes unavailable...
    miss_three_reports(&node_5).await;
    assert!(!next_node_updated_availability(&mut events, NODE_5).await);
    assert_eq!(handler.diagnostic_snapshot().pending_node_updated_count, 1);

    // ...and goes out afterwards with the newer `available`, ahead of `endpoint_added`.
    assert_eq!(handler.flush_due_node_updates_at(u64::MAX).await, 1);
    let sent = node_structure_events_within(&mut events, NODE_5, QUIET_WINDOW).await;
    assert_eq!(sent.len(), 2, "{sent:?}");
    assert_eq!(sent[0].event, EventName::NodeUpdated);
    assert_eq!(
        sent[0].data["available"],
        json!(false),
        "the flushed node_updated carries the newer `available`"
    );
    assert_eq!(sent[0].data["attributes"]["2/6/0"], json!(true));
    assert_eq!(sent[1].event, EventName::EndpointAdded);
    assert_eq!(sent[1].data, json!({ "node_id": NODE_5, "endpoint_id": 2 }));

    running.server.stop().await.expect("stop MatterServer");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn removing_a_watched_node_announces_nothing_more_for_it() {
    let (_scratch, running) = start_golden_storage_server("a30-remove").await;
    let mut events = running.client.subscribe_events();
    running
        .client
        .start_listening()
        .await
        .expect("start_listening");

    running
        .client
        .send_command(ApiCommand::RemoveNode, Some(json!({ "node_id": NODE_6 })))
        .await
        .expect("remove_node");
    let deadline = tokio::time::Instant::now() + EVENT_TIMEOUT;
    loop {
        let event = tokio::time::timeout_at(deadline, events.recv())
            .await
            .expect("node_removed within the timeout")
            .expect("event stream");
        assert!(
            !(event.event == EventName::NodeUpdated && event.data["node_id"] == json!(NODE_6)),
            "no node_updated for a node being removed"
        );
        if event.event == EventName::NodeRemoved && event.data == json!(NODE_6) {
            break;
        }
    }
    assert_eq!(
        node_updated_availability_within(&mut events, NODE_6, QUIET_WINDOW).await,
        Vec::<bool>::new()
    );
    assert_eq!(only_available_node_ids(&running.client).await, vec![NODE_5]);

    running.server.stop().await.expect("stop MatterServer");
}

// ------------------------------------------------------------------------------------------------
// The transition rule, and the ordering guarantee of `WebSocketSession`, without a Matter Server.
// ------------------------------------------------------------------------------------------------

fn reconnecting(attempt: u32) -> NodeConnectivity {
    NodeConnectivity::Reconnecting {
        attempt,
        last_error: "liveness timeout".to_string(),
    }
}

#[test]
fn next_node_availability_applies_python_matter_server_rules_to_node_connectivity() {
    let connected = NodeConnectivity::Connected {
        subscription_id: 1,
        max_interval_secs: 60,
    };
    let sleeping = NodeConnectivity::SleepingIcd {
        last_check_in_counter: 0,
    };
    // `(previous, connectivity, expected)`; line numbers of `device_controller.py` at `8dd49d5`.
    let rows = [
        // Every node starts unavailable until its subscription is set up (line 219).
        (false, NodeConnectivity::Disconnected, false),
        (false, NodeConnectivity::Connecting, false),
        // The subscription is set up (lines 1373 and 1387).
        (false, connected.clone(), true),
        // A LIT ICD between check-ins is reachable by design (ticket 30, decision 1).
        (false, sleeping.clone(), true),
        (true, sleeping, true),
        // Resubscription attempts 1 and 2 change nothing, the third marks the node unavailable
        // (`NODE_RESUBSCRIBE_ATTEMPTS_UNAVAILABLE = 2` at line 93, 0-based index at 1287-1306).
        (true, reconnecting(1), true),
        (true, reconnecting(2), true),
        (true, reconnecting(3), false),
        (true, reconnecting(4), false),
        (false, reconnecting(1), false),
        (false, reconnecting(2), false),
        // Re-establishing changes nothing; success makes the node available (lines 1317-1328).
        (true, NodeConnectivity::Connecting, true),
        (false, connected, true),
        // Without a Node Subscription the node is unavailable (lines 1697-1710).
        (true, NodeConnectivity::Disconnected, false),
    ];
    for (previous, connectivity, expected) in rows {
        assert_eq!(
            next_node_availability(previous, &connectivity),
            expected,
            "previous {previous}, {connectivity:?}"
        );
    }
}

fn server_info() -> ServerInfoMessage {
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

fn session(outbox_capacity: usize, listening: bool) -> WebSocketSession {
    let session = WebSocketSession::with_config(
        "a30-ordering",
        "loopback",
        &server_info(),
        outbox_capacity,
        Arc::new(|| 1_000),
    )
    .expect("WebSocketSession");
    assert!(session.try_recv_text().is_some(), "greeting");
    session.set_listening_started(listening);
    session
}

fn node_data(node_id: u64, available: bool) -> MatterNodeData {
    MatterNodeData {
        node_id,
        date_commissioned: "2024-03-10T12:00:00.000000".to_string(),
        last_interview: "2024-06-15T15:30:00.000000".to_string(),
        interview_version: INTERVIEW_VERSION,
        available,
        is_bridge: false,
        attributes: BTreeMap::from([("1/6/0".to_string(), json!(true))]),
        attribute_subscriptions: Vec::new(),
        matter_version: None,
        endpoint_parents: None,
    }
}

fn node_updated(node_id: u64, available: bool) -> EventMessage {
    EventMessage::node_updated(&node_data(node_id, available)).expect("node_updated")
}

fn endpoint_added(node_id: u64) -> EventMessage {
    EventMessage::try_new(
        EventName::EndpointAdded,
        json!({ "node_id": node_id, "endpoint_id": 1 }),
    )
    .expect("endpoint_added")
}

/// A `start_listening` or `get_nodes` result built from `nodes`.
fn nodes_result(nodes: &[MatterNodeData]) -> WsResultMessage {
    WsResultMessage::Success(SuccessResultMessage {
        message_id: "a30".to_string(),
        result: serde_json::to_value(nodes).expect("MatterNodeData JSON"),
    })
}

fn collect_availability(value: &serde_json::Value, node_id: u64, seen: &mut Vec<bool>) {
    match value {
        serde_json::Value::Array(items) => {
            for item in items {
                collect_availability(item, node_id, seen);
            }
        }
        serde_json::Value::Object(fields) if fields.get("node_id") == Some(&json!(node_id)) => {
            if let Some(available) = fields.get("available").and_then(serde_json::Value::as_bool) {
                seen.push(available);
            }
        }
        _ => {}
    }
}

/// The `available` of `node_id` in every frame the client receives now, in order.
fn received_availability(session: &WebSocketSession, node_id: u64) -> Vec<bool> {
    let mut seen = Vec::new();
    for text in session.drain_outbound_texts() {
        let frame: serde_json::Value = serde_json::from_str(&text).expect("JSON frame");
        if let Some(payload) = frame.get("data").or_else(|| frame.get("result")) {
            collect_availability(payload, node_id, &mut seen);
        }
    }
    seen
}

#[test]
fn session_sends_the_announced_available_through_debounce_coalescing_and_results() {
    // Direct mode: a debounced snapshot that reaches the session after an announcement carries
    // the announced value, and so does a later node_updated built from an older snapshot. The
    // handler's debounce builds its node_updated when it falls due and delivers it like any
    // producer (ticket 43), so it can still carry a value older than an announcement made
    // meanwhile.
    let session = session(64, true);
    session.deliver_event(&node_updated(NODE_5, true)).unwrap();
    let debounced = node_updated(NODE_5, true);
    session
        .deliver_availability_announcement(&node_updated(NODE_5, false))
        .unwrap();
    session.deliver_event(&debounced).unwrap();
    session.deliver_event(&node_updated(NODE_5, true)).unwrap();
    assert_eq!(
        received_availability(&session, NODE_5),
        vec![true, false, false, false]
    );

    // Queued mode: the announcement coalesces over a queued node_updated, an older debounced
    // snapshot coalesces over it and is pinned ahead of `endpoint_added`, and a result built from
    // an older snapshot overtakes the queue. Every frame carries the announced value.
    session.enter_queued_mode();
    session.deliver_event(&node_updated(NODE_5, false)).unwrap();
    session
        .deliver_availability_announcement(&node_updated(NODE_5, true))
        .unwrap();
    session.deliver_event(&node_updated(NODE_5, false)).unwrap();
    session.deliver_event(&endpoint_added(NODE_5)).unwrap();
    session
        .send_result_message(&nodes_result(&[
            node_data(NODE_5, false),
            node_data(NODE_6, true),
        ]))
        .unwrap();
    session.resume_direct_mode();
    assert_eq!(received_availability(&session, NODE_5), vec![true, true]);

    // A queued node_added built before an announcement goes out with the announced value.
    session.enter_queued_mode();
    session
        .deliver_event(&EventMessage::node_added(&node_data(NODE_5, true)).unwrap())
        .unwrap();
    session
        .deliver_availability_announcement(&node_updated(NODE_5, false))
        .unwrap();
    session
        .send_result_message(&nodes_result(&[node_data(NODE_5, true)]))
        .unwrap();
    session.resume_direct_mode();
    assert_eq!(
        received_availability(&session, NODE_5),
        vec![false, false, false]
    );
}

#[test]
fn session_holds_announcements_until_listening_and_aligns_the_start_listening_result() {
    let session = session(64, false);
    assert!(!session.deliver_event(&node_updated(NODE_5, true)).unwrap());
    assert!(
        !session
            .deliver_availability_announcement(&node_updated(NODE_5, false))
            .unwrap()
    );
    // The `start_listening` snapshot was built before the announcement.
    session
        .send_result_message(&nodes_result(&[
            node_data(NODE_5, true),
            node_data(NODE_6, true),
        ]))
        .unwrap();
    session.set_listening_started(true);
    assert_eq!(received_availability(&session, NODE_5), vec![false, false]);
}

#[test]
fn session_aligns_only_the_announced_commissioned_node() {
    let session = session(64, true);
    session
        .deliver_availability_announcement(&node_updated(NODE_5, false))
        .unwrap();
    let test_node = TEST_NODE_START;
    session
        .send_result_message(&nodes_result(&[
            node_data(NODE_5, true),
            node_data(NODE_6, true),
            node_data(test_node, false),
        ]))
        .unwrap();
    let frames = session.drain_outbound_texts();
    let result: serde_json::Value = serde_json::from_str(frames.last().unwrap()).unwrap();
    let served: Vec<(u64, bool)> = result["result"]
        .as_array()
        .unwrap()
        .iter()
        .map(|node| {
            (
                node["node_id"].as_u64().unwrap(),
                node["available"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        served,
        vec![(NODE_5, false), (NODE_6, true), (test_node, false)]
    );

    // A Test Node keeps the `available` of its dump, so it cannot be announced.
    let refused = session
        .deliver_availability_announcement(&node_updated(test_node, true))
        .expect_err("a Test Node is not announced");
    assert!(matches!(
        refused,
        SessionError::InvalidAvailabilityAnnouncement(_)
    ));
}

/// Deterministic xorshift64 generator for the interleaving test.
struct Interleaving(u64);

impl Interleaving {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn coin(&mut self) -> bool {
        self.next() & 1 == 1
    }
}

/// Check that `received` (the `available` values of one node, in receive order) can be read as a
/// non-decreasing walk over `announced` (the announced values in order, after `baseline`), where
/// the frame at position `i` cannot reflect an announcement made after `limits[i]` announcements.
/// An older `available` after a newer one has no such reading once announcements alternate.
fn readable_as_monotonic(baseline: bool, announced: &[bool], received: &[(bool, usize)]) -> bool {
    let value_at = |index: usize| {
        if index == 0 {
            baseline
        } else {
            announced[index - 1]
        }
    };
    let mut index = 0;
    for &(value, limit) in received {
        while value_at(index) != value {
            index += 1;
            if index > limit {
                return false;
            }
        }
    }
    true
}

#[test]
fn session_never_sends_an_older_available_after_a_newer_one_under_random_interleavings() {
    for seed in [
        0x5eed_0001_u64,
        0x0a30_a30a,
        0xdead_beef_cafe,
        0x1234_5678_9abc_def1,
    ] {
        let mut rng = Interleaving(seed);
        let session = session(1024, true);
        // First contact records the baseline.
        session.deliver_event(&node_updated(NODE_5, true)).unwrap();
        let baseline = true;
        let mut truth = baseline;
        let mut announced: Vec<bool> = Vec::new();
        let mut received: Vec<(bool, usize)> = Vec::new();
        let mut node_added_count = 0;

        for _ in 0..2_000 {
            match rng.next() % 10 {
                0 | 1 => {
                    truth = !truth;
                    announced.push(truth);
                    session
                        .deliver_availability_announcement(&node_updated(NODE_5, truth))
                        .unwrap();
                }
                2 | 3 => {
                    // A node_updated from any producer, such as one that the handler's debounce
                    // built from an older snapshot and delivers when it falls due (ticket 43).
                    let stale = rng.coin();
                    session.deliver_event(&node_updated(NODE_5, stale)).unwrap();
                }
                4 => {
                    // The pinning of a queued node_updated that `endpoint_added` triggers.
                    session.flush_node_updated_for(NODE_5).unwrap();
                }
                5 => {
                    session.deliver_event(&endpoint_added(NODE_5)).unwrap();
                }
                6 => {
                    let stale = rng.coin();
                    session
                        .send_result_message(&nodes_result(&[
                            node_data(NODE_5, stale),
                            node_data(NODE_6, true),
                        ]))
                        .unwrap();
                }
                7 if node_added_count < 32 => {
                    node_added_count += 1;
                    let stale = rng.coin();
                    session
                        .deliver_event(
                            &EventMessage::node_added(&node_data(NODE_5, stale)).unwrap(),
                        )
                        .unwrap();
                }
                8 => {
                    if rng.coin() {
                        session.enter_queued_mode();
                    } else {
                        session.resume_direct_mode();
                    }
                }
                _ => {
                    for value in received_availability(&session, NODE_5) {
                        received.push((value, announced.len()));
                    }
                }
            }
        }
        session.resume_direct_mode();
        for value in received_availability(&session, NODE_5) {
            received.push((value, announced.len()));
        }

        assert!(
            readable_as_monotonic(baseline, &announced, &received),
            "seed {seed:#x}: an older `available` followed a newer one"
        );
        assert_eq!(
            received.last().map(|&(value, _)| value),
            Some(truth),
            "seed {seed:#x}: the client converges on the latest announcement"
        );
    }
}

// ------------------------------------------------------------------------------------------------
// A change whose `node_updated` cannot be built, and `IcdStateData` replies (review remediation).
// ------------------------------------------------------------------------------------------------

/// A missed report driven on the Node Subscription itself, which, unlike
/// `trigger_liveness_watchdog()`, does not read the node's stored record.
async fn miss_report_without_stored_record(node: &CommissionedNode) {
    let subscription = node.node_subscription();
    let mut subscription = subscription.lock().await;
    let overdue = subscription.liveness_timeout() + Duration::from_millis(1);
    subscription
        .check_liveness_timeout(overdue)
        .await
        .expect("check_liveness_timeout")
        .expect("the liveness timeout expired");
}

// A current-thread runtime runs the connectivity watcher on the test's thread, where the
// `EventCapture` records its warning.
#[tokio::test]
async fn a_change_whose_node_updated_cannot_be_built_is_logged_and_still_reaches_later_frames() {
    let capture = support::EventCapture::default();
    let _capturing = capture.install();
    let (_scratch, running) = start_golden_storage_server("a30-unbuildable").await;
    let mut events = running.client.subscribe_events();
    running
        .client
        .start_listening()
        .await
        .expect("start_listening");
    let node_5 = commissioned_node(&running, NODE_5).await;
    let handler = running.server.ws_controller();
    let built_before = handler
        .build_commissioned_node_data(NODE_5)
        .await
        .expect("node 5 MatterNodeData");
    assert!(built_before.available);

    // Two missed reports keep node 5 available. Then its stored record goes, so the `node_updated`
    // that would announce the third cannot be built.
    for _ in 0..2 {
        node_5
            .trigger_liveness_watchdog()
            .await
            .expect("trigger_liveness_watchdog");
    }
    running
        .server
        .controller()
        .store()
        .remove_node(NODE_5)
        .await
        .expect("remove the stored record of node 5");
    miss_report_without_stored_record(&node_5).await;
    assert_eq!(
        node_updated_availability_within(&mut events, NODE_5, QUIET_WINDOW).await,
        Vec::<bool>::new(),
        "no node_updated without the MatterNodeData of node 5"
    );
    let warnings: Vec<support::CapturedEvent> = capture
        .take()
        .into_iter()
        .filter(|event| {
            event.level == tracing::Level::WARN
                && event.target == "rs_matter_ws_controller::node_availability"
        })
        .collect();
    assert_eq!(warnings.len(), 1, "one warning: {warnings:?}");
    assert_eq!(warnings[0].field("node_id"), "5");
    assert_eq!(warnings[0].field("error"), "Node 5 does not exist");

    // A frame built before the change goes out with the newer `available`.
    handler.broadcast_event(&EventMessage::node_updated(&built_before).expect("node_updated"));
    assert_eq!(
        node_updated_availability_within(&mut events, NODE_5, QUIET_WINDOW).await,
        vec![false],
        "the session records the change although nothing announced it"
    );

    running.server.stop().await.expect("stop MatterServer");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_icd_state_reply_carries_the_available_last_announced_to_its_session() {
    let (_scratch, running) = start_golden_storage_server("a30-icd-reply").await;
    // The session has recorded an announcement that the handler's reply, computed from the value
    // it kept before, has not caught up with: a reply racing an announcement.
    let session = Arc::new(session(64, true));
    session
        .deliver_availability_announcement(&node_updated(NODE_5, false))
        .unwrap();
    assert_eq!(received_availability(&session, NODE_5), vec![false]);
    let get_icd_state = rs_matter_ws_client::CommandMessage::try_new(
        "icd",
        ApiCommand::GetIcdState,
        Some(json!({ "node_id": NODE_5 })),
    )
    .expect("get_icd_state CommandMessage");
    let reply = running
        .server
        .ws_controller()
        .handle_command(&session, get_icd_state)
        .await
        .expect("get_icd_state");
    let WsResultMessage::Success(computed) = reply else {
        panic!("get_icd_state failed: {reply:?}");
    };
    assert_eq!(computed.result["available"], json!(true));

    let frames = session.drain_outbound_texts();
    let sent: serde_json::Value =
        serde_json::from_str(frames.last().expect("the reply frame")).expect("JSON frame");
    assert_eq!(sent["message_id"], json!("icd"));
    assert_eq!(
        sent["result"]["available"],
        json!(false),
        "the reply carries the announced value"
    );

    running.server.stop().await.expect("stop MatterServer");
}
