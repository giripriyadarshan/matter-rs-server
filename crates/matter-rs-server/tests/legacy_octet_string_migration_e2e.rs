//! Legacy Data Store migration of octet strings through the Cluster Codec Registry.
//!
//! python-matter-server writes every octet string in `<compressed_fabric_id>.json` as padded
//! standard base64. A migrated Commissioned Node must serve each modeled octet string on `/ws`
//! exactly as stored, never the base64 encoding of the base64 text. The test copies the committed
//! `fixtures/compat/golden-storage/storage/` set into a scratch directory under
//! `target/test-scratch/`, replaces the scratch copy of the node file with one written the way
//! python-matter-server writes it, and leaves `fixtures/` byte-identical. Every expected value is a
//! literal checked with Python 3 (`base64` with the standard alphabet and padding, or `datetime`);
//! each comment names the expression it was copied from.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use matter_rs_server::server::DEFAULT_SEAL_KEY_FILE;
use matter_rs_server::{CliOptions, MatterServerBuilder, MatterTracingLayer};
use rs_matter_controller::virtual_net::VirtualFabricNetwork;
use rs_matter_ws_client::{ApiCommand, MatterWsClient};
use serde_json::json;
use tracing::field::{Field, Visit};
use tracing::{Event, Level, Subscriber};
use tracing_subscriber::Layer;
use tracing_subscriber::layer::{Context, SubscriberExt as _};

/// Name of the golden set's node file: the compressed Fabric ID of its `chip.json`.
const NODE_FILE_NAME: &str = "4558762474457838398.json";
const SEAL_KEY_RAW_FILE: &str = "seal-master.key.bin";

/// Unmodeled vendor cluster `0xFFF1FC00`.
const VENDOR_CLUSTER_ID: u64 = 4_294_048_768;

/// `0/49/1` field `0` (`NetworkCommissioning.Networks.NetworkID`, the Wi-Fi SSID `GoldenWiFi`):
/// 10 bytes, two `=` of padding.
/// Python: base64.b64encode(b"GoldenWiFi") == b"R29sZGVuV2lGaQ=="
const NETWORK_ID_B64: &str = "R29sZGVuV2lGaQ==";

/// `0/62/1` field `1` (`OperationalCredentials.Fabrics.RootPublicKey`): the golden set's 65-byte
/// Root CA public key, one `=` of padding, with `+` and `/`.
/// Python: base64.b64encode(bytes.fromhex("0441c8d85ba9e970212836f4eff55e398886e5eb4eb059713e9be4374193ccf14603ffb30fac70de5620de72d50e4814a0b6670800bb95ce51e7ce4a1c5db2c81a"))
const ROOT_PUBLIC_KEY_B64: &str =
    "BEHI2Fup6XAhKDb07/VeOYiG5etOsFlxPpvkN0GTzPFGA/+zD6xw3lYg3nLVDkgUoLZnCAC7lc5R585KHF2yyBo=";

/// `0/62/4` (`OperationalCredentials.TrustedRootCertificates`) entry. Migration and `/ws` treat it
/// as an opaque octet string, so a 12-byte stand-in for a certificate keeps the literal short:
/// no padding, with `+` and `/`.
/// Python: base64.b64encode(bytes.fromhex("1530010820fbffbf7e3f18c0")) == b"FTABCCD7/79+PxjA"
const TRUSTED_ROOT_B64: &str = "FTABCCD7/79+PxjA";

/// `0/53/5` (`ThreadNetworkDiagnostics.MeshLocalPrefix` `fd de ad 00 be ef 00 00`): 8 bytes,
/// one `=` of padding, with `/`.
/// Python: base64.b64encode(bytes.fromhex("fddead00beef0000")) == b"/d6tAL7vAAA="
const MESH_LOCAL_PREFIX_B64: &str = "/d6tAL7vAAA=";

/// `0/49/6` (`NetworkCommissioning.LastNetworkID`) in the accepted `"hex:<hex>"` form, which
/// `/ws` serves as [`NETWORK_ID_B64`].
/// Python: base64.b64encode(bytes.fromhex("476f6c64656e57694669")) == b"R29sZGVuV2lGaQ=="
const LAST_NETWORK_ID_HEX: &str = "hex:476f6c64656e57694669";

/// `0/40/5` (`BasicInformation.NodeLabel`, a UTF-8 string) that is also valid base64.
/// Python: base64.b64decode("R29sZGVu") == b"Golden", so a decoder that treated it as bytes would
/// serve `Golden`.
const NODE_LABEL_BASE64_LOOKING: &str = "R29sZGVu";

