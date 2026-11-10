#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
#[cfg(unix)]
use tokio::net::UnixStream;
use tokio::sync::mpsc;

use matter_rs_server::server::{DEFAULT_SEAL_KEY_FILE, DEFAULT_SEAL_KEY_ID};
use matter_rs_server::{
    CliOptions, MatterServer, MatterServerBuilder, MatterServerSnapshot, PRODUCTION_MODE_SCRIPT,
    UNCLAIMED_WEBSOCKET_UPGRADE_HTTP_RESPONSE,
};
use rs_matter_controller::btp::{BleAdvertisement, BleCentral};
use rs_matter_controller::dcl::format_colon_skid;
use rs_matter_controller::domain::{Discriminator, Passcode};
use rs_matter_controller::onboarding::OnboardingPayload;
use rs_matter_controller::rs_matter::attest::X509DaaCert;
use rs_matter_controller::rs_matter::cert::{
    MAX_CERT_DER_LEN, convert_matter_tlv_to_x509_der,
    r#gen::{CertBuilder, MatterCertType},
};
use rs_matter_controller::rs_matter::crypto::{derive_compressed_fabric_id, generate_p256_keypair};
use rs_matter_controller::rs_matter::ota::{OtaDigestType, OtaImageHeader};
use rs_matter_controller::rs_matter::tlv::{TlvValue, encode_tlv};
use rs_matter_controller::rs_matter::transport::network::BtAddr;
use rs_matter_controller::seal::{SCHEME_CHACHA20_POLY1305_V1, SCHEME_PLAINTEXT_TEST_V1};
use rs_matter_controller::store::{ControllerStore, RedbControllerStore, compute_ota_digest};
use rs_matter_controller::subscription::{DecodedAttrReport, OwnedTlv};
use rs_matter_controller::virtual_net::{
    VirtualBorderRouter, VirtualCommissionableDevice, VirtualFabricNetwork,
};
use rs_matter_ws_client::{
    ApiCommand, EventName, MIN_SUPPORTED_SCHEMA_VERSION, MatterWsClient, SCHEMA_VERSION,
    ServerErrorCode, TEST_NODE_START, WsClientError, rfc6455_sec_websocket_accept,
};
use rs_matter_ws_controller::ble_proxy::{BinaryFrameOpcode, BleBtpFrame, format_bt_addr};
use rs_matter_ws_controller::config::ServerConfigRecord;
use rs_matter_ws_controller::legacy::LegacyServerFile;
use rs_matter_ws_controller::ota_upload::{MatterSoftwareVersion, OTA_UPLOAD_ERROR_CODE};

static E2E_DIR_SEQ: AtomicU64 = AtomicU64::new(1);

struct ScopedE2eDir {
    path: PathBuf,
}

impl ScopedE2eDir {
    fn new(prefix: &str) -> Self {
        let seq = E2E_DIR_SEQ.fetch_add(1, Ordering::SeqCst);
        let pid = std::process::id();
        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let workspace_root = manifest_dir
            .parent()
            .and_then(Path::parent)
            .expect("workspace root");
        // Use a short directory name so Unix domain socket paths stay well within SUN_LEN (108 bytes)
        let path = workspace_root
            .join("target")
            .join("e2e")
            .join(format!("{prefix}-{pid}-{seq}"));
        if path.exists() {
            fs::remove_dir_all(&path).ok();
        }
        fs::create_dir_all(&path).expect("create e2e scratch dir");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for ScopedE2eDir {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.path).ok();
    }
}

struct RawHttpResponse {
    status_code: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl RawHttpResponse {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    fn body_str(&self) -> &str {
        std::str::from_utf8(&self.body).expect("utf-8 body")
    }

    fn body_json(&self) -> serde_json::Value {
        serde_json::from_slice(&self.body).expect("json body")
    }
}

async fn send_raw_http_tcp(
    addr: SocketAddr,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: &[u8],
) -> RawHttpResponse {
    let mut stream = TcpStream::connect(addr).await.expect("connect TCP");
    send_raw_http_stream(&mut stream, method, path, headers, body).await
}

#[cfg(unix)]
async fn send_raw_http_unix(
    sock_path: &Path,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: &[u8],
) -> RawHttpResponse {
    let mut stream = UnixStream::connect(sock_path).await.expect("connect Unix");
    send_raw_http_stream(&mut stream, method, path, headers, body).await
}

async fn send_raw_http_stream<S>(
    stream: &mut S,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: &[u8],
) -> RawHttpResponse
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: localhost\r\n");
    let has_cl = headers
        .iter()
        .any(|(k, _)| k.eq_ignore_ascii_case("content-length"));
    if !has_cl && (!body.is_empty() || method.eq_ignore_ascii_case("POST")) {
        req.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    req.push_str("\r\n");

    stream
        .write_all(req.as_bytes())
        .await
        .expect("write HTTP head");
    if !body.is_empty() {
        stream.write_all(body).await.expect("write HTTP body");
    }
    stream.flush().await.expect("flush HTTP request");

    let mut raw_resp = Vec::new();
    stream
        .read_to_end(&mut raw_resp)
        .await
        .expect("read HTTP response");

    let split_pos = raw_resp
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("HTTP response header separator");
    let head_str = String::from_utf8_lossy(&raw_resp[..split_pos]);
    let body_bytes = raw_resp[split_pos + 4..].to_vec();

    let mut lines = head_str.lines();
    let status_line = lines.next().expect("status line");
    let status_code = status_line
        .split_whitespace()
        .nth(1)
        .expect("status code token")
        .parse::<u16>()
        .expect("valid status code");

    let mut parsed_headers = Vec::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            parsed_headers.push((k.trim().to_string(), v.trim().to_string()));
        }
    }

    RawHttpResponse {
        status_code,
        headers: parsed_headers,
        body: body_bytes,
    }
}

fn build_valid_ota_image(
    vendor_id: u16,
    product_id: u16,
    software_version: u32,
    software_version_string: &str,
    payload: &[u8],
) -> Vec<u8> {
    let payload_digest =
        compute_ota_digest(OtaDigestType::Sha256, payload).expect("compute payload digest");
    OtaImageHeader::build_image(
        vendor_id,
        product_id,
        software_version,
        software_version_string,
        Some(1),
        Some(software_version.saturating_sub(1).max(1)),
        Some("https://example.com/release-notes"),
        OtaDigestType::Sha256,
        &payload_digest,
        payload,
    )
    .expect("build valid Matter OTA image")
}

fn encode_masked_ws_frame(opcode: u8, payload: &[u8]) -> Vec<u8> {
    let mask_key: [u8; 4] = [0x12, 0x34, 0x56, 0x78];
    let len = payload.len();
    let mut frame = Vec::with_capacity(14 + len);
    frame.push(0x80 | (opcode & 0x0f));
    if len < 126 {
        frame.push(0x80 | (len as u8));
    } else if len <= usize::from(u16::MAX) {
        frame.push(0x80 | 126);
        frame.extend_from_slice(&(len as u16).to_be_bytes());
    } else {
        frame.push(0x80 | 127);
        frame.extend_from_slice(&(len as u64).to_be_bytes());
    }
    frame.extend_from_slice(&mask_key);
    for (i, &b) in payload.iter().enumerate() {
        frame.push(b ^ mask_key[i & 3]);
    }
    frame
}

