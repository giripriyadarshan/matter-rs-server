//! End-to-end wire-format known-answer vectors through the primary testing seam
//! (`MatterServer` + `MatterWsClient` + `VirtualFabricNetwork`, ticket 06 of
//! `.scratch/dependency-major-upgrades/`).
//!
//! Every expected value is a committed literal or committed fixture byte derived independently of
//! the code under test: the RFC 4648 and RFC 6455 examples, Python 3.14 `base64` and `hashlib`, or
//! `sha256sum`. The simulated BLE Proxy encodes and decodes base64 with its own RFC 4648 codec
//! (pinned to the RFC 4648 section 10 vectors below), so it acts as an independent peer instead of
//! another caller of the `base64` crate. Fixtures are only read; uploads use scratch copies.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt, ReadHalf, WriteHalf};
use tokio::net::TcpStream;
use tokio::sync::mpsc;

use matter_rs_server::{CliOptions, MatterServer, MatterServerBuilder};
use rs_matter_controller::btp::{BleCentral, BleGattConnection};
use rs_matter_controller::domain::{Discriminator, Passcode};
use rs_matter_controller::onboarding::OnboardingPayload;
use rs_matter_controller::rs_matter::ota::OtaDigestType;
use rs_matter_controller::rs_matter::transport::network::BtAddr;
use rs_matter_controller::store::OtaImageSource;
use rs_matter_controller::virtual_net::{VirtualCommissionableDevice, VirtualFabricNetwork};
use rs_matter_ws_client::{
    ApiCommand, MatterWsClient, ServerErrorCode, ServerInfoMessage, WsClientError,
};
use rs_matter_ws_controller::ble_proxy::{BinaryFrameOpcode, BleBtpFrame, format_bt_addr};
use rs_matter_ws_controller::custom_clusters::UNIT_TESTING_CLUSTER_ID;
use rs_matter_ws_controller::ota_upload::MatterSoftwareVersion;

// ============================================================================
// Shared helpers
// ============================================================================

/// RFC 6455 section 1.3 example `Sec-WebSocket-Key` and the accept value printed in the RFC.
const RFC6455_EXAMPLE_KEY: &str = "dGhlIHNhbXBsZSBub25jZQ==";
const RFC6455_EXAMPLE_ACCEPT: &str = "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=";

/// The committed OTA fixture set (`fixtures/compat/ota/`, provenance in its `README.md`).
const OTA_FIXTURE_IMAGE: &str = "synthetic-fff1-8000-v2.ota";
const OTA_FIXTURE_EXPECTED_DIGESTS: &str = "expected-digests.json";

static NEXT_SCRATCH_ID: AtomicU64 = AtomicU64::new(1);

fn repo_root() -> PathBuf {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    manifest_dir
        .parent()
        .and_then(Path::parent)
        .expect("crate must live under <repo>/crates/matter-rs-server")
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

async fn start_matter_server(
    scratch: &ScopedScratchDir,
    extra_args: &[&str],
    vnet: Arc<VirtualFabricNetwork>,
) -> Arc<MatterServer> {
    let storage_dir = scratch.path().join("storage");
    let mut args = vec![
        "matter-server",
        "--storage-path",
        storage_dir.to_str().expect("UTF-8 scratch path"),
        "--port",
        "0",
        "--listen-address",
        "127.0.0.1",
    ];
    args.extend_from_slice(extra_args);
    let options = CliOptions::parse_from(args).expect("parse CLI options");
    MatterServerBuilder::new(options)
        .with_virtual_network(vnet)
        .start()
        .await
        .expect("start MatterServer")
}

fn lower_hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut out, b| {
            write!(out, "{b:02x}").expect("write to String");
            out
        })
}

struct RawHttpHead {
    status_line: String,
    headers: Vec<(String, String)>,
}

impl RawHttpHead {
    fn parse(raw: &[u8]) -> Self {
        let text = String::from_utf8_lossy(raw);
        let mut lines = text.split("\r\n");
        let status_line = lines.next().unwrap_or_default().to_string();
        let headers = lines
            .filter_map(|line| line.split_once(':'))
            .map(|(name, value)| (name.trim().to_string(), value.trim().to_string()))
            .collect();
        Self {
            status_line,
            headers,
        }
    }

    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    fn status_code(&self) -> u16 {
        self.status_line
            .split_whitespace()
            .nth(1)
            .and_then(|code| code.parse().ok())
            .unwrap_or_else(|| panic!("malformed status line `{}`", self.status_line))
    }
}

async fn read_http_head(stream: &mut TcpStream) -> RawHttpHead {
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        let n = stream.read(&mut byte).await.expect("read HTTP head byte");
        assert!(n > 0, "unexpected EOF in HTTP response head");
        head.push(byte[0]);
    }
    RawHttpHead::parse(&head[..head.len() - 4])
}

