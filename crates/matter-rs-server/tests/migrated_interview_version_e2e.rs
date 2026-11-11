//! `MatterWsClient` reads every Commissioned Node that `/ws` serves after a Legacy Data Store
//! migration, whatever `interview_version` the node file stored, and `/ws` serves no node, Test
//! Nodes included, that `MatterWsClient` rejects (ticket 41 of `.scratch/matter-rs-server/issues/`).
//!
//! A migrated node is served its stored `interview_version` until its re-interview (ADR-0003), and
//! `MatterNodeData` accepts 0 to 7: python-matter-server wrote 1 to 7 (research 04 section 3.6),
//! and it serves 0 for a stored node entry that it cannot load. A stored version above 7, which no
//! python-matter-server release wrote, is served as 0. A node whose `MatterNodeData` breaks another
//! invariant, which only corrupt stored data can cause, is left out of node lists, and
//! `import_test_node` rejects a Test Node that would break one.
//!
//! Every test starts a Matter Server on a scratch copy of `fixtures/compat/golden-storage/storage/`
//! through `MatterServer` + `MatterWsClient` + `VirtualFabricNetwork` and leaves the committed set
//! byte-identical.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use rs_matter_controller::virtual_net::VirtualFabricNetwork;
use rs_matter_ws_client::{
    ApiCommand, DiagnosticsResult, EventMessage, EventName, MatterNodeData, ServerErrorCode,
    TEST_NODE_START, WsClientError,
};
use serde_json::json;
use tokio::sync::broadcast;
use tracing::Level;

use support::{
    CapturedEvent, EventCapture, LocalMatterServer, ScopedScratchDir, SealKey, edit_node_file,
    golden_storage_dir, prepare_scratch_storage, snapshot_tree,
};

/// The target of the warnings that `build_commissioned_node_data` logs.
const HANDLER_LOG_TARGET: &str = "rs_matter_ws_controller::handler";

/// How long a test waits for an expected `node_updated`.
const EVENT_TIMEOUT: Duration = Duration::from_secs(5);
/// How long a test then waits to be sure that no other `node_updated` follows.
const QUIET_WINDOW: Duration = Duration::from_millis(600);

/// The `interview_version` of each node in `nodes`, keyed by Node ID.
fn interview_versions(nodes: &[MatterNodeData]) -> BTreeMap<u64, u16> {
    nodes
        .iter()
        .map(|node| (node.node_id, node.interview_version))
        .collect()
}

/// The warnings of `build_commissioned_node_data` that carry the field `field`.
fn handler_warnings_with(events: &[CapturedEvent], field: &str) -> Vec<CapturedEvent> {
    events
        .iter()
        .filter(|event| {
            event.level == Level::WARN
                && event.target == HANDLER_LOG_TARGET
                && event.fields.contains_key(field)
        })
        .cloned()
        .collect()
}

/// Nodes stored at versions that python-matter-server wrote are served at those versions, and
/// `MatterWsClient` reads them through `start_listening`, `get_nodes`, `get_node`, and
/// `diagnostics`.
#[tokio::test]
async fn matter_ws_client_reads_migrated_nodes_at_their_stored_interview_versions() {
    let fixture_bytes_before = snapshot_tree(&golden_storage_dir());
    let scratch = ScopedScratchDir::new("migrated-interview-versions");
    let storage_dir = prepare_scratch_storage(scratch.path(), SealKey::CommittedRaw);
    edit_node_file(&storage_dir, |node_file| {
        // python-matter-server 5.4.0 and 5.4.1 wrote 7: `SCHEMA_VERSION = 7` in
        // `matter_server/common/const.py#L5` at those tags (research 04 section 3.6).
        node_file["nodes"]["5"]["interview_version"] = json!(7);
        // python-matter-server 5.0.0 to 5.0.3 wrote 5: `SCHEMA_VERSION = 5` at tag 5.0.3.
        node_file["nodes"]["6"]["interview_version"] = json!(5);
    });

    let running =
        LocalMatterServer::start(&storage_dir, Arc::new(VirtualFabricNetwork::new())).await;
    let mut served: BTreeMap<String, Result<BTreeMap<u64, u16>, String>> = BTreeMap::new();
    let listening = running.client.start_listening().await;
    served.insert(
        "start_listening".to_string(),
        listening
            .map(|nodes| interview_versions(&nodes))
            .map_err(|e| e.to_string()),
    );
    let listed = running.client.get_nodes(None).await;
    served.insert(
        "get_nodes".to_string(),
        listed
            .map(|nodes| interview_versions(&nodes))
            .map_err(|e| e.to_string()),
    );
    for node_id in [5, 6] {
        let node = running.client.get_node(node_id).await;
        served.insert(
            format!("get_node {node_id}"),
            node.map(|node| interview_versions(&[node]))
                .map_err(|e| e.to_string()),
        );
    }
    let diagnostics = running
        .client
        .send_command(ApiCommand::Diagnostics, None)
        .await
        .map_err(|e| e.to_string())
        .and_then(|result| {
            serde_json::from_value::<DiagnosticsResult>(result).map_err(|e| e.to_string())
        });
    served.insert(
        "diagnostics".to_string(),
        diagnostics.map(|diagnostics| interview_versions(&diagnostics.nodes)),
    );
    running.server.stop().await.expect("stop MatterServer");

    let both = BTreeMap::from([(5, 7), (6, 5)]);
    let expected: BTreeMap<String, Result<BTreeMap<u64, u16>, String>> = BTreeMap::from([
        ("start_listening".to_string(), Ok(both.clone())),
        ("get_nodes".to_string(), Ok(both.clone())),
        ("get_node 5".to_string(), Ok(BTreeMap::from([(5, 7)]))),
        ("get_node 6".to_string(), Ok(BTreeMap::from([(6, 5)]))),
        ("diagnostics".to_string(), Ok(both)),
    ]);
    assert_eq!(
        served, expected,
        "MatterWsClient must read nodes 5 and 6 at their stored interview_version 7 and 5"
    );
    assert!(
        snapshot_tree(&golden_storage_dir()) == fixture_bytes_before,
        "the golden storage fixture set must stay byte-identical"
    );
}

