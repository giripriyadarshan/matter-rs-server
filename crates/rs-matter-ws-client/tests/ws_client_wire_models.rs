#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeMap;
use tokio::net::TcpListener;

use rs_matter_ws_client::{
    ApiCommand, AttributePath, AttributesData, BleBtpFrame, BleBtpOpcode, BleDeviceDiscoveredData,
    BleHelloMessage, BleHelloResponseMessage, BleProxyCommand, BleProxyCommandEnvelope,
    BleProxyCommandResult, BleProxyErrorCode, BleProxyEvent, CameraAllocatedStreamSummary,
    CameraGetCapabilitiesArgs, CameraNotSupportedErrorDetails, CameraPrivacyModeErrorDetails,
    CameraPrivacyModeKind, CameraProvideAnswerArgs, CameraReleaseStreamArgs,
    CameraResourceExhaustedErrorDetails, CameraStreamBoundField, CameraStreamBoundMismatch,
    CameraStreamInUseErrorDetails, CameraStreamIncompatibleErrorDetails,
    CameraStreamIncompatibleReason, CameraStreamKind, CameraTrackKind, CommandMessage,
    CommissionFailureReason, CommissionOnNetworkArgs, CommissionWithCodeArgs,
    CommissioningWindowResult, DEFAULT_MATTER_SERVER_PORT, ErrorResultMessage, EventMessage,
    EventName, INTERVIEW_VERSION, IcdMultiAdminErrorDetails, MATTER_BLE_C1_UUID,
    MATTER_BLE_C2_UUID, MATTER_BLE_C3_UUID, MATTER_BLE_SERVICE_UUID, MIN_SUPPORTED_SCHEMA_VERSION,
    MatterNodeData, MatterSoftwareVersion, MatterWsClient, OnboardingPayloadResult,
    OnboardingQrPayloadEntry, OtaUploadReservationResult, PingResult, SCHEMA_VERSION,
    ServerErrorCode, ServerInfoMessage, SubscribeCommandArgs, SuccessResultMessage,
    TEST_NODE_START, U64OrBigInt, U128OrBigInt, UpdateSource, WsClientError, WsClientTransport,
    WsResultMessage, format_json_unquoted_bigint, is_matter_ble_service_uuid,
    json_number_from_u128, normalize_ble_uuid,
};

fn sample_server_info() -> ServerInfoMessage {
    ServerInfoMessage {
        fabric_id: 1,
        compressed_fabric_id: 0x8765_4321_fedc_ba98,
        fabric_index: 1,
        schema_version: SCHEMA_VERSION,
        min_supported_schema_version: MIN_SUPPORTED_SCHEMA_VERSION,
        sdk_version: "matter-server/0.1.0 (rs-matter-controller/0.1.0)".to_string(),
        wifi_credentials_set: true,
        wifi_ssid: Some("HomeIoT".to_string()),
        thread_credentials_set: true,
        bluetooth_enabled: true,
        ble_proxy_enabled: true,
        controller_node_id: Some(112_233),
    }
}

fn sample_node_data(node_id: u64) -> MatterNodeData {
    let mut attributes = AttributesData::new();
    attributes.insert(
        "0/40/1".to_string(),
        serde_json::Value::String("Open Home Foundation".to_string()),
    );
    attributes.insert("1/6/0".to_string(), serde_json::Value::Bool(true));
    let mut endpoint_parents = BTreeMap::new();
    endpoint_parents.insert("1".to_string(), 0);

    MatterNodeData {
        node_id,
        date_commissioned: "2026-11-09T12:00:00.000000".to_string(),
        last_interview: "2026-11-09T12:00:05.000000".to_string(),
        interview_version: INTERVIEW_VERSION,
        available: true,
        is_bridge: false,
        attributes,
        attribute_subscriptions: Vec::new(),
        matter_version: Some("1.4.0".to_string()),
        endpoint_parents: Some(endpoint_parents),
    }
}

#[test]
fn constants_and_attribute_path_parsing_and_matching() {
    assert_eq!(SCHEMA_VERSION, 14);
    assert_eq!(MIN_SUPPORTED_SCHEMA_VERSION, 11);
    assert_eq!(DEFAULT_MATTER_SERVER_PORT, 5580);
    assert_eq!(INTERVIEW_VERSION, 6);
    assert_eq!(TEST_NODE_START, 0xffff_fffe_0000_0000);

    let concrete = AttributePath::parse("1/6/0").unwrap();
    assert!(!concrete.is_wildcard());
    assert!(concrete.is_concrete());
    assert_eq!(concrete.endpoint_id(), Some(1));
    assert_eq!(concrete.cluster_id(), Some(6));
    assert_eq!(concrete.attribute_id(), Some(0));
    assert!(concrete.matches(1, 6, 0));
    assert!(!concrete.matches(2, 6, 0));
    assert!(!concrete.matches(1, 8, 0));
    assert!(!concrete.matches(1, 6, 1));
    assert_eq!(concrete.to_string(), "1/6/0");

    let wildcard_ep = AttributePath::parse("*/29/0").unwrap();
    assert!(wildcard_ep.is_wildcard());
    assert_eq!(wildcard_ep.endpoint_id(), None);
    assert_eq!(wildcard_ep.cluster_id(), Some(29));
    assert_eq!(wildcard_ep.attribute_id(), Some(0));
    assert!(wildcard_ep.matches(0, 29, 0));
    assert!(wildcard_ep.matches(42, 29, 0));
    assert!(!wildcard_ep.matches(0, 29, 1));
    assert!(wildcard_ep.validate_concrete().is_err());

    let numeric_wildcard = AttributePath::parse("65535/4294967295/0").unwrap();
    assert!(numeric_wildcard.is_wildcard());
    assert_eq!(numeric_wildcard.endpoint_id(), None);
    assert_eq!(numeric_wildcard.cluster_id(), None);
    assert_eq!(numeric_wildcard.attribute_id(), Some(0));
    assert_eq!(numeric_wildcard.to_string(), "*/*/0");
    assert!(numeric_wildcard.matches(7, 319_486_977, 0));

    // Serde round-trip
    let json = serde_json::to_string(&concrete).unwrap();
    assert_eq!(json, "\"1/6/0\"");
    let decoded: AttributePath = serde_json::from_str(&json).unwrap();
    assert_eq!(decoded, concrete);

    // Invalid paths rejected
    for invalid in [
        "",
        "0/6",
        "0/6/0/1",
        "/6/0",
        "0//0",
        "0/6/",
        "65536/6/0",
        "0/4294967296/0",
        "ep/6/0",
        "-1/6/0",
    ] {
        assert!(
            AttributePath::parse(invalid).is_err(),
            "expected `{invalid}` to fail AttributePath::parse"
        );
    }

    assert_eq!(
        AttributePath::validate_two_segment_cluster_path("1/29").unwrap(),
        (1, 29)
    );
    assert!(AttributePath::validate_two_segment_cluster_path("*/29").is_err());
    assert!(AttributePath::validate_two_segment_cluster_path("1/*").is_err());
    assert!(AttributePath::validate_two_segment_cluster_path("1/29/0").is_err());
}

