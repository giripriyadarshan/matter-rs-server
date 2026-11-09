#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use tokio::sync::mpsc;

use rs_matter_controller::btp::{
    BleAdvertisement, BleCentral, BtpCentralConfig, BtpCentralTransport,
};
use rs_matter_controller::domain::{Discriminator, Passcode};
use rs_matter_controller::error::BleError;
use rs_matter_controller::rs_matter::ota::{OtaDigestType, OtaImageHeader};
use rs_matter_controller::rs_matter::transport::network::{
    Address, BtAddr, NetworkReceive, NetworkSend,
};
use rs_matter_controller::store::{
    ControllerStore, FsOtaBlobStore, MemoryControllerStore, MemoryOtaBlobStore, OtaBlobStore,
    compute_ota_digest,
};
use rs_matter_controller::virtual_net::{VirtualCommissionableDevice, VirtualFabricNetwork};

use rs_matter_ws_controller::ble_proxy::{
    BinaryFrameOpcode, BleBtpFrame, BleHelloMessage, BleProxyConfig, BleProxyErrorCode,
    BleProxyHandler, BleProxyHubSnapshot, BleStartScanArgs, BleWsOutboundFrame,
    CANONICAL_MATTER_C1_UUID, CANONICAL_MATTER_C2_UUID, CANONICAL_MATTER_C3_SPEC_UUID,
    CANONICAL_MATTER_C3_UUID, CANONICAL_MATTER_SERVICE_UUID, CLOSE_CODE_EXPECTED_HELLO,
    CLOSE_CODE_HANDSHAKE_TIMEOUT, CLOSE_CODE_UNSUPPORTED_VERSION, COMMAND_TIMEOUT,
    HANDSHAKE_TIMEOUT, LIVENESS_TIMEOUT, OWNER_MAX_AGE, PING_INTERVAL, SCAN_CONNECT_WAIT,
    format_bt_addr, is_matter_c1_uuid, is_matter_c2_uuid, is_matter_c3_uuid,
    is_matter_service_uuid, parse_bt_addr, to_canonical_uuid,
};
use rs_matter_ws_controller::ota_upload::{
    MatterSoftwareVersion, OTA_UPLOAD_ERROR_CODE, OtaUploadConfig, OtaUploadError,
    OtaUploadRegistry, OtaUploadRegistrySnapshot, OtaUploadTicket, normalize_peer_ip,
};

static NEXT_TEST_DIR_ID: AtomicU64 = AtomicU64::new(1);

struct ScopedTestDir {
    path: PathBuf,
}