async fn read_unmasked_ws_frame<R>(reader: &mut R) -> Option<(u8, Vec<u8>)>
where
    R: tokio::io::AsyncRead + Unpin,
{
    let mut header = [0u8; 2];
    reader.read_exact(&mut header).await.ok()?;
    let opcode = header[0] & 0x0f;
    let masked = (header[1] & 0x80) != 0;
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
    let mask_key = if masked {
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

async fn connect_raw_websocket_tcp(addr: SocketAddr, path: &str) -> TcpStream {
    let mut stream = TcpStream::connect(addr).await.expect("connect TCP");
    stream.set_nodelay(true).ok();
    let sec_key = BASE64.encode(b"0123456789abcdef");
    let expected_accept = rfc6455_sec_websocket_accept(&sec_key);
    let req = format!(
        "GET {path} HTTP/1.1\r\n\
         Host: {addr}\r\n\
         Upgrade: websocket\r\n\
         Connection: Upgrade\r\n\
         Sec-WebSocket-Key: {sec_key}\r\n\
         Sec-WebSocket-Version: 13\r\n\r\n"
    );
    stream
        .write_all(req.as_bytes())
        .await
        .expect("write upgrade");
    stream.flush().await.expect("flush upgrade");

    let mut head = Vec::new();
    let mut b = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        let n = stream.read(&mut b).await.expect("read upgrade byte");
        assert!(n > 0, "unexpected EOF during WebSocket upgrade");
        head.push(b[0]);
    }
    let head_str = String::from_utf8_lossy(&head);
    assert!(
        head_str.starts_with("HTTP/1.1 101"),
        "expected 101 Switching Protocols, got: {head_str}"
    );
    assert!(head_str.contains(&expected_accept));
    stream
}

// ============================================================================
// 1. Multi-Listener (/ws over TCP + Unix Socket), /health, Dashboard & Logging
// ============================================================================

#[tokio::test]
async fn e2e_multi_listener_ws_greeting_health_dashboard_and_dynamic_logging() {
    let scratch = ScopedE2eDir::new("s1");
    let storage_dir = scratch.path().join("storage");
    let sock_path = scratch.path().join("matter.sock");
    let log_path = scratch.path().join("logs").join("matter-server.log");

    let options = CliOptions::parse_from([
        "matter-server",
        "--storage-path",
        storage_dir.to_str().unwrap(),
        "--port",
        "0",
        "--listen-address",
        "127.0.0.1",
        "--listen-address",
        sock_path.to_str().unwrap(),
        "--production-mode",
        "--log-level",
        "info",
        "--log-file",
        log_path.to_str().unwrap(),
    ])
    .expect("parse CLI options");

    let vnet = Arc::new(VirtualFabricNetwork::new());
    let server = MatterServerBuilder::new(options)
        .with_virtual_network(vnet)
        .start()
        .await
        .expect("start MatterServer");

    assert_eq!(server.bound_tcp_addrs().len(), 1);
    let tcp_addr = server.bound_tcp_addrs()[0];
    assert_ne!(tcp_addr.port(), 0);
    assert_eq!(server.bound_unix_paths(), vec![sock_path.clone()]);
    assert!(sock_path.exists());
    assert!(log_path.is_file());

    // 1. Connect MatterWsClient over TCP and over Unix domain socket
    let ws_tcp_url = server.ws_url().expect("ws_url");
    let client_tcp = MatterWsClient::connect(&ws_tcp_url)
        .await
        .expect("connect MatterWsClient over TCP");
    let client_unix = MatterWsClient::connect_unix(&sock_path)
        .await
        .expect("connect MatterWsClient over Unix socket");

    for info in [client_tcp.server_info(), client_unix.server_info()] {
        assert_eq!(info.fabric_id, 1);
        assert_eq!(info.fabric_index, 1);
        assert_eq!(info.schema_version, SCHEMA_VERSION);
        assert_eq!(
            info.min_supported_schema_version,
            MIN_SUPPORTED_SCHEMA_VERSION
        );
        assert_eq!(info.controller_node_id, Some(112_233));
        assert!(!info.bluetooth_enabled);
        assert!(!info.ble_proxy_enabled);
    }

    let nodes_tcp = client_tcp.start_listening().await.expect("start_listening");
    let nodes_unix = client_unix
        .start_listening()
        .await
        .expect("start_listening unix");
    assert!(nodes_tcp.is_empty());
    assert!(nodes_unix.is_empty());

    // 2. Verify GET /health (200 OK) vs POST/DELETE /health (405 Method Not Allowed with Allow: GET)
    let health_get = send_raw_http_tcp(tcp_addr, "GET", "/health", &[], b"").await;
    assert_eq!(health_get.status_code, 200);
    assert_eq!(health_get.header("Content-Type"), Some("application/json"));
    assert_eq!(
        health_get.body_json(),
        serde_json::json!({
            "version": env!("CARGO_PKG_VERSION"),
            "node_count": 0
        })
    );

    let health_unix = send_raw_http_unix(&sock_path, "GET", "/health", &[], b"").await;
    assert_eq!(health_unix.status_code, 200);
    assert_eq!(health_unix.body_json()["node_count"], serde_json::json!(0));

    for method in ["POST", "PUT", "DELETE"] {
        let resp_405 = send_raw_http_tcp(tcp_addr, method, "/health", &[], b"").await;
        assert_eq!(resp_405.status_code, 405);
        assert_eq!(resp_405.header("Allow"), Some("GET"));
        assert!(resp_405.body.is_empty());
    }

    // 3. Verify StaticFileHandler dashboard serving, `--production-mode` injection,
    //    `reserved_prefixes` 404, and unclaimed WebSocket upgrade 404
    let index_resp = send_raw_http_tcp(tcp_addr, "GET", "/", &[], b"").await;
    assert_eq!(index_resp.status_code, 200);
    assert_eq!(
        index_resp.header("Content-Type"),
        Some("text/html; charset=utf-8")
    );
    let expected_injected = format!("{PRODUCTION_MODE_SCRIPT}</head>");
    assert!(index_resp.body_str().contains(&expected_injected));

    let app_js_resp = send_raw_http_tcp(tcp_addr, "GET", "/app.js", &[], b"").await;
    assert_eq!(app_js_resp.status_code, 200);
    assert_eq!(
        app_js_resp.header("Content-Type"),
        Some("application/javascript; charset=utf-8")
    );

    for reserved_path in ["/ws", "/ws/extra", "/ble"] {
        let r = send_raw_http_tcp(tcp_addr, "GET", reserved_path, &[], b"").await;
        assert_eq!(
            r.status_code, 404,
            "expected 404 on reserved or disabled path `{reserved_path}`"
        );
    }
    let ota_get_405 = send_raw_http_tcp(tcp_addr, "GET", "/ota-upload", &[], b"").await;
    assert_eq!(ota_get_405.status_code, 405);
    assert_eq!(ota_get_405.header("Allow"), Some("POST"));
    let ota_post_404 = send_raw_http_tcp(tcp_addr, "POST", "/ota-upload", &[], b"").await;
    assert_eq!(ota_post_404.status_code, 404);

    // Unclaimed WebSocket upgrade on `/not-a-ws-endpoint` or `/ble` (since `--ble-proxy` is false)
    for bad_ws_path in ["/not-a-ws-endpoint", "/ble"] {
        let mut raw_stream = TcpStream::connect(tcp_addr).await.expect("connect");
        let upgrade_req = format!(
            "GET {bad_ws_path} HTTP/1.1\r\n\
             Host: localhost\r\n\
             Upgrade: websocket\r\n\
             Connection: Upgrade\r\n\
             Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n"
        );
        raw_stream
            .write_all(upgrade_req.as_bytes())
            .await
            .expect("write");
        let mut buf = Vec::new();
        raw_stream.read_to_end(&mut buf).await.expect("read");
        assert_eq!(buf, UNCLAIMED_WEBSOCKET_UPGRADE_HTTP_RESPONSE);
    }

    // 4. Verify dynamic `get_loglevel` and `set_loglevel` over `/ws`
    let initial_log = client_tcp
        .send_command(ApiCommand::GetLoglevel, None)
        .await
        .expect("get_loglevel");
    assert_eq!(
        initial_log,
        serde_json::json!({
            "console_loglevel": "info",
            "file_loglevel": "info"
        })
    );

    tracing::info!("e2e-trace-info-at-initial-level");
    tracing::debug!("e2e-trace-debug-suppressed-at-initial-level");

    let updated_log = client_tcp
        .send_command(
            ApiCommand::SetLoglevel,
            Some(serde_json::json!({
                "console_loglevel": "verbose",
                "file_loglevel": "warn"
            })),
        )
        .await
        .expect("set_loglevel");
    assert_eq!(
        updated_log,
        serde_json::json!({
            "console_loglevel": "debug",
            "file_loglevel": "warning"
        })
    );
    assert!(
        server
            .log_controller()
            .should_log_console(tracing::Level::DEBUG)
    );
    assert!(
        !server
            .log_controller()
            .should_log_file(tracing::Level::DEBUG)
    );
    assert!(
        !server
            .log_controller()
            .should_log_file(tracing::Level::INFO)
    );
    assert!(
        server
            .log_controller()
            .should_log_file(tracing::Level::WARN)
    );

    tracing::debug!("e2e-trace-debug-suppressed-when-file-warn");
    tracing::info!("e2e-trace-info-suppressed-when-file-warn");
    tracing::warn!("e2e-trace-warn-recorded-when-file-warn");

    // Invalid log level leaves current levels untouched
    let invalid_log_err = client_tcp
        .send_command(
            ApiCommand::SetLoglevel,
            Some(serde_json::json!({
                "console_loglevel": "not-a-level"
            })),
        )
        .await
        .expect_err("invalid log level must fail");
    assert_eq!(
        invalid_log_err.server_error_code(),
        ServerErrorCode::InvalidArguments
    );
    assert_eq!(
        server.log_controller().get_loglevel_json(),
        serde_json::json!({
            "console_loglevel": "debug",
            "file_loglevel": "warning"
        })
    );

    // Flip levels: console=error, file=debug, and verify debug/info events write to RotatingFileLogger
    let flipped_log = client_tcp
        .send_command(
            ApiCommand::SetLoglevel,
            Some(serde_json::json!({
                "console_loglevel": "error",
                "file_loglevel": "debug"
            })),
        )
        .await
        .expect("set_loglevel console=error, file=debug");
    assert_eq!(
        flipped_log,
        serde_json::json!({
            "console_loglevel": "error",
            "file_loglevel": "debug"
        })
    );
    assert!(
        !server
            .log_controller()
            .should_log_console(tracing::Level::INFO)
    );
    assert!(
        server
            .log_controller()
            .should_log_file(tracing::Level::DEBUG)
    );

    tracing::debug!("e2e-trace-debug-recorded-when-file-debug");
    tracing::info!("e2e-trace-info-recorded-when-file-debug");

    server.stop().await.expect("stop server");
    assert!(!sock_path.exists());

    let log_text = fs::read_to_string(&log_path).expect("read server log file");
    assert!(log_text.contains("e2e-trace-info-at-initial-level"));
    assert!(!log_text.contains("e2e-trace-debug-suppressed-at-initial-level"));
    assert!(!log_text.contains("e2e-trace-debug-suppressed-when-file-warn"));
    assert!(!log_text.contains("e2e-trace-info-suppressed-when-file-warn"));
    assert!(log_text.contains("e2e-trace-warn-recorded-when-file-warn"));
    assert!(log_text.contains("e2e-trace-debug-recorded-when-file-debug"));
    assert!(log_text.contains("e2e-trace-info-recorded-when-file-debug"));
}

// ============================================================================
// 2. Commissioning, Attributes, Commands, Deduplication, Custom Clusters & Test Nodes
// ============================================================================

#[tokio::test]
async fn e2e_commissioning_attributes_commands_dedup_custom_clusters_and_test_nodes() {
    let scratch = ScopedE2eDir::new("s2");
    let storage_dir = scratch.path().join("storage");

    let options = CliOptions::parse_from([
        "matter-server",
        "--storage-path",
        storage_dir.to_str().unwrap(),
        "--port",
        "0",
        "--listen-address",
        "127.0.0.1",
    ])
    .expect("parse CLI options");

    let vnet = Arc::new(VirtualFabricNetwork::new());
    let passcode = Passcode::try_new(20_202_021).unwrap();

    // Virtual device 1 (commissioned via `commission_with_code`)
    let mut vdev1 = VirtualCommissionableDevice::new_with_valid_attestation(
        "MATTER-DIMMER-01",
        3840,
        passcode,
        0xFFF1,
        0x8000,
    );
    vdev1.ip_addresses = vec!["192.168.10.11:5540".parse::<SocketAddr>().unwrap()];
    let qr_code_1 = OnboardingPayload::from_raw(passcode, Discriminator::try_long(3840).unwrap())
        .with_vendor_product(0xFFF1, 0x8000)
        .encode_qr()
        .unwrap();
    vnet.add_device(vdev1);

    // Virtual device 2 (commissioned via `commission_on_network`)
    let mut vdev2 = VirtualCommissionableDevice::new_with_valid_attestation(
        "MATTER-PLUG-02",
        2600,
        passcode,
        0xFFF1,
        0x8001,
    );
    vdev2.ip_addresses = vec!["192.168.10.12:5540".parse::<SocketAddr>().unwrap()];
    vnet.add_device(vdev2);

    // Virtual Thread Border Router
    vnet.add_border_router(VirtualBorderRouter {
        instance_name: "OTBR-LivingRoom".to_string(),
        network_name: Some("HomeThread".to_string()),
        extended_pan_id: [0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88],
        extended_address: Some([0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF, 0x00, 0x11]),
        state_bitmap: 0x0001,
        addresses: vec!["192.168.10.2:8081".parse::<SocketAddr>().unwrap()],
    });

    let server = MatterServerBuilder::new(options)
        .with_virtual_network(Arc::clone(&vnet))
        .start()
        .await
        .expect("start MatterServer");

    let tcp_addr = server.bound_tcp_addrs()[0];
    let client = MatterWsClient::connect(&server.ws_url().unwrap())
        .await
        .expect("connect MatterWsClient");
    let mut events_rx = client.subscribe_events();
    let initial = client.start_listening().await.expect("start_listening");
    assert!(initial.is_empty());

    // 1. `parse_onboarding_payload`
    let parsed_qr = client
        .send_command(
            ApiCommand::ParseOnboardingPayload,
            Some(serde_json::json!({"code": qr_code_1})),
        )
        .await
        .expect("parse_onboarding_payload");
    assert_eq!(parsed_qr["discriminator"], serde_json::json!(3840));
    assert_eq!(parsed_qr["setup_pin_code"], serde_json::json!(20_202_021));

    // 2. `commission_with_code` for Node 1
    let node1_val = client
        .send_command(
            ApiCommand::CommissionWithCode,
            Some(serde_json::json!({
                "code": qr_code_1,
                "network_only": true
            })),
        )
        .await
        .expect("commission_with_code");
    assert_eq!(node1_val["node_id"], serde_json::json!(1));
    assert_eq!(node1_val["available"], serde_json::json!(true));

    // Verify `node_added` event was delivered to the listening session
    let ev1 = tokio::time::timeout(Duration::from_secs(2), events_rx.recv())
        .await
        .expect("timeout")
        .expect("node_added event");
    assert_eq!(ev1.event, EventName::NodeAdded);
    assert_eq!(ev1.data["node_id"], serde_json::json!(1));

    // 3. `commission_on_network` for Node 2
    let node2_val = client
        .send_command(
            ApiCommand::CommissionOnNetwork,
            Some(serde_json::json!({
                "setup_pin_code": 20_202_021,
                "filter_type": 2,
                "filter": 2600,
                "ip_addr": "192.168.10.12"
            })),
        )
        .await
        .expect("commission_on_network");
    assert_eq!(node2_val["node_id"], serde_json::json!(2));

    // 4. `read_attribute` (tag-based JSON struct keys + wildcard expansion) & `write_attribute`
    let read_res = client
        .send_command(
            ApiCommand::ReadAttribute,
            Some(serde_json::json!({
                "node_id": 1,
                "attribute_path": ["0/29/0", "0/40/1", "0/62/1", "1/6/*"]
            })),
        )
        .await
        .expect("read_attribute");
    // Descriptor DeviceTypeList `0/29/0` uses tag-based keys `"0"` (deviceType) and `"1"` (revision)
    assert!(read_res["0/29/0"][0].get("0").is_some());
    assert!(read_res["0/29/0"][0].get("1").is_some());
    // OperationalCredentials Fabrics `0/62/1` uses tag-based keys `"2"`, `"3"`, `"4"`, `"5"`, `"254"`
    assert_eq!(read_res["0/62/1"][0]["2"], serde_json::json!(0xFFF1));
    assert_eq!(read_res["0/62/1"][0]["4"], serde_json::json!(1));
    assert_eq!(read_res["1/6/0"], serde_json::json!(false));

    let write_res = client
        .send_command(
            ApiCommand::WriteAttribute,
            Some(serde_json::json!({
                "node_id": 1,
                "attribute_path": "0/40/5",
                "value": "Hallway Dimmer"
            })),
        )
        .await
        .expect("write_attribute");
    assert_eq!(write_res[0]["Status"], serde_json::json!(0));

    // 5. `device_command`, concurrent unicast invoke deduplication, and `batched_device_commands`
    // Add a small response delay on `vdev1` so two concurrent identical `device_command` calls overlap in flight
    vnet.find_operational_device(1)
        .expect("operational device 1")
        .state
        .lock()
        .unwrap()
        .response_delay = Duration::from_millis(60);

    let c1 = client.clone();
    let c2 = client.clone();
    let (res_a, res_b) = tokio::join!(
        c1.send_command(
            ApiCommand::DeviceCommand,
            Some(serde_json::json!({
                "node_id": 1,
                "endpoint_id": 1,
                "cluster_id": 8,
                "command_name": "MoveToLevel",
                "payload": {"level": 200, "transitionTime": 0, "optionsMask": 0, "optionsOverride": 0}
            })),
        ),
        c2.send_command(
            ApiCommand::DeviceCommand,
            Some(serde_json::json!({
                "node_id": 1,
                "endpoint_id": 1,
                "cluster_id": 8,
                "command_name": "move_to_level",
                "payload": {"optionsOverride": 0, "optionsMask": 0, "transitionTime": 0, "level": 200}
            })),
        )
    );
    assert!(res_a.expect("invoke a").is_null());
    assert!(res_b.expect("invoke b").is_null());

    vnet.find_operational_device(1)
        .unwrap()
        .state
        .lock()
        .unwrap()
        .response_delay = Duration::ZERO;

    let ws_snap = server.ws_controller().diagnostic_snapshot();
    assert_eq!(ws_snap.sessions.len(), 1);
    assert!(ws_snap.sessions[0].deduplicated_invoke_count >= 1);

    let batched_res = client
        .send_command(
            ApiCommand::BatchedDeviceCommands,
            Some(serde_json::json!({
                "node_id": 1,
                "commands": [
                    {"endpoint_id": 1, "cluster_id": 6, "command_name": "On"},
                    {"endpoint_id": 1, "cluster_id": 8, "command_name": "MoveToLevel", "payload": {"level": 150, "transitionTime": 0, "optionsMask": 0, "optionsOverride": 0}}
                ]
            })),
        )
        .await
        .expect("batched_device_commands");
    assert_eq!(batched_res.as_array().unwrap().len(), 2);
    assert_eq!(batched_res[0]["status"], serde_json::json!(0));
    assert_eq!(batched_res[1]["status"], serde_json::json!(0));

    // 6. `import_test_node` (with custom Eve cluster `0x130afc01` = `319486977` and Camera clusters `1361`/`1363`)
    let test_dump = serde_json::json!({
        "data": {
            "node": {
                "node_id": 900_001,
                "available": true,
                "attributes": {
                    "0/40/1": "Eve Systems",
                    "0/40/2": 4874,
                    "0/40/3": "Eve Energy + Camera",
                    "0/40/4": 200,
                    "1/29/0": [{"0": 266, "1": 2}],
                    "1/29/1": [6, 1361, 1363, 319486977],
                    "1/6/0": true,
                    "1/319486977/319422474": 42.5,
                    "1/319486977/319422475": 128.75
                }
            }
        }
    });
    client
        .send_command(
            ApiCommand::ImportTestNode,
            Some(serde_json::json!({"dump": test_dump.to_string()})),
        )
        .await
        .expect("import_test_node");

    // Verify `GET /health` now reports `node_count == 3` (2 real + 1 test node)
    let health_resp = send_raw_http_tcp(tcp_addr, "GET", "/health", &[], b"").await;
    assert_eq!(health_resp.body_json()["node_count"], serde_json::json!(3));

    // Read custom Eve cluster attributes and invoke commands on the imported Test Node at `TEST_NODE_START`
    let tn_attrs = client
        .send_command(
            ApiCommand::ReadAttribute,
            Some(serde_json::json!({
                "node_id": TEST_NODE_START,
                "attribute_path": ["1/319486977/*", "1/6/0"]
            })),
        )
        .await
        .expect("read test node custom cluster attributes");
    assert_eq!(tn_attrs["1/319486977/319422474"], serde_json::json!(42.5));
    assert_eq!(tn_attrs["1/6/0"], serde_json::json!(true));

    // Also verify ClusterCodecRegistry custom cluster schema lookup on the server
    assert!(
        server
            .ws_controller()
            .codec()
            .cluster(0x130a_fc01)
            .is_some()
    );
    assert!(
        server
            .ws_controller()
            .codec()
            .cluster(0x122f_fc31)
            .is_some()
    );
    assert!(
        server
            .ws_controller()
            .codec()
            .cluster(0x1534_fc00)
            .is_some()
    );

    // Verify Camera stream orchestration on the imported Test Node
    let cam_caps = client
        .send_command(
            ApiCommand::CameraGetCapabilities,
            Some(serde_json::json!({
                "node_id": TEST_NODE_START,
                "endpoint_id": 1
            })),
        )
        .await
        .expect("camera_get_capabilities");
    assert_eq!(cam_caps["video"]["codecs"], serde_json::json!(["H264"]));

    let cam_stream = client
        .send_command(
            ApiCommand::CameraStartStream,
            Some(serde_json::json!({
                "node_id": TEST_NODE_START,
                "endpoint_id": 1,
                "stream_usage": "LiveView"
            })),
        )
        .await
        .expect("camera_start_stream");
    let webrtc_sid = cam_stream["webrtc_session_id"].as_u64().unwrap();

    let cam_stop = client
        .send_command(
            ApiCommand::CameraStopStream,
            Some(serde_json::json!({
                "node_id": TEST_NODE_START,
                "endpoint_id": 1,
                "webrtc_session_id": webrtc_sid
            })),
        )
        .await
        .expect("camera_stop_stream");
    assert_eq!(cam_stop["ended"], serde_json::json!(true));

    server.stop().await.expect("stop server");
}

// ============================================================================
// 3. End-to-End `/ble` WebSocket BLE Proxy v1 Handshake & BTP Commissioning
// ============================================================================

#[tokio::test]
async fn e2e_ble_proxy_websocket_handshake_and_btp_device_commissioning() {
    let scratch = ScopedE2eDir::new("s3");
    let storage_dir = scratch.path().join("storage");

    let options = CliOptions::parse_from([
        "matter-server",
        "--storage-path",
        storage_dir.to_str().unwrap(),
        "--port",
        "0",
        "--listen-address",
        "127.0.0.1",
        "--ble-proxy",
    ])
    .expect("parse CLI options");

    let vnet = Arc::new(VirtualFabricNetwork::new());
    let bt_addr = BtAddr([0xAA, 0xBB, 0xCC, 0x11, 0x22, 0x33]);
    let passcode = Passcode::try_new(20_202_021).unwrap();
    let discriminator = 0x0B15u16;

    // Create a BLE-only Commissionable Device (`ip_addresses` empty initially, `post_connect_ip_address` set)
    let mut ble_vdev = VirtualCommissionableDevice::new_with_valid_attestation(
        "BLE-MATTER-LOCK",
        discriminator,
        passcode,
        0xFFF1,
        0x8005,
    )
    .with_ble_address(bt_addr, Some(-44), 247);
    ble_vdev.ip_addresses = Vec::new();
    ble_vdev.post_connect_ip_address = Some("192.168.20.55:5540".parse::<SocketAddr>().unwrap());
    let qr_code =
        OnboardingPayload::from_raw(passcode, Discriminator::try_long(discriminator).unwrap())
            .with_vendor_product(0xFFF1, 0x8005)
            .encode_qr()
            .unwrap();
    vnet.add_device(ble_vdev.clone());

    let server = MatterServerBuilder::new(options)
        .with_virtual_network(Arc::clone(&vnet))
        .start()
        .await
        .expect("start MatterServer with --ble-proxy");

    let tcp_addr = server.bound_tcp_addrs()[0];

    // 1. Verify `/ble` rejects non-hello initial JSON message with close code `4002`
    {
        let mut bad_ws = connect_raw_websocket_tcp(tcp_addr, "/ble").await;
        let non_hello = encode_masked_ws_frame(0x01, br#"{"type":"not_hello","version":1}"#);
        bad_ws.write_all(&non_hello).await.unwrap();
        bad_ws.flush().await.unwrap();
        let (opcode, payload) = read_unmasked_ws_frame(&mut bad_ws)
            .await
            .expect("close frame");
        assert_eq!(opcode, 0x08);
        let code = u16::from_be_bytes([payload[0], payload[1]]);
        assert_eq!(code, 4002);
    }

    // 2. Verify `/ble` rejects unsupported version `2` with `hello_response` error + close code `4003`
    {
        let mut bad_ver_ws = connect_raw_websocket_tcp(tcp_addr, "/ble").await;
        let v2_hello = encode_masked_ws_frame(0x01, br#"{"type":"hello","version":2}"#);
        bad_ver_ws.write_all(&v2_hello).await.unwrap();
        bad_ver_ws.flush().await.unwrap();
        let (op1, p1) = read_unmasked_ws_frame(&mut bad_ver_ws)
            .await
            .expect("hello_response error");
        assert_eq!(op1, 0x01);
        let err_json: serde_json::Value = serde_json::from_slice(&p1).unwrap();
        assert_eq!(err_json["error"], serde_json::json!("unsupported_version"));
        let (op2, p2) = read_unmasked_ws_frame(&mut bad_ver_ws)
            .await
            .expect("4003 close frame");
        assert_eq!(op2, 0x08);
        let code = u16::from_be_bytes([p2[0], p2[1]]);
        assert_eq!(code, 4003);
    }

    // 3. Connect a valid `/ble` proxy client over TCP WebSocket and run the full BTP bridge
    let ble_ws = connect_raw_websocket_tcp(tcp_addr, "/ble").await;
    let (mut ble_reader, mut ble_writer) = tokio::io::split(ble_ws);

    let hello_frame = encode_masked_ws_frame(0x01, br#"{"type":"hello","version":1}"#);
    ble_writer.write_all(&hello_frame).await.unwrap();
    ble_writer.flush().await.unwrap();

    let (op, hello_resp_bytes) = read_unmasked_ws_frame(&mut ble_reader)
        .await
        .expect("hello_response");
    assert_eq!(op, 0x01);
    let hello_resp: serde_json::Value = serde_json::from_slice(&hello_resp_bytes).unwrap();
    assert_eq!(
        hello_resp,
        serde_json::json!({"type": "hello_response", "version": 1})
    );

    let vnet_for_ble = Arc::clone(&vnet);
    let ble_proxy_task = tokio::spawn(async move {
        let mut virtual_gatt = None;
        let mut virtual_c2_rx: Option<mpsc::Receiver<Vec<u8>>> = None;
        let connection_handle: u16 = 11;

        let adv = BleAdvertisement {
            bt_addr,
            discriminator,
            vendor_id: 0xFFF1,
            product_id: 0x8005,
            additional_data_flag: true,
            extended_announcement: false,
            rssi: Some(-44),
        };
        let sd_b64 = BASE64.encode(adv.to_service_data());

        loop {
            tokio::select! {
                maybe_ws = read_unmasked_ws_frame(&mut ble_reader) => {
                    let Some((opcode, payload)) = maybe_ws else {
                        break;
                    };
                    match opcode {
                        0x01 => {
                            let cmd: serde_json::Value = serde_json::from_slice(&payload).unwrap();
                            let Some(cmd_name) = cmd.get("command").and_then(serde_json::Value::as_str) else {
                                continue;
                            };
                            let cmd_id = cmd["id"].as_u64().unwrap();
                            match cmd_name {
                                "start_scan" => {
                                    let reply = serde_json::json!({"id": cmd_id, "success": true, "result": {}});
                                    let f = encode_masked_ws_frame(0x01, reply.to_string().as_bytes());
                                    ble_writer.write_all(&f).await.unwrap();

                                    // Report `device_discovered` for the BLE peripheral
                                    let disc_ev = serde_json::json!({
                                        "event": "device_discovered",
                                        "data": {
                                            "address": format_bt_addr(bt_addr),
                                            "name": "BLE-MATTER-LOCK",
                                            "rssi": -44,
                                            "connectable": true,
                                            "service_data": { "fff6": sd_b64 }
                                        }
                                    });
                                    let ev_f = encode_masked_ws_frame(0x01, disc_ev.to_string().as_bytes());
                                    ble_writer.write_all(&ev_f).await.unwrap();
                                    ble_writer.flush().await.unwrap();
                                }
                                "stop_scan" => {
                                    let reply = serde_json::json!({"id": cmd_id, "success": true, "result": {}});
                                    let f = encode_masked_ws_frame(0x01, reply.to_string().as_bytes());
                                    ble_writer.write_all(&f).await.unwrap();
                                    ble_writer.flush().await.unwrap();
                                }
                                "connect" => {
                                    let gatt = vnet_for_ble.connect(bt_addr).await.expect("connect virtual BLE");
                                    let mtu = gatt.att_mtu();
                                    virtual_gatt = Some(gatt);
                                    let reply = serde_json::json!({
                                        "id": cmd_id,
                                        "success": true,
                                        "result": {
                                            "connection_handle": connection_handle,
                                            "mtu": mtu
                                        }
                                    });
                                    let f = encode_masked_ws_frame(0x01, reply.to_string().as_bytes());
                                    ble_writer.write_all(&f).await.unwrap();
                                    ble_writer.flush().await.unwrap();
                                }
                                "discover_services" => {
                                    let reply = serde_json::json!({
                                        "id": cmd_id,
                                        "success": true,
                                        "result": {
                                            "services": [{ "uuid": "fff6" }]
                                        }
                                    });
                                    let f = encode_masked_ws_frame(0x01, reply.to_string().as_bytes());
                                    ble_writer.write_all(&f).await.unwrap();
                                    ble_writer.flush().await.unwrap();
                                }
                                "discover_characteristics" => {
                                    let reply = serde_json::json!({
                                        "id": cmd_id,
                                        "success": true,
                                        "result": {
                                            "characteristics": [
                                                {"uuid": "18EE2EF5-263D-4559-959F-4F9C429F9D11", "properties": ["write"]},
                                                {"uuid": "18EE2EF5-263D-4559-959F-4F9C429F9D12", "properties": ["indicate", "notify"]},
                                                {"uuid": "18EE2EF5-263D-4559-959F-4F9C429F9D13", "properties": ["read"]}
                                            ]
                                        }
                                    });
                                    let f = encode_masked_ws_frame(0x01, reply.to_string().as_bytes());
                                    ble_writer.write_all(&f).await.unwrap();
                                    ble_writer.flush().await.unwrap();
                                }
                                "read_characteristic" => {
                                    let c3 = BleBtpFrame::try_new(
                                        BinaryFrameOpcode::ReadResponse,
                                        connection_handle,
                                        vec![0x15, 0x18],
                                    ).unwrap();
                                    let bin_f = encode_masked_ws_frame(0x02, &c3.encode());
                                    ble_writer.write_all(&bin_f).await.unwrap();

                                    let reply = serde_json::json!({"id": cmd_id, "success": true, "result": {}});
                                    let f = encode_masked_ws_frame(0x01, reply.to_string().as_bytes());
                                    ble_writer.write_all(&f).await.unwrap();
                                    ble_writer.flush().await.unwrap();
                                }
                                "write_and_subscribe" => {
                                    let write_b64 = cmd["args"]["write_value"].as_str().unwrap();
                                    let write_bytes = BASE64.decode(write_b64.as_bytes()).unwrap();
                                    let gatt = virtual_gatt.as_ref().unwrap();
                                    let mut c2_rx = gatt.subscribe_c2().await.unwrap();
                                    gatt.write_c1(&write_bytes).await.unwrap();
                                    let hs_resp = c2_rx.recv().await.unwrap();
                                    let notif = BleBtpFrame::try_new(
                                        BinaryFrameOpcode::Notification,
                                        connection_handle,
                                        hs_resp,
                                    ).unwrap();
                                    let bin_f = encode_masked_ws_frame(0x02, &notif.encode());
                                    ble_writer.write_all(&bin_f).await.unwrap();
                                    virtual_c2_rx = Some(c2_rx);

                                    let reply = serde_json::json!({"id": cmd_id, "success": true, "result": {}});
                                    let f = encode_masked_ws_frame(0x01, reply.to_string().as_bytes());
                                    ble_writer.write_all(&f).await.unwrap();
                                    ble_writer.flush().await.unwrap();
                                }
                                "disconnect" => {
                                    if let Some(g) = virtual_gatt.take() {
                                        g.disconnect().await.ok();
                                    }
                                    let reply = serde_json::json!({"id": cmd_id, "success": true, "result": {}});
                                    let f = encode_masked_ws_frame(0x01, reply.to_string().as_bytes());
                                    ble_writer.write_all(&f).await.unwrap();
                                    ble_writer.flush().await.unwrap();
                                }
                                _ => {}
                            }
                        }
                        0x02 => {
                            let btp_frame = BleBtpFrame::decode(&payload).unwrap();
                            assert_eq!(btp_frame.opcode(), BinaryFrameOpcode::WriteData);
                            assert_eq!(btp_frame.connection_handle(), connection_handle);
                            if let Some(ref gatt) = virtual_gatt {
                                gatt.write_c1(btp_frame.payload()).await.unwrap();
                            }
                        }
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
                    let notif = BleBtpFrame::try_new(
                        BinaryFrameOpcode::Notification,
                        connection_handle,
                        c2_bytes,
                    ).unwrap();
                    let bin_f = encode_masked_ws_frame(0x02, &notif.encode());
                    if ble_writer.write_all(&bin_f).await.is_err() || ble_writer.flush().await.is_err() {
                        break;
                    }
                }
            }
        }
    });

    // Connect `MatterWsClient` to `/ws`, configure Wi-Fi credentials, and commission the BLE device
    let ws_client = MatterWsClient::connect(&server.ws_url().unwrap())
        .await
        .expect("connect MatterWsClient");
    assert!(ws_client.server_info().bluetooth_enabled);
    assert!(ws_client.server_info().ble_proxy_enabled);

    ws_client
        .send_command(
            ApiCommand::SetWifiCredentials,
            Some(serde_json::json!({
                "ssid": "HomeWiFi",
                "credentials": "wifi-password-123"
            })),
        )
        .await
        .expect("set_wifi_credentials");

    let comm_res = ws_client
        .send_command(
            ApiCommand::CommissionWithCode,
            Some(serde_json::json!({
                "code": qr_code,
                "network_only": false
            })),
        )
        .await
        .expect("commission BLE device over /ble proxy");
    assert_eq!(comm_res["node_id"], serde_json::json!(1));
    assert_eq!(comm_res["available"], serde_json::json!(true));

    let dev_snap = ble_vdev.state_snapshot();
    assert!(dev_snap.btp_handshake_completed);
    assert!(dev_snap.btp_sdus_received >= 1);

    let ble_hub_snap = server.ble_proxy().unwrap().diagnostic_snapshot();
    assert_eq!(ble_hub_snap.connected_proxy_count, 1);
    assert_eq!(ble_hub_snap.owned_peripherals_count, 1);
    assert_eq!(
        ble_hub_snap.peripheral_owners[0].address,
        format_bt_addr(bt_addr)
    );

    // Verify default `AeadSecretSeal`: `<storage_path>/seal-master.key` exists and both
    // `FabricMetadataRecord` and `ConfigStorage` (`config.json`) persist AEAD-sealed secrets (`chacha20poly1305-v1`)
    let master_key_path = storage_dir.join(DEFAULT_SEAL_KEY_FILE);
    assert!(master_key_path.is_file());
    let master_key_bytes = fs::read(&master_key_path).expect("read seal-master.key");
    assert_eq!(master_key_bytes.len(), 32);
    assert_ne!(master_key_bytes.as_slice(), &[0u8; 32]);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = fs::metadata(&master_key_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    let fabric_meta = server
        .controller()
        .store()
        .load_fabric_metadata()
        .await
        .expect("load_fabric_metadata")
        .expect("FabricMetadataRecord present");
    let sealed_cac = fabric_meta.sealed_cac_tlv.as_ref().expect("sealed_cac_tlv");
    assert_eq!(sealed_cac.scheme(), SCHEME_CHACHA20_POLY1305_V1);
    assert_ne!(sealed_cac.scheme(), SCHEME_PLAINTEXT_TEST_V1);
    assert_eq!(sealed_cac.key_id(), DEFAULT_SEAL_KEY_ID);
    assert_eq!(
        fabric_meta.sealed_controller_noc_tlv.scheme(),
        SCHEME_CHACHA20_POLY1305_V1
    );
    assert_eq!(
        fabric_meta.sealed_ipk_epoch_key.scheme(),
        SCHEME_CHACHA20_POLY1305_V1
    );

    let config_json_path = storage_dir.join(server.server_id()).join("config.json");
    let raw_config_text = fs::read_to_string(&config_json_path).expect("read config.json");
    assert!(
        !raw_config_text.contains("wifi-password-123"),
        "config.json on disk must not contain plaintext Wi-Fi password"
    );
    assert!(
        !raw_config_text.contains(SCHEME_PLAINTEXT_TEST_V1),
        "config.json on disk must not use PlaintextSeal"
    );
    let persisted_cfg: ServerConfigRecord =
        serde_json::from_str(&raw_config_text).expect("parse ServerConfigRecord");
    assert!(persisted_cfg.wifi_credentials.is_none());
    let sealed_wifi = persisted_cfg
        .sealed_wifi_credentials
        .as_ref()
        .expect("sealed_wifi_credentials present");
    assert_eq!(sealed_wifi.scheme(), SCHEME_CHACHA20_POLY1305_V1);
    assert_eq!(sealed_wifi.key_id(), DEFAULT_SEAL_KEY_ID);

    server.stop().await.expect("stop server");
    tokio::time::timeout(Duration::from_secs(2), ble_proxy_task)
        .await
        .ok();
}

// ============================================================================
// 4. End-to-End Two-Step OTA Upload (/ws + HTTP POST /ota-upload/:ticket_id) & Node Update
// ============================================================================

#[tokio::test]
async fn e2e_two_step_ota_upload_http_statuses_and_node_firmware_update() {
    let scratch = ScopedE2eDir::new("s4");
    let storage_dir = scratch.path().join("storage");

    let options = CliOptions::parse_from([
        "matter-server",
        "--storage-path",
        storage_dir.to_str().unwrap(),
        "--port",
        "0",
        "--listen-address",
        "127.0.0.1",
        "--ota-upload-max-in-flight",
        "3",
        "--ota-upload-max-size-mb",
        "1",
    ])
    .expect("parse CLI options");

    let vnet = Arc::new(VirtualFabricNetwork::new());
    let passcode = Passcode::try_new(20_202_021).unwrap();
    let mut vdev = VirtualCommissionableDevice::new_with_valid_attestation(
        "MATTER-OTA-NODE",
        3840,
        passcode,
        0xFFF1,
        0x8000,
    );
    vdev.ip_addresses = vec!["192.168.30.10:5540".parse::<SocketAddr>().unwrap()];
    let qr_code = OnboardingPayload::from_raw(passcode, Discriminator::try_long(3840).unwrap())
        .with_vendor_product(0xFFF1, 0x8000)
        .encode_qr()
        .unwrap();
    vnet.add_device(vdev);

    let server = MatterServerBuilder::new(options)
        .with_virtual_network(Arc::clone(&vnet))
        .start()
        .await
        .expect("start MatterServer");
    let tcp_addr = server.bound_tcp_addrs()[0];

    let client = MatterWsClient::connect(&server.ws_url().unwrap())
        .await
        .expect("connect MatterWsClient");
    client.start_listening().await.expect("start_listening");

    // Commission node 1 (currently at software_version = 1)
    let comm_val = client
        .send_command(
            ApiCommand::CommissionWithCode,
            Some(serde_json::json!({"code": qr_code, "network_only": true})),
        )
        .await
        .expect("commission node 1");
    assert_eq!(comm_val["node_id"], serde_json::json!(1));

    // 1. Reserve a ticket via `initiate_ota_upload`
    let ticket_1 = client
        .send_command(ApiCommand::InitiateOtaUpload, None)
        .await
        .expect("initiate_ota_upload");
    let upload_id_1 = ticket_1["upload_id"].as_str().unwrap().to_string();
    assert_eq!(upload_id_1.len(), 32);
    assert_eq!(ticket_1["expires_in"], serde_json::json!(60));
    assert_eq!(ticket_1["max_size"], serde_json::json!(1024 * 1024));

    // 2. Verify HTTP 405 Method Not Allowed on GET /ota-upload/<ticket_id>
    let get_405 = send_raw_http_tcp(
        tcp_addr,
        "GET",
        &format!("/ota-upload/{upload_id_1}"),
        &[],
        b"",
    )
    .await;
    assert_eq!(get_405.status_code, 405);
    assert_eq!(get_405.header("Allow"), Some("POST"));

    // 3. Verify HTTP 404 Not Found on missing or non-32-hex ticket_id
    for invalid_path in [
        "/ota-upload",
        "/ota-upload/short",
        "/ota-upload/UPPERCASE0123456789ABCDEF0123456",
    ] {
        let r_404 = send_raw_http_tcp(tcp_addr, "POST", invalid_path, &[], b"data").await;
        assert_eq!(r_404.status_code, 404);
    }

    // 4. Verify HTTP 400 Bad Request (`error_code: 101`) on unknown 32-hex ticket_id
    let r_unknown_400 = send_raw_http_tcp(
        tcp_addr,
        "POST",
        "/ota-upload/ffffffffffffffffffffffffffffffff",
        &[],
        b"data",
    )
    .await;
    assert_eq!(r_unknown_400.status_code, 400);
    assert_eq!(
        r_unknown_400.body_json()["error_code"],
        serde_json::json!(OTA_UPLOAD_ERROR_CODE)
    );

    // 5. Verify HTTP 413 Payload Too Large when Content-Length exceeds 1 MiB (`--ota-upload-max-size-mb 1`)
    let r_413 = send_raw_http_tcp(
        tcp_addr,
        "POST",
        &format!("/ota-upload/{upload_id_1}"),
        &[("Content-Length", "2097152")],
        b"small-prefix",
    )
    .await;
    assert_eq!(r_413.status_code, 413);

    // 6. Verify single-use enforcement: re-using `upload_id_1` now returns `400 Bad Request` (`101`)
    let r_reused_400 = send_raw_http_tcp(
        tcp_addr,
        "POST",
        &format!("/ota-upload/{upload_id_1}"),
        &[],
        b"data",
    )
    .await;
    assert_eq!(r_reused_400.status_code, 400);
    assert_eq!(
        r_reused_400.body_json()["error_code"],
        serde_json::json!(OTA_UPLOAD_ERROR_CODE)
    );

    // 7. Reserve a fresh ticket and upload a valid `.ota` firmware image (`software_version: 2`) -> 200 OK
    let ticket_2 = client
        .send_command(ApiCommand::InitiateOtaUpload, None)
        .await
        .expect("initiate_ota_upload 2");
    let upload_id_2 = ticket_2["upload_id"].as_str().unwrap().to_string();

    let ota_bytes = build_valid_ota_image(
        0xFFF1,
        0x8000,
        2,
        "2.0.0",
        b"signed-matter-firmware-binary-v2",
    );
    let r_200 = send_raw_http_tcp(
        tcp_addr,
        "POST",
        &format!("/ota-upload/{upload_id_2}"),
        &[("Content-Type", "application/octet-stream")],
        &ota_bytes,
    )
    .await;
    assert_eq!(r_200.status_code, 200);
    let sw_ver: MatterSoftwareVersion =
        serde_json::from_slice(&r_200.body).expect("parse MatterSoftwareVersion");
    assert_eq!(sw_ver.vid, 0xFFF1);
    assert_eq!(sw_ver.pid, 0x8000);
    assert_eq!(sw_ver.software_version, 2);
    assert_eq!(sw_ver.software_version_string, "2.0.0");
    assert_eq!(sw_ver.update_source, "local");

    // 8. Verify `check_node_update` and `update_node` apply the uploaded firmware to node 1
    let mut events_rx = client.subscribe_events();
    let check_res = client
        .send_command(
            ApiCommand::CheckNodeUpdate,
            Some(serde_json::json!({"node_id": 1})),
        )
        .await
        .expect("check_node_update");
    assert_eq!(check_res["software_version"], serde_json::json!(2));
    assert_eq!(check_res["update_source"], serde_json::json!("local"));

    let update_res = client
        .send_command(
            ApiCommand::UpdateNode,
            Some(serde_json::json!({"node_id": 1, "software_version": 2})),
        )
        .await
        .expect("update_node");
    assert_eq!(
        update_res["software_version_string"],
        serde_json::json!("2.0.0")
    );

    let mut saw_ota_progress = false;
    while let Ok(Ok(ev)) = tokio::time::timeout(Duration::from_millis(200), events_rx.recv()).await
    {
        if ev.event == EventName::OtaUpdateProgress {
            saw_ota_progress = true;
            break;
        }
    }
    assert!(saw_ota_progress, "expected ota_update_progress event");

    let node_after = client.get_node(1).await.expect("get_node 1 after update");
    assert_eq!(node_after.attributes["0/40/9"], serde_json::json!(2));
    assert_eq!(node_after.attributes["0/40/10"], serde_json::json!("2.0.0"));

    server.stop().await.expect("stop server");
}

// ============================================================================
// 5. Legacy Python `chip.json` Migration, `LegacyDataWriter` & Startup Directory Loaders
// ============================================================================

#[tokio::test]
async fn e2e_legacy_python_migration_writer_sync_and_startup_directory_ingestion() {
    let scratch = ScopedE2eDir::new("s5");
    let storage_dir = scratch.path().join("storage");
    let rev_dir = scratch.path().join("revocations");
    let certs_dir = scratch.path().join("certs");
    let ota_dir = scratch.path().join("ota-provider");
    fs::create_dir_all(&storage_dir).unwrap();
    fs::create_dir_all(&rev_dir).unwrap();
    fs::create_dir_all(&certs_dir).unwrap();
    fs::create_dir_all(ota_dir.join("ota-uploads")).unwrap();

    // 1. Seed Python `chip.json` + `<compressed_fabric_id>.json` in `storage_dir`
    let (rcac_sk, rcac_pk) = generate_p256_keypair().unwrap();
    let (icac_sk, icac_pk) = generate_p256_keypair().unwrap();
    let (_noc_sk, noc_pk) = generate_p256_keypair().unwrap();

    let rcac_tlv = CertBuilder::build(
        &1u64.to_be_bytes(),
        MatterCertType::Rcac {
            rcac_id: 1,
            fabric_id: Some(1),
        },
        Some(1),
        None,
        700_000_000,
        1_331_152_000,
        rcac_pk.as_ref(),
        rcac_pk.as_ref(),
        rcac_sk.as_ref(),
    )
    .unwrap();
    let icac_tlv = CertBuilder::build(
        &2u64.to_be_bytes(),
        MatterCertType::Icac {
            icac_id: 2,
            fabric_id: Some(1),
        },
        Some(1),
        None,
        700_000_000,
        1_331_152_000,
        icac_pk.as_ref(),
        rcac_pk.as_ref(),
        rcac_sk.as_ref(),
    )
    .unwrap();
    let noc_tlv = CertBuilder::build(
        &3u64.to_be_bytes(),
        MatterCertType::Noc {
            node_id: 112_233,
            fabric_id: 1,
            cat_ids: Vec::new(),
        },
        None,
        Some(2),
        700_000_000,
        1_331_152_000,
        noc_pk.as_ref(),
        icac_pk.as_ref(),
        icac_sk.as_ref(),
    )
    .unwrap();

    let mut rcac_der_buf = [0u8; MAX_CERT_DER_LEN];
    let rcac_der_len = convert_matter_tlv_to_x509_der(&rcac_tlv, &mut rcac_der_buf).unwrap();
    let rcac_der = &rcac_der_buf[..rcac_der_len];

    let mut raw_root_key = Vec::with_capacity(97);
    raw_root_key.extend_from_slice(rcac_pk.as_bytes());
    raw_root_key.extend_from_slice(rcac_sk.as_bytes());

    let mut raw_ica_key = Vec::with_capacity(97);
    raw_ica_key.extend_from_slice(icac_pk.as_bytes());
    raw_ica_key.extend_from_slice(icac_sk.as_bytes());

    let fidx_tlv = encode_tlv(&TlvValue::Struct(vec![
        (0, TlvValue::Unsigned(2)),
        (1, TlvValue::List(vec![(None, TlvValue::Unsigned(1))])),
    ]))
    .unwrap();
    let meta_tlv = encode_tlv(&TlvValue::Struct(vec![
        (0, TlvValue::Unsigned(0xFFF1)),
        (1, TlvValue::Utf8("HomeAssistant".to_string())),
    ]))
    .unwrap();
    let keyset0_tlv = encode_tlv(&TlvValue::Struct(vec![
        (1, TlvValue::Unsigned(0)),
        (2, TlvValue::Unsigned(1)),
        (
            3,
            TlvValue::List(vec![(
                None,
                TlvValue::Struct(vec![
                    (4, TlvValue::Unsigned(0)),
                    (5, TlvValue::Unsigned(1)),
                    (6, TlvValue::Octets(vec![0xBB; 16])),
                ]),
            )]),
        ),
        (7, TlvValue::Unsigned(65535)),
    ]))
    .unwrap();

    let chip_json = serde_json::json!({
        "sdk-config": {
            "g/fidx": BASE64.encode(&fidx_tlv),
            "f/1/n": BASE64.encode(&noc_tlv),
            "f/1/i": BASE64.encode(&icac_tlv),
            "f/1/r": BASE64.encode(rcac_der),
            "f/1/m": BASE64.encode(&meta_tlv),
            "f/1/k/0": BASE64.encode(&keyset0_tlv),
            "ExampleOpCredsCAKey1": BASE64.encode(&raw_root_key),
            "ExampleCARootCert1": BASE64.encode(rcac_der),
            "ExampleOpCredsICAKey1": BASE64.encode(&raw_ica_key),
            "ExampleCAIntermediateCert1": BASE64.encode(&icac_tlv)
        },
        "repl-config": {
            "caList": {
                "1": [{"fabricId": 1, "vendorId": 65521}]
            }
        }
    });
    fs::write(
        storage_dir.join("chip.json"),
        serde_json::to_vec_pretty(&chip_json).unwrap(),
    )
    .unwrap();

    let compressed_fabric_id = derive_compressed_fabric_id(rcac_pk.as_ref(), 1).unwrap();
    let legacy_nodes_json = serde_json::json!({
        "vendor_info": {},
        "last_node_id": 15,
        "nodes": {
            "5": {
                "node_id": 5,
                "date_commissioned": "2024-03-10T12:00:00.000000",
                "last_interview": "2024-06-15T15:30:00.000000",
                "interview_version": 6,
                "available": true,
                "is_bridge": false,
                "attributes": {
                    "0/29/0": [{"0": 22, "1": 2}],
                    "0/29/1": [29, 40, 62],
                    "0/29/2": [],
                    "0/29/3": [1],
                    "0/40/1": "LegacyVendor",
                    "0/40/2": 4874,
                    "0/40/3": "LegacyPlug",
                    "0/40/4": 100,
                    "0/40/5": "Living Room Plug",
                    "0/62/1": [{"1": 1, "4": 1, "5": "MigratedFabric", "254": 1}],
                    "0/62/5": 1,
                    "1/29/0": [{"0": 266, "1": 2}],
                    "1/29/1": [6, 29],
                    "1/29/2": [],
                    "1/29/3": [],
                    "1/6/0": true
                },
                "attribute_subscriptions": []
            }
        }
    });
    let main_legacy_path = storage_dir.join(format!("{compressed_fabric_id}.json"));
    fs::write(
        &main_legacy_path,
        serde_json::to_vec_pretty(&legacy_nodes_json).unwrap(),
    )
    .unwrap();

    // 2. Seed `--revocation-sets-dir`, `--certificates-dir`, and `--ota-provider-dir` (plus orphan file)
    let issuer_ski = [0x55u8; 20];
    fs::write(
        rev_dir.join("revocation-01.json"),
        serde_json::to_vec_pretty(&serde_json::json!({
            "issuerSubjectKeyId": format_colon_skid(&issuer_ski),
            "revokedSerialNumbers": ["DEAD", "BEEF"]
        }))
        .unwrap(),
    )
    .unwrap();

    let (paa_sk, paa_pk) = generate_p256_keypair().unwrap();
    let paa_cert = X509DaaCert::build_signed(
        "CN=Startup PAA",
        "CN=Startup PAA",
        "0102",
        None,
        None,
        true,
        700_000_000,
        1_331_152_000,
        paa_pk.as_ref(),
        paa_pk.as_ref(),
        paa_sk.as_ref(),
    )
    .unwrap();
    let paa_pem_file = certs_dir.join("anchor.prod.paa.pem");
    fs::write(&paa_pem_file, paa_cert.encode_pem().unwrap()).unwrap();

    let ota_image_file = ota_dir.join("provider-v3.ota");
    let ota_image_bytes = build_valid_ota_image(0xFFF1, 0x8009, 3, "3.0.0", b"ota-v3");
    fs::write(&ota_image_file, &ota_image_bytes).unwrap();

    let orphan_staging_file = ota_dir
        .join("ota-uploads")
        .join("0123456789abcdef0123456789abcdef.ota");
    fs::write(&orphan_staging_file, b"stale-partial-upload").unwrap();

    let options = CliOptions::parse_from([
        "matter-server",
        "--storage-path",
        storage_dir.to_str().unwrap(),
        "--port",
        "0",
        "--listen-address",
        "127.0.0.1",
        "--enable-test-net-dcl",
        "--revocation-sets-dir",
        rev_dir.to_str().unwrap(),
        "--certificates-dir",
        certs_dir.to_str().unwrap(),
        "--ota-provider-dir",
        ota_dir.to_str().unwrap(),
    ])
    .expect("parse CLI options");

    let vnet = Arc::new(VirtualFabricNetwork::new());
    let passcode = Passcode::try_new(20_202_021).unwrap();
    let mut vdev = VirtualCommissionableDevice::new_with_valid_attestation(
        "NEW-POST-MIGRATION-NODE",
        3840,
        passcode,
        0xFFF1,
        0x8009,
    );
    vdev.ip_addresses = vec!["192.168.40.10:5540".parse::<SocketAddr>().unwrap()];
    let qr_code = OnboardingPayload::from_raw(passcode, Discriminator::try_long(3840).unwrap())
        .with_vendor_product(0xFFF1, 0x8009)
        .encode_qr()
        .unwrap();
    vnet.add_device(vdev);

    let server = MatterServerBuilder::new(options)
        .with_virtual_network(Arc::clone(&vnet))
        .with_legacy_debounce_delay(Duration::from_millis(40))
        .start()
        .await
        .expect("start MatterServer with legacy migration and startup loaders");

    // Verify startup loaders completed
    assert!(
        !orphan_staging_file.exists(),
        "orphan OTA staging file must be deleted"
    );
    assert_eq!(
        server
            .revocation_load_report()
            .unwrap()
            .imported_revocation_records,
        1
    );
    assert_eq!(
        server.ota_import_report().unwrap().imported_records.len(),
        1
    );
    assert!(
        !ota_image_file.exists(),
        "imported OTA provider file must be unlinked"
    );

    let cert_report = server
        .wait_for_certificate_import()
        .await
        .expect("certificate import report");
    assert_eq!(cert_report.imported_cert_count, 1);
    assert!(
        !paa_pem_file.exists(),
        "imported PAA cert file must be unlinked"
    );

    // Verify legacy migration report & `start_listening` over `/ws`
    let mig_report = server.legacy_migration_report();
    assert!(mig_report.migrated);
    assert_eq!(mig_report.compressed_fabric_id, Some(compressed_fabric_id));
    assert_eq!(mig_report.imported_node_ids, vec![5]);
    assert_eq!(mig_report.next_node_id, 25);
    assert_eq!(server.config_storage().fabric_label(), "MigratedFabric");

    // Verify migrated legacy CA/ICAC/NOC/IPK keys are sealed with `AeadSecretSeal` (`chacha20poly1305-v1`)
    assert!(storage_dir.join(DEFAULT_SEAL_KEY_FILE).is_file());
    let migrated_meta = server
        .controller()
        .store()
        .load_fabric_metadata()
        .await
        .expect("load migrated FabricMetadataRecord")
        .expect("migrated FabricMetadataRecord present");
    assert_eq!(
        migrated_meta.sealed_cac_tlv.as_ref().unwrap().scheme(),
        SCHEME_CHACHA20_POLY1305_V1
    );
    assert_eq!(
        migrated_meta.sealed_icac_key.as_ref().unwrap().scheme(),
        SCHEME_CHACHA20_POLY1305_V1
    );
    assert_eq!(
        migrated_meta.sealed_controller_noc_tlv.scheme(),
        SCHEME_CHACHA20_POLY1305_V1
    );
    assert_eq!(
        migrated_meta.sealed_ipk_epoch_key.scheme(),
        SCHEME_CHACHA20_POLY1305_V1
    );

    let client = MatterWsClient::connect(&server.ws_url().unwrap())
        .await
        .expect("connect MatterWsClient");
    assert_eq!(
        client.server_info().compressed_fabric_id,
        compressed_fabric_id
    );

    let nodes = client.start_listening().await.expect("start_listening");
    assert_eq!(nodes.len(), 1);
    assert_eq!(nodes[0].node_id, 5);
    assert_eq!(
        nodes[0].attributes["0/40/1"],
        serde_json::json!("LegacyVendor")
    );
    assert_eq!(nodes[0].attributes["1/6/0"], serde_json::json!(true));

    // Commission a new node and verify it receives `node_id == 25` and `LegacyDataWriter` syncs it
    let new_node = client
        .send_command(
            ApiCommand::CommissionWithCode,
            Some(serde_json::json!({"code": qr_code, "network_only": true})),
        )
        .await
        .expect("commission node 25");
    assert_eq!(new_node["node_id"], serde_json::json!(25));

    // Stop the server (which flushes `LegacyDataWriter`) and verify `<compressed_fabric_id>.json` and `.backup`
    let writer = server
        .legacy_data_writer()
        .expect("LegacyDataWriter attached")
        .clone();
    server.stop().await.expect("stop server");

    assert!(writer.backup_file_path().is_file());
    let synced_legacy: LegacyServerFile =
        serde_json::from_slice(&fs::read(writer.main_file_path()).unwrap()).unwrap();
    assert_eq!(synced_legacy.last_node_id, 25);
    assert!(synced_legacy.nodes.contains_key("5"));
    assert!(synced_legacy.nodes.contains_key("25"));
}

// ============================================================================
// 6. Graceful `MatterServer::stop()` (`server_shutdown`, `503` on `/ota-upload`,
//    `1001` on `/ws`, Unix Socket Unlink) and `MatterServer::diagnostic_snapshot()`
// ============================================================================

#[tokio::test]
async fn e2e_graceful_shutdown_broadcast_503_refusal_unix_unlink_and_diagnostic_snapshot() {
    let scratch = ScopedE2eDir::new("s6");
    let storage_dir = scratch.path().join("storage");
    let sock_path = scratch.path().join("shutdown.sock");

    let options = CliOptions::parse_from([
        "matter-server",
        "--storage-path",
        storage_dir.to_str().unwrap(),
        "--port",
        "0",
        "--listen-address",
        "127.0.0.1",
        "--listen-address",
        sock_path.to_str().unwrap(),
        "--ble-proxy",
    ])
    .expect("parse CLI options");

    let vnet = Arc::new(VirtualFabricNetwork::new());
    let server = MatterServer::builder(options)
        .with_virtual_network(vnet)
        .start()
        .await
        .expect("start MatterServer");

    let tcp_addr = server.bound_tcp_addrs()[0];
    assert!(sock_path.exists());

    let client = MatterWsClient::connect(&server.ws_url().unwrap())
        .await
        .expect("connect MatterWsClient");
    let mut events_rx = client.subscribe_events();
    client.start_listening().await.expect("start_listening");

    // Reserve an OTA ticket before shutdown
    let ticket_val = client
        .send_command(ApiCommand::InitiateOtaUpload, None)
        .await
        .expect("initiate_ota_upload");
    let upload_id = ticket_val["upload_id"].as_str().unwrap().to_string();

    // 1. Capture `diagnostic_snapshot()` and `log_diagnostic_dump()`, verifying constrained serde round-trip
    let snap = server.diagnostic_snapshot().await;
    snap.validate().expect("valid MatterServerSnapshot");
    assert_eq!(snap.server_id, "server-1-fff1");
    assert!(!snap.shutting_down);
    assert_eq!(snap.ws_controller.active_session_count, 1);
    assert!(snap.ble_proxy.is_some());
    assert!(snap.ota_uploads.is_some());
    assert_eq!(snap.ota_uploads.as_ref().unwrap().active_reservations, 1);

    let snap_json = serde_json::to_string(&snap).expect("serialize MatterServerSnapshot");
    let roundtrip: MatterServerSnapshot =
        serde_json::from_str(&snap_json).expect("deserialize MatterServerSnapshot");
    assert_eq!(roundtrip, snap);

    // Verify `#[serde(deny_unknown_fields)]` on `MatterServerSnapshot`
    let mut snap_val: serde_json::Value = serde_json::from_str(&snap_json).unwrap();
    snap_val
        .as_object_mut()
        .unwrap()
        .insert("unexpected_extra_field".to_string(), serde_json::json!(1));
    assert!(serde_json::from_value::<MatterServerSnapshot>(snap_val).is_err());

    let dumped = server.log_diagnostic_dump().await;
    assert_eq!(dumped.server_id, "server-1-fff1");

    // 2. Call `initiate_shutdown()` and verify:
    //    - `POST /ota-upload/<upload_id>` immediately returns `503 Service Unavailable`
    //    - New `/ws` connection immediately closes with WebSocket code `1001` (`"server shutting down"`)
    server.initiate_shutdown();
    assert!(server.is_shutting_down());

    let r_503 = send_raw_http_tcp(
        tcp_addr,
        "POST",
        &format!("/ota-upload/{upload_id}"),
        &[],
        b"firmware",
    )
    .await;
    assert_eq!(r_503.status_code, 503);
    assert_eq!(
        r_503.body_json()["error"],
        serde_json::json!("Server is shutting down")
    );

    let mut late_ws = connect_raw_websocket_tcp(tcp_addr, "/ws").await;
    let (close_op, close_payload) = read_unmasked_ws_frame(&mut late_ws)
        .await
        .expect("1001 close frame on shutting_down /ws");
    assert_eq!(close_op, 0x08);
    let close_code = u16::from_be_bytes([close_payload[0], close_payload[1]]);
    assert_eq!(close_code, 1001);
    assert_eq!(
        String::from_utf8_lossy(&close_payload[2..]),
        "server shutting down"
    );

    // Also verify `MatterWsClient::connect` fails cleanly when `shutting_down == true`
    let late_client_res = MatterWsClient::connect(&server.ws_url().unwrap()).await;
    assert!(
        matches!(late_client_res, Err(WsClientError::ConnectionClosed)),
        "MatterWsClient::connect must fail during shutdown"
    );

    // 3. Call `server.stop().await` and verify `server_shutdown` broadcast and Unix socket unlink
    server.stop().await.expect("stop server");

    let mut saw_server_shutdown = false;
    while let Ok(Ok(ev)) = tokio::time::timeout(Duration::from_secs(2), events_rx.recv()).await {
        if ev.event == EventName::ServerShutdown {
            assert_eq!(ev.data, serde_json::json!({}));
            saw_server_shutdown = true;
            break;
        }
    }
    assert!(
        saw_server_shutdown,
        "active /ws session must receive server_shutdown event on stop()"
    );
    assert!(
        !sock_path.exists(),
        "bound Unix socket file must be unlinked on stop()"
    );

    let final_snap = server.diagnostic_snapshot().await;
    assert!(final_snap.shutting_down);
    assert_eq!(final_snap.ws_controller.active_session_count, 0);
}

#[tokio::test]
async fn e2e_startup_failure_cleanup_after_controller_start() {
    let scratch = ScopedE2eDir::new("s7");
    let storage_dir = scratch.path().join("storage");
    let bad_rev_dir = scratch.path().join("not-a-directory.json");
    let log_path = scratch.path().join("logs").join("failed-start.log");
    fs::write(&bad_rev_dir, b"regular-file-not-a-dir").unwrap();

    // 1. Fail at Step 6 (`load_revocation_sets_dir`) after `MatterController` has started in Step 5
    let fail_rev_opts = CliOptions::parse_from([
        "matter-server",
        "--storage-path",
        storage_dir.to_str().unwrap(),
        "--port",
        "0",
        "--listen-address",
        "127.0.0.1",
        "--log-file",
        log_path.to_str().unwrap(),
        "--revocation-sets-dir",
        bad_rev_dir.to_str().unwrap(),
        "--ble-proxy",
    ])
    .expect("parse CLI options");

    let vnet = Arc::new(VirtualFabricNetwork::new());
    let rev_err = MatterServerBuilder::new(fail_rev_opts)
        .with_virtual_network(Arc::clone(&vnet))
        .start()
        .await
        .expect_err("non-directory revocation_sets_dir must fail startup at Step 6");
    assert!(
        rev_err.to_string().contains("not-a-directory.json")
            || rev_err.to_string().contains("revocation")
            || rev_err.to_string().contains("I/O")
    );

    // 2. Fail at Step 10 (`bind_all_listeners`) when Unix socket path is a regular file
    let occupied_sock = scratch.path().join("occupied.sock");
    fs::write(&occupied_sock, b"regular-file").unwrap();
    let fail_bind_opts = CliOptions::parse_from([
        "matter-server",
        "--storage-path",
        storage_dir.to_str().unwrap(),
        "--port",
        "0",
        "--listen-address",
        occupied_sock.to_str().unwrap(),
    ])
    .expect("parse CLI options");

    let bind_err = MatterServerBuilder::new(fail_bind_opts)
        .with_virtual_network(Arc::clone(&vnet))
        .start()
        .await
        .expect_err("occupied Unix socket path must fail startup");
    assert!(bind_err.to_string().contains("already in use"));

    // 3. Startup failure cleanup shut down the previous MatterController and ended its lease on
    //    the Controller store, so a valid server starts on the same `storage_dir`: it reuses the
    //    store that upstream keeps open in this process, or reopens `controller.redb` once that
    //    store has closed.
    let valid_opts = CliOptions::parse_from([
        "matter-server",
        "--storage-path",
        storage_dir.to_str().unwrap(),
        "--port",
        "0",
        "--listen-address",
        "127.0.0.1",
        "--write-legacy-data",
        "false",
    ])
    .expect("parse valid CLI options");
    assert!(!valid_opts.write_legacy_data);

    let recovered_server = MatterServerBuilder::new(valid_opts)
        .with_virtual_network(vnet)
        .start()
        .await
        .expect(
            "server must start cleanly on same storage_path after prior startup failure cleanup",
        );
    assert!(recovered_server.legacy_data_writer().is_none());
    recovered_server
        .stop()
        .await
        .expect("stop recovered server");
}

// ============================================================================
// 7. Cached General Diagnostics `NetworkInterfaces` (`0/51/0`) Across Restarts
// ============================================================================

/// Copy the committed golden storage set (`fixtures/compat/golden-storage/`) into
/// `<scratch>/storage`, with `seal-master.key.bin` as `seal-master.key`, and return that path.
fn copy_golden_storage(scratch: &Path) -> PathBuf {
    fn copy_dir(src: &Path, dst: &Path) {
        fs::create_dir_all(dst).unwrap();
        for entry in fs::read_dir(src).unwrap() {
            let entry = entry.unwrap();
            let target = dst.join(entry.file_name());
            if entry.file_type().unwrap().is_dir() {
                copy_dir(&entry.path(), &target);
            } else {
                fs::copy(entry.path(), &target).unwrap();
            }
        }
    }

    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let golden_dir = manifest_dir
        .parent()
        .and_then(Path::parent)
        .expect("workspace root")
        .join("fixtures")
        .join("compat")
        .join("golden-storage");
    let storage_dir = scratch.join("storage");
    copy_dir(&golden_dir.join("storage"), &storage_dir);
    fs::copy(
        golden_dir.join("seal-master.key.bin"),
        storage_dir.join(DEFAULT_SEAL_KEY_FILE),
    )
    .unwrap();
    storage_dir
}

/// Open the `RedbControllerStore` that both starts of a test share: the store of a stopped
/// `MatterServer` keeps `controller.redb` locked until the process exits (ticket 24).
fn open_shared_controller_store(storage_dir: &Path) -> Arc<dyn ControllerStore> {
    let redb_path = storage_dir.join("server-1-fff1").join("controller.redb");
    Arc::new(RedbControllerStore::open(redb_path).expect("open shared RedbControllerStore"))
}

// `NetworkInterfaces` of a Wi-Fi node as hex: MAC `02:c0:ff:ee:00:05`, IPv4 `192.168.1.10`, and
// IPv6 `fe80::c0:ffff:feee:5`.
const NETWORK_INTERFACE_MAC_HEX: &str = "02c0ffee0005";
const NETWORK_INTERFACE_IPV4_HEX: &str = "c0a8010a";
const NETWORK_INTERFACE_IPV6_HEX: &str = "fe8000000000000000c0fffffeee0005";

/// The `NetworkInterfaces` value as `/ws` serves it. Each octet string is padded standard base64,
/// checked with Python `base64.b64encode(bytes.fromhex(..))`: `02c0ffee0005` -> `AsD/7gAF`,
/// `c0a8010a` -> `wKgBCg==`, and `fe8000000000000000c0fffffeee0005` ->
/// `/oAAAAAAAAAAwP///u4ABQ==`.
fn served_network_interfaces() -> serde_json::Value {
    serde_json::json!([{
        "0": "wlan0",
        "1": true,
        "2": null,
        "3": null,
        "4": "AsD/7gAF",
        "5": ["wKgBCg=="],
        "6": ["/oAAAAAAAAAAwP///u4ABQ=="],
        "7": 1
    }])
}

async fn assert_serves_network_interfaces(server: &MatterServer, node_id: u64) {
    let client = MatterWsClient::connect(&server.ws_url().unwrap())
        .await
        .expect("connect MatterWsClient");
    let nodes = client.start_listening().await.expect("start_listening");
    let node = nodes
        .iter()
        .find(|node| node.node_id == node_id)
        .expect("node served by start_listening");
    assert_eq!(node.attributes["0/51/0"], served_network_interfaces());
}

#[tokio::test]
async fn e2e_legacy_migration_with_network_interfaces_attribute_starts_and_restarts() {
    let scratch = ScopedE2eDir::new("s8");
    let storage_dir = copy_golden_storage(scratch.path());

    // Node 5 of the golden Legacy Data Store already lists General Diagnostics (`51`) in its
    // Descriptor ServerList; give it the `NetworkInterfaces` value every real node has.
    let node_file = storage_dir.join("4558762474457838398.json");
    let mut legacy_nodes: serde_json::Value =
        serde_json::from_slice(&fs::read(&node_file).unwrap()).unwrap();
    legacy_nodes["nodes"]["5"]["attributes"]["0/51/0"] = serde_json::json!([{
        "0": "wlan0",
        "1": true,
        "2": null,
        "3": null,
        "4": format!("hex:{NETWORK_INTERFACE_MAC_HEX}"),
        "5": [format!("hex:{NETWORK_INTERFACE_IPV4_HEX}")],
        "6": [format!("hex:{NETWORK_INTERFACE_IPV6_HEX}")],
        "7": 1
    }]);
    fs::write(
        &node_file,
        serde_json::to_vec_pretty(&legacy_nodes).unwrap(),
    )
    .unwrap();

    let options = CliOptions::parse_from([
        "matter-server",
        "--storage-path",
        storage_dir.to_str().unwrap(),
        "--port",
        "0",
        "--listen-address",
        "127.0.0.1",
    ])
    .expect("parse CLI options");
    let store = open_shared_controller_store(&storage_dir);
    let vnet = Arc::new(VirtualFabricNetwork::new());

    let first = MatterServerBuilder::new(options.clone())
        .with_virtual_network(Arc::clone(&vnet))
        .with_controller_store(Arc::clone(&store))
        .start()
        .await
        .expect("first start migrates a Legacy Data Store holding 0/51/0");
    let migration = first.legacy_migration_report();
    assert!(migration.migrated);
    assert!(migration.imported_node_ids.contains(&5));
    assert_serves_network_interfaces(&first, 5).await;
    let snapshot = first.diagnostic_snapshot().await;
    snapshot.validate().expect("valid MatterServerSnapshot");
    let snapshot_node_ids: Vec<u64> = snapshot
        .controller
        .nodes
        .iter()
        .map(|node| node.node_id)
        .collect();
    assert_eq!(snapshot_node_ids, vec![5, 6]);
    first.stop().await.expect("stop first server");

    let second = MatterServerBuilder::new(options)
        .with_virtual_network(vnet)
        .with_controller_store(store)
        .start()
        .await
        .expect("restart on the migrated store holding 0/51/0");
    assert!(!second.legacy_migration_report().migrated);
    assert_serves_network_interfaces(&second, 5).await;
    second.stop().await.expect("stop second server");
}

#[tokio::test]
async fn e2e_live_network_interfaces_report_does_not_block_restart() {
    let scratch = ScopedE2eDir::new("s9");
    let storage_dir = scratch.path().join("storage");
    let options = CliOptions::parse_from([
        "matter-server",
        "--storage-path",
        storage_dir.to_str().unwrap(),
        "--port",
        "0",
        "--listen-address",
        "127.0.0.1",
    ])
    .expect("parse CLI options");
    let store = open_shared_controller_store(&storage_dir);

    let vnet = Arc::new(VirtualFabricNetwork::new());
    let passcode = Passcode::try_new(20_202_021).unwrap();
    let mut vdev = VirtualCommissionableDevice::new_with_valid_attestation(
        "MATTER-PLUG-51",
        3840,
        passcode,
        0xFFF1,
        0x8000,
    );
    vdev.ip_addresses = vec!["192.168.1.10:5540".parse::<SocketAddr>().unwrap()];
    let qr_code = OnboardingPayload::from_raw(passcode, Discriminator::try_long(3840).unwrap())
        .with_vendor_product(0xFFF1, 0x8000)
        .encode_qr()
        .unwrap();
    vnet.add_device(vdev);

    let first = MatterServerBuilder::new(options.clone())
        .with_virtual_network(Arc::clone(&vnet))
        .with_controller_store(Arc::clone(&store))
        .start()
        .await
        .expect("first start on a fresh storage path");
    let client = MatterWsClient::connect(&first.ws_url().unwrap())
        .await
        .expect("connect MatterWsClient");
    let commissioned = client
        .send_command(
            ApiCommand::CommissionWithCode,
            Some(serde_json::json!({"code": qr_code, "network_only": true})),
        )
        .await
        .expect("commission_with_code");
    let node_id = commissioned["node_id"].as_u64().unwrap();

    // Virtual devices serve no General Diagnostics, so apply the `0/51/0` report that a real
    // device's subscription delivers; the Attribute Cache persists Endpoint 0 values.
    let octets = |hex_str: &str| TlvValue::Octets(hex::decode(hex_str).unwrap());
    let octets_list = |hex_str: &str| TlvValue::List(vec![(None, octets(hex_str))]);
    let network_interfaces = TlvValue::List(vec![(
        None,
        TlvValue::Struct(vec![
            (0, TlvValue::Utf8("wlan0".to_string())),
            (1, TlvValue::Bool(true)),
            (2, TlvValue::Null),
            (3, TlvValue::Null),
            (4, octets(NETWORK_INTERFACE_MAC_HEX)),
            (5, octets_list(NETWORK_INTERFACE_IPV4_HEX)),
            (6, octets_list(NETWORK_INTERFACE_IPV6_HEX)),
            (7, TlvValue::Unsigned(1)),
        ]),
    )]);
    first
        .controller()
        .attribute_cache()
        .apply_attribute_report(
            node_id,
            DecodedAttrReport {
                endpoint_id: 0,
                cluster_id: 0x0033,
                attr_id: 0x0000,
                data_version: 9,
                value_tlv: OwnedTlv::from_tlv_value(&network_interfaces).unwrap(),
            },
            None,
        )
        .await
        .expect("apply 0/51/0 report");
    first.stop().await.expect("stop first server");

    let second = MatterServerBuilder::new(options)
        .with_virtual_network(vnet)
        .with_controller_store(store)
        .start()
        .await
        .expect("restart after a live 0/51/0 report");
    assert_serves_network_interfaces(&second, node_id).await;
    second.stop().await.expect("stop second server");
}

// ============================================================================
// 8. Thread Diagnostics OTBR REST Probe on `--thread-rest-probe-port`
// ============================================================================

const MOCK_OTBR_EXT_PAN_ID: [u8; 8] = [0xde, 0xad, 0xbe, 0xef, 0xca, 0xfe, 0xfe, 0xed];
const MOCK_OTBR_EXT_PAN_ID_HEX: &str = "deadbeefcafefeed";
const MOCK_OTBR_NODE_JSON: &str = r#"{"NetworkName":"OpenThread-Mock","ExtPanId":"deadbeefcafefeed","BaId":"00112233445566778899aabbccddeeff"}"#;
const MOCK_OTBR_DIAGNOSTICS_JSON: &str = r#"[{"extAddress":"aabbccddeeff0011","rloc16":1024,"mode":{"rxOnWhenIdle":true,"fullThreadDevice":true,"fullNetworkData":true},"vendorName":"OpenThread"}]"#;
const MOCK_OTBR_ACTIVE_DATASET_HEX: &str = "0E080000000000010000000300000F35060004001FFFE0";

/// Loopback mock OpenThread Border Router REST server that serves `GET /node`,
/// `GET /api/diagnostics`, and `GET /node/dataset/active`, and records each request line
/// (`"<method> <path>"`).
struct MockOtbrRestServer {
    port: u16,
    request_lines: Arc<std::sync::Mutex<Vec<String>>>,
    accept_task: tokio::task::JoinHandle<()>,
}

impl MockOtbrRestServer {
    async fn start() -> Self {
        let tcp_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind ephemeral mock OTBR REST port");
        let port = tcp_listener.local_addr().expect("local_addr").port();
        let request_lines = Arc::new(std::sync::Mutex::new(Vec::new()));
        let accept_task = tokio::spawn({
            let request_lines = Arc::clone(&request_lines);
            async move {
                while let Ok((stream, _)) = tcp_listener.accept().await {
                    tokio::spawn(serve_mock_otbr_rest_request(
                        stream,
                        Arc::clone(&request_lines),
                    ));
                }
            }
        });
        Self {
            port,
            request_lines,
            accept_task,
        }
    }

    fn request_lines(&self) -> Vec<String> {
        self.request_lines.lock().unwrap().clone()
    }
}

impl Drop for MockOtbrRestServer {
    fn drop(&mut self) {
        self.accept_task.abort();
    }
}

async fn serve_mock_otbr_rest_request(
    mut stream: TcpStream,
    request_lines: Arc<std::sync::Mutex<Vec<String>>>,
) {
    let mut head = Vec::new();
    let mut buf = [0u8; 1024];
    while !head.windows(4).any(|w| w == b"\r\n\r\n") {
        match stream.read(&mut buf).await {
            Ok(0) | Err(_) => return,
            Ok(n) => head.extend_from_slice(&buf[..n]),
        }
    }
    let head = String::from_utf8_lossy(&head);
    let mut request_line = head.split_whitespace();
    let method = request_line.next().unwrap_or_default().to_string();
    let path = request_line.next().unwrap_or_default().to_string();
    request_lines
        .lock()
        .unwrap()
        .push(format!("{method} {path}"));
    let (status, content_type, body) = match (method.as_str(), path.as_str()) {
        ("GET", "/node") => ("200 OK", "application/json", MOCK_OTBR_NODE_JSON),
        ("GET", "/api/diagnostics") => ("200 OK", "application/json", MOCK_OTBR_DIAGNOSTICS_JSON),
        ("GET", "/node/dataset/active") => ("200 OK", "text/plain", MOCK_OTBR_ACTIVE_DATASET_HEX),
        _ => ("404 Not Found", "application/json", "{}"),
    };
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(response.as_bytes()).await.ok();
}

#[tokio::test]
async fn e2e_thread_diagnostics_probe_otbr_rest_on_thread_rest_probe_port() {
    let mock_otbr = MockOtbrRestServer::start().await;
    assert_ne!(
        mock_otbr.port, 8081,
        "the mock OTBR REST server must not sit on the default probe port 8081"
    );

    let scratch = ScopedE2eDir::new("otbr");
    let storage_dir = scratch.path().join("storage");
    let probe_port = mock_otbr.port.to_string();
    let options = CliOptions::parse_from([
        "matter-server",
        "--storage-path",
        storage_dir.to_str().unwrap(),
        "--port",
        "0",
        "--listen-address",
        "127.0.0.1",
        "--thread-rest-probe-port",
        probe_port.as_str(),
    ])
    .expect("parse CLI options");

    // The registry keeps only the Border Router's IP (`127.0.0.1`), so the configured probe port
    // alone decides where the OTBR REST probe goes.
    let vnet = Arc::new(VirtualFabricNetwork::new());
    vnet.add_border_router(VirtualBorderRouter {
        instance_name: "OTBR-Loopback".to_string(),
        network_name: Some("OpenThread-Mock".to_string()),
        extended_pan_id: MOCK_OTBR_EXT_PAN_ID,
        extended_address: Some([0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF, 0x00, 0x11]),
        state_bitmap: 0x0001,
        addresses: vec!["127.0.0.1:49154".parse::<SocketAddr>().unwrap()],
    });

    let server = MatterServerBuilder::new(options)
        .with_virtual_network(vnet)
        .start()
        .await
        .expect("start MatterServer");
    let client = MatterWsClient::connect(&server.ws_url().unwrap())
        .await
        .expect("connect MatterWsClient");

    let border_routers = client
        .send_command(ApiCommand::GetThreadBorderRouters, None)
        .await
        .expect("get_thread_border_routers");
    let border_router = border_routers
        .as_array()
        .expect("Border Router list")
        .iter()
        .find(|br| br["extendedPanIdHex"] == "DEADBEEFCAFEFEED")
        .expect("virtual Thread Border Router ingested");
    assert_eq!(border_router["addresses"], serde_json::json!(["127.0.0.1"]));

    let batch = client
        .send_command(
            ApiCommand::GetThreadDiagnostics,
            Some(serde_json::json!({
                "ext_pan_id": MOCK_OTBR_EXT_PAN_ID_HEX,
                "force": true
            })),
        )
        .await
        .expect("get_thread_diagnostics");

    let request_lines = mock_otbr.request_lines();
    assert!(
        request_lines.iter().any(|line| line == "GET /node"),
        "the OTBR REST probe must reach --thread-rest-probe-port {}; mock requests: {request_lines:?}, batch: {batch}",
        mock_otbr.port
    );
    assert_eq!(batch["source"], "otbr-rest", "batch: {batch}");
    assert_eq!(batch["extPanIdHex"], "DEADBEEFCAFEFEED");
    assert!(batch.get("partialReason").is_none(), "batch: {batch}");
    assert_eq!(batch["nodes"].as_array().map(Vec::len), Some(1));

    server.stop().await.expect("stop MatterServer");
}

// ============================================================================
// 9. Current Controller Snapshot While `0/51/0` Is Cached: `diagnostic_snapshot()`,
//    the `SIGUSR2` Dump, and the Final Snapshot of `stop()`
// ============================================================================

/// Add a commissionable virtual device to `vnet` and return its QR code Onboarding Payload.
fn add_commissionable_device(
    vnet: &VirtualFabricNetwork,
    instance_name: &str,
    discriminator: u16,
    product_id: u16,
    ip_address: &str,
) -> String {
    let passcode = Passcode::try_new(20_202_021).unwrap();
    let mut vdev = VirtualCommissionableDevice::new_with_valid_attestation(
        instance_name,
        discriminator,
        passcode,
        0xFFF1,
        product_id,
    );
    vdev.ip_addresses = vec![ip_address.parse::<SocketAddr>().unwrap()];
    vnet.add_device(vdev);
    OnboardingPayload::from_raw(passcode, Discriminator::try_long(discriminator).unwrap())
        .with_vendor_product(0xFFF1, product_id)
        .encode_qr()
        .unwrap()
}

async fn commission_with_code(client: &MatterWsClient, qr_code: &str) -> u64 {
    let commissioned = client
        .send_command(
            ApiCommand::CommissionWithCode,
            Some(serde_json::json!({"code": qr_code, "network_only": true})),
        )
        .await
        .expect("commission_with_code");
    commissioned["node_id"].as_u64().unwrap()
}

/// Validate `snapshot` and return the Node IDs of its `controller` part.
fn controller_node_ids(snapshot: &MatterServerSnapshot) -> Vec<u64> {
    snapshot.validate().expect("valid MatterServerSnapshot");
    snapshot
        .controller
        .nodes
        .iter()
        .map(|node| node.node_id)
        .collect()
}

/// Give node 5 of the golden Legacy Data Store in `storage_dir` the `NetworkInterfaces` value of
/// section 7, with its octet strings as `"hex:<hex>"`.
fn add_legacy_network_interfaces_to_node_5(storage_dir: &Path) {
    let node_file = storage_dir.join("4558762474457838398.json");
    let mut legacy_nodes: serde_json::Value =
        serde_json::from_slice(&fs::read(&node_file).unwrap()).unwrap();
    legacy_nodes["nodes"]["5"]["attributes"]["0/51/0"] = serde_json::json!([{
        "0": "wlan0",
        "1": true,
        "2": null,
        "3": null,
        "4": format!("hex:{NETWORK_INTERFACE_MAC_HEX}"),
        "5": [format!("hex:{NETWORK_INTERFACE_IPV4_HEX}")],
        "6": [format!("hex:{NETWORK_INTERFACE_IPV6_HEX}")],
        "7": 1
    }]);
    fs::write(
        &node_file,
        serde_json::to_vec_pretty(&legacy_nodes).unwrap(),
    )
    .unwrap();
}

/// The `0/51/0` report of section 7's `NetworkInterfaces` value that a real device's subscription
/// delivers (virtual devices serve no General Diagnostics).
fn network_interfaces_report() -> DecodedAttrReport {
    let octets = |hex_str: &str| TlvValue::Octets(hex::decode(hex_str).unwrap());
    let octets_list = |hex_str: &str| TlvValue::List(vec![(None, octets(hex_str))]);
    let network_interfaces = TlvValue::List(vec![(
        None,
        TlvValue::Struct(vec![
            (0, TlvValue::Utf8("wlan0".to_string())),
            (1, TlvValue::Bool(true)),
            (2, TlvValue::Null),
            (3, TlvValue::Null),
            (4, octets(NETWORK_INTERFACE_MAC_HEX)),
            (5, octets_list(NETWORK_INTERFACE_IPV4_HEX)),
            (6, octets_list(NETWORK_INTERFACE_IPV6_HEX)),
            (7, TlvValue::Unsigned(1)),
        ]),
    )]);
    DecodedAttrReport {
        endpoint_id: 0,
        cluster_id: 0x0033,
        attr_id: 0x0000,
        data_version: 9,
        value_tlv: OwnedTlv::from_tlv_value(&network_interfaces).unwrap(),
    }
}

#[tokio::test]
async fn e2e_diagnostic_snapshot_and_stop_stay_current_with_migrated_network_interfaces() {
    let scratch = ScopedE2eDir::new("s10");
    let storage_dir = copy_golden_storage(scratch.path());
    add_legacy_network_interfaces_to_node_5(&storage_dir);

    let options = CliOptions::parse_from([
        "matter-server",
        "--storage-path",
        storage_dir.to_str().unwrap(),
        "--port",
        "0",
        "--listen-address",
        "127.0.0.1",
    ])
    .expect("parse CLI options");
    let vnet = Arc::new(VirtualFabricNetwork::new());
    let first_qr_code =
        add_commissionable_device(&vnet, "MATTER-PLUG-16", 3840, 0x8000, "192.168.50.16:5540");
    let second_qr_code =
        add_commissionable_device(&vnet, "MATTER-PLUG-17", 2600, 0x8001, "192.168.50.17:5540");
    // The 600 s debounce leaves every node addition to the Legacy Data Store for `stop()` to flush.
    let server = MatterServerBuilder::new(options)
        .with_virtual_network(vnet)
        .with_legacy_debounce_delay(Duration::from_secs(600))
        .start()
        .await
        .expect("start on a migrated Legacy Data Store holding 0/51/0");
    assert_eq!(
        controller_node_ids(&server.diagnostic_snapshot().await),
        vec![5, 6]
    );

    let client = MatterWsClient::connect(&server.ws_url().unwrap())
        .await
        .expect("connect MatterWsClient");
    let first_node_id = commission_with_code(&client, &first_qr_code).await;
    assert_eq!(
        controller_node_ids(&server.diagnostic_snapshot().await),
        vec![5, 6, first_node_id]
    );
    assert_eq!(
        controller_node_ids(&server.log_diagnostic_dump().await),
        vec![5, 6, first_node_id]
    );

    // Only the final snapshot that `stop()` captures can list a node commissioned after the last
    // `diagnostic_snapshot()` call: once the Exchange Actor is shut down, no snapshot succeeds.
    let second_node_id = commission_with_code(&client, &second_qr_code).await;
    server.stop().await.expect("stop server");
    assert_eq!(
        controller_node_ids(&server.diagnostic_snapshot().await),
        vec![5, 6, first_node_id, second_node_id]
    );

    let writer = server
        .legacy_data_writer()
        .expect("LegacyDataWriter attached");
    let synced_legacy: LegacyServerFile =
        serde_json::from_slice(&fs::read(writer.main_file_path()).unwrap()).unwrap();
    let mut synced_node_ids: Vec<u64> = synced_legacy
        .nodes
        .keys()
        .map(|node_id| node_id.parse().unwrap())
        .collect();
    synced_node_ids.sort_unstable();
    assert_eq!(synced_node_ids, vec![5, 6, first_node_id, second_node_id]);
}

#[tokio::test]
async fn e2e_diagnostic_snapshot_stays_current_after_live_network_interfaces_report() {
    let scratch = ScopedE2eDir::new("s11");
    let storage_dir = scratch.path().join("storage");
    let options = CliOptions::parse_from([
        "matter-server",
        "--storage-path",
        storage_dir.to_str().unwrap(),
        "--port",
        "0",
        "--listen-address",
        "127.0.0.1",
    ])
    .expect("parse CLI options");
    let vnet = Arc::new(VirtualFabricNetwork::new());
    let first_qr_code =
        add_commissionable_device(&vnet, "MATTER-PLUG-01", 3840, 0x8000, "192.168.51.1:5540");
    let second_qr_code =
        add_commissionable_device(&vnet, "MATTER-PLUG-02", 2600, 0x8001, "192.168.51.2:5540");
    let server = MatterServerBuilder::new(options)
        .with_virtual_network(vnet)
        .start()
        .await
        .expect("start on a fresh storage path");
    let client = MatterWsClient::connect(&server.ws_url().unwrap())
        .await
        .expect("connect MatterWsClient");
    let first_node_id = commission_with_code(&client, &first_qr_code).await;
    assert_eq!(
        controller_node_ids(&server.diagnostic_snapshot().await),
        vec![first_node_id]
    );

    server
        .controller()
        .attribute_cache()
        .apply_attribute_report(first_node_id, network_interfaces_report(), None)
        .await
        .expect("apply 0/51/0 report");
    let second_node_id = commission_with_code(&client, &second_qr_code).await;
    assert_eq!(
        controller_node_ids(&server.diagnostic_snapshot().await),
        vec![first_node_id, second_node_id]
    );
    server.stop().await.expect("stop server");
}
