//! Legacy Data Store migration and `/ws` serving of `single` and `double` values.
//!
//! python-matter-server stores each attribute value as the CHIP SDK decodes its TLV and serves it
//! as stored: a `single` becomes the Python `float` of its `f64` widening, a `double` stays an
//! `f64`, and orjson writes the shortest digits that read back as that `f64`. A `single` of `415.3`
//! is therefore stored as `415.29998779296875`, and a `double` of `0.1` as `0.1`
//! (`.scratch/matter-rs-server/research/04-python-matter-server-legacy-data-formats.md` section
//! 3.4). A migrated Commissioned Node must serve those numbers with the same digits whether or not
//! the Cluster Codec Registry models the attribute, and a modeled `single` reported live must use
//! the same digits (ADR-0002, 2026-11-10 float amendment, ticket 29). The tests edit scratch
//! copies of `fixtures/compat/golden-storage/storage/` and leave `fixtures/` byte-identical. Every
//! expected value is a literal checked with Python 3 (`import struct`); each comment gives the
//! expression. The workspace enables `serde_json`'s `arbitrary_precision`, so served numbers
//! compare by their text: `0.0` and `0` differ.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::sync::Arc;
use std::time::Duration;

use rs_matter_controller::clusters::{AttrId, ClusterId, EndpointId};
use rs_matter_controller::rs_matter::tlv::TlvValue;
use rs_matter_controller::subscription::{DecodedAttrReport, OwnedTlv};
use rs_matter_controller::virtual_net::VirtualFabricNetwork;
use rs_matter_ws_client::{ApiCommand, EventMessage, EventName};
use rs_matter_ws_controller::codec::ClusterCodecRegistry;
use rs_matter_ws_controller::legacy::decode_matter_tlv_any;
use serde_json::json;
use tokio::sync::broadcast;

use support::{
    LocalMatterServer, ScopedScratchDir, SealKey, edit_node_file, golden_storage_dir,
    prepare_scratch_storage, read_attribute_value, read_expected, served_value_mismatches,
    snapshot_tree,
};

/// The golden set's unmodeled vendor cluster `0xFFF1FC00`, `4294048768` in Attribute Paths.
const VENDOR_CLUSTER_ID: u32 = 0xFFF1_FC00;

/// CarbonDioxideConcentrationMeasurement (`0x040D`, `1037` in Attribute Paths).
const CARBON_DIOXIDE_CLUSTER_ID: u32 = 0x040D;

/// Eve (`0x130AFC01`, `319486977` in Attribute Paths).
const EVE_CLUSTER_ID: u32 = 0x130A_FC01;

/// Eve `voltage` (`0x130A0008`, `319422472` in Attribute Paths), a `single`.
const EVE_ATTR_VOLTAGE: u32 = 0x130A_0008;

/// `MeasuredValue` of CarbonDioxide as python-matter-server stores a `single` of `415.3`.
/// Python: struct.unpack("<f", struct.pack("<f", 415.3))[0] == 415.29998779296875
const CO2_MEASURED_VALUE: f64 = 415.29998779296875;

/// `MaxMeasuredValue` of CarbonDioxide, a `single` of `5000.0` (exact in `f32`).
/// Python: struct.unpack("<f", struct.pack("<f", 5000.0))[0] == 5000.0
const CO2_MAX_MEASURED_VALUE: f64 = 5000.0;

/// A `single` of `229.7` as python-matter-server stores it.
/// Python: struct.unpack("<f", struct.pack("<f", 229.7))[0] == 229.6999969482422
const SINGLE_229_7: f64 = 229.6999969482422;

/// Eve `wattAccumulated` as python-matter-server stores a `single` of `1.2345` (research 04,
/// finding F12).
/// Python: struct.unpack("<f", struct.pack("<f", 1.2345))[0] == 1.2345000505447388
const EVE_WATT_ACCUMULATED: f64 = 1.2345000505447388;

/// The bits of a `single` of `229.7`, as upstream `TlvValue` carries a registry `Float32`.
/// Python: struct.unpack("<I", struct.pack("<f", 229.7))[0] == 1130738483
const SINGLE_229_7_BITS: u64 = 1_130_738_483;

/// The bits of a `single` of `415.3`.
/// Python: struct.unpack("<I", struct.pack("<f", 415.3))[0] == 1137682022
const SINGLE_415_3_BITS: u64 = 1_137_682_022;

