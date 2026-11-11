//! Legacy Data Store migration fidelity: a migrated Commissioned Node keeps what
//! python-matter-server 8.1.2 stored and served on `/ws` (ticket 31, research 04 findings F6,
//! F7, F8, F10, and F11).
//!
//! Each test copies the committed `fixtures/compat/golden-storage/storage/` set into a scratch
//! directory under `target/test-scratch/`, makes one edit to the scratch copy of the node file,
//! and migrates it through `MatterServer` + `MatterWsClient` + `VirtualFabricNetwork`, leaving
//! `fixtures/` byte-identical. Every expected value is a literal checked with Python 3 or a value
//! of the golden set's `expected/` files; each comment names the expression it was copied from.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::collections::BTreeMap;
use std::fs;
use std::sync::Arc;
use std::time::{Duration, Instant};

use matter_rs_server::MatterServerBuilder;
use rs_matter_controller::virtual_net::VirtualFabricNetwork;
use rs_matter_ws_client::{ApiCommand, ServerErrorCode};
use serde_json::json;
use tracing::Level;

use support::{
    CapturedEvent, CommissionableDeviceBuilder, EventCapture, LocalMatterServer, NODE_FILE_NAME,
    ScopedScratchDir, SealKey, edit_node_file, expected_str, golden_storage_dir, local_options,
    prepare_scratch_storage, read_expected, served_value_mismatches, snapshot_tree,
};

/// Unmodeled vendor cluster `0xFFF1FC00` of golden node 5.
const VENDOR_CLUSTER_ID: u64 = 4_294_048_768;

/// A failed read as python-matter-server 5.0.0 and later store it (research 04 section 3.5).
/// `reason` is the CHIP SDK's `str(InteractionModelError(status))`, which `v1.4.2.0` formats as
/// `f"InteractionModelError: {status.name} (0x{status.value:x})"`.
fn error_marker(reason: &str) -> serde_json::Value {
    json!({"TLVValue": null, "Reason": reason})
}

/// A failed read that python-matter-server stored as an error marker is served as a present
/// `null`, which is what python-matter-server's client makes of the marker, for a nullable, a
/// non-nullable, and an unmodeled attribute, and migration logs no Cluster Codec Registry
/// rejection for it.
#[tokio::test]
async fn legacy_data_store_migration_serves_attribute_error_markers_as_null() {
    let capture = EventCapture::default();
    let _thread_subscriber = capture.install();
    let vendor_path = format!("1/{VENDOR_CLUSTER_ID}/4");
    let marker_paths = ["1/6/16387", "1/6/16385", vendor_path.as_str()];

    let fixture_bytes_before = snapshot_tree(&golden_storage_dir());
    let scratch = ScopedScratchDir::new("legacy-error-markers");
    let storage_dir = prepare_scratch_storage(scratch.path(), SealKey::CommittedRaw);
    edit_node_file(&storage_dir, |node_file| {
        let attributes = &mut node_file["nodes"]["5"]["attributes"];
        // `OnOff.StartUpOnOff`, a nullable enum, with the marker research 04 observed.
        // Python: f"InteractionModelError: UnsupportedAttribute (0x{0x86:x})"
        attributes["1/6/16387"] =
            error_marker("InteractionModelError: UnsupportedAttribute (0x86)");
        // `OnOff.OnTime`, a non-nullable `uint16`, which the registry rejects as `null`.
        // Python: f"InteractionModelError: Failure (0x{0x01:x})"
        attributes["1/6/16385"] = error_marker("InteractionModelError: Failure (0x1)");
        // An attribute of the unmodeled vendor cluster.
        // Python: f"InteractionModelError: UnsupportedRead (0x{0x8f:x})"
        attributes[vendor_path.as_str()] =
            error_marker("InteractionModelError: UnsupportedRead (0x8f)");
    });

    let running =
        LocalMatterServer::start(&storage_dir, Arc::new(VirtualFabricNetwork::new())).await;
    let imported_node_ids = running
        .server
        .legacy_migration_report()
        .imported_node_ids
        .clone();
    let expected: Vec<(u64, &str, serde_json::Value)> = marker_paths
        .iter()
        .map(|path| (5, *path, serde_json::Value::Null))
        .collect();
    let mut mismatches = served_value_mismatches(&running.client, &expected).await;
    running.server.stop().await.expect("stop MatterServer");

    assert_eq!(imported_node_ids, vec![5, 6]);
    let rejections: Vec<CapturedEvent> = capture
        .migration_events(Level::WARN)
        .into_iter()
        .filter(|event| marker_paths.contains(&event.field("attribute_path")))
        .collect();
    if !rejections.is_empty() {
        mismatches.push(format!(
            "migration logged warnings for error marker paths: {rejections:?}"
        ));
    }
    assert!(
        mismatches.is_empty(),
        "error markers are not served as a present `null`:\n{}",
        mismatches.join("\n")
    );
    assert!(
        snapshot_tree(&golden_storage_dir()) == fixture_bytes_before,
        "the golden storage fixture set must stay byte-identical"
    );
}