/// Raw HTTP/1.1 upgrade carrying the RFC 6455 example key (no `MatterWsClient`, which derives its
/// own key), returning the stream positioned at the first WebSocket frame.
async fn upgrade_with_rfc6455_example_key(addr: SocketAddr, path: &str) -> TcpStream {
    let mut stream = TcpStream::connect(addr).await.expect("connect TCP");
    stream.set_nodelay(true).ok();
    let request = format!(
        "GET {path} HTTP/1.1\r\n\
         Host: {addr}\r\n\
         Upgrade: websocket\r\n\
         Connection: Upgrade\r\n\
         Sec-WebSocket-Key: {RFC6455_EXAMPLE_KEY}\r\n\
         Sec-WebSocket-Version: 13\r\n\r\n"
    );
    stream
        .write_all(request.as_bytes())
        .await
        .expect("write upgrade request");
    stream.flush().await.expect("flush upgrade request");

    let head = read_http_head(&mut stream).await;
    assert_eq!(head.status_code(), 101, "{path}: {}", head.status_line);
    assert!(
        head.header("Upgrade")
            .is_some_and(|v| v.eq_ignore_ascii_case("websocket")),
        "{path}: missing `Upgrade: websocket`"
    );
    assert_eq!(
        head.header("Sec-WebSocket-Accept"),
        Some(RFC6455_EXAMPLE_ACCEPT),
        "{path}: RFC 6455 section 1.3 accept value"
    );
    stream
}

async fn post_raw_http(addr: SocketAddr, path: &str, body: &[u8]) -> (RawHttpHead, Vec<u8>) {
    let mut stream = TcpStream::connect(addr).await.expect("connect TCP");
    let request = format!(
        "POST {path} HTTP/1.1\r\n\
         Host: localhost\r\n\
         Content-Type: application/octet-stream\r\n\
         Content-Length: {}\r\n\r\n",
        body.len()
    );
    stream
        .write_all(request.as_bytes())
        .await
        .expect("write HTTP head");
    stream.write_all(body).await.expect("write HTTP body");
    stream.flush().await.expect("flush HTTP request");
    let mut raw = Vec::new();
    stream
        .read_to_end(&mut raw)
        .await
        .expect("read HTTP response");
    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("HTTP response head separator");
    (RawHttpHead::parse(&raw[..split]), raw[split + 4..].to_vec())
}

fn encode_masked_ws_frame(opcode: u8, payload: &[u8]) -> Vec<u8> {
    let mask_key: [u8; 4] = [0x21, 0x43, 0x65, 0x87];
    let len = payload.len();
    let mut frame = Vec::with_capacity(14 + len);
    frame.push(0x80 | (opcode & 0x0f));
    if len < 126 {
        frame.push(0x80 | u8::try_from(len).expect("short length"));
    } else if let Ok(len16) = u16::try_from(len) {
        frame.push(0x80 | 126);
        frame.extend_from_slice(&len16.to_be_bytes());
    } else {
        frame.push(0x80 | 127);
        frame.extend_from_slice(&(len as u64).to_be_bytes());
    }
    frame.extend_from_slice(&mask_key);
    frame.extend(payload.iter().enumerate().map(|(i, b)| b ^ mask_key[i & 3]));
    frame
}

async fn read_unmasked_ws_frame<R>(reader: &mut R) -> Option<(u8, Vec<u8>)>
where
    R: tokio::io::AsyncRead + Unpin,
{
    let mut header = [0u8; 2];
    reader.read_exact(&mut header).await.ok()?;
    let opcode = header[0] & 0x0f;
    let mut len = usize::from(header[1] & 0x7f);
    if len == 126 {
        let mut ext = [0u8; 2];
        reader.read_exact(&mut ext).await.ok()?;
        len = usize::from(u16::from_be_bytes(ext));
    } else if len == 127 {
        let mut ext = [0u8; 8];
        reader.read_exact(&mut ext).await.ok()?;
        len = usize::try_from(u64::from_be_bytes(ext)).ok()?;
    }
    let mask_key = if header[1] & 0x80 != 0 {
        let mut key = [0u8; 4];
        reader.read_exact(&mut key).await.ok()?;
        Some(key)
    } else {
        None
    };
    let mut payload = vec![0u8; len];
    reader.read_exact(&mut payload).await.ok()?;
    if let Some(key) = mask_key {
        for (i, b) in payload.iter_mut().enumerate() {
            *b ^= key[i & 3];
        }
    }
    Some((opcode, payload))
}

async fn read_text_frame_json<R>(reader: &mut R) -> serde_json::Value
where
    R: tokio::io::AsyncRead + Unpin,
{
    loop {
        let (opcode, payload) =
            tokio::time::timeout(Duration::from_secs(5), read_unmasked_ws_frame(reader))
                .await
                .expect("timed out waiting for a WebSocket frame")
                .expect("WebSocket closed before a text frame");
        if opcode == 0x01 {
            return serde_json::from_slice(&payload).expect("text frame is JSON");
        }
    }
}

