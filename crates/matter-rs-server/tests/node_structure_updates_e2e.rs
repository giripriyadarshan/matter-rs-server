//! A Commissioned Node's structure and BasicInformation changes reach every WebSocket Session as
//! one debounced `node_updated`, `endpoint_added` follows it, `endpoint_removed` goes out at
//! once, and a `node_updated` that the handler sends at once takes over the pending one (ticket
//! 43, ADR-0002 Architectural Guardrail 3).
//!
//! The rules come from matterjs-server (`matter-js/matterjs-server@0bd06f2`):
//! `packages/ws-controller/src/controller/applyAttributeChange.ts` (lines 18-46) names the
//! attributes whose change needs a whole `node_updated`, and `ControllerCommandHandler.ts`
//! (lines 179-183) sets the 2 s debounce and its 10 s maximum deferral. The rule tests run them
//! over an explicit clock. The end-to-end tests commission a `VirtualCommissionableDevice` through
//! `MatterServer` + `MatterWsClient` + `VirtualFabricNetwork` and feed reports through
//! `CommissionedNode::simulate_report_data`, the path on which a Node Subscription applies a
//! `ReportData` chunk, or `AttributeCache::apply_attribute_report`: at `matter-rs@438b937`
//! upstream delivers no subscription report outside tests. Every endpoint event comes from those
//! reports through the handler's debounce. The tests send due `node_updated` frames through the
//! handler's seam over an explicit `now`, `flush_due_node_updates_at(u64::MAX)`, except one test
//! that leaves them to the handler's 100 ms flush task, in real time.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use rs_matter_controller::rs_matter::tlv::TlvValue;
use rs_matter_controller::subscription::{DecodedAttrReport, OwnedTlv};
use rs_matter_controller::virtual_net::{VirtualCommissionableDevice, VirtualFabricNetwork};
use rs_matter_ws_client::{ApiCommand, AttributePath, EventMessage, EventName};
use rs_matter_ws_controller::NODE_UPDATED_DEBOUNCE_MS;
use rs_matter_ws_controller::handler::{
    NODE_UPDATED_FLUSH_INTERVAL_MS, NodeUpdatedDebounce, is_node_structure_attribute,
    next_node_updated_due_ms, retain_parts_list_endpoints,
};
use serde_json::json;
use tokio::sync::broadcast;
use tokio::time::Instant;

use support::{
    CommissionableDeviceBuilder, LocalMatterServer, ScopedScratchDir, SealKey,
    prepare_scratch_storage,
};

// Cluster and attribute IDs of the Matter core and application cluster specifications.
const BASIC_INFORMATION: u32 = 0x0028;
const BRIDGED_DEVICE_BASIC_INFORMATION: u32 = 0x0039;
const DESCRIPTOR: u32 = 0x001D;
const ON_OFF: u32 = 0x0006;
const IDENTIFY: u32 = 0x0003;
const GROUPS: u32 = 0x0004;
const DATA_MODEL_REVISION: u32 = 0x0000;
const NODE_LABEL: u32 = 0x0005;
const SOFTWARE_VERSION: u32 = 0x0009;
const SOFTWARE_VERSION_STRING: u32 = 0x000A;
const REACHABLE: u32 = 0x0011;
const DEVICE_TYPE_LIST: u32 = 0x0000;
const SERVER_LIST: u32 = 0x0001;
const CLIENT_LIST: u32 = 0x0002;
const PARTS_LIST: u32 = 0x0003;
const TAG_LIST: u32 = 0x0004;
const ON_OFF_ATTRIBUTE: u32 = 0x0000;
const GENERATED_COMMAND_LIST: u32 = 0xFFF8;
const ACCEPTED_COMMAND_LIST: u32 = 0xFFF9;
const EVENT_LIST: u32 = 0xFFFA;
const ATTRIBUTE_LIST: u32 = 0xFFFB;
const FEATURE_MAP: u32 = 0xFFFC;
const CLUSTER_REVISION: u32 = 0xFFFD;
/// The On/Off Light device type.
const ON_OFF_LIGHT: u64 = 0x0100;