/// `date_commissioned` and `last_interview` keep their fraction to the millisecond of ADR-0002's
/// `"YYYY-MM-DDTHH:MM:SS.mmm000"` form, truncated, and the golden `.000000` values stay unchanged.
#[tokio::test]
async fn legacy_data_store_migration_keeps_timestamp_milliseconds() {
    // Two timestamps that python-matter-server 8.1.2 wrote (research 04 section 3.3): orjson
    // drops a zero fraction and otherwise writes microseconds.
    const DATE_COMMISSIONED_STORED: &str = "2024-01-15T10:30:00";
    const LAST_INTERVIEW_STORED: &str = "2026-11-10T04:51:33.415909";
    // Python: datetime.fromisoformat("2024-01-15T10:30:00").isoformat(timespec="milliseconds")
    //     + "000" == "2024-01-15T10:30:00.000000"
    const DATE_COMMISSIONED_SERVED: &str = "2024-01-15T10:30:00.000000";
    // Python: datetime.fromisoformat("2026-11-10T04:51:33.415909").isoformat(
    //     timespec="milliseconds") + "000" == "2026-11-10T04:51:33.415000" (truncated; rounding
    //     would give .416000)
    const LAST_INTERVIEW_SERVED: &str = "2026-11-10T04:51:33.415000";

    let fixture_bytes_before = snapshot_tree(&golden_storage_dir());
    let golden_nodes = read_expected("nodes.json");
    let scratch = ScopedScratchDir::new("legacy-timestamp-milliseconds");
    let storage_dir = prepare_scratch_storage(scratch.path(), SealKey::CommittedRaw);
    edit_node_file(&storage_dir, |node_file| {
        node_file["nodes"]["5"]["date_commissioned"] = json!(DATE_COMMISSIONED_STORED);
        node_file["nodes"]["5"]["last_interview"] = json!(LAST_INTERVIEW_STORED);
    });

    let running =
        LocalMatterServer::start(&storage_dir, Arc::new(VirtualFabricNetwork::new())).await;
    let nodes = running
        .client
        .start_listening()
        .await
        .expect("start_listening");
    let node_5 = running.client.get_node(5).await.expect("get_node 5");
    running.server.stop().await.expect("stop MatterServer");

    let served: BTreeMap<u64, (String, String)> = nodes
        .iter()
        .map(|node| {
            let dates = (node.date_commissioned.clone(), node.last_interview.clone());
            (node.node_id, dates)
        })
        .collect();
    let golden_node_6 = &golden_nodes["6"];
    let expected = BTreeMap::from([
        (
            5,
            (
                DATE_COMMISSIONED_SERVED.to_string(),
                LAST_INTERVIEW_SERVED.to_string(),
            ),
        ),
        (
            6,
            (
                expected_str(golden_node_6, "date_commissioned").to_string(),
                expected_str(golden_node_6, "last_interview").to_string(),
            ),
        ),
    ]);
    assert_eq!(
        served, expected,
        "start_listening timestamps differ from the expected millisecond form"
    );
    assert_eq!(
        (node_5.date_commissioned, node_5.last_interview),
        (
            DATE_COMMISSIONED_SERVED.to_string(),
            LAST_INTERVIEW_SERVED.to_string()
        ),
        "get_node timestamps differ from the expected millisecond form"
    );
    assert!(
        snapshot_tree(&golden_storage_dir()) == fixture_bytes_before,
        "the golden storage fixture set must stay byte-identical"
    );
}

