//! Real-format python-matter-server compatibility set (`fixtures/compat/python-matter-server-8.1.2/`,
//! ticket 32).
//!
//! The set holds Legacy Data Stores that python-matter-server 8.1.2 and the CHIP SDK it pins
//! (`home-assistant-chip-core` 2025.7.0) wrote in a sandbox, and what python-matter-server serves
//! from them. Its expectations come from python-matter-server's own code, the SDK's TLV reader, and
//! Python `cryptography`, never from this repository's code (the set's `README.md`). Each test
//! migrates a scratch copy under `target/test-scratch/` through `MatterServer` + `MatterWsClient` +
//! `VirtualFabricNetwork` and leaves `fixtures/` byte-identical.
//!
//! [`PENDING`] lists every node field, attribute, and migrated certificate field that this
//! repository does not serve or keep as python-matter-server did, with the ticket that owns it.
//! Every other value must match its expectation, and every pending value must still differ from
//! it, so the list can only shrink. It lives here, not in the digest-pinned set, so that the change
//! that closes a gap removes the entry without touching `fixtures/`.
//!
//! The set's certificates expire on 2030-12-30. No test here reads the wall clock to judge them:
//! validity fields are compared as numbers with the committed expectations.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use matter_rs_server::MatterServerBuilder;
use rs_matter_controller::rs_matter::cert::DecodedMatterCert;
use rs_matter_controller::virtual_net::VirtualFabricNetwork;
use rs_matter_ws_client::{ApiCommand, MatterWsClient};
use serde_json::{Value, json};

use support::{
    LocalMatterServer, ScopedScratchDir, certificate_fields, commission_new_device,
    expected_certificate_field, local_options_with, prepare_python_matter_server_storage,
    python_matter_server_set_dir, read_attribute_value, read_python_matter_server_expected,
    snapshot_tree,
};

/// The Home Assistant add-on storage: vendor 4939, Fabric 2, three Commissioned Nodes.
const STORAGE_HA: &str = "storage-ha";

/// One Certificate Authority with Fabric `(65521, 1)` (index 1) and Fabric `(4939, 2)` (index 2),
/// and a node file for Fabric 2 only.
const STORAGE_MULTI_FABRIC: &str = "storage-multi-fabric";

