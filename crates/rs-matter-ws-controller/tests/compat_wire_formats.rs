//! Wire-format known-answer vectors for the shared dependency upgrade (ticket 06 of
//! `.scratch/dependency-major-upgrades/`).
//!
//! Every expected value is a committed literal or committed fixture byte derived independently of
//! the code under test: the RFC 4648 and RFC 6455 examples, Python 3.14 `base64` and `hashlib`,
//! or `sha256sum`. No expectation is computed with the `base64` or `sha2` crates, so a format
//! drift after a dependency upgrade fails these tests instead of moving the expectations with it.
//! Fixtures are only read; file inputs are copied into scoped scratch dirs under `target/`.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde_json::json;
use tokio::sync::mpsc;

use rs_matter_controller::btp::BleGattConnection;
use rs_matter_controller::error::BleError;
use rs_matter_controller::rs_matter::ota::{OtaDigestType, OtaImageHeader};
use rs_matter_controller::rs_matter::tlv::TlvValue;
use rs_matter_controller::rs_matter::transport::network::BtAddr;
use rs_matter_controller::store::compute_ota_digest;
use rs_matter_ws_client::rfc6455_sec_websocket_accept;
use rs_matter_ws_controller::ble_proxy::{
    BleProxyConnection, BleProxyHandler, BleWsOutboundFrame, CANONICAL_MATTER_C1_UUID,
    CANONICAL_MATTER_C2_UUID, CANONICAL_MATTER_C3_UUID, WebSocketBleGattConnection, format_bt_addr,
};
use rs_matter_ws_controller::camera::{
    AudioAllocateEnvelope, CameraDeviceIo, CameraEndpointState, CameraFeatures, CameraResolution,
    CameraSnapshotCapability, CameraSnapshotRequest, CameraStreamError, CameraStreamSessionManager,
    CapturedSnapshotFrame, DeviceWebRtcSession, IMAGE_CODEC_JPEG, SnapshotAllocateEnvelope,
    VideoAllocateEnvelope,
};
use rs_matter_ws_controller::codec::{
    ClusterCodecRegistry, CodecError, decode_tlv_unmodeled, decode_wire_octet_string,
};
use rs_matter_ws_controller::custom_clusters::UNIT_TESTING_CLUSTER_ID;
use rs_matter_ws_controller::services::{BoxServiceFuture, tlv_bytes_to_tag_json};

// ============================================================================
// Shared helpers
// ============================================================================

/// `UnitTestingCluster` (`0xfff1fc05`) attributes used as Cluster Codec Registry probes.
const ATTR_OCTET_STRING: u32 = 0x0019;
const ATTR_CHAR_STRING: u32 = 0x001f;
const ATTR_STRUCT: u32 = 0x0025;
const ATTR_LIST_LONG_OCTET_STRING: u32 = 0x002a;

/// The committed OTA fixture set (`fixtures/compat/ota/`, provenance in its `README.md`).
const OTA_FIXTURE_IMAGE: &str = "synthetic-fff1-8000-v2.ota";
const OTA_FIXTURE_EXPECTED_DIGESTS: &str = "expected-digests.json";

static NEXT_SCRATCH_ID: AtomicU64 = AtomicU64::new(1);

fn repo_root() -> PathBuf {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    manifest_dir
        .parent()
        .and_then(Path::parent)
        .expect("crate must live under <repo>/crates/rs-matter-ws-controller")
        .to_path_buf()
}

fn ota_fixture_dir() -> PathBuf {
    repo_root().join("fixtures").join("compat").join("ota")
}

struct ScopedScratchDir {
    path: PathBuf,
}

impl ScopedScratchDir {
    fn new(prefix: &str) -> Self {
        let id = NEXT_SCRATCH_ID.fetch_add(1, Ordering::SeqCst);
        let pid = std::process::id();
        let path = repo_root()
            .join("target")
            .join("test-scratch")
            .join(format!("{prefix}-{pid}-{id}"));
        if path.exists() {
            fs::remove_dir_all(&path).ok();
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
        fs::remove_dir_all(&self.path).ok();
    }
}

fn lower_hex(bytes: &[u8]) -> String {
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut out, b| {
            write!(out, "{b:02x}").expect("write to String");
            out
        })
}

fn octets(bytes: &[u8]) -> TlvValue {
    TlvValue::Octets(bytes.to_vec())
}

// ============================================================================
// 1. Cluster Codec Registry: every base64 encode path (TLV -> JSON)
// ============================================================================

/// `(bytes, expected JSON string)` for the `OctetString` encode path. The first seven rows are the
/// RFC 4648 section 10 test vectors; every expected string was confirmed with Python 3.14
/// `base64.b64encode(bytes.fromhex(...))` (padded standard alphabet).
const OCTET_STRING_ENCODE_VECTORS: &[(&[u8], &str)] = &[
    (b"", ""),
    (b"f", "Zg=="),
    (b"fo", "Zm8="),
    (b"foo", "Zm9v"),
    (b"foob", "Zm9vYg=="),
    (b"fooba", "Zm9vYmE="),
    (b"foobar", "Zm9vYmFy"),
    (&[0xfb, 0xff], "+/8="),
    (&[0xfb, 0xff, 0xbf], "+/+/"),
    (&[0xde, 0xad, 0xbe, 0xef], "3q2+7w=="),
];