/// `attribute_subscriptions` is served as `[]` (ADR-0002), and migration logs the set it drops,
/// once per node that stored one, at info level.
#[tokio::test]
async fn legacy_data_store_migration_logs_dropped_attribute_subscriptions() {
    let capture = EventCapture::default();
    let _thread_subscriber = capture.install();

    let fixture_bytes_before = snapshot_tree(&golden_storage_dir());
    let scratch = ScopedScratchDir::new("legacy-attribute-subscriptions");
    let storage_dir = prepare_scratch_storage(scratch.path(), SealKey::CommittedRaw);
    edit_node_file(&storage_dir, |node_file| {
        // The set as python-matter-server writes it (research 04 section 3.3): `(endpoint,
        // cluster, attribute)` tuples with `None` wildcards, written as lists.
        node_file["nodes"]["5"]["attribute_subscriptions"] = json!([[1, 6, 0], [null, 6, null]]);
    });

    let running =
        LocalMatterServer::start(&storage_dir, Arc::new(VirtualFabricNetwork::new())).await;
    let served = running
        .client
        .send_command(ApiCommand::StartListening, None)
        .await
        .expect("start_listening");
    running.server.stop().await.expect("stop MatterServer");

    let served_subscriptions: BTreeMap<u64, serde_json::Value> = served
        .as_array()
        .expect("start_listening serves a node list")
        .iter()
        .map(|node| {
            let node_id = node["node_id"].as_u64().expect("node_id");
            (node_id, node["attribute_subscriptions"].clone())
        })
        .collect();
    assert_eq!(
        served_subscriptions,
        BTreeMap::from([(5, json!([])), (6, json!([]))]),
        "attribute_subscriptions must be served as []"
    );
    let logged: Vec<(String, String)> = capture
        .migration_events(Level::INFO)
        .into_iter()
        .filter(|event| event.fields.contains_key("attribute_subscriptions"))
        .map(|event| {
            let dropped = event.field("attribute_subscriptions").to_string();
            (event.field("node_id").to_string(), dropped)
        })
        .collect();
    // Python: json.dumps([[1, 6, 0], [None, 6, None]], separators=(",", ":"))
    //     == "[[1,6,0],[null,6,null]]"
    assert_eq!(
        logged,
        vec![("5".to_string(), "[[1,6,0],[null,6,null]]".to_string())],
        "migration must log the dropped attribute_subscriptions once for node 5 only"
    );
    assert!(
        snapshot_tree(&golden_storage_dir()) == fixture_bytes_before,
        "the golden storage fixture set must stay byte-identical"
    );
}

/// A `null` node entry, which python-matter-server before 5.3.0 could leave, is skipped with a
/// warning instead of failing migration and startup.
#[tokio::test]
async fn legacy_data_store_migration_skips_orphan_null_nodes() {
    let capture = EventCapture::default();
    let _thread_subscriber = capture.install();

    let fixture_bytes_before = snapshot_tree(&golden_storage_dir());
    let scratch = ScopedScratchDir::new("legacy-orphan-null-node");
    let storage_dir = prepare_scratch_storage(scratch.path(), SealKey::CommittedRaw);
    edit_node_file(&storage_dir, |node_file| {
        node_file["nodes"]["8"] = serde_json::Value::Null;
    });

    let running =
        LocalMatterServer::start(&storage_dir, Arc::new(VirtualFabricNetwork::new())).await;
    let imported_node_ids = running
        .server
        .legacy_migration_report()
        .imported_node_ids
        .clone();
    let served_node_ids: Vec<u64> = running
        .client
        .start_listening()
        .await
        .expect("start_listening")
        .iter()
        .map(|node| node.node_id)
        .collect();
    let node_8 = running.client.get_node(8).await;
    running.server.stop().await.expect("stop MatterServer");

    assert_eq!(imported_node_ids, vec![5, 6]);
    assert_eq!(served_node_ids, vec![5, 6]);
    let node_8_error = node_8.expect_err("node 8 must not be served");
    assert_eq!(
        node_8_error.server_error_code(),
        ServerErrorCode::NodeNotExists
    );
    let node_8_warnings: Vec<CapturedEvent> = capture
        .migration_events(Level::WARN)
        .into_iter()
        .filter(|event| event.field("node_id") == "8")
        .collect();
    assert!(
        !node_8_warnings.is_empty()
            && node_8_warnings
                .iter()
                .all(|event| event.field("message").contains("`null` node entry")),
        "reading the node file must warn about the `null` entry of node 8: {node_8_warnings:?}"
    );
    assert!(
        snapshot_tree(&golden_storage_dir()) == fixture_bytes_before,
        "the golden storage fixture set must stay byte-identical"
    );
}