// ============================================================================
// Independent RFC 4648 codec of the simulated BLE Proxy
// ============================================================================

const RFC4648_STANDARD_ALPHABET: &[u8; 64] =
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Canonical padded RFC 4648 section 4 encoding, written for this suite so the simulated BLE
/// Proxy never shares code with the server.
fn rfc4648_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b1 = chunk.get(1).copied().unwrap_or(0);
        let b2 = chunk.get(2).copied().unwrap_or(0);
        let group = (u32::from(chunk[0]) << 16) | (u32::from(b1) << 8) | u32::from(b2);
        for i in 0..4 {
            if i <= chunk.len() {
                let index = (group >> (18 - 6 * i)) & 0x3f;
                out.push(char::from(RFC4648_STANDARD_ALPHABET[index as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Strict RFC 4648 section 4 decoding: only the canonical padded standard encoding of some byte
/// string is accepted (no missing padding, no URL-safe symbols, no non-zero pad bits).
fn rfc4648_decode_strict(text: &str) -> Option<Vec<u8>> {
    let symbols = text.as_bytes();
    if !symbols.len().is_multiple_of(4) {
        return None;
    }
    let quads = symbols.len() / 4;
    let mut out = Vec::with_capacity(quads * 3);
    for (index, quad) in symbols.chunks(4).enumerate() {
        let pad = quad.iter().rev().take_while(|&&c| c == b'=').count();
        if pad > 2 || (pad > 0 && index + 1 != quads) {
            return None;
        }
        let mut group = 0u32;
        for &symbol in &quad[..4 - pad] {
            let value = RFC4648_STANDARD_ALPHABET
                .iter()
                .position(|&s| s == symbol)?;
            group = (group << 6) | u32::try_from(value).ok()?;
        }
        group <<= 6 * u32::try_from(pad).ok()?;
        let decoded = group.to_be_bytes();
        out.extend_from_slice(&decoded[1..4 - pad]);
    }
    (rfc4648_encode(&out) == text).then_some(out)
}

#[test]
fn simulated_ble_proxy_rfc4648_codec_matches_rfc4648_section_10_vectors() {
    // RFC 4648 section 10 test vectors.
    for (plain, encoded) in [
        ("", ""),
        ("f", "Zg=="),
        ("fo", "Zm8="),
        ("foo", "Zm9v"),
        ("foob", "Zm9vYg=="),
        ("fooba", "Zm9vYmE="),
        ("foobar", "Zm9vYmFy"),
    ] {
        assert_eq!(rfc4648_encode(plain.as_bytes()), encoded);
        assert_eq!(
            rfc4648_decode_strict(encoded).as_deref(),
            Some(plain.as_bytes())
        );
    }
    // Missing or partial padding, non-zero pad bits, URL-safe symbols, inner padding.
    for rejected in ["Zg", "Zg=", "Zh==", "Z-8=", "Zg==Zg=="] {
        assert_eq!(rfc4648_decode_strict(rejected), None, "{rejected}");
    }
}

// ============================================================================
// 1. RFC 6455 accept value on `/ws` and `/ble`
// ============================================================================

#[tokio::test]
async fn e2e_rfc6455_example_key_upgrades_ws_and_ble_with_the_example_accept_value() {
    let scratch = ScopedScratchDir::new("compat-wire-e2e-rfc6455");
    let server = start_matter_server(
        &scratch,
        &["--ble-proxy"],
        Arc::new(VirtualFabricNetwork::new()),
    )
    .await;
    let addr = server.bound_tcp_addrs()[0];

    // `/ws`: the upgraded WebSocket Session greets with a valid Server Info.
    let mut ws = upgrade_with_rfc6455_example_key(addr, "/ws").await;
    let greeting = read_text_frame_json(&mut ws).await;
    let server_info: ServerInfoMessage =
        serde_json::from_value(greeting).expect("first `/ws` frame is Server Info");
    assert!(server_info.ble_proxy_enabled);

    // `/ble`: the upgraded BLE Proxy connection completes the v1 hello handshake.
    let mut ble = upgrade_with_rfc6455_example_key(addr, "/ble").await;
    ble.write_all(&encode_masked_ws_frame(
        0x01,
        br#"{"type":"hello","version":1}"#,
    ))
    .await
    .expect("write hello");
    ble.flush().await.expect("flush hello");
    assert_eq!(
        read_text_frame_json(&mut ble).await,
        json!({"type": "hello_response", "version": 1})
    );

    server.stop().await.expect("stop server");
}

// ============================================================================
// 2. OTA Upload Ticket upload of the committed `.ota` image
// ============================================================================

#[tokio::test]
async fn e2e_ota_upload_ticket_validates_committed_ota_image_with_expected_digests() {
    let scratch = ScopedScratchDir::new("compat-wire-e2e-ota");
    let committed_image =
        fs::read(ota_fixture_dir().join(OTA_FIXTURE_IMAGE)).expect("read committed OTA image");
    // Expected values: `sha256sum` and Python 3.14 `hashlib` over byte ranges found by an
    // independent parser of the Matter OTA file format (see `fixtures/compat/ota/README.md`).
    let expected: serde_json::Value = serde_json::from_slice(
        &fs::read(ota_fixture_dir().join(OTA_FIXTURE_EXPECTED_DIGESTS))
            .expect("read expected-digests.json"),
    )
    .expect("expected-digests.json is JSON");
    assert_eq!(expected["image"], OTA_FIXTURE_IMAGE);
    let expected_u64 = |key: &str| {
        expected[key]
            .as_u64()
            .unwrap_or_else(|| panic!("expected-digests.json `{key}`"))
    };
    let expected_str = |key: &str| {
        expected[key]
            .as_str()
            .unwrap_or_else(|| panic!("expected-digests.json `{key}`"))
            .to_string()
    };

    let scratch_copy = scratch.path().join(OTA_FIXTURE_IMAGE);
    fs::copy(ota_fixture_dir().join(OTA_FIXTURE_IMAGE), &scratch_copy).expect("copy OTA fixture");
    let image = fs::read(&scratch_copy).expect("read OTA fixture copy");

    let server = start_matter_server(
        &scratch,
        &["--ota-upload-max-size-mb", "1"],
        Arc::new(VirtualFabricNetwork::new()),
    )
    .await;
    let addr = server.bound_tcp_addrs()[0];
    let client = MatterWsClient::connect(&server.ws_url().expect("ws_url"))
        .await
        .expect("connect MatterWsClient");

    let ticket = client
        .send_command(ApiCommand::InitiateOtaUpload, None)
        .await
        .expect("initiate_ota_upload");
    let upload_id = ticket["upload_id"].as_str().expect("upload_id");
    let (head, body) = post_raw_http(addr, &format!("/ota-upload/{upload_id}"), &image).await;
    assert_eq!(
        head.status_code(),
        200,
        "{}",
        String::from_utf8_lossy(&body)
    );

    let version: MatterSoftwareVersion =
        serde_json::from_slice(&body).expect("MatterSoftwareVersion body");
    let vendor_id = u16::try_from(expected_u64("vendor_id")).unwrap();
    let product_id = u16::try_from(expected_u64("product_id")).unwrap();
    let software_version = u32::try_from(expected_u64("software_version")).unwrap();
    assert_eq!(version.vid, vendor_id);
    assert_eq!(version.pid, product_id);
    assert_eq!(version.software_version, software_version);
    assert_eq!(
        version.software_version_string,
        expected_str("software_version_string")
    );
    assert_eq!(
        u64::from(version.min_applicable_software_version),
        expected_u64("min_applicable_version")
    );
    assert_eq!(
        u64::from(version.max_applicable_software_version),
        expected_u64("max_applicable_version")
    );
    assert_eq!(
        version.release_notes_url.as_deref(),
        Some(expected_str("release_notes_url").as_str())
    );
    assert_eq!(version.update_source, "local");

    let record = server
        .controller()
        .store()
        .get_ota_image(vendor_id, product_id, software_version)
        .await
        .expect("get_ota_image")
        .expect("verified OTA image record");
    assert_eq!(record.source, OtaImageSource::LocalFile);
    assert_eq!(record.full_file_digest_type, OtaDigestType::Sha256);
    assert_eq!(
        lower_hex(&record.full_file_digest),
        expected_str("full_file_sha256")
    );
    assert_eq!(record.payload_digest_type, OtaDigestType::Sha256);
    assert_eq!(
        lower_hex(&record.payload_digest),
        expected_str("payload_sha256")
    );
    assert_eq!(
        lower_hex(&record.header_sha256),
        expected_str("header_sha256")
    );
    assert_eq!(record.file_size, expected_u64("file_size"));
    assert_eq!(record.payload_offset, expected_u64("payload_offset"));
    assert_eq!(record.payload_size, expected_u64("payload_size"));
    assert_eq!(
        server
            .ota_uploads()
            .diagnostic_snapshot()
            .total_committed_uploads,
        1
    );

    server.stop().await.expect("stop server");
    assert_eq!(
        fs::read(ota_fixture_dir().join(OTA_FIXTURE_IMAGE)).expect("re-read committed image"),
        committed_image,
        "the committed fixture must stay byte-identical"
    );
}

// ============================================================================
// 3. `write_attribute` with each base64 variant of an `OctetString`
// ============================================================================

/// `(written value, value read back)`. Read-back strings are Python 3.14
/// `base64.b64encode` of the expected bytes: `hex:0001feff` is 00 01 fe ff (`AAH+/w==`), `+/8=`
/// is fb ff, `3q2+7w` is de ad be ef, `--8=` (URL-safe) is fb ef (`++8=`), `__8` (URL-safe) is
/// ff ff (`//8=`). Consecutive rows store different bytes, so an ignored write cannot pass.
fn accepted_attribute_writes() -> Vec<(serde_json::Value, &'static str)> {
    vec![
        (json!("hex:0001feff"), "AAH+/w=="),
        (json!("+/8="), "+/8="),
        (json!("3q2+7w"), "3q2+7w=="),
        (json!("--8="), "++8="),
        (json!(""), ""),
        (json!("__8"), "//8="),
        (json!([1, 2, 3]), "AQID"),
    ]
}

/// `(written value, expected error details prefix)`. Each value is no canonical RFC 4648 encoding
/// (non-zero pad bits, partial padding, mixed alphabets), not valid hexadecimal, not a byte, or not
/// a string or array; all are rejected with `InvalidArguments` (`8`).
fn rejected_attribute_writes() -> Vec<(serde_json::Value, &'static str)> {
    vec![
        (json!("AB=="), "invalid byte string encoding"),
        (json!("AA="), "invalid byte string encoding"),
        (json!("a+b_"), "invalid byte string encoding"),
        (json!("hex:abc"), "invalid byte string encoding"),
        (json!([256]), "invalid byte string encoding"),
        (json!(5), "type mismatch"),
    ]
}

#[tokio::test]
async fn e2e_write_attribute_octet_string_base64_variants_decode_or_reject_as_committed() {
    let scratch = ScopedScratchDir::new("compat-wire-e2e-write");
    let vnet = Arc::new(VirtualFabricNetwork::new());
    let passcode = Passcode::try_new(20_202_021).expect("passcode");
    let mut device = VirtualCommissionableDevice::new_with_valid_attestation(
        "COMPAT-OCTETS-NODE",
        3840,
        passcode,
        0xFFF1,
        0x8000,
    );
    device.ip_addresses = vec!["192.168.60.10:5540".parse().expect("socket addr")];
    vnet.add_device(device);
    let qr_code = OnboardingPayload::from_raw(
        passcode,
        Discriminator::try_long(3840).expect("discriminator"),
    )
    .with_vendor_product(0xFFF1, 0x8000)
    .encode_qr()
    .expect("QR code");

    let server = start_matter_server(&scratch, &[], vnet).await;
    let client = MatterWsClient::connect(&server.ws_url().expect("ws_url"))
        .await
        .expect("connect MatterWsClient");
    let commissioned = client
        .send_command(
            ApiCommand::CommissionWithCode,
            Some(json!({"code": qr_code, "network_only": true})),
        )
        .await
        .expect("commission_with_code");
    let node_id = commissioned["node_id"].as_u64().expect("node_id");

    // UnitTestingCluster (`0xfff1fc05`) `octetString` (`0x0019`) on endpoint 1.
    let path = format!("1/{UNIT_TESTING_CLUSTER_ID}/25");

    for (value, expected) in accepted_attribute_writes() {
        let written = client
            .send_command(
                ApiCommand::WriteAttribute,
                Some(json!({"node_id": node_id, "attribute_path": path, "value": value})),
            )
            .await
            .unwrap_or_else(|err| panic!("write_attribute {value} rejected: {err:?}"));
        assert_eq!(written[0]["Status"], json!(0), "write_attribute {value}");
        assert_eq!(
            read_attribute_value(&client, node_id, &path).await,
            json!(expected),
            "read back after {value}"
        );
    }

    for (value, details_prefix) in rejected_attribute_writes() {
        let err = client
            .send_command(
                ApiCommand::WriteAttribute,
                Some(json!({"node_id": node_id, "attribute_path": path, "value": value})),
            )
            .await
            .expect_err(&format!("write_attribute {value} must be rejected"));
        assert_eq!(
            err.server_error_code(),
            ServerErrorCode::InvalidArguments,
            "{value}: {err:?}"
        );
        let WsClientError::ServerError(result) = &err else {
            panic!("{value}: expected an ErrorResultMessage, got {err:?}");
        };
        let details = result.details.as_deref().unwrap_or_default();
        assert!(
            details.starts_with(details_prefix),
            "{value}: details `{details}`"
        );
        assert_eq!(
            read_attribute_value(&client, node_id, &path).await,
            json!("AQID"),
            "a rejected write must leave the stored value unchanged ({value})"
        );
    }

    server.stop().await.expect("stop server");
}

async fn read_attribute_value(
    client: &MatterWsClient,
    node_id: u64,
    path: &str,
) -> serde_json::Value {
    let read = client
        .send_command(
            ApiCommand::ReadAttribute,
            Some(json!({"node_id": node_id, "attribute_path": path})),
        )
        .await
        .expect("read_attribute");
    read[path].clone()
}

// ============================================================================
// 4. `/ble` base64 vectors during BTP commissioning through a simulated BLE Proxy
// ============================================================================

/// Matter BLE service data `00 150b f1ff fe80 01` (Matter Core Specification 5.4.2.5.6): opcode
/// `0x00`, discriminator `0xB15` (little-endian, advertisement version 0), vendor `0xFFF1`,
/// product `0x80FE`, flags `0x01` (additional data, so the server reads C3).
/// Python: base64.b64encode(bytes.fromhex("00150bf1fffe8001")) == b"ABUL8f/+gAE=";
/// base64.urlsafe_b64encode(...) == b"ABUL8f_-gAE=".
const SERVICE_DATA_PADDED: &str = "ABUL8f/+gAE=";
const SERVICE_DATA_UNPADDED: &str = "ABUL8f/+gAE";
const SERVICE_DATA_URL_SAFE: &str = "ABUL8f_-gAE=";
const DECOY_UNPADDED_ADDRESS: &str = "AA:BB:CC:06:06:01";
const DECOY_URL_SAFE_ADDRESS: &str = "AA:BB:CC:06:06:02";

/// C3 additional data: an empty anonymous TLV structure `15 18`.
/// Python: base64.b64encode(bytes.fromhex("1518")) == b"FRg=".
const C3_VALUE_PADDED: &str = "FRg=";

/// Unpadded notification (bytes `65 6c 04 00`, padded form `ZWwEAA==` per Python): if it reached
/// C2 ahead of the real 6-byte handshake response, the BTP handshake would fail.
const UNPADDED_NOTIFICATION: &str = "ZWwEAA";

const SIMULATED_CONNECTION_HANDLE: u16 = 11;

#[derive(Debug, Default)]
struct SimulatedBleProxyReport {
    connect_addresses: Vec<String>,
    read_characteristic_replies: usize,
    write_values: Vec<String>,
    unpadded_notifications_sent: usize,
    notifications_sent: usize,
    violations: Vec<String>,
}

async fn send_ws_json(writer: &mut WriteHalf<TcpStream>, value: &serde_json::Value) -> bool {
    let frame = encode_masked_ws_frame(0x01, value.to_string().as_bytes());
    writer.write_all(&frame).await.is_ok() && writer.flush().await.is_ok()
}

fn characteristic_notification(value: &str) -> serde_json::Value {
    json!({
        "event": "characteristic_notification",
        "data": {
            "connection_handle": SIMULATED_CONNECTION_HANDLE,
            "characteristic_uuid": "18EE2EF5-263D-4559-959F-4F9C429F9D12",
            "value": value
        }
    })
}

/// Simulated remote BLE Proxy that speaks only JSON base64 for GATT values (no binary C2 or C3
/// frames), bridging the server's GATT commands to the `VirtualFabricNetwork` peripheral.
async fn run_simulated_ble_proxy(
    mut reader: ReadHalf<TcpStream>,
    mut writer: WriteHalf<TcpStream>,
    vnet: Arc<VirtualFabricNetwork>,
    bt_addr: BtAddr,
    report: Arc<Mutex<SimulatedBleProxyReport>>,
) {
    let record = |update: &dyn Fn(&mut SimulatedBleProxyReport)| {
        update(&mut report.lock().unwrap_or_else(|e| e.into_inner()));
    };
    let mut virtual_gatt: Option<Box<dyn BleGattConnection>> = None;
    let mut virtual_c2_rx: Option<mpsc::Receiver<Vec<u8>>> = None;

    loop {
        tokio::select! {
            maybe_frame = read_unmasked_ws_frame(&mut reader) => {
                let Some((opcode, payload)) = maybe_frame else {
                    break;
                };
                match opcode {
                    0x01 => {
                        let Ok(command) = serde_json::from_slice::<serde_json::Value>(&payload) else {
                            continue;
                        };
                        let (Some(name), Some(id)) = (command["command"].as_str(), command["id"].as_u64()) else {
                            continue;
                        };
                        let reply: Result<serde_json::Value, String> = match name {
                            "start_scan" => {
                                if !send_ws_json(&mut writer, &json!({"id": id, "success": true, "result": {}})).await {
                                    break;
                                }
                                for (address, service_data) in [
                                    (DECOY_UNPADDED_ADDRESS.to_string(), SERVICE_DATA_UNPADDED),
                                    (DECOY_URL_SAFE_ADDRESS.to_string(), SERVICE_DATA_URL_SAFE),
                                    (format_bt_addr(bt_addr), SERVICE_DATA_PADDED),
                                ] {
                                    let discovered = json!({
                                        "event": "device_discovered",
                                        "data": {
                                            "address": address,
                                            "rssi": -44,
                                            "connectable": true,
                                            "service_data": {"fff6": service_data}
                                        }
                                    });
                                    if !send_ws_json(&mut writer, &discovered).await {
                                        break;
                                    }
                                }
                                continue;
                            }
                            "connect" => {
                                let address = command["args"]["address"].as_str().unwrap_or_default().to_string();
                                record(&|r| r.connect_addresses.push(address.clone()));
                                match vnet.connect(bt_addr).await {
                                    Ok(gatt) => {
                                        let mtu = gatt.att_mtu();
                                        virtual_gatt = Some(gatt);
                                        Ok(json!({"connection_handle": SIMULATED_CONNECTION_HANDLE, "mtu": mtu}))
                                    }
                                    Err(err) => Err(format!("virtual GATT connect failed: {err}")),
                                }
                            }
                            "discover_services" => Ok(json!({"services": [{"uuid": "fff6"}]})),
                            "discover_characteristics" => Ok(json!({"characteristics": [
                                {"uuid": "18EE2EF5-263D-4559-959F-4F9C429F9D11", "properties": ["write"]},
                                {"uuid": "18EE2EF5-263D-4559-959F-4F9C429F9D12", "properties": ["indicate"]},
                                {"uuid": "18EE2EF5-263D-4559-959F-4F9C429F9D13", "properties": ["read"]}
                            ]})),
                            "read_characteristic" => {
                                record(&|r| r.read_characteristic_replies += 1);
                                Ok(json!({"value": C3_VALUE_PADDED}))
                            }
                            "write_and_subscribe" => {
                                let write_value = command["args"]["write_value"].as_str().unwrap_or_default().to_string();
                                record(&|r| r.write_values.push(write_value.clone()));
                                match (rfc4648_decode_strict(&write_value), virtual_gatt.as_ref()) {
                                    (None, _) => Err(format!("write_value `{write_value}` is not canonical padded standard base64")),
                                    (Some(_), None) => Err("write_and_subscribe before connect".to_string()),
                                    (Some(handshake), Some(gatt)) => {
                                        if !send_ws_json(&mut writer, &characteristic_notification(UNPADDED_NOTIFICATION)).await {
                                            break;
                                        }
                                        record(&|r| r.unpadded_notifications_sent += 1);
                                        let bridged = async {
                                            let mut c2_rx = gatt.subscribe_c2().await.map_err(|e| e.to_string())?;
                                            gatt.write_c1(&handshake).await.map_err(|e| e.to_string())?;
                                            let response = c2_rx.recv().await.ok_or("virtual C2 closed")?;
                                            Ok::<_, String>((c2_rx, response))
                                        };
                                        match bridged.await {
                                            Ok((c2_rx, response)) => {
                                                if !send_ws_json(&mut writer, &characteristic_notification(&rfc4648_encode(&response))).await {
                                                    break;
                                                }
                                                record(&|r| r.notifications_sent += 1);
                                                virtual_c2_rx = Some(c2_rx);
                                                Ok(json!({}))
                                            }
                                            Err(err) => Err(format!("virtual BTP handshake failed: {err}")),
                                        }
                                    }
                                }
                            }
                            "disconnect" => {
                                if let Some(gatt) = virtual_gatt.take() {
                                    gatt.disconnect().await.ok();
                                }
                                virtual_c2_rx = None;
                                Ok(json!({}))
                            }
                            _ => Ok(json!({})),
                        };
                        let response = match reply {
                            Ok(result) => json!({"id": id, "success": true, "result": result}),
                            Err(message) => {
                                record(&|r| r.violations.push(message.clone()));
                                json!({"id": id, "success": false, "error": "internal_error", "message": message})
                            }
                        };
                        if !send_ws_json(&mut writer, &response).await {
                            break;
                        }
                    }
                    0x02 => match (BleBtpFrame::decode(&payload), virtual_gatt.as_ref()) {
                        (Ok(frame), Some(gatt)) if frame.opcode() == BinaryFrameOpcode::WriteData => {
                            if let Err(err) = gatt.write_c1(frame.payload()).await {
                                record(&|r| r.violations.push(format!("virtual C1 write failed: {err}")));
                            }
                        }
                        (frame, _) => record(&|r| r.violations.push(format!("unexpected binary frame {frame:?}"))),
                    },
                    0x08 => break,
                    _ => {}
                }
            }
            Some(c2_bytes) = async {
                match virtual_c2_rx.as_mut() {
                    Some(rx) => rx.recv().await,
                    None => std::future::pending().await,
                }
            } => {
                if !send_ws_json(&mut writer, &characteristic_notification(&rfc4648_encode(&c2_bytes))).await {
                    break;
                }
                record(&|r| r.notifications_sent += 1);
            }
        }
    }
}

#[tokio::test]
async fn e2e_ble_proxy_base64_fields_interoperate_with_an_independent_rfc4648_peer() {
    let scratch = ScopedScratchDir::new("compat-wire-e2e-ble");
    let vnet = Arc::new(VirtualFabricNetwork::new());
    let bt_addr = BtAddr([0xAA, 0xBB, 0xCC, 0x06, 0x06, 0x06]);
    let passcode = Passcode::try_new(20_202_021).expect("passcode");
    let mut device = VirtualCommissionableDevice::new_with_valid_attestation(
        "COMPAT-BLE-NODE",
        0x0B15,
        passcode,
        0xFFF1,
        0x80FE,
    )
    .with_ble_address(bt_addr, Some(-44), 247);
    device.ip_addresses = Vec::new();
    device.post_connect_ip_address = Some("192.168.60.6:5540".parse().expect("socket addr"));
    vnet.add_device(device.clone());
    let qr_code = OnboardingPayload::from_raw(
        passcode,
        Discriminator::try_long(0x0B15).expect("discriminator"),
    )
    .with_vendor_product(0xFFF1, 0x80FE)
    .encode_qr()
    .expect("QR code");

    let server = start_matter_server(&scratch, &["--ble-proxy"], Arc::clone(&vnet)).await;
    let addr = server.bound_tcp_addrs()[0];

    let ble = upgrade_with_rfc6455_example_key(addr, "/ble").await;
    let (mut reader, mut writer) = tokio::io::split(ble);
    assert!(send_ws_json(&mut writer, &json!({"type": "hello", "version": 1})).await);
    assert_eq!(
        read_text_frame_json(&mut reader).await,
        json!({"type": "hello_response", "version": 1})
    );
    let report = Arc::new(Mutex::new(SimulatedBleProxyReport::default()));
    let proxy_task = tokio::spawn(run_simulated_ble_proxy(
        reader,
        writer,
        Arc::clone(&vnet),
        bt_addr,
        Arc::clone(&report),
    ));

    let client = MatterWsClient::connect(&server.ws_url().expect("ws_url"))
        .await
        .expect("connect MatterWsClient");
    client
        .send_command(
            ApiCommand::SetWifiCredentials,
            Some(json!({"ssid": "CompatWiFi", "credentials": "compat-dummy-passphrase"})),
        )
        .await
        .expect("set_wifi_credentials");
    let commissioned = tokio::time::timeout(
        Duration::from_secs(120),
        client.send_command(
            ApiCommand::CommissionWithCode,
            Some(json!({"code": qr_code, "network_only": false})),
        ),
    )
    .await
    .expect("BLE commissioning finished in time")
    .unwrap_or_else(|err| {
        panic!(
            "BLE commissioning failed: {err:?}; simulated BLE Proxy report: {:?}",
            report.lock().unwrap_or_else(|e| e.into_inner())
        )
    });
    assert_eq!(commissioned["node_id"], json!(1));
    assert_eq!(commissioned["available"], json!(true));
    let device_state = device.state_snapshot();
    assert!(device_state.btp_handshake_completed);
    assert!(device_state.btp_sdus_received >= 1);

    // `device_discovered.service_data`: only the padded standard encoding created a peripheral.
    let ble_snapshot = server
        .diagnostic_snapshot()
        .await
        .ble_proxy
        .expect("BLE Proxy snapshot with --ble-proxy");
    assert_eq!(ble_snapshot.owned_peripherals_count, 1);
    let owner = &ble_snapshot.peripheral_owners[0];
    assert_eq!(owner.address, format_bt_addr(bt_addr));
    assert_eq!(owner.discriminator, 0x0B15);
    assert_eq!(owner.vendor_id, 0xFFF1);
    assert_eq!(owner.product_id, 0x80FE);

    server.stop().await.expect("stop server");
    proxy_task.abort();

    let report = report.lock().unwrap_or_else(|e| e.into_inner());
    assert!(report.violations.is_empty(), "{report:?}");
    assert!(
        !report.connect_addresses.is_empty()
            && report
                .connect_addresses
                .iter()
                .all(|a| *a == format_bt_addr(bt_addr)),
        "{report:?}"
    );
    // `read_characteristic.value`: the padded C3 value was accepted (commissioning went on).
    assert!(report.read_characteristic_replies >= 1, "{report:?}");
    // `write_and_subscribe.write_value`: strict padded standard base64 (checked when received).
    assert!(!report.write_values.is_empty(), "{report:?}");
    // `characteristic_notification.value`: the unpadded value never reached C2 (the handshake
    // succeeded), and every padded C2 notification of the peer was decoded.
    assert_eq!(
        report.unpadded_notifications_sent,
        report.write_values.len(),
        "{report:?}"
    );
    assert!(report.notifications_sent >= 2, "{report:?}");
}