/// Python 3.14: `base64.b64encode(bytes(range(256)))`. Every one of the 64 alphabet symbols and
/// the `==` padding appear, so this row pins the whole standard alphabet.
const ALL_BYTE_VALUES_STANDARD_BASE64: &str = "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8gISIjJCUmJygpKissLS4vMDEyMzQ1Njc4OTo7PD0+P0BBQkNERUZHSElKS0xNTk9QUVJTVFVWV1hZWltcXV5fYGFiY2RlZmdoaWprbG1ub3BxcnN0dXZ3eHl6e3x9fn+AgYKDhIWGh4iJiouMjY6PkJGSk5SVlpeYmZqbnJ2en6ChoqOkpaanqKmqq6ytrq+wsbKztLW2t7i5uru8vb6/wMHCw8TFxsfIycrLzM3Oz9DR0tPU1dbX2Nna29zd3t/g4eLj5OXm5+jp6uvs7e7v8PHy8/T19vf4+fr7/P3+/w==";

#[test]
fn cluster_codec_registry_octet_string_encode_paths_emit_padded_standard_base64() {
    let registry = ClusterCodecRegistry::new();

    // 1. Modeled `OctetString` attribute holding TLV `Octets` (tag-based mode, `/ws` attributes).
    for (bytes, expected) in OCTET_STRING_ENCODE_VECTORS {
        assert_eq!(
            registry.decode_attribute_tlv_to_json(
                UNIT_TESTING_CLUSTER_ID,
                ATTR_OCTET_STRING,
                &octets(bytes)
            ),
            json!(expected),
            "OctetString encode of {}",
            lower_hex(bytes)
        );
    }
    assert_eq!(
        registry.decode_attribute_tlv_to_json(
            UNIT_TESTING_CLUSTER_ID,
            ATTR_OCTET_STRING,
            &TlvValue::Octets((0..=255u8).collect())
        ),
        json!(ALL_BYTE_VALUES_STANDARD_BASE64)
    );

    // 2. Modeled `OctetString` attribute holding a TLV `Utf8` string encodes its UTF-8 bytes.
    // Python: base64.b64encode(b"hello") == b"aGVsbG8="
    assert_eq!(
        registry.decode_attribute_tlv_to_json(
            UNIT_TESTING_CLUSTER_ID,
            ATTR_OCTET_STRING,
            &TlvValue::Utf8("hello".to_string())
        ),
        json!("aGVsbG8=")
    );

    // 3. Modeled `Utf8String` attribute holding non-UTF-8 `Octets` falls back to base64, while
    // valid UTF-8 octets stay a plain string.
    // Python: base64.b64encode(bytes.fromhex("c328")) == b"wyg="; ("fffefd") == b"//79"
    for (bytes, expected) in [
        (&[0xc3, 0x28][..], "wyg="),
        (&[0xff, 0xfe, 0xfd][..], "//79"),
    ] {
        assert_eq!(
            registry.decode_attribute_tlv_to_json(
                UNIT_TESTING_CLUSTER_ID,
                ATTR_CHAR_STRING,
                &octets(bytes)
            ),
            json!(expected)
        );
    }
    assert_eq!(
        registry.decode_attribute_tlv_to_json(
            UNIT_TESTING_CLUSTER_ID,
            ATTR_CHAR_STRING,
            &octets(b"plain")
        ),
        json!("plain")
    );

    // 4. `OctetString` field nested in a struct and items of an `OctetString` list.
    // Python: base64.b64encode(b"rs") == b"cnM="; (b"\x00") == b"AA=="; (b"\xff\xff") == b"//8="
    assert_eq!(
        registry.decode_attribute_tlv_to_json(
            UNIT_TESTING_CLUSTER_ID,
            ATTR_STRUCT,
            &TlvValue::Struct(vec![(3, octets(b"rs"))])
        ),
        json!({"3": "cnM="})
    );
    assert_eq!(
        registry.decode_attribute_tlv_to_json(
            UNIT_TESTING_CLUSTER_ID,
            ATTR_LIST_LONG_OCTET_STRING,
            &TlvValue::List(vec![(None, octets(&[0x00])), (None, octets(&[0xff, 0xff]))])
        ),
        json!(["AA==", "//8="])
    );

    // 5. Name-based mode (`device_command` payloads and responses): DoorLock (`0x0101`)
    // `LockDoor` (`0x00`) `PINCode` octets. Python: base64.b64encode(b"1234") == b"MTIzNA=="
    let lock_json = registry.decode_command_tlv_to_json(
        0x0101,
        0x00,
        &TlvValue::Struct(vec![(0, octets(b"1234"))]),
    );
    assert_eq!(lock_json["PINCode"], json!("MTIzNA=="));
    assert_eq!(lock_json["pinCode"], json!("MTIzNA=="));

    // 6. Unmodeled fallback (unknown cluster and the public `decode_tlv_unmodeled`).
    // Python: base64.b64encode(bytes([1, 2, 3])) == b"AQID"
    assert_eq!(
        registry.decode_attribute_tlv_to_json(
            0x9999_fc99,
            1,
            &TlvValue::Struct(vec![
                (0, octets(&[1, 2, 3])),
                (1, TlvValue::List(vec![(None, octets(&[0xfb, 0xff]))])),
            ])
        ),
        json!({"0": "AQID", "1": ["+/8="]})
    );
    assert_eq!(
        decode_tlv_unmodeled(&octets(&[0xde, 0xad, 0xbe, 0xef])),
        json!("3q2+7w==")
    );
}