#[test]
fn server_info_message_validation_and_round_trip() {
    let info = sample_server_info();
    info.validate().unwrap();

    let json = format_json_unquoted_bigint(&info).unwrap();
    assert!(json.contains(&0x8765_4321_fedc_ba98u64.to_string()));
    let round_trip: ServerInfoMessage = serde_json::from_str(&json).unwrap();
    assert_eq!(round_trip, info);

    // Invalid fabric_id == 0
    let mut bad = sample_server_info();
    bad.fabric_id = 0;
    assert!(bad.validate().is_err());

    // Invalid fabric_index == 0 or 255
    let mut bad = sample_server_info();
    bad.fabric_index = 0;
    assert!(bad.validate().is_err());
    bad.fabric_index = 255;
    assert!(bad.validate().is_err());

    // Invalid schema versions
    let mut bad = sample_server_info();
    bad.min_supported_schema_version = 10;
    assert!(bad.validate().is_err());

    let mut bad = sample_server_info();
    bad.schema_version = 11;
    bad.min_supported_schema_version = 12;
    assert!(bad.validate().is_err());

    // Empty sdk_version
    let mut bad = sample_server_info();
    bad.sdk_version = "   ".to_string();
    assert!(bad.validate().is_err());

    // Unknown field rejected
    let unknown_field_json = r#"{
        "fabric_id": 1,
        "compressed_fabric_id": 2,
        "fabric_index": 1,
        "schema_version": 14,
        "min_supported_schema_version": 11,
        "sdk_version": "matter-server/0.1.0",
        "wifi_credentials_set": false,
        "thread_credentials_set": false,
        "bluetooth_enabled": false,
        "unexpected_field": true
    }"#;
    assert!(serde_json::from_str::<ServerInfoMessage>(unknown_field_json).is_err());
}