/// The migrated golden-storage nodes.
const GOLDEN_NODE_5: u64 = 5;
const GOLDEN_NODE_6: u64 = 6;

/// How long a test waits for an expected event.
const EVENT_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a test waits to be sure that no further event follows.
const QUIET_WINDOW: Duration = Duration::from_millis(500);

// ------------------------------------------------------------------------------------------------
// The rules, over an explicit clock.
// ------------------------------------------------------------------------------------------------

#[test]
fn node_structure_attributes_follow_matterjs_server() {
    // Expected values from `describesNodeStructure` in matterjs-server's
    // `packages/ws-controller/src/controller/applyAttributeChange.ts` (lines 18-46 at `0bd06f2`).
    let table = [
        (BASIC_INFORMATION, DATA_MODEL_REVISION, true),
        (BASIC_INFORMATION, NODE_LABEL, false),
        (BASIC_INFORMATION, SOFTWARE_VERSION, true),
        (BASIC_INFORMATION, SOFTWARE_VERSION_STRING, true),
        (BASIC_INFORMATION, CLUSTER_REVISION, true),
        (BRIDGED_DEVICE_BASIC_INFORMATION, NODE_LABEL, false),
        (BRIDGED_DEVICE_BASIC_INFORMATION, REACHABLE, true),
        (DESCRIPTOR, DEVICE_TYPE_LIST, true),
        (DESCRIPTOR, SERVER_LIST, true),
        (DESCRIPTOR, CLIENT_LIST, true),
        (DESCRIPTOR, PARTS_LIST, true),
        (DESCRIPTOR, TAG_LIST, false),
        (DESCRIPTOR, FEATURE_MAP, true),
        (ON_OFF, ON_OFF_ATTRIBUTE, false),
        (ON_OFF, NODE_LABEL, false),
        (ON_OFF, GENERATED_COMMAND_LIST, false),
        (ON_OFF, ACCEPTED_COMMAND_LIST, true),
        (ON_OFF, EVENT_LIST, false),
        (ON_OFF, ATTRIBUTE_LIST, true),
        (ON_OFF, FEATURE_MAP, true),
        (ON_OFF, CLUSTER_REVISION, true),
    ];
    for (cluster_id, attribute_id, expected) in table {
        assert_eq!(
            is_node_structure_attribute(cluster_id, attribute_id),
            expected,
            "cluster {cluster_id:#06x}, attribute {attribute_id:#06x}"
        );
    }
}

#[test]
fn node_updated_falls_due_two_seconds_after_the_last_report_and_ten_seconds_after_the_first() {
    // A node first marked at 10_000 ms: 2000 ms after each report, but never after 20_000 ms.
    for (now_ms, due_at_ms) in [
        (10_000, 12_000),
        (11_500, 13_500),
        (17_999, 19_999),
        (18_000, 20_000),
        (30_000, 20_000),
    ] {
        assert_eq!(next_node_updated_due_ms(10_000, now_ms), due_at_ms);
    }
    assert_eq!(
        next_node_updated_due_ms(u64::MAX - 1, u64::MAX - 1),
        u64::MAX
    );

    // Several nodes: each falls due on its own, and they leave in ascending node order.
    let mut debounce = NodeUpdatedDebounce::new();
    assert!(debounce.mark(7, 1_000));
    assert!(debounce.mark(5, 1_500));
    assert!(!debounce.extend(9, 1_600), "node 9 has nothing pending");
    assert!(debounce.extend(7, 2_000));
    assert_eq!(debounce.due_at_ms(7), Some(4_000));
    assert_eq!(debounce.due_at_ms(5), Some(3_500));
    assert_eq!(debounce.pending_count(), 2);
    assert_eq!(debounce.take_due(3_499), Vec::<u64>::new());
    assert_eq!(debounce.take_due(4_000), vec![5, 7]);
    assert_eq!(debounce.pending_count(), 0);

    // `take` hands a pending node_updated to a node_updated that the handler sends at once, due
    // or not.
    assert!(debounce.mark(5, 5_000));
    assert!(debounce.take(5));
    assert!(!debounce.take(5));
    assert_eq!(debounce.pending_count(), 0);
}