#[test]
fn custom_cluster_poller_tlv_octets_emit_padded_standard_base64() {
    // Raw Matter TLV (Matter Core Specification Appendix A) in the canonical subset that upstream
    // `decode_tlv` accepts (2-byte lengths only): `0x11` is an anonymous octet string with a
    // 2-byte little-endian length; `0x15` / `0x18` open and close an anonymous structure; `0x31`
    // is a context-tagged (`0x20`) octet string with a 2-byte length.
    assert_eq!(
        tlv_bytes_to_tag_json(&[0x11, 0x02, 0x00, 0xfb, 0xff]),
        json!("+/8=")
    );
    assert_eq!(
        tlv_bytes_to_tag_json(&[0x15, 0x31, 0x01, 0x01, 0x00, 0x00, 0x18]),
        json!({"1": "AA=="})
    );
}

// ============================================================================
// 2. Cluster Codec Registry: decode fallback chain (JSON -> TLV), accepted and rejected inputs
// ============================================================================

/// `(wire value, expected bytes)` accepted by the decode chain (`hex:` prefix, padded and
/// unpadded standard, padded and unpadded URL-safe, JSON byte arrays). Expected bytes come from
/// Python 3.14 `bytes.fromhex`, `base64.b64decode(s, validate=True)`, and
/// `base64.urlsafe_b64decode` (restoring the `=` padding the unpadded forms omit), cross-checked
/// with an RFC 4648 oracle that accepts a string only if it is the canonical encoding (padded or
/// unpadded, standard or URL-safe alphabet) of some byte string.
fn accepted_octet_string_vectors() -> Vec<(serde_json::Value, Vec<u8>)> {
    vec![
        // `hex:` or `HEX:` prefix, with digits in either case.
        (json!("hex:deadbeef"), vec![0xde, 0xad, 0xbe, 0xef]),
        (json!("HEX:DEADBEEF"), vec![0xde, 0xad, 0xbe, 0xef]),
        (json!("hex:"), Vec::new()),
        // The empty string decodes to empty bytes.
        (json!(""), Vec::new()),
        // Padded standard alphabet.
        (json!("+/8="), vec![0xfb, 0xff]),
        (json!("3q2+7w=="), vec![0xde, 0xad, 0xbe, 0xef]),
        (json!("Zm9vYmFy"), b"foobar".to_vec()),
        // Unpadded standard alphabet.
        (json!("+/8"), vec![0xfb, 0xff]),
        (json!("3q2+7w"), vec![0xde, 0xad, 0xbe, 0xef]),
        // Padded URL-safe alphabet.
        (json!("-_8="), vec![0xfb, 0xff]),
        (json!("3q2-7w=="), vec![0xde, 0xad, 0xbe, 0xef]),
        // Unpadded URL-safe alphabet.
        (json!("-_8"), vec![0xfb, 0xff]),
        (json!("3q2-7w"), vec![0xde, 0xad, 0xbe, 0xef]),
        // Surrounding whitespace is trimmed before base64 decoding.
        (json!(" +/8= "), vec![0xfb, 0xff]),
        (json!("\t3q2+7w==\n"), vec![0xde, 0xad, 0xbe, 0xef]),
        // JSON byte arrays.
        (json!([222, 173, 190, 239]), vec![0xde, 0xad, 0xbe, 0xef]),
        (json!([0, 255]), vec![0x00, 0xff]),
        (json!([]), Vec::new()),
    ]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OctetStringRejection {
    InvalidByteEncoding,
    TypeMismatch,
}

/// `(wire value, committed rejection)`. Each string fails every branch of the chain: the same
/// RFC 4648 oracle finds no byte string whose canonical encoding it is (non-alphabet symbols,
/// RFC 4648 section 3.3; non-zero pad bits, section 3.5; misplaced or partial padding, section 4)
/// and the `hex:` rows are not valid hexadecimal (`bytes.fromhex` raises).
fn rejected_octet_string_vectors() -> Vec<(serde_json::Value, OctetStringRejection)> {
    use OctetStringRejection::{InvalidByteEncoding, TypeMismatch};
    vec![
        // Odd-length and non-hex `hex:` payloads.
        (json!("hex:abc"), InvalidByteEncoding),
        (json!("hex:zz"), InvalidByteEncoding),
        // Only the `hex:` and `HEX:` prefixes are recognized; `:` is not a base64 symbol.
        (json!("Hex:00"), InvalidByteEncoding),
        // Non-zero pad bits: `AA==` is the canonical encoding of 0x00, `AB==` is no encoding.
        (json!("AB=="), InvalidByteEncoding),
        (json!("AB"), InvalidByteEncoding),
        // Partial padding, padding in the middle, and an impossible 6-bit length.
        (json!("AA="), InvalidByteEncoding),
        (json!("AA==AA=="), InvalidByteEncoding),
        (json!("A"), InvalidByteEncoding),
        // Mixed standard and URL-safe alphabets, and inner whitespace.
        (json!("a+b_"), InvalidByteEncoding),
        (json!("AQ ID"), InvalidByteEncoding),
        // JSON array elements that are not unsigned 8-bit integers.
        (json!([256]), InvalidByteEncoding),
        (json!([-1]), InvalidByteEncoding),
        (json!([1.5]), InvalidByteEncoding),
        (json!(["1"]), InvalidByteEncoding),
        // JSON types that are neither strings nor arrays.
        (json!(5), TypeMismatch),
        (json!(true), TypeMismatch),
        (json!({"0": 1}), TypeMismatch),
        (serde_json::Value::Null, TypeMismatch),
    ]
}

fn rejection_kind(err: &CodecError) -> Option<OctetStringRejection> {
    match err {
        CodecError::InvalidByteEncoding(_) => Some(OctetStringRejection::InvalidByteEncoding),
        CodecError::TypeMismatch { .. } => Some(OctetStringRejection::TypeMismatch),
        _ => None,
    }
}

#[test]
fn cluster_codec_registry_octet_string_decode_chain_accepts_committed_encodings() {
    let registry = ClusterCodecRegistry::new();
    for (wire, expected) in accepted_octet_string_vectors() {
        assert_eq!(
            decode_wire_octet_string(&wire).unwrap_or_else(|err| panic!("{wire} rejected: {err}")),
            expected,
            "decode_wire_octet_string({wire})"
        );

        // The `write_attribute` path: JSON -> `OctetString` TLV through the registry.
        let tlv = registry
            .encode_attribute_json_to_tlv(UNIT_TESTING_CLUSTER_ID, ATTR_OCTET_STRING, &wire)
            .unwrap_or_else(|err| panic!("{wire} rejected by the registry: {err}"));
        assert_eq!(
            tlv.decode_tlv_value().expect("well-formed TLV"),
            TlvValue::Octets(expected),
            "encode_attribute_json_to_tlv({wire})"
        );
    }
}

#[test]
fn cluster_codec_registry_octet_string_decode_chain_rejects_committed_malformed_inputs() {
    let registry = ClusterCodecRegistry::new();
    for (wire, expected) in rejected_octet_string_vectors() {
        let err = decode_wire_octet_string(&wire).expect_err(&format!(
            "decode_wire_octet_string({wire}) must be rejected"
        ));
        assert_eq!(
            rejection_kind(&err),
            Some(expected),
            "decode_wire_octet_string({wire}) failed with {err:?}"
        );

        let err = registry
            .encode_attribute_json_to_tlv(UNIT_TESTING_CLUSTER_ID, ATTR_OCTET_STRING, &wire)
            .expect_err(&format!(
                "encode_attribute_json_to_tlv({wire}) must be rejected"
            ));
        assert_eq!(
            rejection_kind(&err),
            Some(expected),
            "encode_attribute_json_to_tlv({wire}) failed with {err:?}"
        );
    }
}

// ============================================================================
// 3. BLE Proxy JSON codec on `/ble`: strict padded standard base64 for every base64 field
// ============================================================================

/// Matter BLE service data `00 000f f1ff fe80 00` (Matter Core Specification 5.4.2.5.6): opcode
/// `0x00`, discriminator `0xF00` with advertisement version 0 (little-endian), vendor `0xFFF1`,
/// product `0x80FE`, flags `0x00` (no additional data).
/// Python: base64.b64encode(bytes.fromhex("00000ff1fffe8000")) == b"AAAP8f/+gAA="
const SERVICE_DATA_PADDED: &str = "AAAP8f/+gAA=";
const SERVICE_DATA_UNPADDED: &str = "AAAP8f/+gAA";
/// Python: base64.urlsafe_b64encode(bytes.fromhex("00000ff1fffe8000")) == b"AAAP8f_-gAA="
const SERVICE_DATA_URL_SAFE: &str = "AAAP8f_-gAA=";

/// `read_characteristic` result `value` (C3). Python: base64.b64encode(bytes.fromhex("15fbff18"))
/// == b"Ffv/GA=="; urlsafe_b64encode gives b"Ffv_GA==".
const C3_BYTES: [u8; 4] = [0x15, 0xfb, 0xff, 0x18];
const C3_PADDED: &str = "Ffv/GA==";
const C3_UNPADDED: &str = "Ffv/GA";
const C3_URL_SAFE: &str = "Ffv_GA==";

/// `write_characteristic` `value` (C1). Python: base64.b64encode(bytes.fromhex("05fbffbead"))
/// == b"Bfv/vq0=".
const C1_WRITE_BYTES: [u8; 5] = [0x05, 0xfb, 0xff, 0xbe, 0xad];
const C1_WRITE_PADDED: &str = "Bfv/vq0=";

/// `characteristic_notification` `value` (C2). Python: base64.b64encode(bytes.fromhex(
/// "0500feff3e")) == b"BQD+/z4="; for the rejected bytes "0501fbff" the padded form is
/// b"BQH7/w==" and urlsafe_b64encode gives b"BQH7_w==".
const C2_ACCEPTED_BYTES: [u8; 5] = [0x05, 0x00, 0xfe, 0xff, 0x3e];
const C2_ACCEPTED_PADDED: &str = "BQD+/z4=";
const C2_REJECTED_UNPADDED: &str = "BQH7/w";
const C2_REJECTED_URL_SAFE: &str = "BQH7_w==";

/// `write_and_subscribe` `write_value` sent by `write_and_subscribe_handshake`. Python:
/// base64.b64encode(bytes.fromhex("656c04f70006ff")) == b"ZWwE9wAG/w==".
const HANDSHAKE_WRITE_BYTES: [u8; 7] = [0x65, 0x6c, 0x04, 0xf7, 0x00, 0x06, 0xff];
const HANDSHAKE_WRITE_PADDED: &str = "ZWwE9wAG/w==";
/// 6-byte BTP handshake response (`0x65`, `0x6C`, ...). Python: base64.b64encode(bytes.fromhex(
/// "656c04f70006")) == b"ZWwE9wAG" (a multiple of 3 bytes, so no padding).
const HANDSHAKE_RESPONSE_BYTES: [u8; 6] = [0x65, 0x6c, 0x04, 0xf7, 0x00, 0x06];
const HANDSHAKE_RESPONSE_BASE64: &str = "ZWwE9wAG";

/// `write_and_subscribe` `write_value` sent by the atomic first `write_c1`. Python:
/// base64.b64encode(bytes.fromhex("656c04fb0005000000ff")) == b"ZWwE+wAFAAAA/w==".
const ATOMIC_WRITE_BYTES: [u8; 10] = [0x65, 0x6c, 0x04, 0xfb, 0x00, 0x05, 0x00, 0x00, 0x00, 0xff];
const ATOMIC_WRITE_PADDED: &str = "ZWwE+wAFAAAA/w==";

async fn next_text_json(
    out: &mut mpsc::UnboundedReceiver<BleWsOutboundFrame>,
) -> serde_json::Value {
    loop {
        let frame = tokio::time::timeout(Duration::from_secs(5), out.recv())
            .await
            .expect("timed out waiting for an outbound /ble frame")
            .expect("outbound /ble channel closed");
        if let BleWsOutboundFrame::Text(text) = frame {
            return serde_json::from_str(&text).expect("outbound /ble frame is JSON");
        }
    }
}

async fn reply_success(
    conn: &Arc<BleProxyConnection>,
    command: &serde_json::Value,
    result: serde_json::Value,
) {
    let id = command["id"].as_u64().expect("command id");
    conn.handle_text(&json!({"id": id, "success": true, "result": result}).to_string())
        .await;
}

fn device_discovered_event(address: &str, service_data: &str) -> String {
    json!({
        "event": "device_discovered",
        "data": {
            "address": address,
            "rssi": -40,
            "connectable": true,
            "service_data": {"fff6": service_data}
        }
    })
    .to_string()
}

fn characteristic_notification_event(connection_handle: u16, value: &str) -> String {
    json!({
        "event": "characteristic_notification",
        "data": {
            "connection_handle": connection_handle,
            "characteristic_uuid": CANONICAL_MATTER_C2_UUID,
            "value": value
        }
    })
    .to_string()
}

async fn handshaken_ble_proxy() -> (
    BleProxyHandler,
    Arc<BleProxyConnection>,
    mpsc::UnboundedReceiver<BleWsOutboundFrame>,
) {
    let handler = BleProxyHandler::new();
    let (conn, mut out) = handler.register_connection();
    conn.handle_text(r#"{"type":"hello","version":1}"#).await;
    let hello = next_text_json(&mut out).await;
    assert_eq!(hello, json!({"type": "hello_response", "version": 1}));
    (handler, conn, out)
}

async fn connect_gatt_over_ble_proxy(
    handler: &BleProxyHandler,
    conn: &Arc<BleProxyConnection>,
    out: &mut mpsc::UnboundedReceiver<BleWsOutboundFrame>,
    bt_addr: BtAddr,
    connection_handle: u16,
) -> WebSocketBleGattConnection {
    let proxy = handler.proxy();
    let (gatt, ()) = tokio::join!(proxy.connect_gatt(bt_addr), async {
        let connect = next_text_json(out).await;
        assert_eq!(connect["command"], "connect");
        reply_success(
            conn,
            &connect,
            json!({"connection_handle": connection_handle, "mtu": 247}),
        )
        .await;
        let services = next_text_json(out).await;
        assert_eq!(services["command"], "discover_services");
        reply_success(conn, &services, json!({"services": [{"uuid": "fff6"}]})).await;
        let characteristics = next_text_json(out).await;
        assert_eq!(characteristics["command"], "discover_characteristics");
        reply_success(
            conn,
            &characteristics,
            json!({"characteristics": [
                {"uuid": CANONICAL_MATTER_C1_UUID, "properties": ["write"]},
                {"uuid": CANONICAL_MATTER_C2_UUID, "properties": ["indicate"]},
                {"uuid": CANONICAL_MATTER_C3_UUID, "properties": ["read"]}
            ]}),
        )
        .await;
    });
    gatt.expect("GATT connection over the BLE Proxy")
}

#[tokio::test]
async fn ble_proxy_device_discovered_service_data_accepts_only_strict_padded_standard_base64() {
    let (handler, conn, _out) = handshaken_ble_proxy().await;
    let mut advertisements = handler.subscribe_advertisements();

    for (address, rejected) in [
        ("AA:BB:CC:00:00:01", SERVICE_DATA_UNPADDED),
        ("AA:BB:CC:00:00:02", SERVICE_DATA_URL_SAFE),
    ] {
        conn.handle_text(&device_discovered_event(address, rejected))
            .await;
        assert!(
            handler.get_owner(address).is_none(),
            "service_data `{rejected}` must be rejected"
        );
    }

    conn.handle_text(&device_discovered_event(
        "AA:BB:CC:00:00:03",
        SERVICE_DATA_PADDED,
    ))
    .await;
    assert!(handler.get_owner("AA:BB:CC:00:00:03").is_some());

    let advertisement = advertisements
        .try_recv()
        .expect("the padded service data yields one advertisement");
    assert_eq!(advertisement.discriminator, 0x0F00);
    assert_eq!(advertisement.vendor_id, 0xFFF1);
    assert_eq!(advertisement.product_id, 0x80FE);
    assert!(!advertisement.additional_data_flag);
    assert!(!advertisement.extended_announcement);
    assert!(
        advertisements.try_recv().is_err(),
        "rejected service data must not produce advertisements"
    );

    let snapshot = handler.diagnostic_snapshot();
    assert_eq!(snapshot.owned_peripherals_count, 1);
    assert_eq!(snapshot.peripheral_owners[0].address, "AA:BB:CC:00:00:03");
}

#[tokio::test]
async fn ble_proxy_gatt_json_values_are_strict_padded_standard_base64() {
    let (handler, conn, mut out) = handshaken_ble_proxy().await;
    let bt_addr = BtAddr([0xAA, 0xBB, 0xCC, 0x00, 0x00, 0x07]);
    conn.handle_text(&device_discovered_event(
        &format_bt_addr(bt_addr),
        SERVICE_DATA_PADDED,
    ))
    .await;

    let gatt = connect_gatt_over_ble_proxy(&handler, &conn, &mut out, bt_addr, 7).await;

    // 1. `read_characteristic` result `value`: unpadded and URL-safe values are rejected.
    for rejected in [C3_UNPADDED, C3_URL_SAFE] {
        let (read, ()) = tokio::join!(gatt.read_c3(), async {
            let read_cmd = next_text_json(&mut out).await;
            assert_eq!(read_cmd["command"], "read_characteristic");
            reply_success(&conn, &read_cmd, json!({"value": rejected})).await;
        });
        let err = read.expect_err(&format!("read_characteristic value `{rejected}` rejected"));
        assert!(matches!(err, BleError::Framing(_)), "{err:?}");
    }
    let (read, ()) = tokio::join!(gatt.read_c3(), async {
        let read_cmd = next_text_json(&mut out).await;
        assert_eq!(read_cmd["command"], "read_characteristic");
        reply_success(&conn, &read_cmd, json!({"value": C3_PADDED})).await;
    });
    assert_eq!(read.expect("padded C3 value"), Some(C3_BYTES.to_vec()));

    // 2. `write_characteristic` `value` for the first C1 write without a pending subscription.
    let (written, ()) = tokio::join!(gatt.write_c1(&C1_WRITE_BYTES), async {
        let write_cmd = next_text_json(&mut out).await;
        assert_eq!(write_cmd["command"], "write_characteristic");
        assert_eq!(write_cmd["args"]["value"], C1_WRITE_PADDED);
        reply_success(&conn, &write_cmd, json!({})).await;
    });
    written.expect("write_characteristic");

    // 3. `characteristic_notification` `value`: only the padded standard value reaches C2.
    let (subscribed, ()) = tokio::join!(gatt.subscribe_c2(), async {
        let subscribe_cmd = next_text_json(&mut out).await;
        assert_eq!(subscribe_cmd["command"], "subscribe_characteristic");
        reply_success(&conn, &subscribe_cmd, json!({})).await;
    });
    let mut c2_rx = subscribed.expect("subscribe_characteristic");
    for rejected in [C2_REJECTED_UNPADDED, C2_REJECTED_URL_SAFE] {
        conn.handle_text(&characteristic_notification_event(7, rejected))
            .await;
    }
    conn.handle_text(&characteristic_notification_event(7, C2_ACCEPTED_PADDED))
        .await;
    assert_eq!(
        c2_rx.try_recv().expect("padded notification delivered"),
        C2_ACCEPTED_BYTES.to_vec()
    );
    assert!(
        c2_rx.try_recv().is_err(),
        "unpadded and URL-safe notifications must not reach C2"
    );

    // 4. `write_and_subscribe` `write_value` from `write_and_subscribe_handshake`.
    let (handshake, ()) = tokio::join!(
        gatt.write_and_subscribe_handshake(&HANDSHAKE_WRITE_BYTES, Duration::from_secs(5)),
        async {
            let was_cmd = next_text_json(&mut out).await;
            assert_eq!(was_cmd["command"], "write_and_subscribe");
            assert_eq!(was_cmd["args"]["write_value"], HANDSHAKE_WRITE_PADDED);
            conn.handle_text(&characteristic_notification_event(
                7,
                HANDSHAKE_RESPONSE_BASE64,
            ))
            .await;
            reply_success(&conn, &was_cmd, json!({})).await;
        }
    );
    assert_eq!(
        handshake.expect("BTP handshake response"),
        HANDSHAKE_RESPONSE_BYTES.to_vec()
    );

    // 5. `write_and_subscribe` `write_value` from the atomic first C1 write on a new connection.
    let atomic_gatt = connect_gatt_over_ble_proxy(&handler, &conn, &mut out, bt_addr, 8).await;
    let _atomic_c2_rx = atomic_gatt
        .subscribe_c2()
        .await
        .expect("atomic subscription is deferred to write_and_subscribe");
    let (written, ()) = tokio::join!(atomic_gatt.write_c1(&ATOMIC_WRITE_BYTES), async {
        let was_cmd = next_text_json(&mut out).await;
        assert_eq!(was_cmd["command"], "write_and_subscribe");
        assert_eq!(was_cmd["args"]["write_value"], ATOMIC_WRITE_PADDED);
        reply_success(&conn, &was_cmd, json!({})).await;
    });
    written.expect("atomic write_and_subscribe");
}

// ============================================================================
// 4. RFC 6455 accept value of the shared `/ws` and `/ble` upgrade handshake
// ============================================================================

#[test]
fn rfc6455_sec_websocket_accept_matches_rfc_example_and_python_vector() {
    // RFC 6455 section 1.3 worked example.
    assert_eq!(
        rfc6455_sec_websocket_accept("dGhlIHNhbXBsZSBub25jZQ=="),
        "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
    );
    // Header field values exclude surrounding optional whitespace (RFC 9110 section 5.5).
    assert_eq!(
        rfc6455_sec_websocket_accept(" dGhlIHNhbXBsZSBub25jZQ== "),
        "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
    );
    // Python: base64.b64encode(hashlib.sha1(b"MDEyMzQ1Njc4OWFiY2RlZg=="
    //     + b"258EAFA5-E914-47DA-95CA-C5AB0DC85B11").digest()) == b"BACScCJPNqyz+UBoqMH89VmURoA="
    assert_eq!(
        rfc6455_sec_websocket_accept("MDEyMzQ1Njc4OWFiY2RlZg=="),
        "BACScCJPNqyz+UBoqMH89VmURoA="
    );
}

// ============================================================================
// 5. Camera Stream Session snapshot base64
// ============================================================================

/// JPEG-framed snapshot bytes. Python: base64.b64encode(bytes.fromhex("ffd8fffbefbeffd9")) ==
/// b"/9j/++++/9k=" (both `+` and `/` plus padding, so any alphabet or padding drift shows).
const SNAPSHOT_BYTES: [u8; 8] = [0xff, 0xd8, 0xff, 0xfb, 0xef, 0xbe, 0xff, 0xd9];
const SNAPSHOT_BASE64: &str = "/9j/++++/9k=";

/// Camera endpoint that advertises one JPEG snapshot capability and returns [`SNAPSHOT_BYTES`].
struct FixedSnapshotCameraIo;

fn unused_camera_operation(operation: &str) -> CameraStreamError {
    CameraStreamError::StackError {
        message: format!("{operation} is not part of the snapshot vector"),
        status: None,
        cluster_status: None,
    }
}

impl CameraDeviceIo for FixedSnapshotCameraIo {
    fn missing_camera_clusters<'a>(
        &'a self,
        _node_id: u64,
        _endpoint_id: u16,
    ) -> BoxServiceFuture<'a, Result<Vec<u32>, CameraStreamError>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn read_camera_state<'a>(
        &'a self,
        _node_id: u64,
        _endpoint_id: u16,
    ) -> BoxServiceFuture<'a, Result<Option<CameraEndpointState>, CameraStreamError>> {
        Box::pin(async {
            Ok(Some(CameraEndpointState {
                features: CameraFeatures {
                    snapshot: true,
                    ..CameraFeatures::default()
                },
                snapshot_capabilities: vec![CameraSnapshotCapability {
                    resolution: CameraResolution {
                        width: 640,
                        height: 480,
                    },
                    max_frame_rate: 30,
                    image_codec: IMAGE_CODEC_JPEG,
                    requires_encoded_pixels: false,
                    requires_hardware_encoder: false,
                }],
                ..CameraEndpointState::default()
            }))
        })
    }

    fn read_webrtc_sessions<'a>(
        &'a self,
        _node_id: u64,
        _endpoint_id: u16,
    ) -> BoxServiceFuture<'a, Result<Option<Vec<DeviceWebRtcSession>>, CameraStreamError>> {
        Box::pin(async { Ok(Some(Vec::new())) })
    }

    fn allocate_video_stream<'a>(
        &'a self,
        _node_id: u64,
        _endpoint_id: u16,
        _envelope: VideoAllocateEnvelope,
    ) -> BoxServiceFuture<'a, Result<u16, CameraStreamError>> {
        Box::pin(async { Err(unused_camera_operation("VideoStreamAllocate")) })
    }

    fn deallocate_video_stream<'a>(
        &'a self,
        _node_id: u64,
        _endpoint_id: u16,
        _stream_id: u16,
    ) -> BoxServiceFuture<'a, Result<(), CameraStreamError>> {
        Box::pin(async { Err(unused_camera_operation("VideoStreamDeallocate")) })
    }

    fn allocate_audio_stream<'a>(
        &'a self,
        _node_id: u64,
        _endpoint_id: u16,
        _envelope: AudioAllocateEnvelope,
    ) -> BoxServiceFuture<'a, Result<u16, CameraStreamError>> {
        Box::pin(async { Err(unused_camera_operation("AudioStreamAllocate")) })
    }

    fn deallocate_audio_stream<'a>(
        &'a self,
        _node_id: u64,
        _endpoint_id: u16,
        _stream_id: u16,
    ) -> BoxServiceFuture<'a, Result<(), CameraStreamError>> {
        Box::pin(async { Err(unused_camera_operation("AudioStreamDeallocate")) })
    }

    fn allocate_snapshot_stream<'a>(
        &'a self,
        _node_id: u64,
        _endpoint_id: u16,
        _envelope: SnapshotAllocateEnvelope,
    ) -> BoxServiceFuture<'a, Result<u16, CameraStreamError>> {
        Box::pin(async { Ok(3) })
    }

    fn deallocate_snapshot_stream<'a>(
        &'a self,
        _node_id: u64,
        _endpoint_id: u16,
        _stream_id: u16,
    ) -> BoxServiceFuture<'a, Result<(), CameraStreamError>> {
        Box::pin(async { Ok(()) })
    }

    fn capture_snapshot<'a>(
        &'a self,
        _node_id: u64,
        _endpoint_id: u16,
        _stream_id: u16,
        requested_resolution: CameraResolution,
    ) -> BoxServiceFuture<'a, Result<CapturedSnapshotFrame, CameraStreamError>> {
        Box::pin(async move {
            Ok(CapturedSnapshotFrame {
                data: SNAPSHOT_BYTES.to_vec(),
                image_codec: IMAGE_CODEC_JPEG,
                resolution: requested_resolution,
            })
        })
    }

    fn invoke_webrtc_provider<'a>(
        &'a self,
        _node_id: u64,
        _endpoint_id: u16,
        _command_name: &'a str,
        _fields: serde_json::Map<String, serde_json::Value>,
    ) -> BoxServiceFuture<'a, Result<serde_json::Value, CameraStreamError>> {
        Box::pin(async { Err(unused_camera_operation("WebRTCTransportProvider")) })
    }
}