#[test]
fn command_message_args_normalization_and_all_api_commands() {
    // Omitted args normalizes to {}
    let omitted: CommandMessage =
        serde_json::from_str(r#"{"message_id":"cmd-1","command":"start_listening"}"#).unwrap();
    assert_eq!(omitted.message_id, "cmd-1");
    assert_eq!(omitted.command, ApiCommand::StartListening);
    assert_eq!(omitted.args, serde_json::json!({}));

    // Null args normalizes to {}
    let null_args: CommandMessage =
        serde_json::from_str(r#"{"message_id":"cmd-2","command":"server_info","args":null}"#)
            .unwrap();
    assert_eq!(null_args.args, serde_json::json!({}));

    // Non-object args rejected with ServerErrorCode::InvalidArguments (8)
    for bad_args in [
        r#"{"message_id":"1","command":"get_nodes","args":"not_an_object"}"#,
        r#"{"message_id":"1","command":"get_nodes","args":42}"#,
        r#"{"message_id":"1","command":"get_nodes","args":true}"#,
        r#"{"message_id":"1","command":"get_nodes","args":[1,2,3]}"#,
    ] {
        let err = serde_json::from_str::<CommandMessage>(bad_args).unwrap_err();
        assert!(
            err.to_string().contains("InvalidArguments"),
            "expected InvalidArguments for `{bad_args}`, got {err}"
        );
    }

    // Unknown command rejected with ServerErrorCode::InvalidCommand (9)
    let unknown_cmd = serde_json::from_str::<CommandMessage>(
        r#"{"message_id":"1","command":"subscribe_attribute","args":{}}"#,
    )
    .unwrap_err();
    assert!(unknown_cmd.to_string().contains("InvalidCommand"));

    // Verify all 44+ canonical command strings and aliases parse and round-trip
    let all_commands = [
        ("start_listening", ApiCommand::StartListening),
        ("diagnostics", ApiCommand::Diagnostics),
        ("server_info", ApiCommand::ServerInfo),
        ("get_nodes", ApiCommand::GetNodes),
        ("get_node", ApiCommand::GetNode),
        ("commission_with_code", ApiCommand::CommissionWithCode),
        ("commission_on_network", ApiCommand::CommissionOnNetwork),
        ("set_wifi_credentials", ApiCommand::SetWifiCredentials),
        ("set_thread_dataset", ApiCommand::SetThreadDataset),
        (
            "open_commissioning_window",
            ApiCommand::OpenCommissioningWindow,
        ),
        ("discover", ApiCommand::Discover),
        (
            "discover_commissionable_nodes",
            ApiCommand::DiscoverCommissionableNodes,
        ),
        ("interview_node", ApiCommand::InterviewNode),
        ("device_command", ApiCommand::DeviceCommand),
        ("batched_device_commands", ApiCommand::BatchedDeviceCommands),
        ("batched_device_command", ApiCommand::BatchedDeviceCommands),
        ("remove_node", ApiCommand::RemoveNode),
        ("get_vendor_names", ApiCommand::GetVendorNames),
        ("read_attribute", ApiCommand::ReadAttribute),
        ("write_attribute", ApiCommand::WriteAttribute),
        ("ping_node", ApiCommand::PingNode),
        ("get_node_ip_addresses", ApiCommand::GetNodeIpAddresses),
        ("import_test_node", ApiCommand::ImportTestNode),
        (
            "set_default_fabric_label",
            ApiCommand::SetDefaultFabricLabel,
        ),
        ("get_fabric_label", ApiCommand::GetFabricLabel),
        ("get_loglevel", ApiCommand::GetLoglevel),
        ("get_log_level", ApiCommand::GetLogLevel),
        ("set_loglevel", ApiCommand::SetLoglevel),
        ("set_log_level", ApiCommand::SetLogLevel),
        ("check_node_update", ApiCommand::CheckNodeUpdate),
        ("update_node", ApiCommand::UpdateNode),
        ("initiate_ota_upload", ApiCommand::InitiateOtaUpload),
        ("reserve_ota_upload", ApiCommand::ReserveOtaUpload),
        ("cancel_ota_upload", ApiCommand::CancelOtaUpload),
        ("get_matter_fabrics", ApiCommand::GetMatterFabrics),
        ("remove_matter_fabric", ApiCommand::RemoveMatterFabric),
        ("set_acl_entry", ApiCommand::SetAclEntry),
        ("set_node_binding", ApiCommand::SetNodeBinding),
        (
            "parse_onboarding_payload",
            ApiCommand::ParseOnboardingPayload,
        ),
        ("verify_attestation", ApiCommand::VerifyAttestation),
        ("read", ApiCommand::Read),
        ("subscribe", ApiCommand::Subscribe),
        ("unsubscribe", ApiCommand::Unsubscribe),
        (
            "enable_auto_subscription",
            ApiCommand::EnableAutoSubscription,
        ),
        (
            "disable_auto_subscription",
            ApiCommand::DisableAutoSubscription,
        ),
        ("get_all_credentials", ApiCommand::GetAllCredentials),
        ("remove_wifi_credentials", ApiCommand::RemoveWifiCredentials),
        ("remove_thread_dataset", ApiCommand::RemoveThreadDataset),
        ("get_icd_state", ApiCommand::GetIcdState),
        ("register_icd", ApiCommand::RegisterIcd),
        ("unregister_icd", ApiCommand::UnregisterIcd),
        ("resync_icd", ApiCommand::ResyncIcd),
        (
            "get_thread_border_routers",
            ApiCommand::GetThreadBorderRouters,
        ),
        ("get_thread_diagnostics", ApiCommand::GetThreadDiagnostics),
        ("get_network_topology", ApiCommand::GetNetworkTopology),
        ("camera_get_capabilities", ApiCommand::CameraGetCapabilities),
        ("camera_start_stream", ApiCommand::CameraStartStream),
        ("camera_stop_stream", ApiCommand::CameraStopStream),
        ("camera_provide_answer", ApiCommand::CameraProvideAnswer),
        (
            "camera_provide_ice_candidates",
            ApiCommand::CameraProvideIceCandidates,
        ),
        ("camera_snapshot", ApiCommand::CameraSnapshot),
        ("camera_release_stream", ApiCommand::CameraReleaseStream),
        (
            "send_webrtc_provider_command",
            ApiCommand::SendWebrtcProviderCommand,
        ),
    ];

    for (wire_str, expected_variant) in all_commands {
        let parsed: ApiCommand = wire_str.parse().unwrap();
        assert_eq!(parsed, expected_variant);
    }
}

#[test]
fn result_envelopes_error_codes_and_structured_error_details() {
    let valid_codes: &[(u16, ServerErrorCode)] = &[
        (0, ServerErrorCode::UnknownError),
        (1, ServerErrorCode::NodeCommissionFailed),
        (2, ServerErrorCode::NodeInterviewFailed),
        (3, ServerErrorCode::NodeNotReady),
        (4, ServerErrorCode::NodeNotResolving),
        (5, ServerErrorCode::NodeNotExists),
        (6, ServerErrorCode::VersionMismatch),
        (7, ServerErrorCode::SdkStackError),
        (8, ServerErrorCode::InvalidArguments),
        (9, ServerErrorCode::InvalidCommand),
        (10, ServerErrorCode::UpdateCheckError),
        (11, ServerErrorCode::UpdateError),
        (100, ServerErrorCode::IcdMultiAdmin),
        (101, ServerErrorCode::OtaUploadError),
        (102, ServerErrorCode::CameraStreamIncompatible),
        (103, ServerErrorCode::CameraResourceExhausted),
        (104, ServerErrorCode::CameraStreamInUse),
        (105, ServerErrorCode::CameraNotSupported),
        (106, ServerErrorCode::CameraPrivacyMode),
    ];

    for &(raw_code, variant) in valid_codes {
        assert_eq!(ServerErrorCode::try_from(raw_code).unwrap(), variant);
        assert_eq!(u16::from(variant), raw_code);
        let err_msg = ErrorResultMessage {
            message_id: "m-1".to_string(),
            error_code: variant,
            details: Some("failed".to_string()),
            status: Some(0x80),
            cluster_status: Some(0x02),
            reason: Some(CommissionFailureReason::PasscodeMismatch),
            admin_vendor_ids: Some(vec![0x115f, 0x130a]),
            missing_clusters: Some(vec![0x0551]),
        };
        let encoded = serde_json::to_string(&err_msg).unwrap();
        let decoded: ErrorResultMessage = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, err_msg);

        let ws_res: WsResultMessage = serde_json::from_str(&encoded).unwrap();
        assert_eq!(ws_res, WsResultMessage::Error(err_msg));
    }

    assert!(ServerErrorCode::try_from(12).is_err());
    assert!(ServerErrorCode::try_from(99).is_err());
    assert!(ServerErrorCode::try_from(107).is_err());

    // Verify all CommissionFailureReason variants
    for (wire, reason) in [
        ("not-discovered", CommissionFailureReason::NotDiscovered),
        (
            "passcode-mismatch",
            CommissionFailureReason::PasscodeMismatch,
        ),
        ("invalid-payload", CommissionFailureReason::InvalidPayload),
        (
            "attestation-rejected",
            CommissionFailureReason::AttestationRejected,
        ),
        ("timeout", CommissionFailureReason::Timeout),
        ("other", CommissionFailureReason::Other),
    ] {
        assert_eq!(wire.parse::<CommissionFailureReason>().unwrap(), reason);
        assert_eq!(reason.as_str(), wire);
    }

    // SuccessResultMessage with null result vs ErrorResultMessage disambiguation
    let ok_null = SuccessResultMessage::try_new("msg-null", serde_json::Value::Null).unwrap();
    let ok_json = serde_json::to_string(&ok_null).unwrap();
    let parsed_res: WsResultMessage = serde_json::from_str(&ok_json).unwrap();
    assert_eq!(parsed_res, WsResultMessage::Success(ok_null));

    // Structured error detail payloads round-trip
    let icd_details = IcdMultiAdminErrorDetails {
        message: "Peer has administrators from other vendors that may not support LIT".to_string(),
        admin_vendor_ids: vec![4939, 4447],
    };
    let icd_json = serde_json::to_string(&icd_details).unwrap();
    assert_eq!(
        serde_json::from_str::<IcdMultiAdminErrorDetails>(&icd_json).unwrap(),
        icd_details
    );

    let incomp = CameraStreamIncompatibleErrorDetails {
        message: "Resolution below minimum".to_string(),
        reason: CameraStreamIncompatibleReason::Bounds,
        track: Some(CameraTrackKind::Video),
        feature: None,
        device: vec!["1920x1080".to_string()],
        requested: vec!["320x240".to_string()],
        bound: Some(CameraStreamBoundMismatch {
            field: CameraStreamBoundField::MinResolution,
            requested: "320x240".to_string(),
            limit: "640x480".to_string(),
        }),
        device_status: Some(0x87),
    };
    let incomp_json = serde_json::to_string(&incomp).unwrap();
    assert_eq!(
        serde_json::from_str::<CameraStreamIncompatibleErrorDetails>(&incomp_json).unwrap(),
        incomp
    );

    let exhausted = CameraResourceExhaustedErrorDetails {
        message: "Camera has no capacity for this stream".to_string(),
        allocated: vec![CameraAllocatedStreamSummary {
            kind: CameraStreamKind::Video,
            stream_id: 1,
            reference_count: 2,
        }],
        max_concurrent_encoders: Some(2),
        max_encoded_pixel_rate: Some(62_208_000),
    };
    assert_eq!(
        serde_json::from_str::<CameraResourceExhaustedErrorDetails>(
            &serde_json::to_string(&exhausted).unwrap()
        )
        .unwrap(),
        exhausted
    );

    let in_use = CameraStreamInUseErrorDetails {
        message: "Stream is in use and cannot be released".to_string(),
        stream_id: 3,
        reference_count: Some(1),
    };
    assert_eq!(
        serde_json::from_str::<CameraStreamInUseErrorDetails>(
            &serde_json::to_string(&in_use).unwrap()
        )
        .unwrap(),
        in_use
    );

    let unsupported = CameraNotSupportedErrorDetails {
        message: "Endpoint does not support camera streaming".to_string(),
        missing_clusters: vec![0x0551],
    };
    assert_eq!(
        serde_json::from_str::<CameraNotSupportedErrorDetails>(
            &serde_json::to_string(&unsupported).unwrap()
        )
        .unwrap(),
        unsupported
    );

    let privacy = CameraPrivacyModeErrorDetails {
        message: "Camera privacy mode is enabled".to_string(),
        modes: vec![
            CameraPrivacyModeKind::SoftLivestreamModeEnabled,
            CameraPrivacyModeKind::HardModeOn,
        ],
        device_status: 0,
    };
    assert_eq!(
        serde_json::from_str::<CameraPrivacyModeErrorDetails>(
            &serde_json::to_string(&privacy).unwrap()
        )
        .unwrap(),
        privacy
    );
}

#[test]
fn event_messages_matter_node_data_and_command_validation_models() {
    let node = sample_node_data(TEST_NODE_START);
    node.validate().unwrap();

    // Test node with wildcard attribute key fails validation
    let mut bad_node = sample_node_data(1);
    bad_node
        .attributes
        .insert("*/6/0".to_string(), serde_json::Value::Bool(true));
    assert!(bad_node.validate().is_err());

    // All 17 EventName variants round-trip
    let events = [
        (EventName::NodeAdded, serde_json::to_value(&node).unwrap()),
        (EventName::NodeUpdated, serde_json::to_value(&node).unwrap()),
        (EventName::NodeRemoved, serde_json::json!(TEST_NODE_START)),
        (
            EventName::AttributeUpdated,
            serde_json::json!([TEST_NODE_START, "1/6/0", false]),
        ),
        (
            EventName::NodeEvent,
            serde_json::json!({
                "node_id": 1,
                "endpoint_id": 1,
                "cluster_id": 56,
                "event_id": 3,
                "event_number": 99,
                "priority": 1,
                "timestamp": 1700000000,
                "timestamp_type": 1,
                "data": null
            }),
        ),
        (
            EventName::EndpointAdded,
            serde_json::json!({"node_id": 1, "endpoint_id": 2}),
        ),
        (
            EventName::EndpointRemoved,
            serde_json::json!({"node_id": 1, "endpoint_id": 2}),
        ),
        (
            EventName::ServerInfoUpdated,
            serde_json::to_value(sample_server_info()).unwrap(),
        ),
        (EventName::ServerShutdown, serde_json::json!({})),
        (
            EventName::OtaUpdateProgress,
            serde_json::json!({"node_id": 1, "progress": 50}),
        ),
        (
            EventName::ThreadDiagnosticsUpdated,
            serde_json::json!({"ext_pan_id": "0011223344556677"}),
        ),
        (
            EventName::NetworkTopologyUpdated,
            serde_json::json!({"collected_at": 1700000000, "nodes": [], "connections": []}),
        ),
        (
            EventName::SubscriptionReport,
            serde_json::json!({"node_id": 1, "subscription_id": 7, "attributes": {}, "events": []}),
        ),
        (
            EventName::SubscriptionEnded,
            serde_json::json!({"node_id": 1, "subscription_id": 7}),
        ),
        (
            EventName::WebrtcCallback,
            serde_json::json!({
                "webrtc_session_id": 1,
                "node_id": 1,
                "endpoint_id": 1,
                "fabric_index": 1,
                "event_type": "offer",
                "data": {"sdp": "v=0\r\n"}
            }),
        ),
        (
            EventName::CameraSessionEnded,
            serde_json::json!({
                "node_id": 1,
                "endpoint_id": 1,
                "webrtc_session_id": 1,
                "cause": "peer"
            }),
        ),
        (
            EventName::CameraStreamEvicted,
            serde_json::json!({
                "node_id": 1,
                "endpoint_id": 1,
                "kind": "video",
                "stream_id": 2
            }),
        ),
    ];

    for (name, payload) in events {
        let ev = EventMessage::try_new(name, payload).unwrap();
        let raw = format_json_unquoted_bigint(&ev).unwrap();
        let decoded: EventMessage = serde_json::from_str(&raw).unwrap();
        assert_eq!(decoded, ev);
    }

    // Invalid attribute_updated tuple path rejected
    assert!(
        EventMessage::try_new(
            EventName::AttributeUpdated,
            serde_json::json!([1, "*/6/0", true]),
        )
        .is_err()
    );

    // SubscribeCommandArgs boundary validation
    let valid_sub: SubscribeCommandArgs = serde_json::from_str(
        r#"{"node_id":1,"attribute_paths":["1/6/0"],"min_interval":1,"max_interval":60}"#,
    )
    .unwrap();
    assert_eq!(valid_sub.min_interval, 1);
    assert_eq!(valid_sub.max_interval, 60);
    assert!(valid_sub.fabric_filtered);

    // max_interval < min_interval rejected
    assert!(
        serde_json::from_str::<SubscribeCommandArgs>(
            r#"{"node_id":1,"attribute_paths":["1/6/0"],"min_interval":120,"max_interval":60}"#,
        )
        .is_err()
    );

    // max_interval > 65535 rejected
    assert!(
        serde_json::from_str::<SubscribeCommandArgs>(
            r#"{"node_id":1,"attribute_paths":["1/6/0"],"min_interval":0,"max_interval":70000}"#,
        )
        .is_err()
    );

    // CommissionWithCodeArgs & CommissionOnNetworkArgs validation
    assert!(
        serde_json::from_str::<CommissionWithCodeArgs>(
            r#"{"code":"MT:Y.K9042C00KA0648G00","discovery_timeout_s":180}"#,
        )
        .is_ok()
    );
    assert!(
        serde_json::from_str::<CommissionWithCodeArgs>(
            r#"{"code":"MT:Y.K9042C00KA0648G00","discovery_timeout_s":0}"#,
        )
        .is_err()
    );
    assert!(
        serde_json::from_str::<CommissionWithCodeArgs>(
            r#"{"code":"MT:Y.K9042C00KA0648G00","discovery_timeout_s":200000}"#,
        )
        .is_err()
    );
    assert!(
        serde_json::from_str::<CommissionOnNetworkArgs>(
            r#"{"setup_pin_code":20202021,"filter_type":2}"#,
        )
        .is_err()
    );
    assert!(
        serde_json::from_str::<CommissionOnNetworkArgs>(
            r#"{"setup_pin_code":20202021,"filter_type":2,"filter":3840}"#,
        )
        .is_ok()
    );

    // Camera strict deny_unknown_fields validation
    assert!(
        serde_json::from_str::<CameraGetCapabilitiesArgs>(
            r#"{"node_id":1,"endpoint_id":1,"extra":1}"#,
        )
        .is_err()
    );
    assert!(
        serde_json::from_str::<CameraProvideAnswerArgs>(
            r#"{"node_id":1,"endpoint_id":1,"webrtc_session_id":2,"sdp":"v=0"}"#,
        )
        .is_ok()
    );
    assert!(
        serde_json::from_str::<CameraReleaseStreamArgs>(
            r#"{"node_id":1,"endpoint_id":1,"kind":"video","stream_id":1}"#,
        )
        .is_ok()
    );

    // MatterSoftwareVersion, OnboardingPayloadResult, PingResult, CommissioningWindowResult, OtaUploadReservationResult
    let sw = MatterSoftwareVersion {
        vid: 0xfff1,
        pid: 0x8000,
        software_version: 2,
        software_version_string: "2.0.0".to_string(),
        firmware_information: None,
        min_applicable_software_version: 1,
        max_applicable_software_version: 1,
        release_notes_url: Some("https://example.invalid/notes".to_string()),
        update_source: UpdateSource::Local,
    };
    let sw_json = serde_json::to_string(&sw).unwrap();
    assert!(sw_json.contains(r#""update_source":"local""#));
    assert_eq!(
        serde_json::from_str::<MatterSoftwareVersion>(&sw_json).unwrap(),
        sw
    );

    let qr = OnboardingPayloadResult::qr(vec![OnboardingQrPayloadEntry {
        version: 0,
        vendor_id: Some(0xfff1),
        product_id: Some(0x8000),
        flow_type: 0,
        discovery_capabilities: 4,
        discriminator: 3840,
        setup_pin_code: 20_202_021,
    }]);
    let qr_json = serde_json::to_string(&qr).unwrap();
    assert_eq!(
        serde_json::from_str::<OnboardingPayloadResult>(&qr_json).unwrap(),
        qr
    );

    let mut ping = PingResult::new();
    ping.insert("192.168.1.50".to_string(), true);
    assert_eq!(
        serde_json::from_str::<PingResult>(&serde_json::to_string(&ping).unwrap()).unwrap(),
        ping
    );

    let cw = CommissioningWindowResult {
        setup_pin_code: 20_202_021,
        setup_manual_code: "34970112332".to_string(),
        setup_qr_code: "MT:Y.K9042C00KA0648G00".to_string(),
        discriminator: Some(3840),
        vendor_id: None,
        product_id: None,
        commissioning_timeout: Some(300),
    };
    assert_eq!(
        serde_json::from_str::<CommissioningWindowResult>(&serde_json::to_string(&cw).unwrap())
            .unwrap(),
        cw
    );

    let ticket =
        OtaUploadReservationResult::try_new("0123456789abcdef0123456789abcdef", 60, 67_108_864)
            .unwrap();
    assert_eq!(
        serde_json::from_str::<OtaUploadReservationResult>(
            &serde_json::to_string(&ticket).unwrap()
        )
        .unwrap(),
        ticket
    );
    assert!(OtaUploadReservationResult::try_new("UPPERCASE_OR_SHORT", 60, 1024).is_err());
}

#[test]
fn bigint_unquoted_json_numbers_round_trip() {
    // >53-bit u64 (TEST_NODE_START and u64::MAX)
    let large_u64 = U64OrBigInt::new(TEST_NODE_START);
    let raw_u64 = format_json_unquoted_bigint(&large_u64).unwrap();
    assert_eq!(raw_u64, "18446744065119617024");
    let parsed_from_num: U64OrBigInt = serde_json::from_str(&raw_u64).unwrap();
    assert_eq!(parsed_from_num, large_u64);
    let parsed_from_str: U64OrBigInt = serde_json::from_str("\"18446744065119617024\"").unwrap();
    assert_eq!(parsed_from_str, large_u64);

    // 128-bit integer exceeding u64::MAX
    let large_u128 = U128OrBigInt::new(340_282_366_920_938_463_463_374_607_431_768_211_455u128);
    let raw_u128 = format_json_unquoted_bigint(&large_u128).unwrap();
    assert_eq!(raw_u128, "340282366920938463463374607431768211455");
    let parsed_u128_num: U128OrBigInt = serde_json::from_str(&raw_u128).unwrap();
    assert_eq!(parsed_u128_num, large_u128);
    let parsed_u128_str: U128OrBigInt =
        serde_json::from_str("\"340282366920938463463374607431768211455\"").unwrap();
    assert_eq!(parsed_u128_str, large_u128);

    // Value::Number with 128-bit integer inside AttributesData
    let val_128 = json_number_from_u128(large_u128.get()).unwrap();
    let obj = serde_json::json!({ "0/40/99": val_128 });
    let obj_str = format_json_unquoted_bigint(&obj).unwrap();
    assert!(obj_str.contains(":340282366920938463463374607431768211455}"));
}

#[test]
fn ble_proxy_v1_json_and_binary_frame_codec() {
    // Handshake hello & hello_response
    let hello = BleHelloMessage::new();
    let hello_json = serde_json::to_string(&hello).unwrap();
    assert_eq!(hello_json, r#"{"type":"hello","version":1}"#);
    assert_eq!(
        serde_json::from_str::<BleHelloMessage>(&hello_json).unwrap(),
        hello
    );
    assert!(serde_json::from_str::<BleHelloMessage>(r#"{"type":"hello","version":2}"#).is_err());
    assert!(serde_json::from_str::<BleHelloMessage>(r#"{"type":"other","version":1}"#).is_err());

    let hello_ok = BleHelloResponseMessage::ok();
    assert_eq!(
        serde_json::to_string(&hello_ok).unwrap(),
        r#"{"type":"hello_response","version":1}"#
    );
    let hello_err = BleHelloResponseMessage::unsupported_version(2);
    let hello_err_json = serde_json::to_string(&hello_err).unwrap();
    assert!(hello_err_json.contains(r#""error":"unsupported_version""#));

    // UUID normalization
    assert!(is_matter_ble_service_uuid("fff6"));
    assert!(is_matter_ble_service_uuid("FFF6"));
    assert!(is_matter_ble_service_uuid(MATTER_BLE_SERVICE_UUID));
    assert!(is_matter_ble_service_uuid(
        "0000fff600001000800000805f9b34fb"
    ));
    assert_eq!(
        normalize_ble_uuid("18ee2ef5263d4559959f4f9c429f9d11"),
        MATTER_BLE_C1_UUID
    );
    assert_eq!(
        normalize_ble_uuid("18ee2ef5-263d-4559-959f-4f9c429f9d12"),
        MATTER_BLE_C2_UUID
    );
    assert_eq!(
        normalize_ble_uuid("18EE2EF5263D4559959F4F9C429F9D13"),
        MATTER_BLE_C3_UUID
    );

    // All 13 BleProxyCommand variants
    let commands = vec![
        BleProxyCommand::StartScan {
            service_uuids: vec!["fff6".to_string()],
            allow_duplicates: false,
        },
        BleProxyCommand::StopScan,
        BleProxyCommand::Connect {
            address: "AA:BB:CC:DD:EE:FF".to_string(),
            timeout: Some(30_000),
        },
        BleProxyCommand::Disconnect {
            connection_handle: 7,
        },
        BleProxyCommand::DiscoverServices {
            connection_handle: 7,
        },
        BleProxyCommand::DiscoverCharacteristics {
            connection_handle: 7,
            service_uuid: MATTER_BLE_SERVICE_UUID.to_string(),
        },
        BleProxyCommand::ReadCharacteristic {
            connection_handle: 7,
            characteristic_uuid: MATTER_BLE_C3_UUID.to_string(),
        },
        BleProxyCommand::WriteCharacteristic {
            connection_handle: 7,
            characteristic_uuid: MATTER_BLE_C1_UUID.to_string(),
            value: "ZTTF".to_string(),
            response: true,
        },
        BleProxyCommand::SubscribeCharacteristic {
            connection_handle: 7,
            characteristic_uuid: MATTER_BLE_C2_UUID.to_string(),
        },
        BleProxyCommand::UnsubscribeCharacteristic {
            connection_handle: 7,
            characteristic_uuid: MATTER_BLE_C2_UUID.to_string(),
        },
        BleProxyCommand::WriteAndSubscribe {
            connection_handle: 7,
            write_uuid: MATTER_BLE_C1_UUID.to_string(),
            write_value: "ZTTF".to_string(),
            write_response: true,
            subscribe_uuid: MATTER_BLE_C2_UUID.to_string(),
        },
        BleProxyCommand::RequestMtu {
            connection_handle: 7,
            mtu: 247,
        },
        BleProxyCommand::Ping,
    ];

    for (idx, cmd) in commands.into_iter().enumerate() {
        let env = BleProxyCommandEnvelope {
            id: idx as u16,
            command: cmd.clone(),
        };
        let raw = serde_json::to_string(&env).unwrap();
        let decoded: BleProxyCommandEnvelope = serde_json::from_str(&raw).unwrap();
        assert_eq!(decoded, env);
    }

    // BleProxyEvent variants
    let events = vec![
        BleProxyEvent::DeviceDiscovered(BleDeviceDiscoveredData {
            address: "AA:BB:CC:DD:EE:FF".to_string(),
            name: Some("MatterLock".to_string()),
            rssi: Some(-55),
            connectable: true,
            service_data: Some(BTreeMap::from([(
                "fff6".to_string(),
                "AAj/D1ABAIA=".to_string(),
            )])),
            manufacturer_data: None,
            service_uuids: Some(vec!["fff6".to_string()]),
        }),
        BleProxyEvent::Disconnected {
            connection_handle: 7,
            reason: Some("peer_closed".to_string()),
        },
        BleProxyEvent::ScanStopped {
            reason: "adapter_off".to_string(),
        },
        BleProxyEvent::CharacteristicNotification {
            connection_handle: 7,
            characteristic_uuid: MATTER_BLE_C2_UUID.to_string(),
            value: "ZmwF".to_string(),
        },
        BleProxyEvent::CommandResult(BleProxyCommandResult {
            id: 4,
            success: false,
            result: None,
            error: Some(BleProxyErrorCode::DeviceNotFound),
            message: Some("Peripheral not found".to_string()),
        }),
        BleProxyEvent::Pong,
    ];

    for ev in events {
        let raw = serde_json::to_string(&ev).unwrap();
        let decoded: BleProxyEvent = serde_json::from_str(&raw).unwrap();
        assert_eq!(decoded, ev);
    }

    // 3-byte binary BTP frame codec (0x01 WriteData, 0x02 Notification, 0x03 ReadResponse)
    for opcode in [
        BleBtpOpcode::WriteData,
        BleBtpOpcode::Notification,
        BleBtpOpcode::ReadResponse,
    ] {
        let frame =
            BleBtpFrame::try_new(opcode, 0x1234, vec![0x65, 0x6c, 0x04, 0x00, 0xf7, 0x00]).unwrap();
        let bytes = frame.encode_binary();
        assert_eq!(bytes[0], opcode.as_u8());
        assert_eq!(&bytes[1..3], &[0x12, 0x34]);
        assert_eq!(&bytes[3..], &[0x65, 0x6c, 0x04, 0x00, 0xf7, 0x00]);
        let decoded = BleBtpFrame::decode_binary(&bytes).unwrap();
        assert_eq!(decoded, frame);
    }

    // Reject frames <= 3 bytes or invalid opcodes
    assert!(BleBtpFrame::decode_binary(&[]).is_err());
    assert!(BleBtpFrame::decode_binary(&[0x01, 0x00, 0x01]).is_err());
    assert!(BleBtpFrame::decode_binary(&[0x04, 0x00, 0x01, 0xff]).is_err());
    assert!(BleBtpFrame::try_new(BleBtpOpcode::WriteData, 1, vec![]).is_err());
}

#[tokio::test]
async fn matter_ws_client_correlates_concurrent_commands_and_streams_events() {
    let (transport, mut server_ep) = WsClientTransport::channel(32);

    let server_task = tokio::spawn(async move {
        // 1. Send initial ServerInfoMessage greeting
        let greeting = sample_server_info();
        server_ep.send_server_info(&greeting).await.unwrap();

        // 2. Receive two concurrent commands and reply in reverse order
        let cmd_a = server_ep.recv_command().await.unwrap();
        let cmd_b = server_ep.recv_command().await.unwrap();

        assert_eq!(cmd_a.command, ApiCommand::StartListening);
        assert_eq!(cmd_b.command, ApiCommand::GetNode);

        // Emit an asynchronous event in between
        let attr_path = AttributePath::parse("1/6/0").unwrap();
        let ev =
            EventMessage::attribute_updated(1, &attr_path, serde_json::Value::Bool(false)).unwrap();
        server_ep.send_event(&ev).await.unwrap();

        // Reply to cmd_b first, then cmd_a
        let node = sample_node_data(1);
        server_ep
            .send_success(&cmd_b.message_id, serde_json::to_value(&node).unwrap())
            .await
            .unwrap();
        server_ep
            .send_success(&cmd_a.message_id, serde_json::to_value(vec![node]).unwrap())
            .await
            .unwrap();

        // 3. Receive a command that returns ErrorResultMessage
        let cmd_c = server_ep.recv_command().await.unwrap();
        let err_msg = ErrorResultMessage {
            message_id: cmd_c.message_id,
            error_code: ServerErrorCode::NodeNotExists,
            details: Some("Node 999 does not exist".to_string()),
            status: None,
            cluster_status: None,
            reason: None,
            admin_vendor_ids: None,
            missing_clusters: None,
        };
        server_ep.send_error(&err_msg).await.unwrap();
    });

    let client = MatterWsClient::connect_with_transport(transport)
        .await
        .unwrap();
    assert_eq!(client.server_info(), sample_server_info());

    let mut events_rx = client.subscribe_events();

    let client_a = client.clone();
    let client_b = client.clone();
    let (nodes_res, single_node_res) =
        tokio::join!(client_a.start_listening(), client_b.get_node(1),);

    let nodes = nodes_res.unwrap();
    let single_node = single_node_res.unwrap();
    assert_eq!(nodes.len(), 1);
    assert_eq!(single_node.node_id, 1);

    let received_event = events_rx.recv().await.unwrap();
    assert_eq!(received_event.event, EventName::AttributeUpdated);
    assert_eq!(received_event.data, serde_json::json!([1, "1/6/0", false]));

    let missing_err = client.get_node(999).await.unwrap_err();
    match missing_err {
        WsClientError::ServerError(err) => {
            assert_eq!(err.error_code, ServerErrorCode::NodeNotExists);
        }
        other => panic!("expected WsClientError::ServerError, got {other:?}"),
    }

    server_task.await.unwrap();
}

#[tokio::test]
async fn matter_ws_client_over_tcp_rfc6455_websocket_stream() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let server_task = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut server_ep = WsClientTransport::accept_server_stream(stream)
            .await
            .unwrap();
        server_ep
            .send_server_info(&sample_server_info())
            .await
            .unwrap();

        let cmd = server_ep.recv_command().await.unwrap();
        assert_eq!(cmd.command, ApiCommand::GetNodes);
        server_ep
            .send_success(
                cmd.message_id,
                serde_json::to_value(vec![sample_node_data(TEST_NODE_START)]).unwrap(),
            )
            .await
            .unwrap();
    });

    let url = format!("ws://{addr}/ws");
    let client = MatterWsClient::connect(&url).await.unwrap();
    assert_eq!(client.server_info().schema_version, SCHEMA_VERSION);

    let nodes = client.get_nodes(Some(true)).await.unwrap();
    assert_eq!(nodes.len(), 1);
    assert_eq!(nodes[0].node_id, TEST_NODE_START);

    server_task.await.unwrap();
}

/// `MatterNodeData` accepts every `interview_version` that `/ws` serves, 0 to 7, and no other
/// (ticket 41). python-matter-server wrote 1 to 7 (`SCHEMA_VERSION` 1 at 1.0.0 up to 7 at 5.4.0
/// and 5.4.1, then `DATA_MODEL_SCHEMA_VERSION = 6` from 5.5.0 on), and it serves 0 for a stored
/// node entry that it cannot load (`matter_server/server/device_controller.py#L201-L217` at
/// `home-assistant-libs/python-matter-server@8dd49d5`).
#[test]
fn matter_node_data_accepts_interview_versions_0_to_7() {
    let node_json = |interview_version: u16| {
        serde_json::json!({
            "node_id": 5,
            "date_commissioned": "2024-03-10T12:00:00.000000",
            "last_interview": "2024-03-10T12:00:00.000000",
            "interview_version": interview_version,
            "available": false,
            "is_bridge": false,
            "attributes": {"0/40/1": "Open Home Foundation"},
            "attribute_subscriptions": []
        })
        .to_string()
    };

    for version in 0..=7_u16 {
        let node: MatterNodeData = serde_json::from_str(&node_json(version))
            .unwrap_or_else(|e| panic!("interview_version {version} must deserialize: {e}"));
        assert_eq!(node.interview_version, version);

        let mut candidate = sample_node_data(5);
        candidate.interview_version = version;
        if let Err(e) = MatterNodeData::try_new(candidate) {
            panic!("try_new must accept interview_version {version}: {e}");
        }
    }

    for version in [8_u16, u16::MAX] {
        let named = format!("interview_version {version} ");
        let err = serde_json::from_str::<MatterNodeData>(&node_json(version))
            .expect_err("an interview_version above 7 must not deserialize");
        assert!(err.to_string().contains(&named), "{err}");

        let mut candidate = sample_node_data(5);
        candidate.interview_version = version;
        match MatterNodeData::try_new(candidate) {
            Err(WsClientError::InvalidNodeData(details)) => {
                assert!(details.contains(&named), "{details}");
            }
            other => panic!("try_new must reject interview_version {version}: {other:?}"),
        }
    }
}