#[test]
fn only_endpoint_0_and_the_endpoints_of_the_root_parts_list_are_served() {
    let mut attributes: rs_matter_ws_client::AttributesData = [
        "0/29/3",
        "0/40/9",
        "1/6/0",
        "2/6/0",
        "3/29/0",
        "12/6/0",
        // No valid endpoint: left for the `MatterNodeData` invariant to judge (ticket 41).
        "65535/6/0",
        "not-an-attribute-path",
    ]
    .into_iter()
    .map(|path| (path.to_string(), json!(true)))
    .collect();
    retain_parts_list_endpoints(&mut attributes, &[1, 12]);
    assert_eq!(
        attributes.keys().map(String::as_str).collect::<Vec<_>>(),
        [
            "0/29/3",
            "0/40/9",
            "1/6/0",
            "12/6/0",
            "65535/6/0",
            "not-an-attribute-path"
        ]
    );
    retain_parts_list_endpoints(&mut attributes, &[]);
    assert_eq!(
        attributes.keys().map(String::as_str).collect::<Vec<_>>(),
        ["0/29/3", "0/40/9", "65535/6/0", "not-an-attribute-path"]
    );
}

// ------------------------------------------------------------------------------------------------
// End to end, through `MatterServer` + `MatterWsClient` + `VirtualFabricNetwork`.
// ------------------------------------------------------------------------------------------------

/// Start a Matter Server on a scratch storage path, commission a `VirtualCommissionableDevice`
/// that `customize` changes, start listening, and return the server, the event stream, and the
/// Node ID.
async fn start_listening_to_a_commissioned_node(
    scratch: &ScopedScratchDir,
    customize: impl FnOnce(VirtualCommissionableDevice) -> VirtualCommissionableDevice,
) -> (LocalMatterServer, broadcast::Receiver<EventMessage>, u64) {
    let vnet = Arc::new(VirtualFabricNetwork::new());
    let (_, qr_code) = CommissionableDeviceBuilder::new("NODE-STRUCTURE-UPDATES", 3843, 0x8043)
        .ip_address("192.168.43.10:5540")
        .customize_device(customize)
        .add_to(&vnet);
    let running = LocalMatterServer::start(&scratch.path().join("storage"), vnet).await;
    let commissioned = running
        .client
        .send_command(
            ApiCommand::CommissionWithCode,
            Some(json!({ "code": qr_code, "network_only": true })),
        )
        .await
        .expect("commission_with_code");
    let node_id = commissioned["node_id"].as_u64().expect("node_id");
    let events = running.client.subscribe_events();
    running
        .client
        .start_listening()
        .await
        .expect("start_listening");
    (running, events, node_id)
}

fn tlv(value: &TlvValue) -> OwnedTlv {
    OwnedTlv::from_tlv_value(value).expect("report TLV")
}

fn utf8(text: &str) -> OwnedTlv {
    tlv(&TlvValue::Utf8(text.to_string()))
}

fn unsigned(value: u64) -> OwnedTlv {
    tlv(&TlvValue::Unsigned(value))
}

fn endpoint_list(endpoint_ids: &[u16]) -> OwnedTlv {
    OwnedTlv::from_u16_list(endpoint_ids).expect("PartsList TLV")
}

/// A DeviceTypeList that holds one On/Off Light of revision 1.
fn on_off_light_device_types() -> OwnedTlv {
    tlv(&TlvValue::List(vec![(
        None,
        TlvValue::Struct(vec![
            (0, TlvValue::Unsigned(ON_OFF_LIGHT)),
            (1, TlvValue::Unsigned(1)),
        ]),
    )]))
}