#[tokio::test]
async fn camera_stream_session_snapshot_data_is_padded_standard_base64() {
    let manager = CameraStreamSessionManager::new(Arc::new(FixedSnapshotCameraIo));
    let snapshot = manager
        .camera_snapshot(CameraSnapshotRequest {
            node_id: 1,
            endpoint_id: 1,
            ..CameraSnapshotRequest::default()
        })
        .await
        .expect("camera_snapshot");
    assert_eq!(snapshot.data, SNAPSHOT_BASE64);
    assert_eq!(
        serde_json::to_value(&snapshot).expect("serialize CameraSnapshotResult")["data"],
        json!(SNAPSHOT_BASE64)
    );
}

// ============================================================================
// 6. OTA digest of the committed `.ota` fixture
// ============================================================================

/// Expected values committed in `fixtures/compat/ota/expected-digests.json`. They were derived
/// with `sha256sum` (whole file) and Python 3.14 `hashlib.sha256` over the header and payload
/// byte ranges located by an independent Python parser of the Matter OTA file format (Matter
/// Core Specification 11.21.2), never by the code under test; see that set's `README.md`.
struct OtaFixtureExpectation {
    image: Vec<u8>,
    json: serde_json::Value,
}

impl OtaFixtureExpectation {
    fn load(scratch: &ScopedScratchDir) -> Self {
        // Work on a scratch copy so the committed image is never opened for writing.
        let copy = scratch.path().join(OTA_FIXTURE_IMAGE);
        fs::copy(ota_fixture_dir().join(OTA_FIXTURE_IMAGE), &copy).expect("copy OTA fixture");
        let image = fs::read(&copy).expect("read OTA fixture copy");
        let json: serde_json::Value = serde_json::from_slice(
            &fs::read(ota_fixture_dir().join(OTA_FIXTURE_EXPECTED_DIGESTS))
                .expect("read expected-digests.json"),
        )
        .expect("expected-digests.json is JSON");
        assert_eq!(json["image"], OTA_FIXTURE_IMAGE);
        Self { image, json }
    }

