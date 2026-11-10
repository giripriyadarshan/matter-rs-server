//! Migrated Commissioned Nodes are served only the attributes their Legacy Data Store node file
//! held, while a node this Controller commissions keeps the attributes rebuilt from its records
//! (ticket 34 of `.scratch/matter-rs-server/issues/`, research 04 finding F9).
//!
//! python-matter-server serves a node exactly as stored, and a node without attributes as `{}`.
//! Both tests run through `MatterServer` + `MatterWsClient` + `VirtualFabricNetwork` on scratch
//! copies of `fixtures/compat/golden-storage/` and leave the committed set byte-identical.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::sync::Arc;

use rs_matter_controller::virtual_net::VirtualFabricNetwork;
use rs_matter_ws_client::ApiCommand;
use serde_json::json;

use support::{
    LocalMatterServer, NODE_FILE_NAME, ScopedScratchDir, SealKey, add_commissionable_device,
    edit_node_file, golden_storage_dir, prepare_scratch_storage, snapshot_tree,
};

/// A node as python-matter-server writes it when it holds no attributes, for example after a
/// failed strict load or interview (research 04 section 3.3).
fn node_without_attributes(node_id: u64) -> serde_json::Value {
    json!({
        "node_id": node_id,
        "date_commissioned": "2024-05-01T09:00:00",
        "last_interview": "2024-05-01T09:00:00",
        "interview_version": 6,
        "available": false,
        "is_bridge": false,
        "attributes": {},
        "attribute_subscriptions": []
    })
}

/// The Attribute Paths of each node in the committed node file, keyed by Node ID.
fn committed_attribute_paths() -> BTreeMap<u64, BTreeSet<String>> {
    let path = golden_storage_dir().join("storage").join(NODE_FILE_NAME);
    let node_file: serde_json::Value =
        serde_json::from_slice(&fs::read(&path).expect("read the committed node file"))
            .expect("parse the committed node file");
    node_file["nodes"]
        .as_object()
        .expect("nodes object")
        .iter()
        .map(|(node_key, node)| {
            let paths = node["attributes"]
                .as_object()
                .expect("attributes object")
                .keys()
                .cloned()
                .collect();
            (node_key.parse().expect("decimal Node ID"), paths)
        })
        .collect()
}

#[tokio::test]
async fn migrated_nodes_are_served_exactly_the_attributes_their_node_file_held() {
    let fixture_bytes_before = snapshot_tree(&golden_storage_dir());
    let mut expected_paths = committed_attribute_paths();
    // Python, on the committed node file:
    //   import json
    //   nodes = json.load(open("fixtures/compat/golden-storage/storage/4558762474457838398.json"))["nodes"]
    //   print({k: len(v["attributes"]) for k, v in nodes.items()})  # {'5': 37, '6': 25}
    // Node 6 lacks `0/40/0`, `0/40/7`, `0/40/9`, `0/40/10`, and `0/40/21`.
    assert_eq!(expected_paths[&5].len(), 37);
    assert_eq!(expected_paths[&6].len(), 25);
    expected_paths.insert(7, BTreeSet::new());

    let scratch = ScopedScratchDir::new("migrated-node-attributes");
    let storage_dir = prepare_scratch_storage(scratch.path(), SealKey::CommittedRaw);
    edit_node_file(&storage_dir, |node_file| {
        node_file["nodes"]["7"] = node_without_attributes(7);
        node_file["last_node_id"] = json!(7);
    });

    let running =
        LocalMatterServer::start(&storage_dir, Arc::new(VirtualFabricNetwork::new())).await;
    assert_eq!(
        running.server.legacy_migration_report().imported_node_ids,
        vec![5, 6, 7]
    );

    // `(command, MatterNodeData JSON)` for every node each command serves.
    let mut served: Vec<(&str, serde_json::Value)> = Vec::new();
    let listening = running
        .client
        .start_listening()
        .await
        .expect("start_listening");
    for node in listening {
        let node = serde_json::to_value(node).expect("MatterNodeData JSON");
        served.push(("start_listening", node));
    }
    let listed = running
        .client
        .send_command(ApiCommand::GetNodes, None)
        .await
        .expect("get_nodes");
    for node in listed.as_array().expect("get_nodes array") {
        served.push(("get_nodes", node.clone()));
    }
    for node_id in expected_paths.keys() {
        let node = running
            .client
            .send_command(ApiCommand::GetNode, Some(json!({"node_id": node_id})))
            .await
            .expect("get_node");
        served.push(("get_node", node));
    }
    running.server.stop().await.expect("stop MatterServer");

    let mut mismatches = Vec::new();
    for command in ["start_listening", "get_nodes", "get_node"] {
        let node_ids: BTreeSet<u64> = served
            .iter()
            .filter(|(served_by, _)| *served_by == command)
            .map(|(_, node)| node["node_id"].as_u64().expect("node_id"))
            .collect();
        if node_ids != BTreeSet::from([5, 6, 7]) {
            mismatches.push(format!(
                "{command} served nodes {node_ids:?}, expected 5, 6, 7"
            ));
        }
    }
    for (command, node) in &served {
        let node_id = node["node_id"].as_u64().expect("node_id");
        let paths: BTreeSet<String> = node["attributes"]
            .as_object()
            .expect("attributes object")
            .keys()
            .cloned()
            .collect();
        let expected = &expected_paths[&node_id];
        let not_stored: Vec<&String> = paths.difference(expected).collect();
        let not_served: Vec<&String> = expected.difference(&paths).collect();
        if !not_stored.is_empty() || !not_served.is_empty() {
            mismatches.push(format!(
                "{command} node {node_id}: served paths missing from its node file \
                 {not_stored:?}, stored paths not served {not_served:?}"
            ));
        }
        // Neither node file of 6 and 7 holds `0/40/21` or `0/40/0`, the only sources of
        // `matter_version`, and node 7 holds no Descriptor `PartsList` for `endpoint_parents`.
        if node_id != 5 && node.get("matter_version").is_some() {
            mismatches.push(format!(
                "{command} node {node_id}: served matter_version {}",
                node["matter_version"]
            ));
        }
        if node_id == 7 && node.get("endpoint_parents").is_some() {
            mismatches.push(format!(
                "{command} node 7: served endpoint_parents {}",
                node["endpoint_parents"]
            ));
        }
    }
    assert!(
        mismatches.is_empty(),
        "migrated nodes must be served exactly the attributes their node file held:\n{}",
        mismatches.join("\n")
    );
    assert!(
        snapshot_tree(&golden_storage_dir()) == fixture_bytes_before,
        "the golden storage fixture set must stay byte-identical"
    );
}