/// The cached TLV of a migrated CarbonDioxide `MeasuredValue`: the registry's `Float32`, an
/// anonymous unsigned integer with an 8-byte value (control byte `0x07`, Matter Core Specification
/// Appendix A) holding the bits of the `single`.
/// Python: (bytes([0x07]) + struct.pack("<Q", 1137682022)).hex(" ")
///     == "07 66 a6 cf 43 00 00 00 00"
const CO2_MEASURED_VALUE_TLV: [u8; 9] = [0x07, 0x66, 0xa6, 0xcf, 0x43, 0x00, 0x00, 0x00, 0x00];

/// The cached TLV of an unmodeled `0.1`: the schema-less float marker, an anonymous list (`0x17`)
/// whose one member is an 8-byte unsigned integer with context tag `0x0B` (`0x27 0x0B`) holding the
/// bits of the `f64`, then the end of the container (`0x18`).
/// Python: (bytes([0x17, 0x27, 0x0B]) + struct.pack("<d", 0.1) + bytes([0x18])).hex(" ")
///     == "17 27 0b 9a 99 99 99 99 99 b9 3f 18"
const VENDOR_DOUBLE_TLV: [u8; 12] = [
    0x17, 0x27, 0x0b, 0x9a, 0x99, 0x99, 0x99, 0x99, 0x99, 0xb9, 0x3f, 0x18,
];

/// Wait up to 5 seconds for the next `attribute_updated` of `path` on `node_id`, and return the
/// value it carries.
async fn next_attribute_updated(
    events: &mut broadcast::Receiver<EventMessage>,
    node_id: u64,
    path: &str,
) -> Option<serde_json::Value> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        match tokio::time::timeout(remaining, events.recv()).await {
            Ok(Ok(message)) => {
                if message.event == EventName::AttributeUpdated
                    && message.data[0] == node_id
                    && message.data[1] == path
                {
                    return Some(message.data[2].clone());
                }
            }
            Ok(Err(broadcast::error::RecvError::Lagged(_))) => {}
            Ok(Err(broadcast::error::RecvError::Closed)) | Err(_) => return None,
        }
    }
}

#[tokio::test]
async fn legacy_data_store_migration_serves_float_attributes_as_stored() {
    // `(node_id, Attribute Path, value as python-matter-server stores and serves it)`, added to the
    // scratch node file. Node `6` gets CarbonDioxideConcentrationMeasurement: `MeasuredValue`,
    // `MinMeasuredValue`, `MaxMeasuredValue`, a `PeakMeasuredValue` that orjson wrote as `null`
    // (a NaN), and the `enum8` `MeasurementUnit` (`0`, ppm). Node `5` gets the unmodeled vendor
    // cluster: a `double`, a `single`, fractions inside a struct and a list, an integer above 2^53,
    // a negative integer, and `null`.
    let stored: Vec<(u64, &str, serde_json::Value)> = vec![
        (6, "1/1037/0", json!(CO2_MEASURED_VALUE)),
        (6, "1/1037/1", json!(0.0)),
        (6, "1/1037/2", json!(CO2_MAX_MEASURED_VALUE)),
        (6, "1/1037/3", serde_json::Value::Null),
        (6, "1/1037/8", json!(0)),
        (5, "1/4294048768/9", json!(0.1)),
        (5, "1/4294048768/10", json!(SINGLE_229_7)),
        (5, "1/4294048768/11", json!({"0": 1.5, "1": [0.25, 7]})),
        (5, "1/4294048768/12", json!([0.5, 2])),
        (5, "1/4294048768/13", json!(9_007_199_254_740_993_u64)),
        (5, "1/4294048768/14", json!(-40)),
        (5, "1/4294048768/15", serde_json::Value::Null),
    ];
    // Unchanged golden values: an integer above 2^53, a negative integer, and `null`.
    let golden = read_expected("nodes.json");
    let mut expected = stored.clone();
    for (node_id, path) in [(6_u64, "0/53/4"), (6, "1/1026/1"), (5, "0/49/7")] {
        let value = golden[node_id.to_string()]["attributes"][path].clone();
        expected.push((node_id, path, value));
    }

    let fixture_bytes_before = snapshot_tree(&golden_storage_dir());
    let scratch = ScopedScratchDir::new("legacy-float-migration");
    let storage_dir = prepare_scratch_storage(scratch.path(), SealKey::CommittedRaw);
    edit_node_file(&storage_dir, |node_file| {
        node_file["nodes"]["6"]["attributes"]["1/29/1"] = json!([3, 29, 1026, 1037]);
        for (node_id, path, value) in &stored {
            node_file["nodes"][node_id.to_string()]["attributes"][*path] = value.clone();
        }
    });
    let running =
        LocalMatterServer::start(&storage_dir, Arc::new(VirtualFabricNetwork::new())).await;
    let report = running.server.legacy_migration_report();
    assert!(
        report.migrated,
        "first start must migrate the Legacy Data Store"
    );
    assert_eq!(report.imported_node_ids, vec![5, 6]);

    let mut mismatches = served_value_mismatches(&running.client, &expected).await;

    // The persisted format: a modeled `single` keeps the registry's `Float32` bits, and a float
    // without a schema is cached as the schema-less float marker.
    for (node_id, cluster_id, attr_id, expected_tlv) in [
        (
            6_u64,
            CARBON_DIOXIDE_CLUSTER_ID,
            0_u32,
            &CO2_MEASURED_VALUE_TLV[..],
        ),
        (5, VENDOR_CLUSTER_ID, 9, &VENDOR_DOUBLE_TLV[..]),
    ] {
        let node = running
            .server
            .controller()
            .node(node_id)
            .await
            .expect("migrated Commissioned Node");
        let cached = node
            .cached_attr_raw(EndpointId(1), ClusterId(cluster_id), AttrId(attr_id))
            .expect("read the Attribute Cache")
            .map(|tlv| tlv.0);
        if cached.as_deref() != Some(expected_tlv) {
            mismatches.push(format!(
                "cached TLV of node {node_id} `1/{cluster_id}/{attr_id}`: {cached:02x?}, \
                 expected {expected_tlv:02x?}"
            ));
        }
    }

    running.server.stop().await.expect("stop MatterServer");
    assert!(
        mismatches.is_empty(),
        "migrated floats differ from what python-matter-server stored and served:\n{}",
        mismatches.join("\n")
    );
    assert!(
        snapshot_tree(&golden_storage_dir()) == fixture_bytes_before,
        "the golden storage fixture set must stay byte-identical"
    );
}