    fn str_field(&self, key: &str) -> &str {
        self.json[key]
            .as_str()
            .unwrap_or_else(|| panic!("expected-digests.json `{key}` must be a string"))
    }

    fn u64_field(&self, key: &str) -> u64 {
        self.json[key]
            .as_u64()
            .unwrap_or_else(|| panic!("expected-digests.json `{key}` must be an integer"))
    }
}

#[test]
fn ota_digest_and_header_of_committed_image_match_expected_values() {
    let scratch = ScopedScratchDir::new("compat-wire-ota");
    let expected = OtaFixtureExpectation::load(&scratch);
    let image = &expected.image;
    let vendor_id = u16::try_from(expected.u64_field("vendor_id")).unwrap();
    let product_id = u16::try_from(expected.u64_field("product_id")).unwrap();
    let software_version = u32::try_from(expected.u64_field("software_version")).unwrap();

    // The set's `SHA256SUMS` line for the image matches the committed full-file digest.
    let sums = fs::read_to_string(ota_fixture_dir().join("SHA256SUMS")).expect("read SHA256SUMS");
    let image_sum = sums
        .lines()
        .find_map(|line| {
            let (digest, name) = line.split_once("  ")?;
            (name == OTA_FIXTURE_IMAGE).then_some(digest)
        })
        .expect("SHA256SUMS lists the image");
    assert_eq!(image_sum, expected.str_field("full_file_sha256"));
    assert_eq!(image.len() as u64, expected.u64_field("file_size"));

    // 1. The OTA digest through the public upstream facade.
    assert_eq!(
        lower_hex(&compute_ota_digest(OtaDigestType::Sha256, image).expect("OTA digest")),
        expected.str_field("full_file_sha256")
    );

    // 2. The inner header fields, including the vendor-written payload digest.
    let (header, payload_offset) = OtaImageHeader::load(image).expect("parse OTA header");
    assert_eq!(payload_offset as u64, expected.u64_field("payload_offset"));
    assert_eq!(header.payload_size, expected.u64_field("payload_size"));
    assert_eq!(header.vendor_id, vendor_id);
    assert_eq!(header.product_id, product_id);
    assert_eq!(header.software_version, software_version);
    assert_eq!(
        header.software_version_string,
        expected.str_field("software_version_string")
    );
    assert_eq!(header.image_digest_type, OtaDigestType::Sha256);
    assert_eq!(
        lower_hex(&header.image_digest),
        expected.str_field("payload_sha256")
    );
}