/// Nodes are queued for re-interview by python-matter-server's rule: a stored `interview_version`
/// other than 6, or no attributes. A migrated node whose node file entry holds no attributes while
/// the Attribute Cache holds its migrated ones is not queued at the next start.
#[tokio::test]
async fn legacy_data_store_migration_reinterviews_like_python_matter_server() {
    let fixture_bytes_before = snapshot_tree(&golden_storage_dir());
    let scratch = ScopedScratchDir::new("legacy-reinterview-rule");
    let storage_dir = prepare_scratch_storage(scratch.path(), SealKey::CommittedRaw);
    edit_node_file(&storage_dir, |node_file| {
        let nodes = &mut node_file["nodes"];
        // A node that python-matter-server holds without attributes, at the current version 6.
        nodes["7"] = json!({
            "node_id": 7,
            "date_commissioned": "2024-05-01T09:00:00",
            "last_interview": "2024-05-01T09:00:00",
            "interview_version": 6,
            "available": false,
            "is_bridge": false,
            "attributes": {},
            "attribute_subscriptions": []
        });
        // Node 6 as python-matter-server 5.4.0 and 5.4.1 stored it, at version 7 (research 04
        // section 3.6), under Node ID 9.
        let mut node_9 = nodes["6"].clone();
        node_9["node_id"] = json!(9);
        node_9["interview_version"] = json!(7);
        nodes["9"] = node_9;
    });
    let vnet = Arc::new(VirtualFabricNetwork::new());

    let first = LocalMatterServer::start(&storage_dir, Arc::clone(&vnet)).await;
    let report_queue = first
        .server
        .legacy_migration_report()
        .nodes_requiring_reinterview
        .clone();
    let first_queue = first.server.ws_controller().nodes_requiring_reinterview();
    let first_registered = first
        .server
        .ws_controller()
        .reinterview_processor_snapshot()
        .registered_node_count;
    first
        .server
        .stop()
        .await
        .expect("stop the first MatterServer");
    drop(first);

    // Empty node 5's entry the way `LegacyDataWriter::write_tasks_to_disk` writes entries; the
    // Attribute Cache keeps node 5's migrated attributes.
    edit_node_file(&storage_dir, |node_file| {
        node_file["nodes"]["5"] = json!({
            "node_id": 5,
            "date_commissioned": "2024-03-10T12:00:00.000000",
            "last_interview": "2024-03-10T12:00:00.000000",
            "interview_version": 6,
            "available": false,
            "is_bridge": false,
            "attributes": {},
            "attribute_subscriptions": []
        });
    });
    let second = LocalMatterServer::start(&storage_dir, vnet).await;
    let migrated_again = second.server.legacy_migration_report().migrated;
    let second_queue = second.server.ws_controller().nodes_requiring_reinterview();
    second
        .server
        .stop()
        .await
        .expect("stop the second MatterServer");

    assert_eq!(
        report_queue,
        vec![7, 9],
        "migration report: nodes 7 (no attributes) and 9 (version 7) need a re-interview"
    );
    assert_eq!(
        first_queue,
        vec![7, 9],
        "nodes queued for re-interview at the first start"
    );
    assert_eq!(first_registered, 2, "re-interview processor entries");
    assert!(!migrated_again, "the second start must not migrate again");
    assert!(
        second_queue.contains(&7) && !second_queue.contains(&5) && !second_queue.contains(&6),
        "at the second start node 7 must still be queued, and nodes 5 and 6, which hold cached \
         attributes, must not be: {second_queue:?}"
    );
    assert!(
        snapshot_tree(&golden_storage_dir()) == fixture_bytes_before,
        "the golden storage fixture set must stay byte-identical"
    );
}