#[tokio::test]
async fn modeled_float32_values_are_served_with_python_matter_server_digits_when_migrated_and_live()
{
    let scratch = ScopedScratchDir::new("legacy-float-single-digits");
    let storage_dir = prepare_scratch_storage(scratch.path(), SealKey::CommittedRaw);
    edit_node_file(&storage_dir, |node_file| {
        node_file["nodes"]["5"]["attributes"]["1/319486977/319422475"] =
            json!(EVE_WATT_ACCUMULATED);
    });
    let running =
        LocalMatterServer::start(&storage_dir, Arc::new(VirtualFabricNetwork::new())).await;
    let mut events = running.client.subscribe_events();

    // Migrated: Eve `wattAccumulated` is served with the digits python-matter-server stored.
    let mut mismatches = served_value_mismatches(
        &running.client,
        &[(5, "1/319486977/319422475", json!(EVE_WATT_ACCUMULATED))],
    )
    .await;

    // Live: AttributeCache reports of a modeled `single`, carried as the registry's `Float32` bits,
    // for Eve `voltage` and CarbonDioxide `MeasuredValue`, neither of which was migrated here.
    let live = [
        (
            5_u64,
            EVE_CLUSTER_ID,
            EVE_ATTR_VOLTAGE,
            SINGLE_229_7_BITS,
            "1/319486977/319422472",
            json!(SINGLE_229_7),
        ),
        (
            6,
            CARBON_DIOXIDE_CLUSTER_ID,
            0,
            SINGLE_415_3_BITS,
            "1/1037/0",
            json!(CO2_MEASURED_VALUE),
        ),
    ];
    for (node_id, cluster_id, attr_id, bits, path, served) in &live {
        running
            .server
            .controller()
            .attribute_cache()
            .apply_attribute_report(
                *node_id,
                DecodedAttrReport {
                    endpoint_id: 1,
                    cluster_id: *cluster_id,
                    attr_id: *attr_id,
                    data_version: 2,
                    value_tlv: OwnedTlv::from_tlv_value(&TlvValue::Unsigned(*bits))
                        .expect("report TLV"),
                },
                None,
            )
            .await
            .expect("apply attribute report");
        let updated = next_attribute_updated(&mut events, *node_id, path).await;
        if updated.as_ref() != Some(served) {
            mismatches.push(format!(
                "attribute_updated node {node_id} `{path}`: served {updated:?}, expected {served}"
            ));
        }
        let read = read_attribute_value(&running.client, *node_id, path).await;
        if read.as_ref() != Some(served) {
            mismatches.push(format!(
                "read_attribute node {node_id} `{path}`: served {read:?}, expected {served}"
            ));
        }
    }

    running.server.stop().await.expect("stop MatterServer");
    assert!(
        mismatches.is_empty(),
        "modeled singles are not served with python-matter-server's digits:\n{}",
        mismatches.join("\n")
    );
}