/// A stored version above 7, which no python-matter-server release wrote, is served as 0, with one
/// warning naming it; a stored `null`, which the loader reads as 0, is served as 0 without one.
/// Both nodes stay queued for re-interview, because the rule compares the stored version with 6.
#[tokio::test]
async fn migrated_nodes_stored_at_an_unknown_interview_version_are_served_0() {
    let capture = EventCapture::default();
    let _thread_subscriber = capture.install();

    let fixture_bytes_before = snapshot_tree(&golden_storage_dir());
    let scratch = ScopedScratchDir::new("migrated-unknown-interview-version");
    let storage_dir = prepare_scratch_storage(scratch.path(), SealKey::CommittedRaw);
    edit_node_file(&storage_dir, |node_file| {
        // Above the 7 of python-matter-server 5.4.0 and 5.4.1, its highest (research 04 section 3.6).
        node_file["nodes"]["5"]["interview_version"] = json!(8);
        node_file["nodes"]["6"]["interview_version"] = serde_json::Value::Null;
    });

    let running =
        LocalMatterServer::start(&storage_dir, Arc::new(VirtualFabricNetwork::new())).await;
    let listening = running
        .client
        .start_listening()
        .await
        .map(|nodes| interview_versions(&nodes))
        .map_err(|e| e.to_string());
    let listed = running
        .client
        .get_nodes(None)
        .await
        .map(|nodes| interview_versions(&nodes))
        .map_err(|e| e.to_string());
    let mut fetched = BTreeMap::new();
    for node_id in [5, 6] {
        let node = running.client.get_node(node_id).await;
        fetched.insert(
            node_id,
            node.map(|node| node.interview_version)
                .map_err(|e| e.to_string()),
        );
    }
    let queue = running.server.ws_controller().nodes_requiring_reinterview();
    running.server.stop().await.expect("stop MatterServer");

    let both_unknown = BTreeMap::from([(5, 0), (6, 0)]);
    assert_eq!(listening, Ok(both_unknown.clone()), "start_listening");
    assert_eq!(listed, Ok(both_unknown), "get_nodes");
    assert_eq!(
        fetched,
        BTreeMap::from([(5, Ok(0)), (6, Ok(0))]),
        "get_node"
    );
    assert_eq!(
        queue,
        vec![5, 6],
        "nodes 5 and 6 must stay queued for re-interview"
    );
    let warnings = handler_warnings_with(&capture.take(), "stored_interview_version");
    let named: Vec<(&str, &str)> = warnings
        .iter()
        .map(|warning| {
            (
                warning.field("node_id"),
                warning.field("stored_interview_version"),
            )
        })
        .collect();
    assert_eq!(
        named,
        vec![("5", "8")],
        "one warning for node 5 naming its stored interview_version 8, although each command \
         built it, and none for node 6: {warnings:?}"
    );
    assert!(
        snapshot_tree(&golden_storage_dir()) == fixture_bytes_before,
        "the golden storage fixture set must stay byte-identical"
    );
}