/// A node that this server commissions keeps BasicInformation and its Endpoint Tree as records,
/// and `LegacyDataWriter` writes it back to the node file with `attributes: {}` and
/// `interview_version` 6. The next start does not queue it for re-interview, even though neither
/// its node file entry nor the Attribute Cache holds an attribute for it.
#[tokio::test]
async fn legacy_data_store_restart_does_not_reinterview_locally_commissioned_nodes() {
    let fixture_bytes_before = snapshot_tree(&golden_storage_dir());
    let scratch = ScopedScratchDir::new("legacy-reinterview-local-node");
    let storage_dir = prepare_scratch_storage(scratch.path(), SealKey::CommittedRaw);
    let vnet = Arc::new(VirtualFabricNetwork::new());
    let qr_code = add_root_endpoint_only_commissionable_device(&vnet);

    let first = LocalMatterServer::start_with(
        MatterServerBuilder::new(local_options(&storage_dir))
            .with_legacy_debounce_delay(Duration::from_millis(40)),
        Arc::clone(&vnet),
    )
    .await;
    let commissioned = first
        .client
        .send_command(
            ApiCommand::CommissionWithCode,
            Some(json!({"code": qr_code, "network_only": true})),
        )
        .await
        .expect("commission_with_code");
    let new_node_id = commissioned["node_id"]
        .as_u64()
        .expect("node_id of the commissioned node");
    let writer = first
        .server
        .legacy_data_writer()
        .expect("LegacyDataWriter attached after migration")
        .clone();
    let deadline = Instant::now() + Duration::from_secs(10);
    while writer.flush_count() == 0 {
        assert!(
            Instant::now() < deadline,
            "LegacyDataWriter write-back timed out"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    first
        .server
        .stop()
        .await
        .expect("stop the first MatterServer");
    drop(first);
    let node_file: serde_json::Value = serde_json::from_slice(
        &fs::read(storage_dir.join(NODE_FILE_NAME)).expect("read the node file"),
    )
    .expect("parse the node file");
    let written_back = node_file["nodes"][new_node_id.to_string().as_str()].clone();

    let second = LocalMatterServer::start(&storage_dir, vnet).await;
    let second_queue = second.server.ws_controller().nodes_requiring_reinterview();
    let cached_attribute_count = second
        .server
        .controller()
        .attribute_cache()
        .cached_attribute_count_for_node(new_node_id);
    second
        .server
        .stop()
        .await
        .expect("stop the second MatterServer");

    assert_eq!(
        (
            written_back["interview_version"].clone(),
            written_back["attributes"].clone()
        ),
        (json!(6), json!({})),
        "LegacyDataWriter writes node {new_node_id} back at version 6 without attributes"
    );
    assert_eq!(
        cached_attribute_count, 0,
        "precondition: the Attribute Cache holds no attribute for node {new_node_id}, so only its \
         records tell it from a migrated node without attributes"
    );
    assert!(
        second_queue.is_empty(),
        "no node may be queued for re-interview at the second start, node {new_node_id} included: \
         {second_queue:?}"
    );
    assert!(
        snapshot_tree(&golden_storage_dir()) == fixture_bytes_before,
        "the golden storage fixture set must stay byte-identical"
    );
}

/// Add a Commissionable Node whose only endpoint is the root endpoint `0` with an empty Descriptor
/// PartsList, so the Attribute Cache holds no attribute for it after commissioning, and return
/// its QR Onboarding Payload. Otherwise it is the device of `support::add_commissionable_device`:
/// valid attestation, passcode `20202021`, and vendor `0xFFF1`.
fn add_root_endpoint_only_commissionable_device(vnet: &VirtualFabricNetwork) -> String {
    let (_, qr_code) =
        CommissionableDeviceBuilder::new("LEGACY-FIDELITY-ROOT-ENDPOINT-ONLY", 3841, 0x8009)
            .customize_device(|mut device| {
                device
                    .endpoints
                    .retain(|endpoint| endpoint.endpoint_id == 0);
                for endpoint in &mut device.endpoints {
                    endpoint.parts_list.clear();
                }
                device
            })
            .ip_address("192.168.41.10:5540")
            .add_to(vnet);
    qr_code
}

// Ticket 42: a re-interview is recorded in the node file for the next start.

/// A re-interview is recorded in the node file, as python-matter-server records its own
/// interviews, so the next start serves the node at `interview_version` 6 with the date of its
/// re-interview and does not queue it again (ticket 42). Only an entry stored at 5, 6, or 7, which
/// python-matter-server 5.0.0 and later wrote in the data format of version 6, is recorded: an
/// entry stored at 1 to 4 keeps its version, so python-matter-server still re-interviews it after
/// a rollback, and every start queues it again.
#[tokio::test]
async fn legacy_data_store_restart_does_not_reinterview_a_reinterviewed_node() {
    let fixture_bytes_before = snapshot_tree(&golden_storage_dir());
    let scratch = ScopedScratchDir::new("legacy-reinterview-recorded");
    let storage_dir = prepare_scratch_storage(scratch.path(), SealKey::CommittedRaw);
    edit_node_file(&storage_dir, |node_file| {
        // Version 4, which python-matter-server 3.6.0 to 4.0.2 wrote in an older data format
        // (research 04 sections 3.6 and 3.7), under Node ID 8.
        node_file["nodes"]["8"] = golden_node_6_at(node_file, 8, 4);
        // Version 7, which python-matter-server 5.4.0 and 5.4.1 wrote, under Node ID 9.
        node_file["nodes"]["9"] = golden_node_6_at(node_file, 9, 7);
    });
    let edited_bytes = fs::read(storage_dir.join(NODE_FILE_NAME)).expect("read the node file");
    let edited = read_node_file(&storage_dir).expect("parse the edited node file");
    let vnet = Arc::new(VirtualFabricNetwork::new());

    let first = LocalMatterServer::start_with(
        MatterServerBuilder::new(local_options(&storage_dir))
            .with_legacy_debounce_delay(Duration::from_millis(40)),
        Arc::clone(&vnet),
    )
    .await;
    let first_queue = first.server.ws_controller().nodes_requiring_reinterview();
    let processed = first
        .server
        .ws_controller()
        .run_pending_reinterviews()
        .await;
    let reinterviewed = [
        served_interview(&first, 8).await,
        served_interview(&first, 9).await,
    ];
    // `stop()` flushes as well; wait for the debounced write so that the test sees it land first.
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut recorded_by_debounce = false;
    while !recorded_by_debounce && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(20)).await;
        recorded_by_debounce = read_node_file(&storage_dir)
            .is_some_and(|node_file| node_file["nodes"]["9"]["interview_version"] == json!(6));
    }
    first
        .server
        .stop()
        .await
        .expect("stop the first MatterServer");
    drop(first);
    let recorded = read_node_file(&storage_dir).expect("parse the node file after stop()");
    let backup_bytes = fs::read(storage_dir.join(format!("{NODE_FILE_NAME}.backup"))).ok();

    let second = LocalMatterServer::start(&storage_dir, vnet).await;
    let second_queue = second.server.ws_controller().nodes_requiring_reinterview();
    let restarted = [
        served_interview(&second, 8).await,
        served_interview(&second, 9).await,
    ];
    second
        .server
        .stop()
        .await
        .expect("stop the second MatterServer");

    assert_eq!(
        first_queue,
        vec![8, 9],
        "precondition: nodes 8 (version 4) and 9 (version 7) are queued at the first start"
    );
    assert_eq!(
        processed, 2,
        "precondition: one cycle re-interviews nodes 8 and 9"
    );
    assert_eq!(
        reinterviewed.clone().map(|(version, _)| version),
        [json!(6), json!(6)],
        "after their re-interviews `get_node` serves nodes 8 and 9 at version 6"
    );
    let node_9_reinterviewed_at = reinterviewed[1].1.clone();
    // Node 6's stored `last_interview`, from `expected/nodes.json`.
    assert!(
        node_9_reinterviewed_at
            .as_str()
            .is_some_and(|date| date > "2024-06-15T15:31:00.000000"),
        "node 9 must be served the date of this run's re-interview: {node_9_reinterviewed_at}"
    );
    let mut expected_node_9 = edited["nodes"]["9"].clone();
    expected_node_9["interview_version"] = json!(6);
    expected_node_9["last_interview"] = node_9_reinterviewed_at.clone();
    assert_eq!(
        recorded["nodes"]["9"], expected_node_9,
        "LegacyDataWriter records node 9's re-interview in its node file entry: version 6 and \
         the date that `/ws` served, and nothing else"
    );
    assert_eq!(
        recorded["nodes"]["8"], edited["nodes"]["8"],
        "node 8, stored at version 4, keeps its node file entry"
    );
    assert!(
        recorded_by_debounce,
        "the debounced write must record node 9's re-interview before stop()"
    );
    assert!(
        backup_bytes.as_deref() == Some(edited_bytes.as_slice()),
        "the node file must be written once, so that `.backup` holds the bytes the test wrote: \
         node 8's re-interview changes no entry and writes nothing"
    );
    assert_eq!(
        second_queue,
        vec![8],
        "at the restart node 8 is queued again and node 9 is not"
    );
    assert_eq!(
        restarted,
        [
            (json!(4), json!("2024-06-15T15:31:00.000000")),
            (json!(6), node_9_reinterviewed_at),
        ],
        "at the restart `get_node` serves node 8 as stored and node 9 as its re-interview left it"
    );
    assert!(
        snapshot_tree(&golden_storage_dir()) == fixture_bytes_before,
        "the golden storage fixture set must stay byte-identical"
    );
}