impl ScopedTestDir {
    fn new(prefix: &str) -> Self {
        let id = NEXT_TEST_DIR_ID.fetch_add(1, Ordering::SeqCst);
        let pid = std::process::id();
        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let workspace_root = manifest_dir
            .parent()
            .and_then(Path::parent)
            .expect("workspace root");
        let path = workspace_root
            .join("target")
            .join("test-ota-upload-staging")
            .join(format!("{prefix}-{pid}-{id}"));
        if path.exists() {
            fs::remove_dir_all(&path).ok();
        }
        fs::create_dir_all(&path).expect("create test staging dir");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for ScopedTestDir {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.path).ok();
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

async fn recv_next_json(rx: &mut mpsc::UnboundedReceiver<BleWsOutboundFrame>) -> serde_json::Value {
    loop {
        let frame = tokio::time::timeout(Duration::from_secs(5), rx.recv())
            .await
            .expect("timed out waiting for outbound WS frame")
            .expect("outbound WS channel closed");
        if let BleWsOutboundFrame::Text(text) = frame {
            return serde_json::from_str(&text).expect("valid outbound JSON frame");
        }
    }
}

#[tokio::test]
async fn ble_proxy_handshake_timeout_4001_non_hello_4002_and_version_mismatch_4003() {
    assert_eq!(HANDSHAKE_TIMEOUT, Duration::from_secs(10));
    assert_eq!(PING_INTERVAL, Duration::from_secs(15));
    assert_eq!(LIVENESS_TIMEOUT, Duration::from_secs(45));
    assert_eq!(SCAN_CONNECT_WAIT, Duration::from_secs(30));
    assert_eq!(COMMAND_TIMEOUT, Duration::from_secs(60));
    assert_eq!(OWNER_MAX_AGE, Duration::from_secs(15 * 60));

    let handler = BleProxyHandler::with_config(BleProxyConfig {
        handshake_timeout: Duration::from_millis(60),
        ..BleProxyConfig::default()
    });

    // 1. Handshake timeout (4001 "Handshake timeout").
    // Also verify pre-handshake non-JSON text and binary frames are ignored.
    let (conn1, mut out1) = handler.register_connection();
    assert_eq!(conn1.id(), "ble0");
    conn1.handle_text("not-json-at-all").await;
    conn1.handle_binary(&[0x02, 0x00, 0x01, 0xAA]).await;
    assert!(!conn1.is_closed());

    let close_frame = tokio::time::timeout(Duration::from_secs(2), out1.recv())
        .await
        .expect("handshake timeout fired")
        .expect("expected 4001 close frame");
    assert_eq!(
        close_frame,
        BleWsOutboundFrame::Close {
            code: CLOSE_CODE_HANDSHAKE_TIMEOUT,
            reason: "Handshake timeout".to_string(),
        }
    );
    assert!(conn1.is_closed());
    assert_eq!(handler.diagnostic_snapshot().handshake_timeouts, 1);

    // 2. First JSON message is not "hello" -> 4002 "Expected hello message".
    let (conn2, mut out2) = handler.register_connection();
    assert_eq!(conn2.id(), "ble1");
    conn2
        .handle_text(r#"{"type":"start_scan","version":1}"#)
        .await;
    let close_frame2 = out2.recv().await.expect("expected 4002 close frame");
    assert_eq!(
        close_frame2,
        BleWsOutboundFrame::Close {
            code: CLOSE_CODE_EXPECTED_HELLO,
            reason: "Expected hello message".to_string(),
        }
    );
    assert!(conn2.is_closed());

    // 3. Unsupported protocol version -> hello_response error + 4003 "Unsupported protocol version".
    let (conn3, mut out3) = handler.register_connection();
    assert_eq!(conn3.id(), "ble2");
    conn3.handle_text(r#"{"type":"hello","version":2}"#).await;

    let err_hello_resp = recv_next_json(&mut out3).await;
    assert_eq!(err_hello_resp["type"], "hello_response");
    assert_eq!(err_hello_resp["version"], 1);
    assert_eq!(err_hello_resp["error"], "unsupported_version");
    assert_eq!(
        err_hello_resp["message"],
        "Server supports protocol version 1, client sent version 2"
    );

    let close_frame3 = out3.recv().await.expect("expected 4003 close frame");
    assert_eq!(
        close_frame3,
        BleWsOutboundFrame::Close {
            code: CLOSE_CODE_UNSUPPORTED_VERSION,
            reason: "Unsupported protocol version".to_string(),
        }
    );
    assert!(conn3.is_closed());
}

#[tokio::test]
async fn ble_proxy_15s_ping_and_45s_liveness_timeout() {
    let handler = BleProxyHandler::with_config(BleProxyConfig {
        ping_interval: Duration::from_millis(35),
        liveness_timeout: Duration::from_millis(90),
        ..BleProxyConfig::default()
    });
    let (conn, mut out) = handler.register_connection();

    conn.handle_text(r#"{"type":"hello","version":1}"#).await;
    let hello_resp = recv_next_json(&mut out).await;
    assert_eq!(hello_resp["type"], "hello_response");
    assert_eq!(hello_resp["version"], 1);
    assert!(conn.is_connected());

    // First ping arrives; client replies with Pong to refresh last_seen.
    let first_ping = tokio::time::timeout(Duration::from_secs(2), out.recv())
        .await
        .expect("first ping")
        .expect("ping frame");
    assert_eq!(first_ping, BleWsOutboundFrame::Ping(Vec::new()));
    conn.handle_pong();

    // Remain silent until liveness timeout triggers Terminate.
    let mut saw_terminate = false;
    for _ in 0..8 {
        if let Ok(Some(frame)) = tokio::time::timeout(Duration::from_secs(2), out.recv()).await {
            if frame == BleWsOutboundFrame::Terminate {
                saw_terminate = true;
                break;
            }
        }
    }
    assert!(saw_terminate, "expected Terminate frame on liveness drop");
    assert!(conn.is_closed());
    assert!(!handler.is_connected());
    assert_eq!(handler.diagnostic_snapshot().liveness_drops, 1);
}

#[tokio::test]
async fn ble_proxy_pre_scan_30s_wait_and_multi_client_broadcast_ownership_failover() {
    let handler = BleProxyHandler::with_config(BleProxyConfig {
        scan_connect_wait: Duration::from_millis(80),
        owner_max_age: Duration::from_millis(120),
        ..BleProxyConfig::default()
    });
    let proxy = handler.proxy();

    // 1. When no proxy connects within scan_connect_wait, scan() returns AdapterUnavailable.
    let err = proxy
        .scan(None, Duration::from_millis(50))
        .await
        .expect_err("expected scan timeout when no proxy connects");
    assert!(matches!(err, BleError::AdapterUnavailable(_)));

    // 2. Start another scan while no proxy is connected, then connect Proxy A during the wait window.
    let handler = BleProxyHandler::with_config(BleProxyConfig {
        scan_connect_wait: Duration::from_secs(5),
        owner_max_age: Duration::from_millis(80),
        ..BleProxyConfig::default()
    });
    let proxy2 = handler.proxy();
    let handler_for_client = handler.clone();
    let scan_task = tokio::spawn(async move {
        proxy2
            .scan(
                Some(Discriminator::try_long(0x0F00).expect("valid discriminator")),
                Duration::from_secs(5),
            )
            .await
    });

    tokio::time::sleep(Duration::from_millis(25)).await;

    let (conn_a, mut out_a) = handler_for_client.register_connection();
    conn_a.handle_text(r#"{"type":"hello","version":1}"#).await;
    let hello_a = recv_next_json(&mut out_a).await;
    assert_eq!(hello_a["type"], "hello_response");

    // Proxy A receives start_scan `{ service_uuids: ["fff6"], allow_duplicates: false }`.
    let start_scan_cmd = recv_next_json(&mut out_a).await;
    assert_eq!(start_scan_cmd["command"], "start_scan");
    assert_eq!(
        start_scan_cmd["args"],
        serde_json::json!({
            "service_uuids": ["fff6"],
            "allow_duplicates": false,
        })
    );
    let cmd_id = start_scan_cmd["id"].as_u64().expect("id");
    conn_a
        .handle_text(&format!(
            r#"{{"id":{cmd_id},"success":true,"result":{{}}}}"#
        ))
        .await;

    // Late-joining Proxy B connects while scan is active and immediately receives start_scan.
    let (conn_b, mut out_b) = handler.register_connection();
    conn_b.handle_text(r#"{"type":"hello","version":1}"#).await;
    let hello_b = recv_next_json(&mut out_b).await;
    assert_eq!(hello_b["type"], "hello_response");
    let start_scan_b = recv_next_json(&mut out_b).await;
    assert_eq!(start_scan_b["command"], "start_scan");
    let cmd_id_b = start_scan_b["id"].as_u64().expect("id");
    conn_b
        .handle_text(&format!(
            r#"{{"id":{cmd_id_b},"success":false,"error":"already_scanning","message":"Already scanning"}}"#
        ))
        .await;

    // Non-connectable and invalid service_data advertisements must be ignored.
    let valid_adv = BleAdvertisement {
        bt_addr: BtAddr([0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0x01]),
        discriminator: 0x0F00,
        vendor_id: 0xFFF1,
        product_id: 0x8001,
        additional_data_flag: true,
        extended_announcement: false,
        rssi: Some(-48),
    };
    let valid_sd_b64 = BASE64.encode(valid_adv.to_service_data());

    conn_a
        .handle_text(
            &serde_json::to_string(&serde_json::json!({
                "event": "device_discovered",
                "data": {
                    "address": "AA:BB:CC:DD:EE:99",
                    "connectable": false,
                    "service_data": { "fff6": valid_sd_b64 }
                }
            }))
            .expect("json"),
        )
        .await;
    assert!(handler.get_owner("AA:BB:CC:DD:EE:99").is_none());

    // Proxy A reports peripheral first -> becomes owner; Proxy B reports same peripheral -> joins seers.
    let discovery_event = serde_json::to_string(&serde_json::json!({
        "event": "device_discovered",
        "data": {
            "address": "aa:bb:cc:dd:ee:01",
            "name": "MatterBulb",
            "rssi": -48,
            "connectable": true,
            "service_data": { "0000fff6-0000-1000-8000-00805f9b34fb": valid_sd_b64 }
        }
    }))
    .expect("json");
    conn_a.handle_text(&discovery_event).await;
    conn_b.handle_text(&discovery_event).await;

    // Answer stop_scan on both proxies when scan finishes.
    tokio::spawn({
        let conn_a = Arc::clone(&conn_a);
        let conn_b = Arc::clone(&conn_b);
        async move {
            let stop_a = recv_next_json(&mut out_a).await;
            assert_eq!(stop_a["command"], "stop_scan");
            assert!(stop_a.get("args").is_none());
            let stop_id_a = stop_a["id"].as_u64().expect("id");
            conn_a
                .handle_text(&format!(
                    r#"{{"id":{stop_id_a},"success":true,"result":{{}}}}"#
                ))
                .await;

            let stop_b = recv_next_json(&mut out_b).await;
            assert_eq!(stop_b["command"], "stop_scan");
            let stop_id_b = stop_b["id"].as_u64().expect("id");
            conn_b
                .handle_text(&format!(
                    r#"{{"id":{stop_id_b},"success":false,"error":"not_scanning","message":"Not scanning"}}"#
                ))
                .await;
        }
    });

    let found_ads = scan_task.await.expect("join").expect("scan succeeded");
    assert_eq!(found_ads.len(), 1);
    assert_eq!(found_ads[0], valid_adv);

    // Verify Proxy A owns AA:BB:CC:DD:EE:01 and both proxies are in seers.
    let owner_before = handler
        .get_owner("AA:BB:CC:DD:EE:01")
        .expect("owner present");
    assert_eq!(owner_before.id(), conn_a.id());

    let snap_before = handler.diagnostic_snapshot();
    assert_eq!(snap_before.connected_proxy_count, 2);
    assert_eq!(snap_before.owned_peripherals_count, 1);
    assert_eq!(snap_before.peripheral_owners[0].owner, conn_a.id());
    assert_eq!(snap_before.peripheral_owners[0].seers.len(), 2);

    // Disconnect Proxy A -> ownership automatically fails over to Proxy B.
    conn_a.handle_disconnect().await;
    let owner_after = handler
        .get_owner("AA:BB:CC:DD:EE:01")
        .expect("failover owner present");
    assert_eq!(owner_after.id(), conn_b.id());

    let snap_after = handler.diagnostic_snapshot();
    assert_eq!(snap_after.connected_proxy_count, 1);
    assert_eq!(snap_after.failover_count, 1);
    assert_eq!(snap_after.peripheral_owners[0].owner, conn_b.id());

    // Wait past `owner_max_age` (80ms) after scan stopped -> stale owner is purged.
    tokio::time::sleep(Duration::from_millis(100)).await;
    handler.forget_unreported_owners();
    assert!(handler.get_owner("AA:BB:CC:DD:EE:01").is_none());
}

#[tokio::test]
async fn ble_proxy_full_btp_commissioning_and_gatt_simulation_over_websocket_ble_proxy() {
    let vnet = Arc::new(VirtualFabricNetwork::new());
    let bt_addr = BtAddr([0x11, 0x22, 0x33, 0x44, 0x55, 0x66]);
    let passcode = Passcode::try_new(20_202_021).expect("valid passcode");
    let vdev = VirtualCommissionableDevice::new_with_valid_attestation(
        "BLE-Matter-Lock",
        0x0A12,
        passcode,
        0xFFF1,
        0x8002,
    )
    .with_ble_address(bt_addr, Some(-40), 247);
    vnet.add_device(vdev.clone());

    let handler = BleProxyHandler::new();
    let ws_ble_proxy = Arc::new(handler.proxy());

    let (proxy_conn, mut outbound_rx) = handler.register_connection();
    proxy_conn
        .handle_text(r#"{"type":"hello","version":1}"#)
        .await;
    let hello_resp = recv_next_json(&mut outbound_rx).await;
    assert_eq!(hello_resp["type"], "hello_response");

    // Seed the discovered peripheral (with additional_data_flag = true so C3 read is exercised).
    let adv = BleAdvertisement {
        bt_addr,
        discriminator: 0x0A12,
        vendor_id: 0xFFF1,
        product_id: 0x8002,
        additional_data_flag: true,
        extended_announcement: false,
        rssi: Some(-40),
    };
    let sd_b64 = BASE64.encode(adv.to_service_data());
    proxy_conn
        .handle_text(
            &serde_json::to_string(&serde_json::json!({
                "event": "device_discovered",
                "data": {
                    "address": format_bt_addr(bt_addr),
                    "name": "BLE-Matter-Lock",
                    "rssi": -40,
                    "connectable": true,
                    "service_data": { "fff6": sd_b64 }
                }
            }))
            .expect("json"),
        )
        .await;

    // Spawn a simulated remote `/ble` proxy bridging JSON GATT commands and 3-byte binary frames
    // to the VirtualCommissionableDevice on `VirtualFabricNetwork`.
    let vnet_for_proxy = Arc::clone(&vnet);
    let proxy_conn_worker = Arc::clone(&proxy_conn);
    let proxy_simulator = tokio::spawn(async move {
        let mut virtual_gatt = None;
        let mut virtual_c2_rx: Option<mpsc::Receiver<Vec<u8>>> = None;
        let connection_handle: u16 = 7;

        loop {
            tokio::select! {
                maybe_out = outbound_rx.recv() => {
                    let Some(frame) = maybe_out else {
                        break;
                    };
                    match frame {
                        BleWsOutboundFrame::Text(text) => {
                            let cmd: serde_json::Value = serde_json::from_str(&text).expect("json");
                            let Some(cmd_name) = cmd.get("command").and_then(serde_json::Value::as_str) else {
                                continue;
                            };
                            let cmd_id = cmd["id"].as_u64().expect("cmd id");
                            match cmd_name {
                                "connect" => {
                                    let gatt = vnet_for_proxy.connect(bt_addr).await.expect("virtual gatt connect");
                                    let mtu = gatt.att_mtu();
                                    virtual_gatt = Some(gatt);
                                    proxy_conn_worker
                                        .handle_text(&serde_json::to_string(&serde_json::json!({
                                            "id": cmd_id,
                                            "success": true,
                                            "result": {
                                                "connection_handle": connection_handle,
                                                "mtu": mtu
                                            }
                                        })).expect("json"))
                                        .await;
                                }
                                "discover_services" => {
                                    proxy_conn_worker
                                        .handle_text(&serde_json::to_string(&serde_json::json!({
                                            "id": cmd_id,
                                            "success": true,
                                            "result": {
                                                "services": [
                                                    { "uuid": "fff6" }
                                                ]
                                            }
                                        })).expect("json"))
                                        .await;
                                }
                                "discover_characteristics" => {
                                    // Return compact 32-hex UUIDs (noble style) to verify format preservation
                                    proxy_conn_worker
                                        .handle_text(&serde_json::to_string(&serde_json::json!({
                                            "id": cmd_id,
                                            "success": true,
                                            "result": {
                                                "characteristics": [
                                                    {
                                                        "uuid": "18ee2ef5263d4559959f4f9c429f9d11",
                                                        "properties": ["write"]
                                                    },
                                                    {
                                                        "uuid": "18ee2ef5263d4559959f4f9c429f9d12",
                                                        "properties": ["indicate", "notify"]
                                                    },
                                                    {
                                                        "uuid": "18ee2ef5263d4559959f4f9c429f9d13",
                                                        "properties": ["read"]
                                                    }
                                                ]
                                            }
                                        })).expect("json"))
                                        .await;
                                }
                                "read_characteristic" => {
                                    // Deliver C3 payload via 3-byte binary frame 0x03 (`ReadResponse`)
                                    let c3_frame = BleBtpFrame::try_new(
                                        BinaryFrameOpcode::ReadResponse,
                                        connection_handle,
                                        vec![0x15, 0x30, 0x00, 0x04, 0x01, 0x02, 0x03, 0x04, 0x18],
                                    ).expect("c3 frame");
                                    proxy_conn_worker.handle_binary(&c3_frame.encode()).await;
                                    proxy_conn_worker
                                        .handle_text(&serde_json::to_string(&serde_json::json!({
                                            "id": cmd_id,
                                            "success": true,
                                            "result": {}
                                        })).expect("json"))
                                        .await;
                                }
                                "write_and_subscribe" => {
                                    let args = &cmd["args"];
                                    assert_eq!(args["write_uuid"], "18ee2ef5263d4559959f4f9c429f9d11");
                                    assert_eq!(args["subscribe_uuid"], "18ee2ef5263d4559959f4f9c429f9d12");
                                    assert_eq!(args["write_response"], true);
                                    let write_b64 = args["write_value"].as_str().expect("write_value");
                                    let write_bytes = BASE64.decode(write_b64.as_bytes()).expect("base64");

                                    let gatt = virtual_gatt.as_ref().expect("gatt");
                                    let mut c2_rx = gatt.subscribe_c2().await.expect("subscribe c2");
                                    gatt.write_c1(&write_bytes).await.expect("write c1 handshake");

                                    // Receive the 6-byte BTP handshake response from the virtual peripheral
                                    // and deliver it via binary 0x02 BEFORE replying to write_and_subscribe
                                    // to verify the pre-registered handshake observer!
                                    let hs_resp = c2_rx.recv().await.expect("btp handshake response");
                                    let notif_frame = BleBtpFrame::try_new(
                                        BinaryFrameOpcode::Notification,
                                        connection_handle,
                                        hs_resp,
                                    ).expect("notif frame");
                                    proxy_conn_worker.handle_binary(&notif_frame.encode()).await;
                                    virtual_c2_rx = Some(c2_rx);

                                    proxy_conn_worker
                                        .handle_text(&serde_json::to_string(&serde_json::json!({
                                            "id": cmd_id,
                                            "success": true,
                                            "result": {}
                                        })).expect("json"))
                                        .await;
                                }
                                "disconnect" => {
                                    if let Some(gatt) = virtual_gatt.take() {
                                        gatt.disconnect().await.ok();
                                    }
                                    proxy_conn_worker
                                        .handle_text(&serde_json::to_string(&serde_json::json!({
                                            "id": cmd_id,
                                            "success": true,
                                            "result": {}
                                        })).expect("json"))
                                        .await;
                                    break;
                                }
                                _ => {}
                            }
                        }
                        BleWsOutboundFrame::Binary(raw) => {
                            let parsed = BleBtpFrame::decode(&raw).expect("valid 0x01 binary frame");
                            assert_eq!(parsed.opcode(), BinaryFrameOpcode::WriteData);
                            assert_eq!(parsed.connection_handle(), connection_handle);
                            if let Some(ref gatt) = virtual_gatt {
                                gatt.write_c1(parsed.payload()).await.expect("forward C1 BTP segment");
                            }
                        }
                        _ => {}
                    }
                }
                Some(c2_payload) = async {
                    match virtual_c2_rx.as_mut() {
                        Some(rx) => rx.recv().await,
                        None => std::future::pending().await,
                    }
                } => {
                    let notif = BleBtpFrame::try_new(
                        BinaryFrameOpcode::Notification,
                        connection_handle,
                        c2_payload,
                    ).expect("c2 notification frame");
                    proxy_conn_worker.handle_binary(&notif.encode()).await;
                }
            }
        }
    });

    // Drive `BtpCentralTransport` over `WebSocketBleProxy` (`impl BleCentral`).
    let mut btp_transport = BtpCentralTransport::new(
        Arc::clone(&ws_ble_proxy) as Arc<dyn BleCentral>,
        BtpCentralConfig::default(),
    );
    btp_transport
        .connect_session(bt_addr)
        .await
        .expect("BTP v4 handshake over WebSocketBleProxy succeeded");

    assert!(vdev.state_snapshot().btp_handshake_completed);
    assert_eq!(handler.diagnostic_snapshot().active_btp_connections, 1);

    // Send a Commissioning SDU over BTP and receive the peripheral's response SDU.
    let sdu_payload = vec![0xA5u8; 128];
    btp_transport
        .send_to(&sdu_payload, Address::Btp(bt_addr))
        .await
        .expect("send BTP SDU over 0x01 binary frames");

    let mut recv_buf = [0u8; 128];
    let (n, from_addr) = btp_transport
        .recv_from(&mut recv_buf)
        .await
        .expect("receive BTP response SDU over 0x02 binary frames");
    assert_eq!(from_addr, Address::Btp(bt_addr));
    assert_eq!(&recv_buf[..n], &[0x4F, 0x4B]);
    assert_eq!(vdev.state_snapshot().btp_sdus_received, 1);

    btp_transport
        .close_connection(bt_addr)
        .await
        .expect("clean BTP disconnect");
    proxy_simulator.await.expect("simulator joined");
    assert_eq!(handler.diagnostic_snapshot().active_btp_connections, 0);
}

#[test]
fn ble_proxy_uuid_normalization_and_constrained_serde_models() {
    assert!(is_matter_service_uuid("fff6"));
    assert!(is_matter_service_uuid("0xFFF6"));
    assert!(is_matter_service_uuid(
        "0000fff6-0000-1000-8000-00805f9b34fb"
    ));
    assert!(is_matter_service_uuid("0000FFF600001000800000805F9B34FB"));
    assert_eq!(to_canonical_uuid("fff6"), CANONICAL_MATTER_SERVICE_UUID);

    assert!(is_matter_c1_uuid("18ee2ef5263d4559959f4f9c429f9d11"));
    assert_eq!(
        to_canonical_uuid("18ee2ef5263d4559959f4f9c429f9d11"),
        CANONICAL_MATTER_C1_UUID
    );
    assert!(is_matter_c2_uuid(CANONICAL_MATTER_C2_UUID));
    assert!(is_matter_c3_uuid(CANONICAL_MATTER_C3_UUID));
    assert!(is_matter_c3_uuid(CANONICAL_MATTER_C3_SPEC_UUID));

    let addr = parse_bt_addr("aa:bb:cc:dd:ee:ff").expect("parse colon MAC");
    assert_eq!(format_bt_addr(addr), "AA:BB:CC:DD:EE:FF");

    // BleHelloMessage rejects unknown fields and invalid versions.
    assert!(
        serde_json::from_str::<BleHelloMessage>(r#"{"type":"hello","version":1,"extra":true}"#)
            .is_err()
    );
    assert!(serde_json::from_str::<BleHelloMessage>(r#"{"type":"hello","version":2}"#).is_err());
    let valid_hello: BleHelloMessage =
        serde_json::from_str(r#"{"type":"hello","version":1}"#).expect("valid hello");
    assert_eq!(valid_hello.version(), 1);

    // BleBtpFrame rejects frames < 3 bytes, empty payloads, or invalid opcodes.
    assert!(BleBtpFrame::decode(&[0x01, 0x00]).is_err());
    assert!(BleBtpFrame::decode(&[0x01, 0x00, 0x01]).is_err());
    assert!(BleBtpFrame::decode(&[0x99, 0x00, 0x01, 0xFF]).is_err());

    let frame = BleBtpFrame::decode(&[0x02, 0x01, 0x02, 0x65, 0x6C]).expect("valid BTP frame");
    assert_eq!(frame.opcode(), BinaryFrameOpcode::Notification);
    assert_eq!(frame.connection_handle(), 0x0102);
    assert_eq!(frame.payload(), &[0x65, 0x6C]);
    assert_eq!(frame.encode(), vec![0x02, 0x01, 0x02, 0x65, 0x6C]);

    assert_eq!(
        BleProxyErrorCode::from_wire("notify_not_supported"),
        BleProxyErrorCode::NotifyNotSupported
    );
    assert_eq!(
        BleStartScanArgs::default(),
        BleStartScanArgs {
            service_uuids: vec!["fff6".to_string()],
            allow_duplicates: false,
        }
    );

    // BleProxyHubSnapshot rejects unknown fields and invalid counts.
    assert!(serde_json::from_str::<BleProxyHubSnapshot>(
        r#"{"connected_proxy_count":0,"scanning_proxy_count":1,"scan_active":true,"owned_peripherals_count":0,"active_btp_connections":0,"handshake_timeouts":0,"liveness_drops":0,"failover_count":0}"#
    ).is_err());
}

#[test]
fn ota_upload_normalize_peer_ip_and_constrained_serde_models() {
    assert_eq!(normalize_peer_ip("127.0.0.1"), "loopback");
    assert_eq!(normalize_peer_ip("127.0.0.1:5580"), "loopback");
    assert_eq!(normalize_peer_ip("::1"), "loopback");
    assert_eq!(normalize_peer_ip("[::1]"), "loopback");
    assert_eq!(normalize_peer_ip("[::1]:5580"), "loopback");
    assert_eq!(normalize_peer_ip("::ffff:127.0.0.1"), "loopback");
    assert_eq!(normalize_peer_ip("[::ffff:127.0.0.1]:5580"), "loopback");
    assert_eq!(normalize_peer_ip("/run/matter-server.sock"), "loopback");
    assert_eq!(normalize_peer_ip("unix:/var/run/matter.sock"), "loopback");
    assert_eq!(normalize_peer_ip("192.168.1.50:54321"), "192.168.1.50");
    assert_eq!(normalize_peer_ip("::ffff:192.168.1.50"), "192.168.1.50");
    assert_eq!(normalize_peer_ip("[2001:db8::1]:8080"), "2001:db8::1");

    // OtaUploadConfig defaults and validation.
    let cfg = OtaUploadConfig::default();
    assert_eq!(cfg.max_in_flight, 5);
    assert_eq!(cfg.max_size_mb, 64);
    assert_eq!(cfg.ttl_secs, 60);
    assert_eq!(cfg.max_size_bytes(), 64 * 1024 * 1024);
    assert!(OtaUploadConfig::try_new(0, 64, 60).is_err());
    assert!(OtaUploadConfig::try_new(5, 0, 60).is_err());
    assert!(OtaUploadConfig::try_new(5, 64, 0).is_err());
    assert!(
        serde_json::from_str::<OtaUploadConfig>(r#"{"max_in_flight":5,"unknown_field":1}"#)
            .is_err()
    );

    // OtaUploadTicket validation and single-use transition.
    let mut ticket = OtaUploadTicket::try_new(
        "0123456789abcdef0123456789abcdef",
        "127.0.0.1",
        60,
        64 * 1024 * 1024,
    )
    .expect("valid ticket");
    assert_eq!(ticket.peer_ip(), "loopback");
    assert!(!ticket.is_consumed());
    ticket.mark_consumed().expect("first consume succeeds");
    assert!(ticket.is_consumed());
    assert_eq!(
        ticket.mark_consumed(),
        Err(OtaUploadError::TicketAlreadyConsumed)
    );

    // Reject uppercase hex, wrong length, empty peer, or non-60 expires_in.
    assert!(
        OtaUploadTicket::try_new("0123456789ABCDEF0123456789ABCDEF", "loopback", 60, 1024).is_err()
    );
    assert!(OtaUploadTicket::try_new("012345", "loopback", 60, 1024).is_err());
    assert!(OtaUploadTicket::try_new("0123456789abcdef0123456789abcdef", "", 60, 1024).is_err());
    assert!(
        OtaUploadTicket::try_new("0123456789abcdef0123456789abcdef", "loopback", 30, 1024).is_err()
    );
    assert!(serde_json::from_str::<OtaUploadTicket>(
        r#"{"upload_id":"0123456789abcdef0123456789abcdef","expires_in":60,"max_size":1024,"extra":1}"#
    )
    .is_err());

    // OtaUploadRegistrySnapshot rejects active_in_flight_uploads > max_in_flight.
    assert!(serde_json::from_str::<OtaUploadRegistrySnapshot>(
        r#"{"active_reservations":1,"active_in_flight_uploads":6,"max_in_flight":5,"max_size_bytes":1024,"total_committed_uploads":0,"total_rejected_uploads":0,"expired_tickets_swept":0}"#
    )
    .is_err());
}

#[tokio::test]
async fn ota_upload_registry_orphan_cleanup_symlink_rejection_and_all_http_status_codes() {
    let test_dir = ScopedTestDir::new("ota-registry");
    let config = OtaUploadConfig::try_new(2, 1, 60).expect("valid config (max_in_flight=2, 1 MiB)");
    let registry = OtaUploadRegistry::new(test_dir.path(), config)
        .with_reservation_ttl(Duration::from_millis(60));

    // 1. Create orphan `<32-hex>.ota` staging files and a non-matching file, then run cleanup_orphan_uploads().
    fs::create_dir_all(registry.temp_dir()).expect("create temp_dir");
    let orphan1 = registry
        .temp_dir()
        .join("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa.ota");
    let orphan2 = registry
        .temp_dir()
        .join("0123456789abcdef0123456789abcdef.ota");
    let keep_file = registry.temp_dir().join("keep-note.txt");
    fs::write(&orphan1, b"stale1").expect("write orphan1");
    fs::write(&orphan2, b"stale2").expect("write orphan2");
    fs::write(&keep_file, b"keep").expect("write keep_file");

    let removed_count = registry
        .cleanup_orphan_uploads()
        .expect("cleanup_orphan_uploads");
    assert_eq!(removed_count, 2);
    assert!(!orphan1.exists());
    assert!(!orphan2.exists());
    assert!(keep_file.exists());

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let meta = fs::symlink_metadata(registry.temp_dir()).expect("symlink_metadata");
        assert!(!meta.file_type().is_symlink());
        assert_eq!(meta.permissions().mode() & 0o777, 0o700);

        // Verify symlinked staging directory is rejected by `ensure_secure_temp_dir`.
        let symlink_test_dir = ScopedTestDir::new("ota-symlink");
        let real_target = symlink_test_dir.path().join("real-target");
        fs::create_dir_all(&real_target).expect("create real target");
        let symlink_ota_dir = symlink_test_dir.path().join("ota-uploads");
        std::os::unix::fs::symlink(&real_target, &symlink_ota_dir).expect("create symlink");
        let symlink_registry = OtaUploadRegistry::new(symlink_test_dir.path(), config);
        assert!(matches!(
            symlink_registry.cleanup_orphan_uploads(),
            Err(OtaUploadError::StagingDirectory(_))
        ));
    }

    let blob_store =
        FsOtaBlobStore::open(test_dir.path().join("ota-blobs")).expect("open FsOtaBlobStore");
    let controller_store = MemoryControllerStore::new();

    // 2. HTTP 503 Service Unavailable when shutting_down is true.
    let resp_503 = registry
        .handle_http_upload(
            "POST",
            "0123456789abcdef0123456789abcdef",
            "127.0.0.1",
            None,
            &[],
            true,
            &blob_store,
            &controller_store,
        )
        .await;
    assert_eq!(resp_503.status(), 503);

    // 3. HTTP 405 Method Not Allowed (with Allow: POST header) for non-POST methods.
    for method in ["GET", "PUT", "DELETE", "PATCH"] {
        let resp_405 = registry
            .handle_http_upload(
                method,
                "0123456789abcdef0123456789abcdef",
                "127.0.0.1",
                None,
                &[],
                false,
                &blob_store,
                &controller_store,
            )
            .await;
        assert_eq!(resp_405.status(), 405);
        assert_eq!(resp_405.header("Allow"), Some("POST"));
    }

    // 4. HTTP 404 Not Found for missing or non-32-lowercase-hex ticket_id.
    for invalid_id in [
        "",
        "/ota-upload",
        "/ota-upload/",
        "short",
        "0123456789ABCDEF0123456789ABCDEF",
        "0123456789abcdef0123456789abcdeg",
    ] {
        let resp_404 = registry
            .handle_http_upload(
                "POST",
                invalid_id,
                "127.0.0.1",
                None,
                &[],
                false,
                &blob_store,
                &controller_store,
            )
            .await;
        assert_eq!(resp_404.status(), 404);
    }

    // 5. HTTP 400 Bad Request (`error_code: 101`) for unknown ticket.
    let resp_unknown = registry
        .handle_http_upload(
            "POST",
            "11111111111111111111111111111111",
            "127.0.0.1",
            None,
            &[],
            false,
            &blob_store,
            &controller_store,
        )
        .await;
    assert_eq!(resp_unknown.status(), 400);
    assert_eq!(resp_unknown.error_code(), Some(OTA_UPLOAD_ERROR_CODE));

    // 6. Enforce `max_in_flight = 2` cap and TTL expiry (60s).
    let t_exp_1 = registry.reserve_ticket("127.0.0.1").expect("reserve 1");
    let t_exp_2 = registry.reserve_ticket("[::1]").expect("reserve 2");
    let err_cap = registry
        .reserve_ticket("/run/matter.sock")
        .expect_err("3rd reservation should fail max_in_flight=2");
    assert_eq!(
        err_cap,
        OtaUploadError::MaxInFlightExceeded { max_in_flight: 2 }
    );
    assert_eq!(err_cap.error_code(), OTA_UPLOAD_ERROR_CODE);

    // Wait past the 60ms effective TTL so both unconsumed tickets expire.
    tokio::time::sleep(Duration::from_millis(80)).await;

    // Uploading with the expired ticket returns 400 Bad Request (`error_code: 101`).
    let resp_expired = registry
        .handle_http_upload(
            "POST",
            t_exp_1.upload_id(),
            "127.0.0.1",
            None,
            &[],
            false,
            &blob_store,
            &controller_store,
        )
        .await;
    assert_eq!(resp_expired.status(), 400);
    assert_eq!(resp_expired.error_code(), Some(OTA_UPLOAD_ERROR_CODE));
    assert!(
        resp_expired
            .message()
            .unwrap_or_default()
            .contains("expired")
    );
    let _ = t_exp_2;

    // 7. Peer IP mismatch returns 400 Bad Request (`error_code: 101`) and consumes the single-use ticket
    // only when Peer IP matches.
    let ticket_ip = registry
        .reserve_ticket("192.168.10.25:51000")
        .expect("reserve for 192.168.10.25");
    let resp_wrong_ip = registry
        .handle_http_upload(
            "POST",
            ticket_ip.upload_id(),
            "192.168.10.99:51000",
            None,
            &[],
            false,
            &blob_store,
            &controller_store,
        )
        .await;
    assert_eq!(resp_wrong_ip.status(), 400);
    assert_eq!(resp_wrong_ip.error_code(), Some(OTA_UPLOAD_ERROR_CODE));
    assert!(
        resp_wrong_ip
            .message()
            .unwrap_or_default()
            .contains("different peer IP")
    );
    registry
        .cancel_ota_upload(ticket_ip.upload_id(), "192.168.10.25")
        .expect("cancel ticket_ip");

    // 8. HTTP 413 Payload Too Large (both via Content-Length and streamed byte count).
    let ticket_cl_413 = registry
        .reserve_ticket("127.0.0.1")
        .expect("reserve cl 413");
    let resp_cl_413 = registry
        .handle_http_upload(
            "POST",
            ticket_cl_413.upload_id(),
            "::1",
            Some(2 * 1024 * 1024),
            &[b"tiny"],
            false,
            &blob_store,
            &controller_store,
        )
        .await;
    assert_eq!(resp_cl_413.status(), 413);

    // Reusing `ticket_cl_413` must fail with 400 (`consumed = true`).
    let resp_reused = registry
        .handle_http_upload(
            "POST",
            ticket_cl_413.upload_id(),
            "127.0.0.1",
            None,
            &[b"tiny"],
            false,
            &blob_store,
            &controller_store,
        )
        .await;
    assert_eq!(resp_reused.status(), 400);
    assert_eq!(resp_reused.error_code(), Some(OTA_UPLOAD_ERROR_CODE));

    // Streamed overflow > 1 MiB without Content-Length cleans up the staged file and returns 413.
    let ticket_stream_413 = registry
        .reserve_ticket("::ffff:127.0.0.1")
        .expect("reserve stream 413");
    let chunk_600k = vec![0x5Au8; 600 * 1024];
    let resp_stream_413 = registry
        .handle_http_upload(
            "POST",
            ticket_stream_413.upload_id(),
            "/var/run/matter.sock",
            None,
            &[&chunk_600k, &chunk_600k],
            false,
            &blob_store,
            &controller_store,
        )
        .await;
    assert_eq!(resp_stream_413.status(), 413);
    assert!(
        !registry
            .temp_dir()
            .join(format!("{}.ota", ticket_stream_413.upload_id()))
            .exists()
    );

    // 9. Corrupt OTA image -> 400 Bad Request (`error_code: 101`) and staged file is removed.
    let ticket_corrupt = registry
        .reserve_ticket("127.0.0.1")
        .expect("reserve corrupt");
    let resp_corrupt = registry
        .handle_http_upload(
            "POST",
            ticket_corrupt.upload_id(),
            "127.0.0.1",
            Some(12),
            &[b"not-an-ota!!"],
            false,
            &blob_store,
            &controller_store,
        )
        .await;
    assert_eq!(resp_corrupt.status(), 400);
    assert_eq!(resp_corrupt.error_code(), Some(OTA_UPLOAD_ERROR_CODE));
    assert!(
        !registry
            .temp_dir()
            .join(format!("{}.ota", ticket_corrupt.upload_id()))
            .exists()
    );

    // 10. Valid Matter OTA image -> 200 OK with `MatterSoftwareVersion` (`update_source: "local"`),
    // committed into `OtaBlobStore` and `ControllerStore`, and staged file removed.
    let firmware_payload = b"MATTER-FIRMWARE-V2-BINARY-PAYLOAD-CONTENTS";
    let valid_ota_bytes = build_valid_ota_image(0xFFF1, 0x8010, 2, "2.0.0", firmware_payload);
    let mid = valid_ota_bytes.len() / 2;

    let ticket_ok = registry.reserve_ticket("127.0.0.1").expect("reserve valid");
    let resp_200 = registry
        .handle_http_upload(
            "POST",
            &format!("/ota-upload/{}", ticket_ok.upload_id()),
            "[::1]:5580",
            Some(valid_ota_bytes.len() as u64),
            &[&valid_ota_bytes[..mid], &valid_ota_bytes[mid..]],
            false,
            &blob_store,
            &controller_store,
        )
        .await;
    assert_eq!(resp_200.status(), 200);

    let sw_ver: MatterSoftwareVersion =
        serde_json::from_value(resp_200.body.clone()).expect("parse MatterSoftwareVersion");
    assert_eq!(sw_ver.vid, 0xFFF1);
    assert_eq!(sw_ver.pid, 0x8010);
    assert_eq!(sw_ver.software_version, 2);
    assert_eq!(sw_ver.software_version_string, "2.0.0");
    assert_eq!(sw_ver.min_applicable_software_version, 1);
    assert_eq!(sw_ver.max_applicable_software_version, 1);
    assert_eq!(sw_ver.update_source, "local");

    // Staged file was removed after import.
    assert!(
        !registry
            .temp_dir()
            .join(format!("{}.ota", ticket_ok.upload_id()))
            .exists()
    );

    // Verify blob and metadata record are committed in OtaBlobStore and ControllerStore.
    let stored_meta = controller_store
        .get_ota_image(0xFFF1, 0x8010, 2)
        .await
        .expect("get_ota_image")
        .expect("OTA metadata record present");
    assert_eq!(stored_meta.blob_designator, "fff1-8010-v2");
    assert_eq!(stored_meta.file_size, valid_ota_bytes.len() as u64);

    let blob_snap = blob_store
        .diagnostic_snapshot()
        .await
        .expect("blob snapshot");
    assert_eq!(blob_snap.blob_designators, vec!["fff1-8010-v2".to_string()]);
    assert_eq!(registry.invalidated_vid_pids(), vec![(0xFFF1, 0x8010)]);

    let reg_snap = registry.diagnostic_snapshot();
    assert_eq!(reg_snap.active_reservations, 0);
    assert_eq!(reg_snap.active_in_flight_uploads, 0);
    assert_eq!(reg_snap.total_committed_uploads, 1);
    assert!(reg_snap.expired_tickets_swept >= 2);

    // Also verify MemoryOtaBlobStore works identically.
    let mem_blobs = MemoryOtaBlobStore::new();
    let ticket_mem = registry
        .initiate_ota_upload("127.0.0.1")
        .expect("initiate_ota_upload");
    let resp_mem = registry
        .handle_http_upload(
            "POST",
            ticket_mem.upload_id(),
            "127.0.0.1",
            Some(valid_ota_bytes.len() as u64),
            &[&valid_ota_bytes],
            false,
            &mem_blobs,
            &controller_store,
        )
        .await;
    assert_eq!(resp_mem.status(), 200);
}

#[tokio::test]
async fn ble_proxy_command_id_wrap_around_skips_in_flight_command_without_overwriting_pending_channel()
 {
    let handler = BleProxyHandler::new();
    let (conn, mut out) = handler.register_connection();

    conn.handle_text(r#"{"type":"hello","version":1}"#).await;
    let hello_resp = recv_next_json(&mut out).await;
    assert_eq!(hello_resp["type"], "hello_response");

    // 1. Start an initial command (`cmd_id == 1`) and keep it in-flight without replying yet.
    let conn_first = Arc::clone(&conn);
    let first_cmd_handle =
        tokio::spawn(async move { conn_first.send_command("start_scan", None).await });

    let first_outbound = recv_next_json(&mut out).await;
    assert_eq!(first_outbound["command"], "start_scan");
    assert_eq!(first_outbound["id"], 1);

    // 2. Advance `next_command_id` through `2..=u16::MAX` so the next allocation wraps around to `1`.
    let conn_responder = Arc::clone(&conn);
    let responder_handle = tokio::spawn(async move {
        for expected_id in 2..=u16::MAX {
            let outbound = recv_next_json(&mut out).await;
            assert_eq!(outbound["id"], u64::from(expected_id));
            conn_responder
                .handle_text(&format!(
                    r#"{{"id":{expected_id},"success":true,"result":{{"ack":{expected_id}}}}}"#
                ))
                .await;
        }
        out
    });

    for expected_id in 2..=u16::MAX {
        let res = conn
            .send_command("stop_scan", None)
            .await
            .expect("intermediate command succeeded");
        assert_eq!(res["ack"], u64::from(expected_id));
    }

    let mut out = responder_handle.await.expect("responder finished");

    // 3. `cmd_id == 1` is still in-flight; the next command after wrap-around must skip `1` and allocate `2`.
    let conn_wrapped = Arc::clone(&conn);
    let wrapped_cmd_handle =
        tokio::spawn(async move { conn_wrapped.send_command("disconnect", None).await });

    let wrapped_outbound = recv_next_json(&mut out).await;
    assert_eq!(wrapped_outbound["command"], "disconnect");
    assert_eq!(wrapped_outbound["id"], 2);

    let snap = handler.diagnostic_snapshot();
    assert_eq!(snap.in_flight_gatt_commands, 2);
    assert_eq!(snap.in_flight_commands[0].command_id, 1);
    assert_eq!(snap.in_flight_commands[0].command, "start_scan");
    assert_eq!(snap.in_flight_commands[1].command_id, 2);
    assert_eq!(snap.in_flight_commands[1].command, "disconnect");

    // 4. Reply to both commands and verify the original `cmd_id == 1` channel was never overwritten.
    conn.handle_text(r#"{"id":2,"success":true,"result":{"wrapped":true}}"#)
        .await;
    conn.handle_text(r#"{"id":1,"success":true,"result":{"first":true}}"#)
        .await;

    let wrapped_res = wrapped_cmd_handle
        .await
        .expect("wrapped join")
        .expect("wrapped command succeeded");
    assert_eq!(wrapped_res["wrapped"], true);

    let first_res = first_cmd_handle
        .await
        .expect("first join")
        .expect("first in-flight command succeeded without channel overwrite");
    assert_eq!(first_res["first"], true);
}