/// A node whose `MatterNodeData` breaks another invariant, which only corrupt stored data can
/// cause, is left out of `start_listening`, `get_nodes`, and the `node_updated` that announces its
/// availability, so `MatterWsClient` still reads the other nodes and their events. `get_node`
/// answers `SDKStackError`, and one warning names the node and the invariant.
///
/// The current-thread runtime of `#[tokio::test]` runs the connectivity watcher on the test's
/// thread, where the `EventCapture` records its warnings too.
#[tokio::test]
async fn migrated_node_with_corrupt_data_is_left_out_without_failing_the_other_nodes() {
    let capture = EventCapture::default();
    let _thread_subscriber = capture.install();

    let fixture_bytes_before = snapshot_tree(&golden_storage_dir());
    let scratch = ScopedScratchDir::new("migrated-corrupt-node-data");
    let storage_dir = prepare_scratch_storage(scratch.path(), SealKey::CommittedRaw);
    edit_node_file(&storage_dir, |node_file| {
        // Endpoint 65535 (0xFFFF) is the wildcard endpoint ID, which no device has, so only a
        // corrupt node file holds an Attribute Path on it. Migration stores it as it reads it.
        node_file["nodes"]["6"]["attributes"]["65535/6/0"] = json!(true);
    });

    let running =
        LocalMatterServer::start(&storage_dir, Arc::new(VirtualFabricNetwork::new())).await;
    let mut events = running.client.subscribe_events();
    let listening = running
        .client
        .start_listening()
        .await
        .map(|nodes| interview_versions(&nodes))
        .map_err(|e| e.to_string());
    let listed = running
        .client
        .get_nodes(None)
        .await
        .map(|nodes| interview_versions(&nodes))
        .map_err(|e| e.to_string());
    let node_6 = running.client.get_node(6).await;

    // Three missed reports make a node unavailable (ticket 30), which the connectivity watcher
    // announces with a `node_updated` built from the node's `MatterNodeData`.
    for node_id in [6, 5] {
        let node = running
            .server
            .controller()
            .node(node_id)
            .await
            .unwrap_or_else(|e| panic!("CommissionedNode {node_id}: {e}"));
        for _ in 0..3 {
            node.trigger_liveness_watchdog()
                .await
                .expect("trigger_liveness_watchdog");
        }
    }
    let announced = node_updated_availability(&mut events, 5).await;
    running.server.stop().await.expect("stop MatterServer");

    let only_node_5 = BTreeMap::from([(5, 6)]);
    assert_eq!(listening, Ok(only_node_5.clone()), "start_listening");
    assert_eq!(listed, Ok(only_node_5), "get_nodes");
    match node_6 {
        Err(WsClientError::ServerError(error)) => {
            assert_eq!(
                error.error_code,
                ServerErrorCode::SdkStackError,
                "{error:?}"
            );
        }
        other => panic!("get_node 6 must answer SDKStackError: {other:?}"),
    }
    assert_eq!(
        announced,
        BTreeMap::from([(5, vec![false])]),
        "a node_updated announces that node 5 is unavailable, and none carries node 6"
    );
    let captured = capture.take();
    let warnings = handler_warnings_with(&captured, "invariant");
    assert!(
        warnings.len() == 1
            && warnings[0].field("node_id") == "6"
            && warnings[0].field("invariant").contains("`65535/6/0`"),
        "one warning naming node 6 and the Attribute Path `65535/6/0`, although each command and \
         the connectivity watcher built it: {warnings:?}"
    );
    let watcher_warnings: Vec<&CapturedEvent> = captured
        .iter()
        .filter(|event| {
            event.level == Level::WARN
                && event.target == "rs_matter_ws_controller::node_availability"
        })
        .collect();
    assert!(
        watcher_warnings.is_empty(),
        "the connectivity watcher must not warn again about node 6: {watcher_warnings:?}"
    );
    assert!(
        snapshot_tree(&golden_storage_dir()) == fixture_bytes_before,
        "the golden storage fixture set must stay byte-identical"
    );
}

/// The `available` of every `node_updated` that arrives, keyed by Node ID: until the first one for
/// `awaited_node_id` arrives (or `EVENT_TIMEOUT` passes), and then for `QUIET_WINDOW` more, long
/// enough for the watcher to announce any other change it has seen.
async fn node_updated_availability(
    events: &mut broadcast::Receiver<EventMessage>,
    awaited_node_id: u64,
) -> BTreeMap<u64, Vec<bool>> {
    let mut deadline = tokio::time::Instant::now() + EVENT_TIMEOUT;
    let mut awaited_seen = false;
    let mut announced: BTreeMap<u64, Vec<bool>> = BTreeMap::new();
    while let Ok(received) = tokio::time::timeout_at(deadline, events.recv()).await {
        let event = received.expect("event stream");
        if event.event != EventName::NodeUpdated {
            continue;
        }
        let node_id = event.data["node_id"]
            .as_u64()
            .expect("node_updated node_id");
        let available = event.data["available"]
            .as_bool()
            .expect("node_updated carries a boolean `available`");
        announced.entry(node_id).or_default().push(available);
        if node_id == awaited_node_id && !awaited_seen {
            awaited_seen = true;
            deadline = tokio::time::Instant::now() + QUIET_WINDOW;
        }
    }
    announced
}