/// Where a pending value is served or kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PendingAt<'a> {
    /// A field of a Commissioned Node that `start_listening` serves, other than `attributes`.
    NodeField { node_id: u64, field: &'a str },
    /// An Attribute Path of a Commissioned Node, served by `start_listening` and `read_attribute`.
    Attribute { node_id: u64, path: &'a str },
    /// A field of the migrated RCAC (`"rcac"`) or ICAC (`"icac"`) of `storage-ha`, as a newly
    /// commissioned device receives it, named as in the TLV form of
    /// `expected/fabric-certificates.json`.
    Certificate {
        certificate: &'a str,
        field: &'a str,
    },
}

/// A value that this repository does not serve or keep as python-matter-server 8.1.2 did.
#[derive(Debug, Clone, Copy)]
struct Pending {
    storage: &'static str,
    at: PendingAt<'static>,
    /// The ticket that owns the difference, and what it decided.
    owner: &'static str,
}

/// Why `attribute_subscriptions` differs.
const SUBSCRIPTIONS: &str = "ticket 31 item C (closed): /ws serves `attribute_subscriptions` as \
     [] (ADR-0002 Guardrail 1), and migration logs the stored set; python-matter-server 8.1.2 \
     serves the stored set as its parse_value reads it, which drops the null wildcards";

/// Why `available` differs.
const AVAILABILITY: &str = "ticket 30 (closed): `available` follows the Node Subscription, and \
     rs-matter-controller's MatterControllerBuilder::build() establishes a migrated node's \
     subscription without contacting a device, so it starts Connected on the Virtual Fabric \
     Network; python-matter-server serves false until its own subscription is set up";

/// Why `date_commissioned` and `last_interview` differ.
const TIMESTAMPS: &str = "ticket 31 item B (closed): ADR-0002 Guardrail 1 renders \
     YYYY-MM-DDTHH:MM:SS.mmm000 with the milliseconds truncated; python-matter-server serves \
     orjson's microseconds, and no fraction when it is zero";

/// Why the subject of the migrated RCAC and ICAC differs.
const CERTIFICATE_SUBJECT: &str = "ticket 28 (open), decision 3: migration re-mints the RCAC and \
     ICAC with a Fabric ID in their subject; it is to keep the subject of the certificate it \
     replaces, which has none";

/// Why the serial and validity of the migrated RCAC and ICAC differ.
const CERTIFICATE_SERIAL_AND_VALIDITY: &str = "ticket 28 (open), decision 4: the re-minted RCAC \
     and ICAC keep the serial and validity that rs-matter-controller mints (2022-03-07 to \
     2042-03-07), not the CHIP SDK's (serial 1, 2021-01-01 to 2030-12-30)";

/// Why the key identifiers of the migrated RCAC and ICAC differ.
const CERTIFICATE_KEY_IDENTIFIERS: &str = "ticket 28 (open), blocked upstream: \
     rs-matter-controller derives key identifiers from a truncated SHA-256 where the CHIP SDK \
     uses SHA-1, and CertBuilder::build takes no key identifier";

/// A pending node field of `storage`.
const fn node_field(
    storage: &'static str,
    node_id: u64,
    field: &'static str,
    owner: &'static str,
) -> Pending {
    Pending {
        storage,
        at: PendingAt::NodeField { node_id, field },
        owner,
    }
}

/// A pending field of the migrated RCAC or ICAC of `storage-ha`.
const fn certificate_field(
    certificate: &'static str,
    field: &'static str,
    owner: &'static str,
) -> Pending {
    Pending {
        storage: STORAGE_HA,
        at: PendingAt::Certificate { certificate, field },
        owner,
    }
}

/// Every value that still differs from the set's expectations. Remove an entry when its value
/// starts to match; the tests fail until then.
const PENDING: &[Pending] = &[
    node_field(STORAGE_HA, 5, "attribute_subscriptions", SUBSCRIPTIONS),
    node_field(STORAGE_HA, 5, "available", AVAILABILITY),
    node_field(STORAGE_HA, 6, "available", AVAILABILITY),
    node_field(STORAGE_HA, 7, "available", AVAILABILITY),
    node_field(STORAGE_HA, 5, "date_commissioned", TIMESTAMPS),
    node_field(STORAGE_HA, 5, "last_interview", TIMESTAMPS),
    node_field(STORAGE_HA, 6, "date_commissioned", TIMESTAMPS),
    node_field(STORAGE_HA, 6, "last_interview", TIMESTAMPS),
    node_field(STORAGE_HA, 7, "date_commissioned", TIMESTAMPS),
    node_field(STORAGE_HA, 7, "last_interview", TIMESTAMPS),
    node_field(
        STORAGE_MULTI_FABRIC,
        5,
        "attribute_subscriptions",
        SUBSCRIPTIONS,
    ),
    node_field(STORAGE_MULTI_FABRIC, 5, "available", AVAILABILITY),
    node_field(STORAGE_MULTI_FABRIC, 5, "date_commissioned", TIMESTAMPS),
    node_field(STORAGE_MULTI_FABRIC, 5, "last_interview", TIMESTAMPS),
    certificate_field("rcac", "subject", CERTIFICATE_SUBJECT),
    certificate_field("icac", "subject", CERTIFICATE_SUBJECT),
    certificate_field("rcac", "serial", CERTIFICATE_SERIAL_AND_VALIDITY),
    certificate_field("icac", "serial", CERTIFICATE_SERIAL_AND_VALIDITY),
    certificate_field(
        "rcac",
        "not_before_matter_epoch_s",
        CERTIFICATE_SERIAL_AND_VALIDITY,
    ),
    certificate_field(
        "icac",
        "not_before_matter_epoch_s",
        CERTIFICATE_SERIAL_AND_VALIDITY,
    ),
    certificate_field(
        "rcac",
        "not_after_matter_epoch_s",
        CERTIFICATE_SERIAL_AND_VALIDITY,
    ),
    certificate_field(
        "icac",
        "not_after_matter_epoch_s",
        CERTIFICATE_SERIAL_AND_VALIDITY,
    ),
    certificate_field(
        "rcac",
        "subject_key_identifier",
        CERTIFICATE_KEY_IDENTIFIERS,
    ),
    certificate_field(
        "icac",
        "subject_key_identifier",
        CERTIFICATE_KEY_IDENTIFIERS,
    ),
    certificate_field(
        "rcac",
        "authority_key_identifier",
        CERTIFICATE_KEY_IDENTIFIERS,
    ),
    certificate_field(
        "icac",
        "authority_key_identifier",
        CERTIFICATE_KEY_IDENTIFIERS,
    ),
];

/// One Fabric of a storage, as `expected/server-info.json` lists it.
struct ExpectedFabric {
    vendor_id: u16,
    fabric_id: u64,
    chip_fabric_index: u8,
    node_file: Option<String>,
    server_info: Value,
}

impl ExpectedFabric {
    fn compressed_fabric_id(&self) -> u64 {
        self.server_info["compressed_fabric_id"]
            .as_u64()
            .expect("compressed_fabric_id")
    }
}

/// The Fabrics of `storage` in `expected/server-info.json`, in `chip.json` order.
fn expected_fabrics(storage: &str) -> Vec<ExpectedFabric> {
    read_python_matter_server_expected("server-info.json")[storage]
        .as_array()
        .unwrap_or_else(|| panic!("server-info.json lists no Fabric for {storage}"))
        .iter()
        .map(|entry| ExpectedFabric {
            vendor_id: u16::try_from(entry["vendor_id"].as_u64().expect("vendor_id"))
                .expect("16-bit vendor ID"),
            fabric_id: entry["fabric_id"].as_u64().expect("fabric_id"),
            chip_fabric_index: u8::try_from(
                entry["chip_fabric_index"]
                    .as_u64()
                    .expect("chip_fabric_index"),
            )
            .expect("8-bit fabric index"),
            node_file: entry["node_file"].as_str().map(str::to_string),
            server_info: entry["server_info"].clone(),
        })
        .collect()
}

/// Start a Matter Server on `storage_dir` for one Fabric, as `--vendorid <vendor_id> --fabricid
/// <fabric_id>`, which migrates the Legacy Data Store on first start.
async fn start_for_fabric(
    storage_dir: &Path,
    fabric: &ExpectedFabric,
    vnet: Arc<VirtualFabricNetwork>,
) -> LocalMatterServer {
    let vendor_id = fabric.vendor_id.to_string();
    let fabric_id = fabric.fabric_id.to_string();
    let options = local_options_with(
        storage_dir,
        &[
            "--vendorid",
            vendor_id.as_str(),
            "--fabricid",
            fabric_id.as_str(),
        ],
    );
    LocalMatterServer::start_with(
        MatterServerBuilder::new(options).with_legacy_debounce_delay(Duration::from_millis(40)),
        vnet,
    )
    .await
}

/// The differences between what `/ws` served and the expectations.
#[derive(Debug, Default)]
struct Differences {
    /// Values that differ from their expectation and are not in [`PENDING`].
    unexpected: Vec<String>,
    /// Entries of [`PENDING`] whose value now matches its expectation everywhere it is served.
    now_matching: Vec<String>,
}

impl Differences {
    /// Compare `expected` with each `(channel, served)` value of one pending-able value.
    fn compare(
        &mut self,
        storage: &str,
        at: PendingAt<'_>,
        expected: &Value,
        served: &[(&str, Option<&Value>)],
    ) {
        let mismatches: Vec<String> = served
            .iter()
            .filter(|(_, value)| *value != Some(expected))
            .map(|(channel, value)| {
                format!("{storage} {at:?}: {channel} served {value:?}, expected {expected}")
            })
            .collect();
        match pending_entry(storage, at) {
            None => self.unexpected.extend(mismatches),
            Some(entry) if mismatches.is_empty() => self.now_matching.push(format!(
                "{storage} {at:?} now matches {expected}; remove its PENDING entry ({})",
                entry.owner
            )),
            Some(_) => {}
        }
    }

    fn assert_none(&self, context: &str) {
        assert!(
            self.unexpected.is_empty() && self.now_matching.is_empty(),
            "{context}:\nunexpected differences:\n{}\npending entries that now match:\n{}",
            self.unexpected.join("\n"),
            self.now_matching.join("\n")
        );
    }
}

/// The [`PENDING`] entry for `at` in `storage`, if any.
fn pending_entry(storage: &str, at: PendingAt<'_>) -> Option<&'static Pending> {
    PENDING
        .iter()
        .find(|entry| entry.storage == storage && entry.at == at)
}

/// What `start_listening` serves, as raw `/ws` JSON keyed by node ID.
async fn served_nodes(client: &MatterWsClient) -> BTreeMap<u64, Value> {
    let nodes = client
        .send_command(ApiCommand::StartListening, None)
        .await
        .expect("start_listening");
    nodes
        .as_array()
        .expect("start_listening serves an array")
        .iter()
        .map(|node| (node["node_id"].as_u64().expect("node_id"), node.clone()))
        .collect()
}

/// What `read_attribute` serves for every Attribute Path of `expected_nodes`, one path per
/// command.
async fn read_every_attribute(
    client: &MatterWsClient,
    expected_nodes: &Value,
) -> BTreeMap<(u64, String), Option<Value>> {
    let mut reads = BTreeMap::new();
    for (node_key, node) in expected_nodes.as_object().expect("nodes object") {
        let node_id: u64 = node_key.parse().expect("node ID key");
        for path in node["attributes"].as_object().expect("attributes").keys() {
            let value = read_attribute_value(client, node_id, path).await;
            reads.insert((node_id, path.clone()), value);
        }
    }
    reads
}

/// Compare the served nodes, and the `read_attribute` results in `reads` when given, with
/// `expected_nodes` (an object of node ID to node, as `expected/nodes.json` holds them). Every
/// node field and Attribute Path that python-matter-server served is compared, and no other
/// Attribute Path may be served. Node fields that python-matter-server never served, such as
/// `matter_version` and `endpoint_parents` of schema 14 (ADR-0002), are not compared.
fn compare_nodes(
    storage: &str,
    expected_nodes: &Value,
    served: &BTreeMap<u64, Value>,
    reads: Option<&BTreeMap<(u64, String), Option<Value>>>,
) -> Differences {
    let mut differences = Differences::default();
    let expected_nodes = expected_nodes.as_object().expect("nodes object");
    let expected_ids: BTreeSet<u64> = expected_nodes
        .keys()
        .map(|key| key.parse().expect("node ID key"))
        .collect();
    let served_ids: BTreeSet<u64> = served.keys().copied().collect();
    if served_ids != expected_ids {
        differences.unexpected.push(format!(
            "{storage}: start_listening served nodes {served_ids:?}, expected {expected_ids:?}"
        ));
    }
    for (node_key, expected_node) in expected_nodes {
        let node_id: u64 = node_key.parse().expect("node ID key");
        let Some(served_node) = served.get(&node_id) else {
            continue;
        };
        for (field, expected) in expected_node.as_object().expect("node object") {
            if field == "attributes" {
                continue;
            }
            let at = PendingAt::NodeField { node_id, field };
            differences.compare(
                storage,
                at,
                expected,
                &[("start_listening", served_node.get(field))],
            );
        }
        let expected_attributes = expected_node["attributes"].as_object().expect("attributes");
        let served_attributes = served_node["attributes"]
            .as_object()
            .expect("served attributes");
        for path in served_attributes.keys() {
            if !expected_attributes.contains_key(path) {
                differences.unexpected.push(format!(
                    "{storage} node {node_id}: start_listening serves `{path}`, which \
                     python-matter-server did not store"
                ));
            }
        }
        for (path, expected) in expected_attributes {
            let mut channels = vec![("start_listening", served_attributes.get(path))];
            if let Some(reads) = reads {
                channels.push((
                    "read_attribute",
                    reads.get(&(node_id, path.clone())).and_then(Option::as_ref),
                ));
            }
            let at = PendingAt::Attribute { node_id, path };
            differences.compare(storage, at, expected, &channels);
        }
    }
    differences
}

/// Compare the migrated RCAC and ICAC that a newly commissioned device received with the TLV
/// form of the python-matter-server certificates in `expected` (one Fabric of
/// `expected/fabric-certificates.json`).
fn compare_certificates(
    storage: &str,
    expected: &Value,
    rcac: &DecodedMatterCert,
    icac: &DecodedMatterCert,
) -> Differences {
    let mut differences = Differences::default();
    for (name, migrated) in [("rcac", rcac), ("icac", icac)] {
        let expected_tlv = &expected[name]["tlv"];
        for (field, served) in certificate_fields(migrated) {
            let expected_value = expected_certificate_field(expected_tlv, field);
            let at = PendingAt::Certificate {
                certificate: name,
                field,
            };
            differences.compare(
                storage,
                at,
                &expected_value,
                &[("newly commissioned device", Some(&served))],
            );
        }
    }
    differences
}

// ============================================================================
// 1. `storage-ha`: Server Info, Commissioned Nodes, and the migrated Fabric
// ============================================================================

/// `storage-ha`, migrated with `--vendorid 4939 --fabricid 2` as the Home Assistant add-on runs
/// python-matter-server, serves the expected Server Info, and every node field and attribute
/// through `start_listening` and `read_attribute`, except the [`PENDING`] ones, which still differ.
/// A newly commissioned device receives an RCAC and an ICAC with the python-matter-server CA keys;
/// their other fields are pending (ticket 28).
#[tokio::test]
async fn python_matter_server_ha_storage_serves_what_python_matter_server_served() {
    let fixture_bytes_before = snapshot_tree(&python_matter_server_set_dir());
    let fabrics = expected_fabrics(STORAGE_HA);
    let [fabric] = fabrics.as_slice() else {
        panic!("storage-ha holds one Fabric");
    };
    let expected_nodes = read_python_matter_server_expected("nodes.json")[STORAGE_HA].clone();
    let expected_certificates = read_python_matter_server_expected("fabric-certificates.json")
        [STORAGE_HA][fabric.chip_fabric_index.to_string()]
    .clone();

    let scratch = ScopedScratchDir::new("pms-ha");
    let storage_dir = prepare_python_matter_server_storage(scratch.path(), STORAGE_HA);
    let running =
        start_for_fabric(&storage_dir, fabric, Arc::new(VirtualFabricNetwork::new())).await;

    let report = running.server.legacy_migration_report().clone();
    let server_info = serde_json::to_value(running.client.server_info()).expect("Server Info JSON");
    let served = served_nodes(&running.client).await;
    let reads = read_every_attribute(&running.client, &expected_nodes).await;
    let (rcac, icac, device_compressed_fabric_id) = commission_new_device(&running).await;
    running.server.stop().await.expect("stop MatterServer");

    assert!(
        report.migrated,
        "first start migrates the Legacy Data Store"
    );
    assert!(report.loaded_from_main_file && !report.loaded_from_backup_file);
    assert_eq!(
        report.compressed_fabric_id,
        Some(fabric.compressed_fabric_id())
    );
    assert_eq!(report.imported_node_ids, vec![5, 6, 7]);
    for (field, expected) in fabric.server_info.as_object().expect("server_info object") {
        assert_eq!(
            server_info.get(field),
            Some(expected),
            "Server Info `{field}` differs from expected/server-info.json"
        );
    }
    compare_nodes(STORAGE_HA, &expected_nodes, &served, Some(&reads))
        .assert_none("storage-ha Commissioned Nodes");
    assert_eq!(device_compressed_fabric_id, fabric.compressed_fabric_id());
    compare_certificates(STORAGE_HA, &expected_certificates, &rcac, &icac)
        .assert_none("storage-ha migrated RCAC and ICAC");
    assert!(
        snapshot_tree(&python_matter_server_set_dir()) == fixture_bytes_before,
        "fixtures/compat/python-matter-server-8.1.2/ must stay byte-identical"
    );
}

// ============================================================================
// 2. `storage-multi-fabric`: each Fabric of one Certificate Authority
// ============================================================================

/// `storage-multi-fabric`, migrated once per Fabric, selects that Fabric: Server Info names it,
/// and only Fabric 2, which has a node file, serves Commissioned Nodes.
#[tokio::test]
async fn python_matter_server_multi_fabric_storage_migrates_each_fabric() {
    let fixture_bytes_before = snapshot_tree(&python_matter_server_set_dir());
    let fabrics = expected_fabrics(STORAGE_MULTI_FABRIC);
    assert_eq!(fabrics.len(), 2, "storage-multi-fabric holds two Fabrics");
    let nodes_of_the_node_file =
        read_python_matter_server_expected("nodes.json")[STORAGE_MULTI_FABRIC].clone();

    for fabric in &fabrics {
        let context = format!(
            "storage-multi-fabric Fabric {} of vendor {} (chip.json fabric index {})",
            fabric.fabric_id, fabric.vendor_id, fabric.chip_fabric_index
        );
        let expected_nodes = if fabric.node_file.is_some() {
            nodes_of_the_node_file.clone()
        } else {
            json!({})
        };
        let scratch = ScopedScratchDir::new("pms-multi-fabric");
        let storage_dir =
            prepare_python_matter_server_storage(scratch.path(), STORAGE_MULTI_FABRIC);
        let running =
            start_for_fabric(&storage_dir, fabric, Arc::new(VirtualFabricNetwork::new())).await;

        let report = running.server.legacy_migration_report().clone();
        let server_info =
            serde_json::to_value(running.client.server_info()).expect("Server Info JSON");
        let served = served_nodes(&running.client).await;
        let reads = read_every_attribute(&running.client, &expected_nodes).await;
        running.server.stop().await.expect("stop MatterServer");

        assert!(report.migrated, "{context}: first start migrates");
        assert_eq!(
            report.compressed_fabric_id,
            Some(fabric.compressed_fabric_id()),
            "{context}"
        );
        assert_eq!(
            report.loaded_from_main_file,
            fabric.node_file.is_some(),
            "{context}"
        );
        for (field, expected) in fabric.server_info.as_object().expect("server_info object") {
            assert_eq!(
                server_info.get(field),
                Some(expected),
                "{context}: Server Info `{field}` differs from expected/server-info.json"
            );
        }
        compare_nodes(STORAGE_MULTI_FABRIC, &expected_nodes, &served, Some(&reads))
            .assert_none(&context);
    }
    assert!(
        snapshot_tree(&python_matter_server_set_dir()) == fixture_bytes_before,
        "fixtures/compat/python-matter-server-8.1.2/ must stay byte-identical"
    );
}

// ============================================================================
// 3. Node file variants derived at test time
// ============================================================================

/// A broken node file, as python-matter-server 6.6.1 and earlier could leave it, which renamed the
/// main file to the backup and then wrote the main file without an atomic rename.
#[derive(Debug, Clone, Copy)]
enum BrokenMainFile {
    /// The main file cut in half, as a crash during that write leaves it.
    Truncated,
    /// No main file, as a crash between the rename and the write leaves it.
    Missing,
}

/// With the main node file truncated or missing, migration reads `.json.backup`, as
/// python-matter-server's `StorageController._load` does (`matter_server/server/storage.py`,
/// lines 106-126 at tag 8.1.2), and serves its nodes. The backup holds the first start's save,
/// whose nodes python-matter-server serves exactly as the main file's.
#[tokio::test]
async fn python_matter_server_backup_node_file_replaces_a_truncated_or_missing_main_file() {
    let fixture_bytes_before = snapshot_tree(&python_matter_server_set_dir());
    let fabrics = expected_fabrics(STORAGE_HA);
    let [fabric] = fabrics.as_slice() else {
        panic!("storage-ha holds one Fabric");
    };
    let expected_nodes = read_python_matter_server_expected("nodes.json")[STORAGE_HA].clone();
    let node_file = fabric.node_file.as_deref().expect("node file");

    for broken in [BrokenMainFile::Truncated, BrokenMainFile::Missing] {
        let scratch = ScopedScratchDir::new("pms-ha-backup");
        let storage_dir = prepare_python_matter_server_storage(scratch.path(), STORAGE_HA);
        let main_file = storage_dir.join(node_file);
        match broken {
            BrokenMainFile::Truncated => {
                let bytes = fs::read(&main_file).expect("read the scratch node file");
                fs::write(&main_file, &bytes[..bytes.len() / 2])
                    .expect("truncate the scratch node file");
            }
            BrokenMainFile::Missing => {
                fs::remove_file(&main_file).expect("remove the scratch node file");
            }
        }
        let running =
            start_for_fabric(&storage_dir, fabric, Arc::new(VirtualFabricNetwork::new())).await;
        let report = running.server.legacy_migration_report().clone();
        let served = served_nodes(&running.client).await;
        running.server.stop().await.expect("stop MatterServer");

        assert!(report.migrated, "{broken:?}: first start migrates");
        assert!(
            report.loaded_from_backup_file && !report.loaded_from_main_file,
            "{broken:?}: migration reads the backup, report {report:?}"
        );
        compare_nodes(STORAGE_HA, &expected_nodes, &served, None)
            .assert_none(&format!("storage-ha with the main node file {broken:?}"));
    }
    assert!(
        snapshot_tree(&python_matter_server_set_dir()) == fixture_bytes_before,
        "fixtures/compat/python-matter-server-8.1.2/ must stay byte-identical"
    );
}

/// An orphan `"8": null` entry, which python-matter-server before 5.3.0 could leave in `nodes`, is
/// skipped as python-matter-server 8.1.2 skips and removes it
/// (`matter_server/server/device_controller.py`, lines 195-200 and 221-223 at tag 8.1.2): nodes 5,
/// 6, and 7 are served as expected, and node 8 is not served.
#[tokio::test]
async fn python_matter_server_orphan_null_node_entry_is_skipped() {
    let fixture_bytes_before = snapshot_tree(&python_matter_server_set_dir());
    let fabrics = expected_fabrics(STORAGE_HA);
    let [fabric] = fabrics.as_slice() else {
        panic!("storage-ha holds one Fabric");
    };
    let expected_nodes = read_python_matter_server_expected("nodes.json")[STORAGE_HA].clone();
    let node_file = fabric.node_file.as_deref().expect("node file");

    let scratch = ScopedScratchDir::new("pms-ha-null-node");
    let storage_dir = prepare_python_matter_server_storage(scratch.path(), STORAGE_HA);
    for file_name in [node_file.to_string(), format!("{node_file}.backup")] {
        let path = storage_dir.join(file_name);
        let text = fs::read_to_string(&path).expect("read the scratch node file");
        // python-matter-server writes `nodes` with orjson's 2-space indent.
        let nodes_start = "  \"nodes\": {\n";
        assert_eq!(text.matches(nodes_start).count(), 1, "{}", path.display());
        let edited = text.replacen(nodes_start, &format!("{nodes_start}    \"8\": null,\n"), 1);
        fs::write(&path, edited).expect("write the scratch node file");
    }
    let running =
        start_for_fabric(&storage_dir, fabric, Arc::new(VirtualFabricNetwork::new())).await;
    let report = running.server.legacy_migration_report().clone();
    let served = served_nodes(&running.client).await;
    running.server.stop().await.expect("stop MatterServer");

    assert!(report.migrated && report.loaded_from_main_file);
    assert_eq!(report.imported_node_ids, vec![5, 6, 7]);
    compare_nodes(STORAGE_HA, &expected_nodes, &served, None)
        .assert_none("storage-ha with an orphan null node entry");
    assert!(
        snapshot_tree(&python_matter_server_set_dir()) == fixture_bytes_before,
        "fixtures/compat/python-matter-server-8.1.2/ must stay byte-identical"
    );
}

// ============================================================================
// 4. The pending list itself
// ============================================================================

/// Every [`PENDING`] entry names a value of the set's expectations that a test compares, so a
/// typo cannot hide a difference: node fields and attributes of `expected/nodes.json`, and
/// certificate fields of the TLV forms in `expected/fabric-certificates.json` for `storage-ha`,
/// the one storage whose migrated certificates a test compares.
#[test]
fn pending_entries_name_compared_values_of_the_expectations() {
    let nodes = read_python_matter_server_expected("nodes.json");
    let certificates = read_python_matter_server_expected("fabric-certificates.json");
    for entry in PENDING {
        let found = match entry.at {
            PendingAt::NodeField { node_id, field } => {
                field != "attributes"
                    && nodes[entry.storage][node_id.to_string()]
                        .get(field)
                        .is_some()
            }
            PendingAt::Attribute { node_id, path } => {
                nodes[entry.storage][node_id.to_string()]["attributes"]
                    .get(path)
                    .is_some()
            }
            PendingAt::Certificate { certificate, field } => {
                entry.storage == STORAGE_HA
                    && ["rcac", "icac"].contains(&certificate)
                    && certificates[STORAGE_HA].as_object().is_some_and(|fabrics| {
                        fabrics
                            .values()
                            .all(|fabric| fabric[certificate]["tlv"].get(field).is_some())
                    })
            }
        };
        assert!(
            found,
            "PENDING entry {entry:?} names no compared expected value"
        );
    }
}