/// A node that `remove_node` removed while `--write-legacy-data false` kept its node file entry is
/// not queued for re-interview at the next start: the Controller store no longer holds it, so its
/// re-interview could only fail with `NodeNotExists` at every cycle (ticket 42).
#[tokio::test]
async fn legacy_data_store_restart_does_not_reinterview_nodes_removed_from_the_controller_store() {
    let fixture_bytes_before = snapshot_tree(&golden_storage_dir());
    let scratch = ScopedScratchDir::new("legacy-reinterview-removed-node");
    let storage_dir = prepare_scratch_storage(scratch.path(), SealKey::CommittedRaw);
    edit_node_file(&storage_dir, |node_file| {
        node_file["nodes"]["9"] = golden_node_6_at(node_file, 9, 7);
    });
    let vnet = Arc::new(VirtualFabricNetwork::new());
    let without_legacy_writes = || {
        MatterServerBuilder::new(support::local_options_with(
            &storage_dir,
            &["--write-legacy-data", "false"],
        ))
    };

    let first = LocalMatterServer::start_with(without_legacy_writes(), Arc::clone(&vnet)).await;
    let first_queue = first.server.ws_controller().nodes_requiring_reinterview();
    let writer_attached = first.server.legacy_data_writer().is_some();
    first
        .client
        .send_command(ApiCommand::RemoveNode, Some(json!({"node_id": 9})))
        .await
        .expect("remove_node 9");
    first
        .server
        .stop()
        .await
        .expect("stop the first MatterServer");
    drop(first);
    let kept_version = read_node_file(&storage_dir)
        .map(|node_file| node_file["nodes"]["9"]["interview_version"].clone());

    let second = LocalMatterServer::start_with(without_legacy_writes(), vnet).await;
    let second_queue = second.server.ws_controller().nodes_requiring_reinterview();
    let second_registered = second
        .server
        .ws_controller()
        .reinterview_processor_snapshot()
        .registered_node_count;
    second
        .server
        .stop()
        .await
        .expect("stop the second MatterServer");

    assert_eq!(
        first_queue,
        vec![9],
        "precondition: node 9 (version 7) is queued at the first start"
    );
    assert!(
        !writer_attached,
        "precondition: `--write-legacy-data false` attaches no LegacyDataWriter"
    );
    assert_eq!(
        kept_version,
        Some(json!(7)),
        "precondition: the node file keeps the removed node 9"
    );
    assert!(
        second_queue.is_empty(),
        "a node that the Controller store does not hold must not be queued: {second_queue:?}"
    );
    assert_eq!(
        second_registered, 0,
        "re-interview processor entries at the restart"
    );
    assert!(
        snapshot_tree(&golden_storage_dir()) == fixture_bytes_before,
        "the golden storage fixture set must stay byte-identical"
    );
}