/// `import_test_node` rejects a dump with `InvalidArguments` when the `MatterNodeData` of one of
/// its Test Nodes would break an invariant, before it stores any node of the dump, so `/ws` never
/// serves a Test Node that `MatterWsClient` rejects. A valid Test Node imports and is served as
/// before.
#[tokio::test]
async fn import_test_node_rejects_node_data_that_matter_ws_client_rejects() {
    let fixture_bytes_before = snapshot_tree(&golden_storage_dir());
    let scratch = ScopedScratchDir::new("test-node-node-data");
    let storage_dir = prepare_scratch_storage(scratch.path(), SealKey::CommittedRaw);
    let running =
        LocalMatterServer::start(&storage_dir, Arc::new(VirtualFabricNetwork::new())).await;

    // A node as a diagnostics dump holds it. Home Assistant's own test fixtures carry
    // `interview_version` 2, and a Test Node is served `INTERVIEW_VERSION` whatever it carries.
    let valid_node = json!({
        "node_id": 1,
        "date_commissioned": "2024-03-10T12:00:00.000000",
        "last_interview": "2024-03-10T12:00:00.000000",
        "interview_version": 2,
        "available": true,
        "is_bridge": false,
        "attributes": {"0/40/1": "Open Home Foundation", "1/6/0": true},
        "attribute_subscriptions": []
    });
    let mut wildcard_key = valid_node.clone();
    wildcard_key["node_id"] = json!(2);
    wildcard_key["attributes"]["*/6/0"] = json!(true);
    let mut empty_date = valid_node.clone();
    empty_date["node_id"] = json!(3);
    empty_date["last_interview"] = json!("");

    let mut rejections = Vec::new();
    for (invalid_node, named) in [
        (wildcard_key, "`*/6/0`"),
        (empty_date, "last_interview must not be empty"),
    ] {
        let dump = json!({"data": {"server": {"nodes": [valid_node.clone(), invalid_node]}}});
        let imported = running
            .client
            .send_command(
                ApiCommand::ImportTestNode,
                Some(json!({"dump": dump.to_string()})),
            )
            .await;
        let rejected = matches!(
            &imported,
            Err(WsClientError::ServerError(error))
                if error.error_code == ServerErrorCode::InvalidArguments
                    && error.details.as_deref().is_some_and(|details| details.contains(named))
        );
        rejections.push((named, rejected, format!("{imported:?}")));
    }
    let listed_after_rejections = running
        .client
        .get_nodes(None)
        .await
        .map(|nodes| interview_versions(&nodes))
        .map_err(|e| e.to_string());

    let dump = json!({"data": {"node": valid_node}});
    let imported = running
        .client
        .send_command(
            ApiCommand::ImportTestNode,
            Some(json!({"dump": dump.to_string()})),
        )
        .await
        .map_err(|e| e.to_string());
    let listening = running
        .client
        .start_listening()
        .await
        .map(|nodes| interview_versions(&nodes))
        .map_err(|e| e.to_string());
    let test_node = running
        .client
        .get_node(TEST_NODE_START)
        .await
        .map(|node| node.interview_version)
        .map_err(|e| e.to_string());
    running.server.stop().await.expect("stop MatterServer");

    assert!(
        rejections.iter().all(|(_, rejected, _)| *rejected),
        "import_test_node must answer InvalidArguments naming the broken invariant: \
         {rejections:?}"
    );
    assert_eq!(
        listed_after_rejections,
        Ok(BTreeMap::from([(5, 6), (6, 6)])),
        "a rejected dump stores none of its nodes, the valid one included"
    );
    assert_eq!(imported, Ok(serde_json::Value::Null), "import_test_node");
    assert_eq!(
        listening,
        Ok(BTreeMap::from([(5, 6), (6, 6), (TEST_NODE_START, 6)])),
        "start_listening serves the imported Test Node, under the first Test Node ID"
    );
    assert_eq!(test_node, Ok(6), "get_node of the Test Node");
    assert!(
        snapshot_tree(&golden_storage_dir()) == fixture_bytes_before,
        "the golden storage fixture set must stay byte-identical"
    );
}
