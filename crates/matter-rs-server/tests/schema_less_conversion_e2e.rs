//! The one conversion of JSON without a schema into upstream `TlvValue` (ticket 40).
//!
//! First-start migration of the Legacy Data Store and the live `write_attribute`,
//! `device_command`, and `batched_device_commands` convert a value that the Cluster Codec
//! Registry does not model with the same rules: a `hex:` or `HEX:` string becomes bytes, a BigInt
//! marker string an integer of either sign, an object a struct of the keys that are the decimal
//! text of a context tag (`"0"` to `"255"`) in ascending tag order. They differ only in what they
//! do with a value that `TlvValue` cannot carry as sent: a number without a finite `f64` value, a
//! `hex:` string whose rest is not an even number of hex digits, or an object key that is not a
//! context tag. The live path rejects it with `InvalidArguments` and sends nothing; migration
//! keeps such a string or number as UTF-8 and skips such a key, because it never rejects a value
//! (ADR-0003). The tests edit scratch copies of `fixtures/compat/golden-storage/storage/` and
//! leave `fixtures/` byte-identical. Every expected value is a literal checked with Python 3; each
//! comment gives the expression. The workspace enables `serde_json`'s `arbitrary_precision`, so
//! served numbers compare by their text.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::sync::Arc;

use rs_matter_controller::clusters::{AttrId, ClusterId, EndpointId};
use rs_matter_controller::virtual_net::VirtualFabricNetwork;
use rs_matter_ws_client::{ApiCommand, ServerErrorCode, WsClientError};
use serde_json::json;

use support::{
    LocalMatterServer, ScopedScratchDir, SealKey, edit_node_file, golden_storage_dir,
    prepare_scratch_storage, served_value_mismatches, snapshot_tree,
};

/// The migrated Commissioned Node that holds the unmodeled vendor cluster, on endpoint 1.
const NODE_ID: u64 = 5;

/// The golden set's unmodeled vendor cluster `0xFFF1FC00`, `4294048768` in Attribute Paths. The
/// golden set uses its attributes 0 to 3; these tests use 20 to 28.
const VENDOR_CLUSTER_ID: u32 = 0xFFF1_FC00;

/// The attribute that holds `{"2": 1, "10": 2}`, whose tags sort differently as text.
const TAG_ORDER_ATTR_ID: u32 = 27;

/// The attribute that holds `{"1": 5, "01": 6}`, whose second key is not the decimal text of a tag.
const NON_CANONICAL_KEY_ATTR_ID: u32 = 28;

/// The cached TLV of `{"2": 1, "10": 2}`: an anonymous struct (`0x15`) holding the 8-byte unsigned
/// integer 1 with context tag 2 and the 8-byte unsigned integer 2 with context tag 10 (control
/// byte `0x27`, then the tag; Matter Core Specification Appendix A), in ascending tag order, then
/// the end of the container (`0x18`).
/// Python: (bytes([0x15, 0x27, 0x02]) + struct.pack("<Q", 1) + bytes([0x27, 0x0a])
///     + struct.pack("<Q", 2) + bytes([0x18])).hex(" ")
///     == "15 27 02 01 00 00 00 00 00 00 00 27 0a 02 00 00 00 00 00 00 00 18"
const TAG_ORDER_STRUCT_TLV: [u8; 22] = [
    0x15, 0x27, 0x02, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x27, 0x0a, 0x02, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x18,
];

/// The cached TLV of `{"1": 5}`: an anonymous struct holding only the 8-byte unsigned integer 5
/// with context tag 1.
/// Python: (bytes([0x15, 0x27, 0x01]) + struct.pack("<Q", 5) + bytes([0x18])).hex(" ")
///     == "15 27 01 05 00 00 00 00 00 00 00 18"
const ONE_MEMBER_STRUCT_TLV: [u8; 12] = [
    0x15, 0x27, 0x01, 0x05, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x18,
];