/// Apply one `ReportData` chunk of `records` (endpoint, cluster, attribute, value) to `node_id`,
/// as its Node Subscription applies a report, with `data_version` on every record.
async fn report(
    running: &LocalMatterServer,
    node_id: u64,
    data_version: u32,
    records: &[(u16, u32, u32, OwnedTlv)],
) {
    let node = running
        .server
        .controller()
        .node(node_id)
        .await
        .expect("CommissionedNode");
    let attributes = records
        .iter()
        .map(
            |(endpoint_id, cluster_id, attr_id, value_tlv)| DecodedAttrReport {
                endpoint_id: *endpoint_id,
                cluster_id: *cluster_id,
                attr_id: *attr_id,
                data_version,
                value_tlv: value_tlv.clone(),
            },
        )
        .collect();
    let outcome = node
        .simulate_report_data(attributes, Vec::new())
        .await
        .expect("simulate_report_data");
    assert_eq!(outcome.rejected_report_records, 0, "{outcome:?}");
    assert_eq!(outcome.skipped_by_data_version, 0, "{outcome:?}");
}

/// The node that `event` is about, if any.
fn event_node_id(event: &EventMessage) -> Option<u64> {
    match event.event {
        EventName::AttributeUpdated => event.data.get(0)?.as_u64(),
        EventName::NodeRemoved => event.data.as_u64(),
        _ => event.data.get("node_id")?.as_u64(),
    }
}

/// The next event about `node_id` that arrives before `deadline`, with its arrival time.
async fn next_node_event(
    events: &mut broadcast::Receiver<EventMessage>,
    node_id: u64,
    deadline: Instant,
) -> Option<(Instant, EventMessage)> {
    loop {
        let event = tokio::time::timeout_at(deadline, events.recv())
            .await
            .ok()?
            .expect("event stream");
        if event_node_id(&event) == Some(node_id) {
            return Some((Instant::now(), event));
        }
    }
}

/// Wait for the `attribute_updated` of `path` of `node_id`, skipping the node's other events, and
/// panic on a `node_updated` before it.
async fn wait_for_attribute_updated(
    events: &mut broadcast::Receiver<EventMessage>,
    node_id: u64,
    path: &str,
) {
    let deadline = Instant::now() + EVENT_TIMEOUT;
    loop {
        let (_, event) = next_node_event(events, node_id, deadline)
            .await
            .unwrap_or_else(|| panic!("no attribute_updated of {path} within {EVENT_TIMEOUT:?}"));
        assert_ne!(event.event, EventName::NodeUpdated, "{event:?}");
        if event.event == EventName::AttributeUpdated && event.data[1] == json!(path) {
            return;
        }
    }
}

/// The `node_updated` events about `node_id` that arrive before `deadline`.
async fn node_updated_until(
    events: &mut broadcast::Receiver<EventMessage>,
    node_id: u64,
    deadline: Instant,
) -> Vec<EventMessage> {
    let mut seen = Vec::new();
    while let Some((_, event)) = next_node_event(events, node_id, deadline).await {
        if event.event == EventName::NodeUpdated {
            seen.push(event);
        }
    }
    seen
}

/// The endpoints of the Attribute Path keys of `attributes`, a `MatterNodeData.attributes`.
fn endpoints(attributes: &serde_json::Value) -> BTreeSet<u16> {
    attributes
        .as_object()
        .expect("attributes")
        .keys()
        .filter_map(|key| AttributePath::parse(key).ok()?.endpoint_id())
        .collect()
}