/// Padded base64 string in an unmodeled vendor attribute.
/// Python: base64.b64encode(b"Golden") == b"R29sZGVu"
const UNMODELED_PADDED_B64: &str = "R29sZGVu";

/// Unpadded base64-looking string in an unmodeled vendor attribute.
/// Python: base64.b64encode(base64.b64decode("R29sZGVuV2lGaQ==")) == b"R29sZGVuV2lGaQ==", so
/// decoding and re-encoding it would add the `==` that the stored string lacks.
const UNMODELED_UNPADDED_B64: &str = "R29sZGVuV2lGaQ";

/// `0/53/4` (`ThreadNetworkDiagnostics.ExtendedPanId`), above 2^53.
/// Python: 16045481867444538110 > 2**53 == 9007199254740992
const EXTENDED_PAN_ID: u64 = 16_045_481_867_444_538_110;

/// `1/1026/1` (`TemperatureMeasurement.MinMeasuredValue`, -40.00 degrees Celsius).
const MIN_MEASURED_VALUE: i64 = -4000;

/// `0/56/0` (`TimeSynchronization.UTCTime`) as python-matter-server stores and serves it: the raw
/// TLV value in Matter epoch microseconds, here 2024-11-05T08:49:37Z (research 04 F4, research 05
/// section 3).
/// Python: (datetime(2024, 11, 5, 8, 49, 37, tzinfo=timezone.utc)
///     - datetime(2000, 1, 1, tzinfo=timezone.utc)) // timedelta(microseconds=1) == 784111777000000
const UTC_TIME_MATTER_EPOCH_US: u64 = 784_111_777_000_000;

/// `0/145/1` field `1` (`ElectricalEnergyMeasurement.CumulativeEnergyImported.StartTimestamp`, an
/// epoch-s field) as python-matter-server stores it: Matter epoch seconds, here
/// 2024-11-05T08:40:00Z.
/// Python: (datetime(2024, 11, 5, 8, 40, tzinfo=timezone.utc)
///     - datetime(2000, 1, 1, tzinfo=timezone.utc)) // timedelta(seconds=1) == 784111200
const ENERGY_START_MATTER_EPOCH_S: u64 = 784_111_200;

/// `0/145/1` field `2` (`EndTimestamp`, epoch-s) as python-matter-server stores it, here
/// 2024-11-05T08:49:37Z.
/// Python: (datetime(2024, 11, 5, 8, 49, 37, tzinfo=timezone.utc)
///     - datetime(2000, 1, 1, tzinfo=timezone.utc)) // timedelta(seconds=1) == 784111777
const ENERGY_END_MATTER_EPOCH_S: u64 = 784_111_777;

/// `0/56/5` (`TimeSynchronization.TimeZone`) as python-matter-server stores it: Europe/Berlin at
/// UTC+1 (`Offset` 3600 s), valid from Matter epoch `0` (`ValidAt`, an epoch-us field).
fn time_zone_list() -> serde_json::Value {
    json!([{"0": 3600, "1": 0, "2": "Europe/Berlin"}])
}

/// `0/145/1` (`ElectricalEnergyMeasurement.CumulativeEnergyImported`) as python-matter-server
/// stores it: 12345678 mWh imported from [`ENERGY_START_MATTER_EPOCH_S`] to
/// [`ENERGY_END_MATTER_EPOCH_S`].
fn cumulative_energy_imported() -> serde_json::Value {
    json!({
        "0": 12_345_678,
        "1": ENERGY_START_MATTER_EPOCH_S,
        "2": ENERGY_END_MATTER_EPOCH_S
    })
}

/// `0/31/0` (`AccessControl.ACL`) with another Fabric's entry that holds only its FabricIndex, as
/// an unfiltered read returns it (python-matter-server interviews with `fabric_filtered=False`).
/// The Cluster Codec Registry rejects that entry for its missing `Privilege`, so migration
/// converts that entry without a schema and the node's own entry through the registry, and `/ws`
/// serves the value as stored.
fn acl_with_other_fabric_entry() -> serde_json::Value {
    json!([
        {"1": 5, "2": 2, "3": [112_233], "4": null, "254": 1},
        {"254": 2}
    ])
}