/// A stored `interview_version` above 65535 is recorded as `u16::MAX`, not as 6, the version of a
/// node interviewed at the current data model, both when the node file is seeded at start and
/// when a migration report is applied (ticket 42, from ticket 41).
#[tokio::test]
async fn legacy_data_store_records_interview_versions_above_65535_as_u16_max() {
    let fixture_bytes_before = snapshot_tree(&golden_storage_dir());
    let scratch = ScopedScratchDir::new("legacy-interview-version-above-u16");
    let storage_dir = prepare_scratch_storage(scratch.path(), SealKey::CommittedRaw);
    edit_node_file(&storage_dir, |node_file| {
        // Python: 2**16
        node_file["nodes"]["9"] = golden_node_6_at(node_file, 9, 65_536);
    });

    let running =
        LocalMatterServer::start(&storage_dir, Arc::new(VirtualFabricNetwork::new())).await;
    let ws_controller = running.server.ws_controller();
    let seeded = (
        ws_controller.node_interview_version(9),
        ws_controller.nodes_requiring_reinterview(),
    );
    // A report that holds golden node 5 at 2**16 + 1 (Python: 2**16 + 1).
    ws_controller.apply_legacy_migration(&rs_matter_ws_controller::legacy::LegacyMigrationReport {
        node_interview_versions: BTreeMap::from([(5, 65_537)]),
        nodes_requiring_reinterview: vec![5],
        ..Default::default()
    });
    let applied = ws_controller.node_interview_version(5);
    running.server.stop().await.expect("stop the MatterServer");

    assert_eq!(
        seeded,
        (u16::MAX, vec![9]),
        "seeding records node 9's stored 65536 as u16::MAX and queues it for re-interview"
    );
    assert_eq!(
        applied,
        u16::MAX,
        "apply_legacy_migration records node 5's 65537 as u16::MAX"
    );
    assert!(
        snapshot_tree(&golden_storage_dir()) == fixture_bytes_before,
        "the golden storage fixture set must stay byte-identical"
    );
}