#[tokio::test]
async fn node_commissioned_by_this_controller_keeps_attributes_rebuilt_from_its_records() {
    let fixture_bytes_before = snapshot_tree(&golden_storage_dir());
    let scratch = ScopedScratchDir::new("commissioned-node-attributes");
    let storage_dir = prepare_scratch_storage(scratch.path(), SealKey::CommittedRaw);
    let vnet = Arc::new(VirtualFabricNetwork::new());
    let qr_code = add_commissionable_device(
        &vnet,
        "REBUILT-ATTRIBUTES-NODE",
        3840,
        0x8034,
        "192.168.34.10:5540",
    );
    let running = LocalMatterServer::start(&storage_dir, Arc::clone(&vnet)).await;

    let commissioned = running
        .client
        .send_command(
            ApiCommand::CommissionWithCode,
            Some(json!({"code": qr_code, "network_only": true})),
        )
        .await
        .expect("commission_with_code");
    let node_id = commissioned["node_id"].as_u64().expect("new node_id");
    let node = running
        .client
        .send_command(ApiCommand::GetNode, Some(json!({"node_id": node_id})))
        .await
        .expect("get_node");
    let device = vnet
        .find_operational_device(node_id)
        .expect("commissioned virtual device");
    running.server.stop().await.expect("stop MatterServer");

    // The expected values are the configuration of the Commissionable Node this test added, which
    // its Commissioning Session read into the node's records. No attribute value is stored for
    // such a node, so these paths exist only because they are rebuilt from those records.
    let attributes = &node["attributes"];
    let basic_info = &device.basic_info;
    for (path, expected) in [
        ("0/40/1", json!(basic_info.vendor_name)),
        ("0/40/2", json!(basic_info.vid)),
        ("0/40/3", json!(basic_info.product_name)),
        ("0/40/4", json!(basic_info.pid)),
        ("0/40/10", json!(basic_info.sw_ver_str)),
        ("0/40/15", json!(basic_info.serial_no)),
        ("1/6/0", json!(false)),
    ] {
        assert_eq!(
            attributes.get(path),
            Some(&expected),
            "node {node_id} `{path}`"
        );
    }
    assert_eq!(basic_info.pid, 0x8034);
    assert!(!device.endpoints.is_empty(), "device Endpoint Tree");
    for endpoint in &device.endpoints {
        let ep = endpoint.endpoint_id;
        for (path, expected) in [
            (format!("{ep}/29/1"), json!(endpoint.server_clusters)),
            (format!("{ep}/29/3"), json!(endpoint.parts_list)),
        ] {
            assert_eq!(
                attributes.get(path.as_str()),
                Some(&expected),
                "node {node_id} `{path}`"
            );
        }
    }
    assert!(
        snapshot_tree(&golden_storage_dir()) == fixture_bytes_before,
        "the golden storage fixture set must stay byte-identical"
    );
}