/// Legacy Data Store node file as python-matter-server writes it: tag-based attribute JSON,
/// octet strings in padded standard base64, and integers as plain JSON numbers.
fn python_node_file() -> serde_json::Value {
    let vendor = VENDOR_CLUSTER_ID;
    json!({
        "vendor_info": {},
        "last_node_id": 6,
        "nodes": {
            "5": {
                "node_id": 5,
                "date_commissioned": "2024-03-10T12:00:00.000000",
                "last_interview": "2024-06-15T15:30:00.000000",
                "interview_version": 6,
                "available": true,
                "is_bridge": false,
                "attributes": {
                    "0/29/0": [{"0": 22, "1": 1}],
                    "0/29/1": [29, 31, 40, 49, 62],
                    "0/29/2": [],
                    "0/29/3": [1],
                    "0/31/0": acl_with_other_fabric_entry(),
                    "0/40/1": "Golden Vendor",
                    "0/40/2": 65521,
                    "0/40/3": "Golden Plug",
                    "0/40/4": 32769,
                    "0/40/5": NODE_LABEL_BASE64_LOOKING,
                    "0/49/1": [{"0": NETWORK_ID_B64, "1": true}],
                    "0/49/6": LAST_NETWORK_ID_HEX,
                    "0/49/7": null,
                    "0/62/1": [{
                        "1": ROOT_PUBLIC_KEY_B64,
                        "2": 65521,
                        "3": 1,
                        "4": 5,
                        "5": "Golden Home",
                        "254": 1
                    }],
                    "0/62/4": [TRUSTED_ROOT_B64],
                    "0/62/5": 1,
                    "1/29/0": [{"0": 266, "1": 3}],
                    "1/29/1": [6, 29, vendor],
                    "1/29/2": [],
                    "1/29/3": [],
                    "1/6/0": true,
                    format!("1/{vendor}/1"): UNMODELED_PADDED_B64,
                    format!("1/{vendor}/4"): UNMODELED_UNPADDED_B64
                },
                "attribute_subscriptions": []
            },
            "6": {
                "node_id": 6,
                "date_commissioned": "2024-04-01T08:00:00.000000",
                "last_interview": "2024-06-15T15:31:00.000000",
                "interview_version": 6,
                "available": true,
                "is_bridge": false,
                "attributes": {
                    "0/29/0": [{"0": 22, "1": 1}],
                    "0/29/1": [29, 40, 53, 56, 62, 145],
                    "0/29/2": [],
                    "0/29/3": [1],
                    "0/40/1": "Golden Vendor",
                    "0/40/2": 65521,
                    "0/40/3": "Golden Sensor",
                    "0/40/4": 32770,
                    "0/53/4": EXTENDED_PAN_ID,
                    "0/53/5": MESH_LOCAL_PREFIX_B64,
                    "0/56/0": UTC_TIME_MATTER_EPOCH_US,
                    "0/56/5": time_zone_list(),
                    "0/62/1": [{
                        "1": ROOT_PUBLIC_KEY_B64,
                        "2": 65521,
                        "3": 1,
                        "4": 6,
                        "5": "Golden Home",
                        "254": 1
                    }],
                    "0/62/5": 1,
                    "0/145/1": cumulative_energy_imported(),
                    "1/29/0": [{"0": 770, "1": 2}],
                    "1/29/1": [29, 1026],
                    "1/29/2": [],
                    "1/29/3": [],
                    "1/1026/1": MIN_MEASURED_VALUE
                },
                "attribute_subscriptions": []
            }
        }
    })
}

static SCRATCH_COUNTER: AtomicU64 = AtomicU64::new(1);

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("workspace root")
        .to_path_buf()
}

fn golden_storage_dir() -> PathBuf {
    workspace_root()
        .join("fixtures")
        .join("compat")
        .join("golden-storage")
}

struct ScopedScratchDir {
    path: PathBuf,
}