/// Golden node 6 under `node_id`, stored at `interview_version`.
fn golden_node_6_at(
    node_file: &serde_json::Value,
    node_id: u64,
    interview_version: u64,
) -> serde_json::Value {
    let mut node = node_file["nodes"]["6"].clone();
    node["node_id"] = json!(node_id);
    node["interview_version"] = json!(interview_version);
    node
}

/// The node file of `storage_dir` as JSON, or `None` while it cannot be read or parsed, as
/// between the two renames of a `LegacyDataWriter` write.
fn read_node_file(storage_dir: &std::path::Path) -> Option<serde_json::Value> {
    let bytes = fs::read(storage_dir.join(NODE_FILE_NAME)).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// The `interview_version` and `last_interview` that `get_node` serves for `node_id`, read from
/// the raw result, which `MatterWsClient` does not validate as `MatterNodeData`.
async fn served_interview(
    running: &LocalMatterServer,
    node_id: u64,
) -> (serde_json::Value, serde_json::Value) {
    let node = running
        .client
        .send_command(ApiCommand::GetNode, Some(json!({"node_id": node_id})))
        .await
        .unwrap_or_else(|e| panic!("get_node {node_id}: {e}"));
    (
        node["interview_version"].clone(),
        node["last_interview"].clone(),
    )
}