/// The endpoints that `get_node` serves for `node_id`.
async fn served_endpoints(running: &LocalMatterServer, node_id: u64) -> BTreeSet<u16> {
    let node = running
        .client
        .send_command(ApiCommand::GetNode, Some(json!({ "node_id": node_id })))
        .await
        .expect("get_node");
    endpoints(&node["attributes"])
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_runtime_structure_change_sends_one_node_updated_after_two_seconds_and_endpoint_added_after_it()
 {
    let scratch = ScopedScratchDir::new("node-structure-runtime-change");
    let (running, mut events, node_id) =
        start_listening_to_a_commissioned_node(&scratch, |device| device).await;

    // A bridge adds endpoint 2 and reports a new SoftwareVersionString in one chunk.
    let reported_at = Instant::now();
    report(
        &running,
        node_id,
        1_000,
        &[
            (0, BASIC_INFORMATION, SOFTWARE_VERSION_STRING, utf8("2.0")),
            (0, DESCRIPTOR, PARTS_LIST, endpoint_list(&[1, 2])),
            (2, DESCRIPTOR, DEVICE_TYPE_LIST, on_off_light_device_types()),
            (
                2,
                DESCRIPTOR,
                SERVER_LIST,
                OwnedTlv::from_u32_list(&[IDENTIFY, GROUPS, ON_OFF, DESCRIPTOR])
                    .expect("ServerList TLV"),
            ),
            (2, ON_OFF, ON_OFF_ATTRIBUTE, tlv(&TlvValue::Bool(true))),
        ],
    )
    .await;

    // No test call flushes here: the handler's 100 ms task sends the node_updated when it falls
    // due. Every attribute_updated goes out at once, before it.
    let mut attribute_paths = Vec::new();
    let (node_updated_at, node_updated) = loop {
        let (at, event) = next_node_event(&mut events, node_id, reported_at + EVENT_TIMEOUT)
            .await
            .expect("a node_updated within 10 s of the report");
        match event.event {
            EventName::AttributeUpdated => attribute_paths.push(event.data[1].clone()),
            EventName::NodeUpdated => break (at, event),
            other => panic!("{other:?} before the node's node_updated: {event:?}"),
        }
    };
    for path in ["0/40/10", "0/29/3", "2/29/0", "2/29/1", "2/6/0"] {
        assert!(
            attribute_paths.contains(&json!(path)),
            "attribute_updated of {path} before the node_updated: {attribute_paths:?}"
        );
    }
    assert!(
        node_updated_at >= reported_at + Duration::from_millis(NODE_UPDATED_DEBOUNCE_MS),
        "the node_updated came {:?} after the report",
        node_updated_at - reported_at
    );

    // It is built when it falls due, so it carries the whole chunk.
    let attributes = &node_updated.data["attributes"];
    assert_eq!(attributes["0/40/10"], json!("2.0"));
    assert_eq!(attributes["0/29/3"], json!([1, 2]));
    assert_eq!(attributes["2/29/0"], json!([{ "0": ON_OFF_LIGHT, "1": 1 }]));
    assert_eq!(attributes["2/6/0"], json!(true));

    // `endpoint_added` is the node's next event, and nothing follows.
    let (_, endpoint_added) = next_node_event(&mut events, node_id, Instant::now() + EVENT_TIMEOUT)
        .await
        .expect("endpoint_added after the node_updated");
    assert_eq!(endpoint_added.event, EventName::EndpointAdded);
    assert_eq!(
        endpoint_added.data,
        json!({ "node_id": node_id, "endpoint_id": 2 })
    );
    assert!(
        next_node_event(&mut events, node_id, Instant::now() + QUIET_WINDOW)
            .await
            .is_none()
    );

    // The flush task ends with `MatterServer::stop()`: a node_updated due at once stays pending.
    running.server.stop().await.expect("stop MatterServer");
    let handler = running.server.ws_controller();
    handler.schedule_node_updated_at(node_id, 0);
    tokio::time::sleep(Duration::from_millis(5 * NODE_UPDATED_FLUSH_INTERVAL_MS)).await;
    assert_eq!(handler.diagnostic_snapshot().pending_node_updated_count, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unchanged_values_and_node_label_mark_nothing_and_a_removed_node_gets_no_node_updated() {
    let scratch = ScopedScratchDir::new("node-structure-unchanged-values");
    let (running, mut events, node_id) =
        start_listening_to_a_commissioned_node(&scratch, |device| device).await;
    let handler = running.server.ws_controller();

    // A new SoftwareVersion marks the node, and its node_updated carries it.
    report(
        &running,
        node_id,
        1_000,
        &[(0, BASIC_INFORMATION, SOFTWARE_VERSION, unsigned(2))],
    )
    .await;
    wait_for_attribute_updated(&mut events, node_id, "0/40/9").await;
    handler.flush_due_node_updates_at(u64::MAX).await;
    let updated = node_updated_until(&mut events, node_id, Instant::now() + QUIET_WINDOW).await;
    assert_eq!(updated.len(), 1, "{updated:?}");
    assert_eq!(updated[0].data["attributes"]["0/40/9"], json!(2));

    // A report that repeats it, and a NodeLabel change, mark nothing.
    report(
        &running,
        node_id,
        1_001,
        &[
            (0, BASIC_INFORMATION, SOFTWARE_VERSION, unsigned(2)),
            (0, BASIC_INFORMATION, NODE_LABEL, utf8("Kitchen")),
        ],
    )
    .await;
    wait_for_attribute_updated(&mut events, node_id, "0/40/5").await;
    assert_eq!(handler.diagnostic_snapshot().pending_node_updated_count, 0);
    assert_eq!(handler.flush_due_node_updates_at(u64::MAX).await, 0);
    assert_eq!(
        node_updated_until(&mut events, node_id, Instant::now() + QUIET_WINDOW).await,
        Vec::<EventMessage>::new()
    );

    // A node removed while its node_updated is pending gets none after `node_removed`.
    handler.schedule_node_updated_at(node_id, u64::MAX / 2);
    assert_eq!(handler.diagnostic_snapshot().pending_node_updated_count, 1);
    running
        .client
        .send_command(ApiCommand::RemoveNode, Some(json!({ "node_id": node_id })))
        .await
        .expect("remove_node");
    let deadline = Instant::now() + EVENT_TIMEOUT;
    loop {
        let (_, event) = next_node_event(&mut events, node_id, deadline)
            .await
            .expect("node_removed");
        assert_ne!(event.event, EventName::NodeUpdated, "{event:?}");
        if event.event == EventName::NodeRemoved {
            break;
        }
    }
    assert_eq!(handler.diagnostic_snapshot().pending_node_updated_count, 0);
    assert_eq!(handler.flush_due_node_updates_at(u64::MAX).await, 0);
    assert_eq!(
        node_updated_until(&mut events, node_id, Instant::now() + QUIET_WINDOW).await,
        Vec::<EventMessage>::new()
    );

    running.server.stop().await.expect("stop MatterServer");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_endpoint_leaving_the_parts_list_is_announced_at_once_and_no_longer_served() {
    let scratch = ScopedScratchDir::new("node-structure-endpoint-removed");
    // Endpoints 1 and 2 are in the device's Endpoint Tree, and its root PartsList record is
    // empty, so the Attribute Cache holds no root PartsList for it (upstream caches one only from
    // a non-empty record) and the serve-time rule changes nothing: all three endpoints are served.
    let (running, mut events, node_id) =
        start_listening_to_a_commissioned_node(&scratch, |mut device| {
            let mut endpoint_2 = device.endpoints[1].clone();
            endpoint_2.endpoint_id = 2;
            device.endpoints.push(endpoint_2);
            device.endpoints[0].parts_list.clear();
            device
        })
        .await;
    assert_eq!(
        served_endpoints(&running, node_id).await,
        BTreeSet::from([0, 1, 2])
    );

    // The root PartsList is reported: endpoint 2 is announced as removed at once, before the
    // report's own `attribute_updated` and before any node_updated...
    report(
        &running,
        node_id,
        1_000,
        &[(0, DESCRIPTOR, PARTS_LIST, endpoint_list(&[1]))],
    )
    .await;
    let deadline = Instant::now() + EVENT_TIMEOUT;
    let (_, removed) = next_node_event(&mut events, node_id, deadline)
        .await
        .expect("endpoint_removed");
    assert_eq!(removed.event, EventName::EndpointRemoved, "{removed:?}");
    assert_eq!(
        removed.data,
        json!({ "node_id": node_id, "endpoint_id": 2 })
    );
    let (_, parts_list) = next_node_event(&mut events, node_id, deadline)
        .await
        .expect("attribute_updated of 0/29/3");
    assert_eq!(parts_list.event, EventName::AttributeUpdated);
    assert_eq!(parts_list.data, json!([node_id, "0/29/3", [1]]));

    // ...and neither the debounced node_updated nor `get_node` serves endpoint 2 any more.
    handler_flush(&running).await;
    let updated = node_updated_until(&mut events, node_id, Instant::now() + QUIET_WINDOW).await;
    assert_eq!(updated.len(), 1, "{updated:?}");
    assert_eq!(
        endpoints(&updated[0].data["attributes"]),
        BTreeSet::from([0, 1])
    );
    assert_eq!(updated[0].data["attributes"]["0/29/3"], json!([1]));
    assert_eq!(
        served_endpoints(&running, node_id).await,
        BTreeSet::from([0, 1])
    );

    running.server.stop().await.expect("stop MatterServer");
}

/// Send every pending debounced `node_updated` of `running` now.
async fn handler_flush(running: &LocalMatterServer) {
    running
        .server
        .ws_controller()
        .flush_due_node_updates_at(u64::MAX)
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_node_updated_sent_at_once_takes_over_the_pending_one_ahead_of_endpoint_added() {
    let scratch = ScopedScratchDir::new("node-structure-immediate-take-over");
    let (running, mut events, node_id) =
        start_listening_to_a_commissioned_node(&scratch, |device| device).await;
    let handler = running.server.ws_controller();

    // A bridge adds endpoint 2, which marks the node for a debounced node_updated...
    report(
        &running,
        node_id,
        1_000,
        &[
            (0, DESCRIPTOR, PARTS_LIST, endpoint_list(&[1, 2])),
            (2, DESCRIPTOR, DEVICE_TYPE_LIST, on_off_light_device_types()),
            (2, ON_OFF, ON_OFF_ATTRIBUTE, tlv(&TlvValue::Bool(true))),
        ],
    )
    .await;
    wait_for_attribute_updated(&mut events, node_id, "2/6/0").await;
    // ...which a mark at the far end of the handler's clock defers to its 10 s ceiling, so the
    // 100 ms task cannot send it before `interview_node` does.
    handler.schedule_node_updated_at(node_id, u64::MAX / 2);
    assert_eq!(handler.diagnostic_snapshot().pending_node_updated_count, 1);

    // `interview_node` sends the node's node_updated at once: it carries endpoint 2, takes over
    // the pending one, and `endpoint_added` follows it.
    running
        .client
        .send_command(
            ApiCommand::InterviewNode,
            Some(json!({ "node_id": node_id })),
        )
        .await
        .expect("interview_node");
    let deadline = Instant::now() + EVENT_TIMEOUT;
    let (_, node_updated) = next_node_event(&mut events, node_id, deadline)
        .await
        .expect("the node_updated of interview_node");
    assert_eq!(
        node_updated.event,
        EventName::NodeUpdated,
        "{node_updated:?}"
    );
    assert_eq!(node_updated.data["attributes"]["0/29/3"], json!([1, 2]));
    assert_eq!(node_updated.data["attributes"]["2/6/0"], json!(true));
    let (_, endpoint_added) = next_node_event(&mut events, node_id, deadline)
        .await
        .expect("endpoint_added after the node_updated");
    assert_eq!(
        endpoint_added.event,
        EventName::EndpointAdded,
        "{endpoint_added:?}"
    );
    assert_eq!(
        endpoint_added.data,
        json!({ "node_id": node_id, "endpoint_id": 2 })
    );

    // Nothing stays pending, so no second node_updated follows.
    assert_eq!(handler.diagnostic_snapshot().pending_node_updated_count, 0);
    assert_eq!(handler.flush_due_node_updates_at(u64::MAX).await, 0);
    assert!(
        next_node_event(&mut events, node_id, Instant::now() + QUIET_WINDOW)
            .await
            .is_none()
    );

    running.server.stop().await.expect("stop MatterServer");
}

/// On a current-thread runtime so that the reports below run without the AttributeCache bridge,
/// and so that `support::EventCapture` sees its warning.
#[tokio::test]
async fn a_lagging_attribute_cache_bridge_warns_keeps_running_and_resyncs_every_node() {
    let capture = support::EventCapture::default();
    let _capturing = capture.install();
    let scratch = ScopedScratchDir::new("node-structure-lagging-bridge");
    let storage_dir = prepare_scratch_storage(scratch.path(), SealKey::CommittedRaw);
    let running =
        LocalMatterServer::start(&storage_dir, Arc::new(VirtualFabricNetwork::new())).await;
    let handler = running.server.ws_controller();
    let cache = running.server.controller().attribute_cache();

    // Nothing else runs while these updates are applied, so they overflow the bridge's channel,
    // which holds 256 (`AttributeCache::subscribe_attributes` at `matter-rs@438b937`).
    for version in 0..300_u32 {
        cache
            .apply_attribute_report(
                GOLDEN_NODE_5,
                DecodedAttrReport {
                    endpoint_id: 1,
                    cluster_id: ON_OFF,
                    attr_id: ON_OFF_ATTRIBUTE,
                    data_version: 1_000 + version,
                    value_tlv: tlv(&TlvValue::Bool(version % 2 == 0)),
                },
                None,
            )
            .await
            .expect("apply_attribute_report");
    }

    // The bridge warns with the count of updates it missed...
    let deadline = Instant::now() + EVENT_TIMEOUT;
    let warning = loop {
        let lagged = capture.take().into_iter().find(|event| {
            event.level == tracing::Level::WARN
                && event.target == "rs_matter_ws_controller::handler"
                && !event.field("skipped").is_empty()
        });
        if let Some(warning) = lagged {
            break warning;
        }
        assert!(
            Instant::now() < deadline,
            "no warning about missed attribute updates"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    let skipped: u64 = warning.field("skipped").parse().expect("skipped count");
    assert!(skipped >= 300 - 256, "{warning:?}");

    // ...marks every Commissioned Node for a node_updated...
    let deadline = Instant::now() + EVENT_TIMEOUT;
    while handler.diagnostic_snapshot().pending_node_updated_count != 2 {
        assert!(
            Instant::now() < deadline,
            "the bridge did not mark both nodes"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(handler.flush_due_node_updates_at(u64::MAX).await, 2);

    // ...and keeps running: a later SoftwareVersionString of node 6 marks it.
    cache
        .apply_attribute_report(
            GOLDEN_NODE_6,
            DecodedAttrReport {
                endpoint_id: 0,
                cluster_id: BASIC_INFORMATION,
                attr_id: SOFTWARE_VERSION_STRING,
                data_version: 2_000,
                value_tlv: utf8("9.9.9"),
            },
            None,
        )
        .await
        .expect("apply_attribute_report");
    let deadline = Instant::now() + EVENT_TIMEOUT;
    while handler.diagnostic_snapshot().pending_node_updated_count != 1 {
        assert!(
            Instant::now() < deadline,
            "the bridge no longer marks nodes"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    running.server.stop().await.expect("stop MatterServer");
}