#[tokio::test]
async fn fractional_number_written_to_an_unmodeled_attribute_reads_back_as_written() {
    let scratch = ScopedScratchDir::new("legacy-float-unmodeled-write");
    let storage_dir = prepare_scratch_storage(scratch.path(), SealKey::CommittedRaw);
    let running =
        LocalMatterServer::start(&storage_dir, Arc::new(VirtualFabricNetwork::new())).await;
    let path = "1/4294048768/16";

    running
        .client
        .send_command(
            ApiCommand::WriteAttribute,
            Some(json!({"node_id": 5, "attribute_path": path, "value": 0.1})),
        )
        .await
        .expect("write_attribute of an unmodeled vendor attribute");
    let read = read_attribute_value(&running.client, 5, path).await;

    running.server.stop().await.expect("stop MatterServer");
    // Before ticket 29 the value was sent and cached as the bits of a `single`, an integer.
    // Python: struct.unpack("<I", struct.pack("<f", 0.1))[0] == 1036831949
    assert_eq!(read, Some(json!(0.1)), "read_attribute `{path}` of node 5");
}

/// The schema-less float marker that carries `bits`, the IEEE 754 bits of an `f64`: a list whose
/// one member is an unsigned integer with context tag `0x0B`.
fn schema_less_float_marker(bits: u64) -> TlvValue {
    TlvValue::List(vec![(Some(0x0B), TlvValue::Unsigned(bits))])
}

#[test]
fn chip_json_tlv_reader_carries_float_elements_as_the_schema_less_float_marker() {
    // Matter TLV floats (Matter Core Specification Appendix A): an anonymous single (control byte
    // `0x0A`) and an anonymous double (`0x0B`), each with its little-endian value, and an
    // anonymous struct (`0x15`) holding a single with context tag 1 (`0x2A 0x01`) and the 8-bit
    // unsigned integer 7 with context tag 2 (`0x24 0x02`), closed by `0x18`.
    // Python: struct.pack("<f", 42.5).hex(" ") == "00 00 2a 42"
    let single = [0x0a, 0x00, 0x00, 0x2a, 0x42];
    // Python: struct.pack("<d", 0.1).hex(" ") == "9a 99 99 99 99 99 b9 3f"
    let double = [0x0b, 0x9a, 0x99, 0x99, 0x99, 0x99, 0x99, 0xb9, 0x3f];
    // Python: struct.pack("<f", 415.3).hex(" ") == "66 a6 cf 43"
    let structure = [
        0x15, 0x2a, 0x01, 0x66, 0xa6, 0xcf, 0x43, 0x24, 0x02, 0x07, 0x18,
    ];

    // Each float becomes the marker of its `f64` value, a single widened first, never its bits
    // in an unsigned integer.
    // Python: struct.unpack("<Q", struct.pack("<d", 42.5))[0] == 4631178160564600832
    // Python: struct.unpack("<Q", struct.pack("<d", 0.1))[0] == 4591870180066957722
    // Python: struct.unpack("<Q", struct.pack("<d", 415.29998779296875))[0] == 4646013650841108480
    let cases = [
        (
            &single[..],
            schema_less_float_marker(4_631_178_160_564_600_832),
        ),
        (
            &double[..],
            schema_less_float_marker(4_591_870_180_066_957_722),
        ),
        (
            &structure[..],
            TlvValue::Struct(vec![
                (1, schema_less_float_marker(4_646_013_650_841_108_480)),
                (2, TlvValue::Unsigned(7)),
            ]),
        ),
    ];
    for (bytes, expected) in &cases {
        let decoded = decode_matter_tlv_any(bytes).expect("decode Matter TLV");
        assert_eq!(&decoded, expected, "decode_matter_tlv_any({bytes:02x?})");
    }

    // The Cluster Codec Registry serves each marker with python-matter-server's digits.
    let registry = ClusterCodecRegistry::new();
    let served: Vec<serde_json::Value> = cases
        .iter()
        .map(|(_, tlv)| registry.decode_attribute_tlv_to_json(VENDOR_CLUSTER_ID, 9, tlv))
        .collect();
    assert_eq!(
        served,
        [
            json!(42.5),
            json!(0.1),
            json!({"1": CO2_MEASURED_VALUE, "2": 7})
        ]
    );
}