impl ScopedScratchDir {
    fn new(prefix: &str) -> Self {
        let id = SCRATCH_COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let path = workspace_root()
            .join("target")
            .join("test-scratch")
            .join(format!("{prefix}-{pid}-{id}"));
        if path.exists() {
            drop(fs::remove_dir_all(&path));
        }
        fs::create_dir_all(&path).expect("create scratch dir under target/");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for ScopedScratchDir {
    fn drop(&mut self) {
        drop(fs::remove_dir_all(&self.path));
    }
}

fn copy_dir_recursive(src: &Path, dst: &Path) {
    fs::create_dir_all(dst).expect("create copy destination");
    for entry in fs::read_dir(src).expect("read copy source") {
        let entry = entry.expect("dir entry");
        let target = dst.join(entry.file_name());
        if entry.file_type().expect("file type").is_dir() {
            copy_dir_recursive(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), &target).expect("copy fixture file");
        }
    }
}

fn snapshot_tree(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fn walk(dir: &Path, out: &mut BTreeMap<PathBuf, Vec<u8>>) {
        for entry in fs::read_dir(dir).expect("read fixture dir") {
            let path = entry.expect("dir entry").path();
            if path.is_dir() {
                walk(&path, out);
            } else {
                let bytes = fs::read(&path).expect("read fixture file");
                out.insert(path, bytes);
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, &mut out);
    out
}

/// Copy the committed `storage/` tree and seal key into `<scratch>/storage`, then replace the
/// scratch copy of the node file with [`python_node_file`].
fn prepare_scratch_storage(scratch: &Path) -> PathBuf {
    let set_dir = golden_storage_dir();
    let storage_dir = scratch.join("storage");
    copy_dir_recursive(&set_dir.join("storage"), &storage_dir);
    fs::copy(
        set_dir.join(SEAL_KEY_RAW_FILE),
        storage_dir.join(DEFAULT_SEAL_KEY_FILE),
    )
    .expect("copy seal key fixture to seal-master.key");
    let node_file = serde_json::to_vec_pretty(&python_node_file()).expect("node file JSON");
    fs::write(storage_dir.join(NODE_FILE_NAME), node_file)
        .expect("write the node file into the scratch copy");
    storage_dir
}

fn local_options(storage_dir: &Path) -> CliOptions {
    CliOptions::parse_from([
        "matter-server",
        "--storage-path",
        storage_dir.to_str().expect("UTF-8 storage path"),
        "--port",
        "0",
        "--listen-address",
        "127.0.0.1",
    ])
    .expect("parse CLI options")
}

#[tokio::test]
async fn legacy_data_store_migration_serves_base64_octet_strings_without_double_encoding() {
    let vendor = VENDOR_CLUSTER_ID;
    // `(node_id, Attribute Path, value /ws must serve)`.
    let expected: Vec<(u64, String, serde_json::Value)> = vec![
        // Modeled octet strings in python-matter-server base64 are served exactly as stored.
        (
            5,
            "0/49/1".into(),
            json!([{"0": NETWORK_ID_B64, "1": true}]),
        ),
        (
            5,
            "0/62/1".into(),
            json!([{
                "1": ROOT_PUBLIC_KEY_B64,
                "2": 65521,
                "3": 1,
                "4": 5,
                "5": "Golden Home",
                "254": 1
            }]),
        ),
        (5, "0/62/4".into(), json!([TRUSTED_ROOT_B64])),
        (6, "0/53/5".into(), json!(MESH_LOCAL_PREFIX_B64)),
        // Unchanged: `"hex:<hex>"` is served as padded standard base64.
        (5, "0/49/6".into(), json!(NETWORK_ID_B64)),
        // Unchanged: a modeled UTF-8 string that is valid base64 stays that string.
        (5, "0/40/5".into(), json!(NODE_LABEL_BASE64_LOOKING)),
        // Unchanged: base64-looking strings in an unmodeled vendor attribute pass through.
        (5, format!("1/{vendor}/1"), json!(UNMODELED_PADDED_B64)),
        (5, format!("1/{vendor}/4"), json!(UNMODELED_UNPADDED_B64)),
        // Unchanged: an integer above 2^53, a negative integer, and `null`.
        (6, "0/53/4".into(), json!(EXTENDED_PAN_ID)),
        (6, "1/1026/1".into(), json!(MIN_MEASURED_VALUE)),
        (5, "0/49/7".into(), serde_json::Value::Null),
        // Raw Matter epoch values (epoch-us in `0/56/0` and `0/56/5`, epoch-s in `0/145/1`) are
        // served as stored, as python-matter-server serves them and as a live report is.
        (6, "0/56/0".into(), json!(UTC_TIME_MATTER_EPOCH_US)),
        (6, "0/56/5".into(), time_zone_list()),
        (6, "0/145/1".into(), cumulative_energy_imported()),
        // A modeled value the registry rejects is still migrated and served as stored.
        (5, "0/31/0".into(), acl_with_other_fabric_entry()),
    ];

    let set_dir = golden_storage_dir();
    let fixture_bytes_before = snapshot_tree(&set_dir);
    let scratch = ScopedScratchDir::new("legacy-octet-string-migration");
    let storage_dir = prepare_scratch_storage(scratch.path());

    let server = MatterServerBuilder::new(local_options(&storage_dir))
        .with_virtual_network(Arc::new(VirtualFabricNetwork::new()))
        .start()
        .await
        .expect("start MatterServer on the scratch Legacy Data Store");
    let report = server.legacy_migration_report();
    assert!(
        report.migrated,
        "first start must migrate the Legacy Data Store"
    );
    assert_eq!(report.imported_node_ids, vec![5, 6]);

    let ws_client = MatterWsClient::connect(&server.ws_url().expect("ws url"))
        .await
        .expect("connect MatterWsClient");
    let mut mismatches = Vec::new();

    let nodes = ws_client.start_listening().await.expect("start_listening");
    let served_nodes: BTreeMap<u64, serde_json::Value> = nodes
        .iter()
        .map(|node| {
            let served = serde_json::to_value(node).expect("MatterNodeData JSON");
            (node.node_id, served)
        })
        .collect();
    for (node_id, path, value) in &expected {
        let served = served_nodes
            .get(node_id)
            .and_then(|node| node["attributes"].get(path));
        if served != Some(value) {
            mismatches.push(format!(
                "start_listening node {node_id} `{path}`: served {served:?}, expected {value}"
            ));
        }
    }

    for node_id in [5_u64, 6] {
        let node_expected: Vec<&(u64, String, serde_json::Value)> = expected
            .iter()
            .filter(|(id, _, _)| *id == node_id)
            .collect();
        let paths: Vec<&str> = node_expected
            .iter()
            .map(|(_, path, _)| path.as_str())
            .collect();
        let read = ws_client
            .send_command(
                ApiCommand::ReadAttribute,
                Some(json!({"node_id": node_id, "attribute_path": paths})),
            )
            .await
            .expect("read_attribute");
        for (_, path, value) in node_expected {
            let served = read.get(path);
            if served != Some(value) {
                mismatches.push(format!(
                    "read_attribute node {node_id} `{path}`: served {served:?}, expected {value}"
                ));
            }
        }
    }

    server.stop().await.expect("stop MatterServer");
    assert!(
        mismatches.is_empty(),
        "migrated attributes served on /ws differ from the expected values:\n{}",
        mismatches.join("\n")
    );
    assert!(
        snapshot_tree(&set_dir) == fixture_bytes_before,
        "the golden storage fixture set must stay byte-identical"
    );
}

/// `0/62/0` field `1` (`OperationalCredentials.NOCs.NOC`) of the node's own entry. Migration and
/// `/ws` treat it as an opaque octet string, so a 12-byte stand-in for a certificate keeps the
/// literal short: no padding, with `+` and `/`.
/// Python: base64.b64encode(bytes.fromhex("1530010820fbffbf7e3f18c0")) == b"FTABCCD7/79+PxjA"
const OWN_NOC_B64: &str = "FTABCCD7/79+PxjA";

/// `0/62/0` field `2` (`OperationalCredentials.NOCs.ICAC`) of the node's own entry: an 11-byte
/// stand-in, one `=` of padding, with `+` and `/`.
/// Python: base64.b64encode(bytes.fromhex("153001fbfe3f4943414318")) == b"FTAB+/4/SUNBQxg="
const OWN_ICAC_B64: &str = "FTAB+/4/SUNBQxg=";

/// `0/31/1` field `1` (`AccessControl.Extension.Data`) of the node's own entry: 10 opaque bytes,
/// two `=` of padding.
/// Python: base64.b64encode(b"GoldenWiFi") == b"R29sZGVuV2lGaQ=="
const OWN_EXTENSION_DATA_B64: &str = "R29sZGVuV2lGaQ==";

/// `0/62/0` field `1` of a node commissioned into this Fabric only: an 11-byte stand-in, one `=`
/// of padding, with `+`.
/// Python: base64.b64encode(bytes.fromhex("15300108fbfe3f4e4f4336")) == b"FTABCPv+P05PQzY="
const SINGLE_FABRIC_NOC_B64: &str = "FTABCPv+P05PQzY=";

/// `tracing` target of the warnings that first-start migration logs.
const LEGACY_MIGRATION_LOG_TARGET: &str = "rs_matter_ws_controller::legacy";

/// `0/62/0` (`OperationalCredentials.NOCs`) as an unfiltered read returns it from a node that is
/// shared with another Fabric and runs CHIP SDK `v1.4.0.0`, which omits the certificates of other
/// Fabrics' entries: the node's own entry, which the Cluster Codec Registry accepts, and another
/// Fabric's entry that holds only its FabricIndex, which the registry rejects for its missing
/// `NOC`.
fn nocs_with_other_fabric_entry() -> serde_json::Value {
    json!([
        {"1": OWN_NOC_B64, "2": OWN_ICAC_B64, "254": 1},
        {"254": 2}
    ])
}

/// `0/31/1` (`AccessControl.Extension`) as an unfiltered read returns it when another Fabric also
/// holds an extension. `Data` is fabric-sensitive, so that Fabric's entry holds only its
/// FabricIndex, and the Cluster Codec Registry rejects it for its missing `Data`.
fn extensions_with_other_fabric_entry() -> serde_json::Value {
    json!([
        {"1": OWN_EXTENSION_DATA_B64, "254": 1},
        {"254": 2}
    ])
}

/// `0/31/1` as an unfiltered read returns it when only other Fabrics hold an extension, so the
/// Cluster Codec Registry rejects every element.
fn other_fabrics_extensions() -> serde_json::Value {
    json!([{"254": 2}, {"254": 3}])
}

/// `0/62/0` of a node commissioned into this Fabric only, which the Cluster Codec Registry
/// accepts.
fn single_fabric_nocs() -> serde_json::Value {
    json!([{"1": SINGLE_FABRIC_NOC_B64, "2": null, "254": 1}])
}

/// `0/40/19` (`BasicInformation.CapabilityMinima`, a struct, not a list) of a nonconformant node
/// that leaves out the mandatory `SubscriptionsPerFabric`, so the Cluster Codec Registry rejects
/// the whole value.
fn capability_minima_without_subscriptions_per_fabric() -> serde_json::Value {
    json!({"0": 3})
}

/// One node of a python-matter-server node file: the Root Node Descriptor and BasicInformation
/// attributes migration needs, plus `attributes_under_test`, a JSON object keyed by Attribute
/// Path.
fn python_node_entry(node_id: u64, attributes_under_test: serde_json::Value) -> serde_json::Value {
    let mut attributes = attributes_under_test;
    for (path, value) in [
        ("0/29/0", json!([{"0": 22, "1": 1}])),
        ("0/29/1", json!([29, 31, 40, 62])),
        ("0/29/2", json!([])),
        ("0/29/3", json!([])),
        ("0/40/1", json!("Golden Vendor")),
        ("0/40/2", json!(65521)),
        ("0/40/3", json!("Golden Plug")),
        ("0/40/4", json!(32769)),
    ] {
        attributes[path] = value;
    }
    json!({
        "node_id": node_id,
        "date_commissioned": "2024-03-10T12:00:00.000000",
        "last_interview": "2024-06-15T15:30:00.000000",
        "interview_version": 6,
        "available": true,
        "is_bridge": false,
        "attributes": attributes,
        "attribute_subscriptions": []
    })
}

/// Legacy Data Store node file as python-matter-server writes it right after interviewing its
/// nodes. An interview reads without fabric filtering, so other Fabrics' entries in Fabric-scoped
/// lists lack their fabric-sensitive fields.
/// - Node 5 is shared with a second Fabric (FabricIndex 2).
/// - Node 6 is commissioned into this Fabric only and is nonconformant in `0/40/19`.
/// - Node 7 is shared with two more Fabrics, and only those hold an access control extension.
fn shared_fabric_node_file() -> serde_json::Value {
    json!({
        "vendor_info": {},
        "last_node_id": 7,
        "nodes": {
            "5": python_node_entry(5, json!({
                "0/31/0": acl_with_other_fabric_entry(),
                "0/31/1": extensions_with_other_fabric_entry(),
                "0/62/0": nocs_with_other_fabric_entry()
            })),
            "6": python_node_entry(6, json!({
                "0/40/19": capability_minima_without_subscriptions_per_fabric(),
                "0/62/0": single_fabric_nocs()
            })),
            "7": python_node_entry(7, json!({"0/31/1": other_fabrics_extensions()}))
        }
    })
}

/// [`prepare_scratch_storage`] with `node_file` as the scratch copy of the node file.
fn prepare_scratch_storage_with_node_file(
    scratch: &Path,
    node_file: &serde_json::Value,
) -> PathBuf {
    let storage_dir = prepare_scratch_storage(scratch);
    let node_file = serde_json::to_vec_pretty(node_file).expect("node file JSON");
    fs::write(storage_dir.join(NODE_FILE_NAME), node_file)
        .expect("write the node file into the scratch copy");
    storage_dir
}

/// Compare what `start_listening` and `read_attribute` serve with each
/// `(node_id, Attribute Path, value)` in `expected`, returning one line per difference.
async fn served_value_mismatches(
    ws_client: &MatterWsClient,
    expected: &[(u64, &str, serde_json::Value)],
) -> Vec<String> {
    let mut mismatches = Vec::new();

    let nodes = ws_client.start_listening().await.expect("start_listening");
    let served_nodes: BTreeMap<u64, serde_json::Value> = nodes
        .iter()
        .map(|node| {
            let served = serde_json::to_value(node).expect("MatterNodeData JSON");
            (node.node_id, served)
        })
        .collect();
    for (node_id, path, value) in expected {
        let served = served_nodes
            .get(node_id)
            .and_then(|node| node["attributes"].get(*path));
        if served != Some(value) {
            mismatches.push(format!(
                "start_listening node {node_id} `{path}`: served {served:?}, expected {value}"
            ));
        }
    }

    let node_ids: BTreeSet<u64> = expected.iter().map(|(node_id, _, _)| *node_id).collect();
    for node_id in node_ids {
        let node_expected: Vec<&(u64, &str, serde_json::Value)> = expected
            .iter()
            .filter(|(id, _, _)| *id == node_id)
            .collect();
        let paths: Vec<&str> = node_expected.iter().map(|(_, path, _)| *path).collect();
        let read = ws_client
            .send_command(
                ApiCommand::ReadAttribute,
                Some(json!({"node_id": node_id, "attribute_path": paths})),
            )
            .await
            .expect("read_attribute");
        for (_, path, value) in node_expected {
            let served = read.get(*path);
            if served != Some(value) {
                mismatches.push(format!(
                    "read_attribute node {node_id} `{path}`: served {served:?}, expected {value}"
                ));
            }
        }
    }
    mismatches
}

/// Warning event recorded by [`WarningCapture`], with each field rendered as text.
#[derive(Debug)]
struct CapturedWarning {
    target: String,
    fields: BTreeMap<String, String>,
}

impl CapturedWarning {
    fn field(&self, name: &str) -> &str {
        self.fields.get(name).map_or("", String::as_str)
    }
}

/// `tracing` layer that records every warning event. Installed as the default subscriber of the
/// test's thread, it records only what that thread logs; `#[tokio::test]` runs the server, and so
/// its first-start migration, on that thread.
#[derive(Clone, Default)]
struct WarningCapture {
    warnings: Arc<Mutex<Vec<CapturedWarning>>>,
}

impl WarningCapture {
    fn take(&self) -> Vec<CapturedWarning> {
        std::mem::take(&mut *self.warnings.lock().unwrap())
    }
}

impl<S: Subscriber> Layer<S> for WarningCapture {
    fn on_event(&self, event: &Event<'_>, _ctx: Context<'_, S>) {
        if *event.metadata().level() != Level::WARN {
            return;
        }
        let mut fields = FieldText::default();
        event.record(&mut fields);
        self.warnings.lock().unwrap().push(CapturedWarning {
            target: event.metadata().target().to_string(),
            fields: fields.0,
        });
    }
}

/// Event fields as text: strings as they are, other values through `Debug`, which prints a value
/// recorded with `%` as its `Display` text.
#[derive(Default)]
struct FieldText(BTreeMap<String, String>);

impl Visit for FieldText {
    fn record_str(&mut self, field: &Field, value: &str) {
        self.0.insert(field.name().to_string(), value.to_string());
    }

    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        self.0
            .insert(field.name().to_string(), format!("{value:?}"));
    }
}

/// Check that migration logged exactly one warning naming an Attribute Path for each
/// `(node_id, Attribute Path, element index, missing field)` in `expected`, carrying the node ID,
/// the Attribute Path, the element index (`None` for a whole value, which has none), and a registry
/// error that names the missing field.
fn rejection_warning_mismatches(
    warnings: &[CapturedWarning],
    expected: &[(u64, &str, Option<usize>, &str)],
) -> Vec<String> {
    let path_warnings: Vec<&CapturedWarning> = warnings
        .iter()
        .filter(|warning| {
            warning.target == LEGACY_MIGRATION_LOG_TARGET
                && warning.fields.contains_key("attribute_path")
        })
        .collect();
    let mut mismatches = Vec::new();
    for &(node_id, path, element_index, missing_field) in expected {
        let element_index_text = element_index.map_or_else(String::new, |index| index.to_string());
        let logged: Vec<&CapturedWarning> = path_warnings
            .iter()
            .copied()
            .filter(|warning| {
                warning.field("node_id") == node_id.to_string()
                    && warning.field("attribute_path") == path
                    && warning.field("element_index") == element_index_text
            })
            .collect();
        let named_field = format!("`{missing_field}`");
        if logged.len() != 1 || !logged[0].field("error").contains(&named_field) {
            mismatches.push(format!(
                "warning for node {node_id} `{path}` element {element_index:?}: logged {logged:?}, \
                 expected one whose error names {named_field}"
            ));
        }
    }
    if path_warnings.len() != expected.len() {
        mismatches.push(format!(
            "migration logged {} warnings naming an Attribute Path, expected {}: {path_warnings:?}",
            path_warnings.len(),
            expected.len()
        ));
    }
    mismatches
}

/// When the Cluster Codec Registry rejects one element of a migrated list attribute, such as
/// another Fabric's entry without its fabric-sensitive fields, migration converts each element on
/// its own. The elements the registry accepts keep their octet strings as bytes, so `/ws` serves
/// them as stored instead of as the base64 of their base64 text, and each rejected element is
/// logged once at warning level.
#[tokio::test]
async fn legacy_data_store_migration_falls_back_per_list_element_for_other_fabrics_entries() {
    let warnings = WarningCapture::default();
    let _thread_subscriber = tracing::subscriber::set_default(
        tracing_subscriber::registry()
            .with(MatterTracingLayer)
            .with(warnings.clone()),
    );

    // `(node_id, Attribute Path, value /ws must serve)`.
    let expected = [
        // The node's own entries keep their base64 octet strings next to another Fabric's entry.
        (5, "0/62/0", nocs_with_other_fabric_entry()),
        (5, "0/31/1", extensions_with_other_fabric_entry()),
        // Unchanged: an ACL with another Fabric's entry, a NOC list without one, a list whose
        // every element the registry rejects, and a rejected value that is not a list are served
        // as stored.
        (5, "0/31/0", acl_with_other_fabric_entry()),
        (6, "0/62/0", single_fabric_nocs()),
        (7, "0/31/1", other_fabrics_extensions()),
        (
            6,
            "0/40/19",
            capability_minima_without_subscriptions_per_fabric(),
        ),
    ];
    // `(node_id, Attribute Path, element index, field the registry reports missing)` for each
    // list element, or whole value that is not a list, that the Cluster Codec Registry rejects.
    // The server's `MatterTracingLayer` prints each such warning; one line from a test run:
    // WARNING rs_matter_ws_controller::legacy: Cluster Codec Registry rejected an element of a migrated list attribute; keeping the schema-less conversion for that element node_id=5 attribute_path=0/62/0 element_index=1 error=missing required field `noc` (tag 1)
    let expected_rejections = [
        (5, "0/31/0", Some(1), "privilege"),
        (5, "0/31/1", Some(1), "data"),
        (5, "0/62/0", Some(1), "noc"),
        (6, "0/40/19", None, "subscriptionsPerFabric"),
        (7, "0/31/1", Some(0), "data"),
        (7, "0/31/1", Some(1), "data"),
    ];

    let set_dir = golden_storage_dir();
    let fixture_bytes_before = snapshot_tree(&set_dir);
    let scratch = ScopedScratchDir::new("legacy-per-element-fallback");
    let storage_dir =
        prepare_scratch_storage_with_node_file(scratch.path(), &shared_fabric_node_file());

    let server = MatterServerBuilder::new(local_options(&storage_dir))
        .with_virtual_network(Arc::new(VirtualFabricNetwork::new()))
        .start()
        .await
        .expect("start MatterServer on the scratch Legacy Data Store");
    let report = server.legacy_migration_report();
    assert!(
        report.migrated,
        "first start must migrate the Legacy Data Store"
    );
    assert_eq!(report.imported_node_ids, vec![5, 6, 7]);

    let ws_client = MatterWsClient::connect(&server.ws_url().expect("ws url"))
        .await
        .expect("connect MatterWsClient");
    let mut mismatches = served_value_mismatches(&ws_client, &expected).await;
    mismatches.extend(rejection_warning_mismatches(
        &warnings.take(),
        &expected_rejections,
    ));

    server.stop().await.expect("stop MatterServer");
    assert!(
        mismatches.is_empty(),
        "migrated attributes differ from the expected values or warnings:\n{}",
        mismatches.join("\n")
    );
    assert!(
        snapshot_tree(&set_dir) == fixture_bytes_before,
        "the golden storage fixture set must stay byte-identical"
    );
}