/// What `write_attribute` does with a value without a schema.
enum Live {
    /// Sends the value, which `read_attribute` then serves as this.
    ReadsBack(serde_json::Value),
    /// Answers `InvalidArguments` and sends nothing, so nothing is cached.
    Rejected,
    /// Answers `InvalidArguments` with details that name this object key as not a context tag,
    /// and sends nothing.
    RejectedKey(&'static str),
}

/// One value without a schema, in attribute `attr_id` of the vendor cluster.
struct Case {
    attr_id: u32,
    value: serde_json::Value,
    /// What `start_listening` and `read_attribute` serve after migrating `value`.
    migrated: serde_json::Value,
    live: Live,
}

/// A BigInt marker string as matterjs-server's `parseBigIntAwareJson` builds one: U+E000, a random
/// hex part, `:`, and the digits of the integer (research 02, "BigInt-Aware JSON Parsing").
fn bigint_marker(digits: &str) -> serde_json::Value {
    json!(format!("\u{e000}9f3a1c2b:{digits}"))
}

/// Every disagreement that the two schema-less conversions had before ticket 40, with the rule
/// both now follow.
fn cases() -> Vec<Case> {
    // Python: float("1e400") == float("inf"), so `1e400` has no finite `f64` value.
    let without_finite_f64: serde_json::Value =
        serde_json::from_str("1e400").expect("`arbitrary_precision` keeps 1e400");
    vec![
        // Both prefixes, in both modes.
        // Python: base64.b64encode(bytes.fromhex("0a0b")) == b"Cgs="
        Case {
            attr_id: 20,
            value: json!("HEX:0a0b"),
            migrated: json!("Cgs="),
            live: Live::ReadsBack(json!("Cgs=")),
        },
        // Not hex digits, and an odd number of them: carried as text only in migration.
        Case {
            attr_id: 21,
            value: json!("hex:0g"),
            migrated: json!("hex:0g"),
            live: Live::Rejected,
        },
        Case {
            attr_id: 22,
            value: json!("hex:abc"),
            migrated: json!("hex:abc"),
            live: Live::Rejected,
        },
        // matterjs-server marks integers below Number.MIN_SAFE_INTEGER as well.
        // Python: -(2**53) - 1 == -9007199254740993 and -(2**53) - 1 < -(2**53 - 1)
        Case {
            attr_id: 23,
            value: bigint_marker("-9007199254740993"),
            migrated: json!(-9_007_199_254_740_993_i64),
            live: Live::ReadsBack(json!(-9_007_199_254_740_993_i64)),
        },
        // Python: 2**64 - 1 == 18446744073709551615
        Case {
            attr_id: 24,
            value: bigint_marker("18446744073709551615"),
            migrated: json!(18_446_744_073_709_551_615_u64),
            live: Live::ReadsBack(json!(18_446_744_073_709_551_615_u64)),
        },
        // Migration keeps a number without a finite `f64` value as its text in scientific
        // notation with a signed exponent.
        // Python: format(decimal.Decimal("1e400"), "e") == "1e+400"
        Case {
            attr_id: 25,
            value: without_finite_f64,
            migrated: json!("1e+400"),
            live: Live::Rejected,
        },
        // A key that is not a tag: skipped in migration, never given another key's tag.
        Case {
            attr_id: 26,
            value: json!({"1": 5, "a": 6}),
            migrated: json!({"1": 5}),
            live: Live::RejectedKey("a"),
        },
        Case {
            attr_id: TAG_ORDER_ATTR_ID,
            value: json!({"2": 1, "10": 2}),
            migrated: json!({"2": 1, "10": 2}),
            live: Live::ReadsBack(json!({"2": 1, "10": 2})),
        },
        // `"01"` names tag 1 for `u8::from_str`, but only `"1"` is its decimal text.
        Case {
            attr_id: NON_CANONICAL_KEY_ATTR_ID,
            value: json!({"1": 5, "01": 6}),
            migrated: json!({"1": 5}),
            live: Live::RejectedKey("01"),
        },
    ]
}

/// The details that the Matter Server gave with a rejected Command Message.
fn rejection_details(err: &WsClientError) -> String {
    match err {
        WsClientError::ServerError(message) => message.details.clone().unwrap_or_default(),
        other => other.to_string(),
    }
}

/// Whether `details` name `key` as an object key that is not a context tag, rather than as a value
/// out of range (`CodecError::InvalidStructKey`, not `CodecError::OutOfRange`).
fn names_non_tag_key(details: &str, key: &str) -> bool {
    details.contains(&format!("`{key}`"))
        && details.contains("not a context tag")
        && !details.contains("out of range")
}

/// The rejection that `live` expects, for a mismatch line.
fn expected_rejection(live: &Live) -> String {
    match live {
        Live::RejectedKey(key) => format!("InvalidArguments naming `{key}` as not a context tag"),
        Live::Rejected | Live::ReadsBack(_) => "InvalidArguments".to_string(),
    }
}

/// The Attribute Path of attribute `attr_id` of the vendor cluster on endpoint 1.
fn vendor_path(attr_id: u32) -> String {
    format!("1/{VENDOR_CLUSTER_ID}/{attr_id}")
}

/// The TLV that the Attribute Cache holds for attribute `attr_id` of the vendor cluster on node
/// [`NODE_ID`], endpoint 1, or `None` when it holds none.
async fn cached_vendor_tlv(running: &LocalMatterServer, attr_id: u32) -> Option<Vec<u8>> {
    let node = running
        .server
        .controller()
        .node(NODE_ID)
        .await
        .expect("migrated Commissioned Node");
    node.cached_attr_raw(EndpointId(1), ClusterId(VENDOR_CLUSTER_ID), AttrId(attr_id))
        .expect("read the Attribute Cache")
        .map(|tlv| tlv.into_bytes())
}

/// Compare the cached TLV of attribute `attr_id` with `expected`, returning a line on difference.
async fn cached_tlv_mismatch(
    running: &LocalMatterServer,
    attr_id: u32,
    expected: Option<&[u8]>,
) -> Option<String> {
    let cached = cached_vendor_tlv(running, attr_id).await;
    (cached.as_deref() != expected).then(|| {
        format!(
            "cached TLV of node {NODE_ID} `{}`: {cached:02x?}, expected {expected:02x?}",
            vendor_path(attr_id)
        )
    })
}

#[tokio::test]
async fn legacy_data_store_migration_converts_unmodeled_values_with_the_shared_schema_less_rules() {
    let cases = cases();
    let fixture_bytes_before = snapshot_tree(&golden_storage_dir());
    let scratch = ScopedScratchDir::new("schema-less-migration");
    let storage_dir = prepare_scratch_storage(scratch.path(), SealKey::CommittedRaw);
    edit_node_file(&storage_dir, |node_file| {
        for case in &cases {
            node_file["nodes"][NODE_ID.to_string()]["attributes"][vendor_path(case.attr_id)] =
                case.value.clone();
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

    let paths: Vec<String> = cases.iter().map(|case| vendor_path(case.attr_id)).collect();
    let expected: Vec<(u64, &str, serde_json::Value)> = cases
        .iter()
        .zip(&paths)
        .map(|(case, path)| (NODE_ID, path.as_str(), case.migrated.clone()))
        .collect();
    let mut mismatches = served_value_mismatches(&running.client, &expected).await;

    // The served JSON cannot show the order of struct members or a repeated tag: a JSON object
    // keeps one value per key and lists its keys in text order.
    for (attr_id, expected_tlv) in [
        (TAG_ORDER_ATTR_ID, &TAG_ORDER_STRUCT_TLV[..]),
        (NON_CANONICAL_KEY_ATTR_ID, &ONE_MEMBER_STRUCT_TLV[..]),
    ] {
        mismatches.extend(cached_tlv_mismatch(&running, attr_id, Some(expected_tlv)).await);
    }

    running.server.stop().await.expect("stop MatterServer");
    assert!(
        mismatches.is_empty(),
        "migration does not follow the shared schema-less rules:\n{}",
        mismatches.join("\n")
    );
    assert!(
        snapshot_tree(&golden_storage_dir()) == fixture_bytes_before,
        "the golden storage fixture set must stay byte-identical"
    );
}

#[tokio::test]
async fn write_attribute_sends_unmodeled_values_with_the_shared_schema_less_rules_and_rejects_the_rest()
 {
    let cases = cases();
    let scratch = ScopedScratchDir::new("schema-less-write");
    let storage_dir = prepare_scratch_storage(scratch.path(), SealKey::CommittedRaw);
    let running =
        LocalMatterServer::start(&storage_dir, Arc::new(VirtualFabricNetwork::new())).await;

    let mut mismatches = Vec::new();
    let mut paths_read_back = Vec::new();
    for case in &cases {
        let path = vendor_path(case.attr_id);
        let written = running
            .client
            .send_command(
                ApiCommand::WriteAttribute,
                Some(json!({"node_id": NODE_ID, "attribute_path": path, "value": case.value})),
            )
            .await;
        match (&case.live, written) {
            (Live::ReadsBack(served), Ok(_)) => paths_read_back.push((path, served.clone())),
            (Live::ReadsBack(_), Err(err)) => mismatches.push(format!(
                "write_attribute `{path}` of {}: rejected with {err:?}, expected it to be sent",
                case.value
            )),
            (live, Ok(_)) => mismatches.push(format!(
                "write_attribute `{path}` of {}: accepted, expected {}",
                case.value,
                expected_rejection(live)
            )),
            (live, Err(err)) => {
                let names_the_key = match live {
                    Live::RejectedKey(key) => names_non_tag_key(&rejection_details(&err), key),
                    _ => true,
                };
                if err.server_error_code() != ServerErrorCode::InvalidArguments || !names_the_key {
                    mismatches.push(format!(
                        "write_attribute `{path}` of {}: rejected with {err:?}, expected {}",
                        case.value,
                        expected_rejection(live)
                    ));
                }
                // A rejected value is neither sent nor cached.
                mismatches.extend(cached_tlv_mismatch(&running, case.attr_id, None).await);
            }
        }
    }

    let expected: Vec<(u64, &str, serde_json::Value)> = paths_read_back
        .iter()
        .map(|(path, served)| (NODE_ID, path.as_str(), served.clone()))
        .collect();
    mismatches.extend(served_value_mismatches(&running.client, &expected).await);
    mismatches.extend(
        cached_tlv_mismatch(&running, TAG_ORDER_ATTR_ID, Some(&TAG_ORDER_STRUCT_TLV[..])).await,
    );

    running.server.stop().await.expect("stop MatterServer");
    assert!(
        mismatches.is_empty(),
        "write_attribute does not follow the shared schema-less rules:\n{}",
        mismatches.join("\n")
    );
}

#[tokio::test]
async fn device_command_rejects_a_payload_key_that_is_not_a_context_tag() {
    let scratch = ScopedScratchDir::new("schema-less-device-command");
    let storage_dir = prepare_scratch_storage(scratch.path(), SealKey::CommittedRaw);
    let running =
        LocalMatterServer::start(&storage_dir, Arc::new(VirtualFabricNetwork::new())).await;

    // OnOff (`6`) `On` has no request fields, so the Cluster Codec Registry converts a non-empty
    // payload without a schema. An empty payload reaches the migrated node.
    let on = |payload: serde_json::Value| json!({"endpoint_id": 1, "cluster_id": 6, "command_name": "On", "payload": payload});
    let mut device_command = on(json!({}));
    device_command["node_id"] = json!(NODE_ID);
    running
        .client
        .send_command(ApiCommand::DeviceCommand, Some(device_command))
        .await
        .expect("device_command OnOff On with an empty payload");

    let mut device_command = on(json!({"a": 1}));
    device_command["node_id"] = json!(NODE_ID);
    let rejected = running
        .client
        .send_command(ApiCommand::DeviceCommand, Some(device_command))
        .await;
    let batched_rejected = running
        .client
        .send_command(
            ApiCommand::BatchedDeviceCommands,
            Some(json!({"node_id": NODE_ID, "commands": [on(json!({"a": 1}))]})),
        )
        .await;

    running.server.stop().await.expect("stop MatterServer");
    for (command, result) in [
        ("device_command", rejected),
        ("batched_device_commands", batched_rejected),
    ] {
        let err = result.expect_err(&format!(
            "{command} OnOff On with payload {{\"a\": 1}} must be rejected"
        ));
        assert_eq!(
            err.server_error_code(),
            ServerErrorCode::InvalidArguments,
            "{command}: {err:?}"
        );
        assert!(
            names_non_tag_key(&rejection_details(&err), "a"),
            "{command} must name `a` as not a context tag: {err:?}"
        );
    }
}