/// Generator of `fixtures/compat/ota/synthetic-fff1-8000-v2.ota`. It writes only under
/// `target/test-scratch/compat-ota-generator/`; copying the output into `fixtures/` is a reviewed
/// manual step that must never happen in a change that also changes a dependency version.
#[test]
#[ignore = "fixture generator: run manually; writes only under target/test-scratch/"]
fn generate_synthetic_ota_fixture_image_into_scratch_dir() {
    let payload: &[u8] =
        b"Synthetic Matter OTA payload for matter-rs-server compat fixtures. Not firmware.\n";
    let payload_digest =
        compute_ota_digest(OtaDigestType::Sha256, payload).expect("payload digest");
    let image = OtaImageHeader::build_image(
        0xFFF1,
        0x8000,
        2,
        "2.0.0",
        Some(1),
        Some(1),
        Some("https://example.com/compat/ota/release-notes"),
        OtaDigestType::Sha256,
        &payload_digest,
        payload,
    )
    .expect("build synthetic OTA image");

    let out_dir = repo_root()
        .join("target")
        .join("test-scratch")
        .join("compat-ota-generator");
    fs::create_dir_all(&out_dir).expect("create generator output dir");
    let out_path = out_dir.join(OTA_FIXTURE_IMAGE);
    fs::write(&out_path, &image).expect("write generated OTA image");
    println!("wrote {} ({} bytes)", out_path.display(), image.len());
}
