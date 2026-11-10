#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeMap;
use std::time::{Duration, UNIX_EPOCH};

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use serde_json::json;

use rs_matter_controller::clusters::EndpointTree;
use rs_matter_controller::rs_matter::tlv::TlvValue;
use rs_matter_controller::store::{DeviceTypeEntry, EndpointDescriptorRecord};
use rs_matter_ws_controller::codec::{
    ClusterCodecRegistry, ClusterCodecRegistrySnapshot, CodecError, FIELD_NAME_OVERRIDES,
    GLOBAL_ATTR_CLUSTER_REVISION, GLOBAL_ATTR_FEATURE_MAP, canonical_key, compute_endpoint_parents,
    determine_matter_version, expand_wildcard_attribute_path, expand_wildcard_attribute_paths,
    get_date_as_string, is_bridge_node, matter_name_to_property_field, matter_name_to_wire_field,
};
use rs_matter_ws_controller::custom_clusters::{
    AQARA_AMBIENT_SENSING_CONFIGURATION_CLUSTER_ID, AQARA_CUSTOM_CLUSTER_ID,
    AQARA_LED_STRIP_CLUSTER_ID, AQARA_OCCUPANT_LOCATION_CLUSTER_ID,
    AQARA_RADAR_SENSING_UNION_CLUSTER_ID, CAMERA_AV_STREAM_MANAGEMENT_CLUSTER_ID, CHIME_CLUSTER_ID,
    ClusterFieldSchema, ClusterFieldType, CustomAttributeDef, CustomClusterSchema,
    CustomCommandDef, CustomEventDef, DOOR_LOCK_CLUSTER_ID,
    DRAFT_ELECTRICAL_MEASUREMENT_CLUSTER_ID, EVE_ATTR_CURRENT, EVE_ATTR_VOLTAGE, EVE_ATTR_WATT,
    EVE_ATTR_WATT_ACCUMULATED, EVE_CLUSTER_ID, EVE_WEATHER_CLUSTER_ID, FAULT_INJECTION_CLUSTER_ID,
    HEIMAN_CLUSTER_ID, IKEA_CUSTOM_CLUSTER_ID, IKEA_VALVE_CALIBRATION_CLUSTER_ID,
    INOVELLI_ALT_CLUSTER_ID, INOVELLI_CLUSTER_ID, NEO_ALT_CLUSTER_ID, NEO_CLUSTER_ID,
    SAMPLE_MEI_CLUSTER_ID, TCL_ALT_CLUSTER_ID, TCL_DEHUMIDIFIER_CLUSTER_ID,
    THIRD_REALITY_ALT_CLUSTER_ID, THIRD_REALITY_METERING_CLUSTER_ID,
    THIRD_REALITY_RADAR_CLUSTER_ID, UNIT_TESTING_CLUSTER_ID, WAGO_ALT_CLUSTER_ID,
    WAGO_ATTR_BLIND_TYPE, WAGO_ATTR_MANUAL_MODE, WAGO_ATTR_SLAT_ROTATION_TIME,
    WAGO_ATTR_TRAVEL_TIME_DOWN, WAGO_ATTR_TRAVEL_TIME_UP, WAGO_CLUSTER_ID,
    WEBRTC_TRANSPORT_PROVIDER_CLUSTER_ID, WEBRTC_TRANSPORT_REQUESTOR_CLUSTER_ID,
    WINDOW_COVERING_CLUSTER_ID, YEELIGHT_BASIC_CLUSTER_ID, YEELIGHT_BASIC_CONFIG_CLUSTER_ID,
    YEELIGHT_CUBE_CONTROL_CLUSTER_ID, YEELIGHT_ENHANCED_COLOR_EFFECT_CONFIG_V2_CLUSTER_ID,
    YEELIGHT_OVER_THE_AIR_CLUSTER_ID, all_custom_cluster_schemas, custom_cluster_extensions,
    custom_cluster_schemas,
};

#[test]
fn registry_indexes_all_standard_and_custom_clusters() {
    let registry = ClusterCodecRegistry::new();

    // Verify all 18 canonical @matter-server/custom-clusters schemas
    let canonical_custom = custom_cluster_schemas();
    assert_eq!(canonical_custom.len(), 18);

    // Standard Matter 1.6 clusters required by spec
    let required_standard: &[(u32, &str)] = &[
        (3, "Identify"),
        (4, "Groups"),
        (6, "OnOff"),
        (8, "LevelControl"),
        (29, "Descriptor"),
        (30, "Binding"),
        (31, "AccessControl"),
        (40, "BasicInformation"),
        (41, "OtaSoftwareUpdateProvider"),
        (42, "OtaSoftwareUpdateRequestor"),
        (48, "GeneralCommissioning"),
        (49, "NetworkCommissioning"),
        (51, "GeneralDiagnostics"),
        (52, "SoftwareDiagnostics"),
        (53, "ThreadNetworkDiagnostics"),
        (54, "WiFiNetworkDiagnostics"),
        (55, "EthernetNetworkDiagnostics"),
        (56, "TimeSynchronization"),
        (57, "BridgedDeviceBasicInformation"),
        (60, "AdministratorCommissioning"),
        (62, "OperationalCredentials"),
        (63, "GroupKeyManagement"),
        (64, "FixedLabel"),
        (65, "UserLabel"),
        (69, "BooleanState"),
        (70, "IcdManagement"),
        (98, "ScenesManagement"),
        (144, "ElectricalPowerMeasurement"),
        (145, "ElectricalEnergyMeasurement"),
        (257, "DoorLock"),
        (258, "WindowCovering"),
        (513, "Thermostat"),
        (768, "ColorControl"),
        (1026, "TemperatureMeasurement"),
        (1029, "RelativeHumidityMeasurement"),
        (1030, "OccupancySensing"),
        (
            CAMERA_AV_STREAM_MANAGEMENT_CLUSTER_ID,
            "CameraAvStreamManagement",
        ),
        (
            WEBRTC_TRANSPORT_PROVIDER_CLUSTER_ID,
            "WebRtcTransportProvider",
        ),
        (
            WEBRTC_TRANSPORT_REQUESTOR_CLUSTER_ID,
            "WebRtcTransportRequestor",
        ),
        (CHIME_CLUSTER_ID, "Chime"),
    ];

    for &(id, name) in required_standard {
        let by_id = registry
            .cluster(id)
            .unwrap_or_else(|| panic!("missing standard cluster ID {id} ({name})"));
        assert!(
            !by_id.is_custom,
            "standard cluster {id} should not be marked custom"
        );
        let by_name = registry
            .cluster_by_name(name)
            .unwrap_or_else(|| panic!("missing standard cluster name {name}"));
        assert_eq!(by_name.id, id);
        // Every cluster also exposes global attributes
        assert!(registry.attribute(id, GLOBAL_ATTR_FEATURE_MAP).is_some());
        assert!(
            registry
                .attribute(id, GLOBAL_ATTR_CLUSTER_REVISION)
                .is_some()
        );
    }

    // All custom vendor/draft clusters (canonical + alternative vendor cluster IDs)
    let required_custom_ids = [
        AQARA_AMBIENT_SENSING_CONFIGURATION_CLUSTER_ID,
        AQARA_RADAR_SENSING_UNION_CLUSTER_ID,
        AQARA_OCCUPANT_LOCATION_CLUSTER_ID,
        AQARA_LED_STRIP_CLUSTER_ID,
        AQARA_CUSTOM_CLUSTER_ID,
        DRAFT_ELECTRICAL_MEASUREMENT_CLUSTER_ID,
        EVE_CLUSTER_ID,
        EVE_WEATHER_CLUSTER_ID,
        HEIMAN_CLUSTER_ID,
        IKEA_VALVE_CALIBRATION_CLUSTER_ID,
        IKEA_CUSTOM_CLUSTER_ID,
        INOVELLI_CLUSTER_ID,
        INOVELLI_ALT_CLUSTER_ID,
        NEO_CLUSTER_ID,
        NEO_ALT_CLUSTER_ID,
        TCL_DEHUMIDIFIER_CLUSTER_ID,
        TCL_ALT_CLUSTER_ID,
        THIRD_REALITY_METERING_CLUSTER_ID,
        THIRD_REALITY_ALT_CLUSTER_ID,
        THIRD_REALITY_RADAR_CLUSTER_ID,
        UNIT_TESTING_CLUSTER_ID,
        FAULT_INJECTION_CLUSTER_ID,
        SAMPLE_MEI_CLUSTER_ID,
        WAGO_CLUSTER_ID,
        WAGO_ALT_CLUSTER_ID,
        YEELIGHT_BASIC_CLUSTER_ID,
        YEELIGHT_BASIC_CONFIG_CLUSTER_ID,
        YEELIGHT_CUBE_CONTROL_CLUSTER_ID,
        YEELIGHT_ENHANCED_COLOR_EFFECT_CONFIG_V2_CLUSTER_ID,
        YEELIGHT_OVER_THE_AIR_CLUSTER_ID,
    ];

    for cluster_id in required_custom_ids {
        let cluster = registry
            .cluster(cluster_id)
            .unwrap_or_else(|| panic!("missing custom cluster 0x{cluster_id:08x}"));
        assert!(cluster.is_custom);
    }

    // WAGO WindowCovering (0x0102) extension attributes
    for attr_id in [
        WAGO_ATTR_TRAVEL_TIME_UP,
        WAGO_ATTR_TRAVEL_TIME_DOWN,
        WAGO_ATTR_SLAT_ROTATION_TIME,
        WAGO_ATTR_MANUAL_MODE,
        WAGO_ATTR_BLIND_TYPE,
    ] {
        let attr = registry
            .attribute(WINDOW_COVERING_CLUSTER_ID, attr_id)
            .unwrap_or_else(|| panic!("missing WAGO WindowCovering extension 0x{attr_id:08x}"));
        assert!(attr.writable);
    }

    // Aqara DoorLock (0x0101) extension attributes
    assert!(
        registry
            .attribute(DOOR_LOCK_CLUSTER_ID, 0x115f_0001)
            .is_some()
    );
    assert_eq!(custom_cluster_extensions().len(), 2);
    assert!(all_custom_cluster_schemas().len() >= 18);
}

#[test]
fn eve_energy_custom_cluster_polled_float_attributes_round_trip() {
    let registry = ClusterCodecRegistry::new();
    let eve = registry.cluster(EVE_CLUSTER_ID).unwrap();
    assert_eq!(eve.id, 319_486_977);
    assert_eq!(eve.vendor_id, Some(0x130a));

    for (attr_id, expected_name, sample_val) in [
        (EVE_ATTR_VOLTAGE, "voltage", 230.5_f64),
        (EVE_ATTR_CURRENT, "current", 1.25_f64),
        (EVE_ATTR_WATT, "watt", 288.125_f64),
        (EVE_ATTR_WATT_ACCUMULATED, "wattAccumulated", 1024.75_f64),
    ] {
        let def = registry.attribute(EVE_CLUSTER_ID, attr_id).unwrap();
        assert_eq!(def.name, expected_name);
        assert_eq!(def.field_type, ClusterFieldType::Float32);
        assert!(
            !def.subscribable,
            "Eve energy attribute {expected_name} is polled, not subscribable"
        );

        let encoded = registry
            .encode_attribute_json_to_tlv(EVE_CLUSTER_ID, attr_id, &json!(sample_val))
            .unwrap();
        let decoded = registry
            .decode_attribute_owned_tlv_to_json(EVE_CLUSTER_ID, attr_id, &encoded)
            .unwrap();
        assert_eq!(decoded.as_f64().unwrap(), sample_val);
    }
}

#[test]
fn tag_based_attribute_struct_and_list_round_trip() {
    let registry = ClusterCodecRegistry::new();

    // 1. Descriptor DeviceTypeList (0/29/0): Array of Struct({0: deviceType, 1: revision})
    let device_types_json = json!([
        {"0": 14, "1": 1},
        {"0": 19, "1": 2}
    ]);
    let encoded_dt = registry
        .encode_attribute_json_to_tlv(29, 0, &device_types_json)
        .unwrap();
    let decoded_dt = registry
        .decode_attribute_owned_tlv_to_json(29, 0, &encoded_dt)
        .unwrap();
    assert_eq!(decoded_dt, device_types_json);

    // 2. OperationalCredentials Fabrics (0/62/1): tag-based struct with tag 254 fabricIndex
    let root_pk = [0x04u8; 65];
    let root_pk_b64 = BASE64.encode(root_pk);
    let fabrics_json = json!([
        {
            "1": root_pk_b64,
            "2": 4939,
            "3": 1,
            "4": 112233,
            "5": "HomeAssistant",
            "254": 1
        }
    ]);
    let encoded_fabrics = registry
        .encode_attribute_from_json(62, 1, &fabrics_json)
        .unwrap();
    let decoded_fabrics =
        registry.decode_attribute_tag_based(62, 1, &encoded_fabrics.decode_tlv_value().unwrap());
    assert_eq!(decoded_fabrics, fabrics_json);

    // 3. UnitTestingCluster structAttr (0xfff1fc05 / 0x0025)
    let ut_struct_json = json!({
        "0": 7,
        "1": true,
        "2": 2,
        "3": BASE64.encode(b"matter"),
        "4": "hello",
        "5": 5,
        "6": 3.5,
        "7": 6.25,
        "8": 9
    });
    let encoded_ut = registry
        .encode_attribute_json_to_tlv(UNIT_TESTING_CLUSTER_ID, 0x0025, &ut_struct_json)
        .unwrap();
    let decoded_ut = registry
        .decode_attribute_owned_tlv_to_json(UNIT_TESTING_CLUSTER_ID, 0x0025, &encoded_ut)
        .unwrap();
    assert_eq!(decoded_ut, ut_struct_json);
}

#[test]
fn name_based_command_and_event_conversion_with_field_name_overrides() {
    let registry = ClusterCodecRegistry::new();

    // Verify FIELD_NAME_OVERRIDES helper behavior
    assert!(!FIELD_NAME_OVERRIDES.is_empty());
    assert_eq!(matter_name_to_property_field("vendorID"), "vendorId");
    assert_eq!(matter_name_to_wire_field("vendorId", None), "vendorID");
    assert_eq!(
        matter_name_to_wire_field("webRtcSessionId", Some("WebRTCTransportProvider")),
        "webRTCSessionID"
    );
    assert_eq!(
        matter_name_to_wire_field("utcTime", Some("TimeSynchronization")),
        "UTCTime"
    );
    assert_eq!(
        matter_name_to_wire_field("dstOffsetRequired", Some("TimeSynchronization")),
        "DSTOffsetRequired"
    );
    assert_eq!(
        matter_name_to_wire_field("pinCode", Some("DoorLock")),
        "PINCode"
    );
    assert_eq!(canonical_key("web_rtc_session_id"), "webrtcsessionid");

    // 1. WebRTCTransportProvider SolicitOfferResponse (command_id 0x02):
    // webRtcSessionId -> emits both "webRTCSessionID" and "webRtcSessionId"
    let solicit_resp_tlv = TlvValue::Struct(vec![
        (0, TlvValue::Unsigned(42)),
        (1, TlvValue::Bool(false)),
        (2, TlvValue::Unsigned(1)),
        (3, TlvValue::Null),
    ]);
    let solicit_json = registry.decode_command_tlv_to_json(
        WEBRTC_TRANSPORT_PROVIDER_CLUSTER_ID,
        0x02,
        &solicit_resp_tlv,
    );
    assert_eq!(solicit_json["webRTCSessionID"], json!(42));
    assert_eq!(solicit_json["webRtcSessionId"], json!(42));
    assert_eq!(solicit_json["deferredOffer"], json!(false));
    assert_eq!(solicit_json["videoStreamID"], json!(1));
    assert_eq!(solicit_json["videoStreamId"], json!(1));
    assert_eq!(solicit_json["audioStreamID"], serde_json::Value::Null);
    assert_eq!(solicit_json["audioStreamId"], serde_json::Value::Null);

    // 2. TimeSynchronization setTimeZoneResponse (command_id 0x03):
    // dstOffsetRequired -> emits both "DSTOffsetRequired" and "dstOffsetRequired"
    let tz_resp_tlv = TlvValue::Struct(vec![(0, TlvValue::Bool(true))]);
    let tz_json = registry.decode_command_or_event_name_based(56, 0x03, &tz_resp_tlv);
    assert_eq!(tz_json["DSTOffsetRequired"], json!(true));
    assert_eq!(tz_json["dstOffsetRequired"], json!(true));

    // 3. Incoming command accepts snake_case, camelCase, or wire_name keys
    let (cmd_id, cmd_tlv, timed) = registry
        .encode_command_json_to_tlv(
            257, // DoorLock
            "lock_door",
            &json!({ "PINCode": "hex:31323334" }),
        )
        .unwrap();
    assert_eq!(cmd_id, 0x00);
    assert!(timed, "DoorLock commands must require timed invoke");
    let decoded_lock = registry
        .decode_command_owned_tlv_to_json(257, 0x00, &cmd_tlv.unwrap())
        .unwrap();
    assert_eq!(decoded_lock["PINCode"], json!(BASE64.encode(b"1234")));
    assert_eq!(decoded_lock["pinCode"], json!(BASE64.encode(b"1234")));

    // 4. AqaraOccupantLocationCluster event 0x00 (locationInfo) with AqaraTargetStruct
    let event_tlv = TlvValue::Struct(vec![(
        0,
        TlvValue::List(vec![(
            None,
            TlvValue::Struct(vec![
                (0, TlvValue::Unsigned(3)),
                (1, TlvValue::Signed(-120)),
                (2, TlvValue::Signed(450)),
                (3, TlvValue::Signed(170)),
                (4, TlvValue::Unsigned(1)),
            ]),
        )]),
    )]);
    let event_json =
        registry.decode_event_tlv_to_json(AQARA_OCCUPANT_LOCATION_CLUSTER_ID, 0x00, &event_tlv);
    let target = &event_json["targets"][0];
    assert_eq!(target["targetID"], json!(3));
    assert_eq!(target["targetId"], json!(3));
    assert_eq!(target["x"], json!(-120));
    assert_eq!(target["y"], json!(450));
    assert_eq!(target["z"], json!(170));
    assert_eq!(target["activityState"], json!(1));
}

// Matter `epoch-us` and `epoch-s` values count microseconds and seconds since 2000-01-01T00:00:00Z
// (Matter Core sections 7.19.2.3 and 7.19.2.4). matterjs-server and python-matter-server serve and
// accept them on `/ws` exactly as a device reports them (research 05,
// `.scratch/matter-rs-server/research/05-epoch-typed-attribute-wire-representation.md`). Each
// expected value below is a literal checked with Python 3 `datetime` against the Matter epoch, or
// the reference servers' own output that research 05 recorded.

/// 2024-11-05T08:49:37Z as epoch-us, which both reference servers serve unchanged for `0/56/0` and
/// send unchanged in `SetUTCTime` (research 05 sections 2.6 and 3.5).
/// Python: (datetime(2024, 11, 5, 8, 49, 37, tzinfo=timezone.utc)
///     - datetime(2000, 1, 1, tzinfo=timezone.utc)) // timedelta(microseconds=1) == 784111777000000
const UTC_TIME_US: u64 = 784_111_777_000_000;

/// TLV of [`UTC_TIME_US`] as both reference servers encode it, an anonymous 8-byte unsigned integer
/// (research 05 sections 2.6 and 3.5).
/// Python: (bytes([0x07]) + (784111777000000).to_bytes(8, "little")).hex() == "0740aaee3f25c90200"
const UTC_TIME_US_TLV_HEX: &str = "0740aaee3f25c90200";

/// 2024-11-05T08:49:37Z as epoch-s, the `EndTimestamp` both reference servers serve unchanged in
/// `CumulativeEnergyMeasured` (research 05 sections 2.6 and 3.5).
/// Python: (datetime(2024, 11, 5, 8, 49, 37, tzinfo=timezone.utc)
///     - datetime(2000, 1, 1, tzinfo=timezone.utc)) // timedelta(seconds=1) == 784111777
const UTC_TIME_S: u64 = 784_111_777;

/// 2024-11-05T08:40:00Z as epoch-s, the `StartTimestamp` both reference servers serve unchanged in
/// `CumulativeEnergyMeasured` (research 05 sections 2.6 and 3.5).
/// Python: (datetime(2024, 11, 5, 8, 40, tzinfo=timezone.utc)
///     - datetime(2000, 1, 1, tzinfo=timezone.utc)) // timedelta(seconds=1) == 784111200
const ENERGY_START_S: u64 = 784_111_200;

/// `0/56/7` (`LocalTime`, epoch-us) at [`UTC_TIME_US`] in Europe/Berlin (UTC+1): 09:49:37.
/// Python: (datetime(2024, 11, 5, 9, 49, 37, tzinfo=timezone.utc)
///     - datetime(2000, 1, 1, tzinfo=timezone.utc)) // timedelta(microseconds=1) == 784115377000000
const LOCAL_TIME_US: u64 = 784_115_377_000_000;

/// `DSTOffsetStruct.ValidUntil` (epoch-us): 2024-10-27T01:00:00Z, the end of Central European
/// Summer Time in 2024.
/// Python: (datetime(2024, 10, 27, 1, 0, tzinfo=timezone.utc)
///     - datetime(2000, 1, 1, tzinfo=timezone.utc)) // timedelta(microseconds=1) == 783306000000000
const DST_VALID_UNTIL_US: u64 = 783_306_000_000_000;

/// `CumulativeEnergyResetStruct.ImportedResetTimestamp` (epoch-s): 2024-11-04T01:46:40Z.
/// Python: (datetime(2024, 11, 4, 1, 46, 40, tzinfo=timezone.utc)
///     - datetime(2000, 1, 1, tzinfo=timezone.utc)) // timedelta(seconds=1) == 784000000
const IMPORTED_RESET_S: u64 = 784_000_000;

/// `EnergyMeasurementStruct` of 12345678 mWh between [`ENERGY_START_S`] and [`UTC_TIME_S`].
fn energy_measurement_tlv() -> TlvValue {
    TlvValue::Struct(vec![
        (0, TlvValue::Signed(12_345_678)),
        (1, TlvValue::Unsigned(ENERGY_START_S)),
        (2, TlvValue::Unsigned(UTC_TIME_S)),
    ])
}

#[test]
fn epoch_s_and_epoch_us_decode_as_raw_matter_epoch() {
    let registry = ClusterCodecRegistry::new();

    // `(cluster, attribute, TLV a device reports, tag-based JSON both reference servers serve)`.
    let attributes = [
        (
            0x0038,
            0x0000,
            TlvValue::Unsigned(UTC_TIME_US),
            json!(UTC_TIME_US),
        ),
        (
            0x0038,
            0x0005,
            TlvValue::List(vec![(
                None,
                TlvValue::Struct(vec![
                    (0, TlvValue::Signed(3600)),
                    (1, TlvValue::Unsigned(0)),
                    (2, TlvValue::Utf8("Europe/Berlin".to_string())),
                ]),
            )]),
            json!([{"0": 3600, "1": 0, "2": "Europe/Berlin"}]),
        ),
        (
            0x0038,
            0x0006,
            TlvValue::List(vec![(
                None,
                TlvValue::Struct(vec![
                    (0, TlvValue::Signed(3600)),
                    (1, TlvValue::Unsigned(0)),
                    (2, TlvValue::Unsigned(DST_VALID_UNTIL_US)),
                ]),
            )]),
            json!([{"0": 3600, "1": 0, "2": DST_VALID_UNTIL_US}]),
        ),
        (
            0x0038,
            0x0007,
            TlvValue::Unsigned(LOCAL_TIME_US),
            json!(LOCAL_TIME_US),
        ),
        (
            0x0091,
            0x0001,
            energy_measurement_tlv(),
            json!({"0": 12_345_678, "1": ENERGY_START_S, "2": UTC_TIME_S}),
        ),
        (
            0x0091,
            0x0005,
            TlvValue::Struct(vec![
                (0, TlvValue::Unsigned(IMPORTED_RESET_S)),
                (1, TlvValue::Null),
            ]),
            json!({"0": IMPORTED_RESET_S, "1": null}),
        ),
    ];
    for (cluster_id, attr_id, reported, served) in attributes {
        assert_eq!(
            registry.decode_attribute_tlv_to_json(cluster_id, attr_id, &reported),
            served,
            "0/{cluster_id}/{attr_id}"
        );
    }

    // GroupKeyManagement (`0x003F`) `KeySetReadResponse` (`0x02`); a device answers the epoch keys
    // with null.
    let key_set_read_response = TlvValue::Struct(vec![(
        0,
        TlvValue::Struct(vec![
            (0, TlvValue::Unsigned(42)),
            (1, TlvValue::Unsigned(0)),
            (2, TlvValue::Null),
            (3, TlvValue::Unsigned(UTC_TIME_US)),
            (4, TlvValue::Null),
            (5, TlvValue::Null),
            (6, TlvValue::Null),
            (7, TlvValue::Null),
        ]),
    )]);
    let decoded = registry.decode_command_tlv_to_json(0x003F, 0x02, &key_set_read_response);
    assert_eq!(
        decoded["groupKeySet"]["epochStartTime0"],
        json!(UTC_TIME_US),
        "{decoded}"
    );

    // ElectricalEnergyMeasurement (`0x0091`) event `CumulativeEnergyMeasured` (`0x00`), as
    // matterjs-server serves its data (research 05 section 2.6).
    let event = registry.decode_event_tlv_to_json(
        0x0091,
        0x00,
        &TlvValue::Struct(vec![(0, energy_measurement_tlv())]),
    );
    assert_eq!(
        event,
        json!({
            "energyImported": {
                "energy": 12_345_678,
                "startTimestamp": ENERGY_START_S,
                "endTimestamp": UTC_TIME_S
            }
        })
    );
}

#[test]
fn epoch_s_and_epoch_us_encode_raw_matter_epoch_as_unsigned_tlv() {
    let registry = ClusterCodecRegistry::new();

    let utc_time = registry
        .encode_attribute_json_to_tlv(0x0038, 0x0000, &json!(UTC_TIME_US))
        .unwrap();
    assert_eq!(hex::encode(utc_time.as_bytes()), UTC_TIME_US_TLV_HEX);

    let (command_id, request, timed) = registry
        .encode_command_request(
            0x0038,
            "setUtcTime",
            &json!({"UTCTime": UTC_TIME_US, "granularity": 3}),
        )
        .unwrap();
    assert_eq!((command_id, timed), (0x00, false));
    assert_eq!(
        request.unwrap().decode_tlv_value().unwrap(),
        TlvValue::Struct(vec![
            (0, TlvValue::Unsigned(UTC_TIME_US)),
            (1, TlvValue::Unsigned(3)),
        ])
    );

    // Group key set 42 with a dummy 16-byte epoch key.
    let (_, request, _) = registry
        .encode_command_request(
            0x003F,
            "keySetWrite",
            &json!({
                "groupKeySet": {
                    "groupKeySetID": 42,
                    "groupKeySecurityPolicy": 0,
                    "epochKey0": "hex:d0d1d2d3d4d5d6d7d8d9dadbdcdddedf",
                    "epochStartTime0": UTC_TIME_US,
                    "epochKey1": null,
                    "epochStartTime1": null,
                    "epochKey2": null,
                    "epochStartTime2": null
                }
            }),
        )
        .unwrap();
    assert_eq!(
        request.unwrap().decode_tlv_value().unwrap(),
        TlvValue::Struct(vec![(
            0,
            TlvValue::Struct(vec![
                (0, TlvValue::Unsigned(42)),
                (1, TlvValue::Unsigned(0)),
                (
                    2,
                    TlvValue::Octets(hex::decode("d0d1d2d3d4d5d6d7d8d9dadbdcdddedf").unwrap()),
                ),
                (3, TlvValue::Unsigned(UTC_TIME_US)),
                (4, TlvValue::Null),
                (5, TlvValue::Null),
                (6, TlvValue::Null),
                (7, TlvValue::Null),
            ]),
        )])
    );
}

#[test]
fn epoch_s_and_epoch_us_reject_values_outside_their_unsigned_range() {
    let registry = ClusterCodecRegistry::new();

    let negative_epoch_us = registry.encode_command_request(
        0x0038,
        "setUtcTime",
        &json!({"UTCTime": -1, "granularity": 3}),
    );
    assert!(
        matches!(negative_epoch_us, Err(CodecError::OutOfRange { .. })),
        "setUtcTime UTCTime -1: {negative_epoch_us:?}"
    );

    // UnitTesting `epoch_s` (`0x0021`) is unsigned 32-bit and `epoch_us` (`0x0020`) unsigned
    // 64-bit. Python: 2**32 == 4294967296 and 2**64 == 18446744073709551616.
    for (attr_id, value) in [
        (0x0021, json!(-1)),
        (0x0021, json!(4_294_967_296_u64)),
        (
            0x0020,
            serde_json::from_str::<serde_json::Value>("18446744073709551616").unwrap(),
        ),
    ] {
        let result =
            registry.encode_attribute_json_to_tlv(UNIT_TESTING_CLUSTER_ID, attr_id, &value);
        assert!(
            matches!(result, Err(CodecError::OutOfRange { .. })),
            "UnitTesting {attr_id:#06x} = {value}: {result:?}"
        );
    }
}

#[test]
fn unit_testing_cluster_models_epoch_and_boolean_attributes_at_their_sdk_ids() {
    // CHIP SDK `src/app/zap-templates/zcl/data-model/chip/test-cluster.xml`
    // (`project-chip/connectedhomeip@06523c2`, lines 180-181 and 194-199): `epoch_us` `0x0020`,
    // `epoch_s` `0x0021`, `timed_write_boolean` `0x0030`, and `general_error_boolean` `0x0031`.
    let registry = ClusterCodecRegistry::new();

    for (attr_id, value) in [(0x0020, UTC_TIME_US), (0x0021, UTC_TIME_S)] {
        let encoded = registry
            .encode_attribute_json_to_tlv(UNIT_TESTING_CLUSTER_ID, attr_id, &json!(value))
            .unwrap();
        assert_eq!(
            encoded.decode_tlv_value().unwrap(),
            TlvValue::Unsigned(value)
        );
        assert_eq!(
            registry
                .decode_attribute_owned_tlv_to_json(UNIT_TESTING_CLUSTER_ID, attr_id, &encoded)
                .unwrap(),
            json!(value)
        );
    }

    for attr_id in [0x0030, 0x0031] {
        let encoded = registry
            .encode_attribute_json_to_tlv(UNIT_TESTING_CLUSTER_ID, attr_id, &json!(true))
            .unwrap_or_else(|err| panic!("UnitTesting {attr_id:#06x} = true: {err}"));
        assert_eq!(encoded.decode_tlv_value().unwrap(), TlvValue::Bool(true));
        assert_eq!(
            registry.decode_attribute_tlv_to_json(
                UNIT_TESTING_CLUSTER_ID,
                attr_id,
                &TlvValue::Bool(true)
            ),
            json!(true)
        );
    }
}

#[test]
fn bitmap32_packing_and_unpacking_and_octet_string_encodings() {
    let registry = ClusterCodecRegistry::new();

    // 1. Bitmap32 from packed u32 and from boolean-flag object
    let encoded_from_u32 = registry
        .encode_attribute_json_to_tlv(70, GLOBAL_ATTR_FEATURE_MAP, &json!(0x05))
        .unwrap();
    assert_eq!(
        encoded_from_u32.decode_tlv_value().unwrap(),
        TlvValue::Unsigned(5)
    );

    let encoded_from_flags = registry
        .encode_attribute_json_to_tlv(
            70,
            GLOBAL_ATTR_FEATURE_MAP,
            &json!({
                "checkInProtocolSupport": true,
                "userActiveModeTrigger": false,
                "longIdleTimeSupport": true
            }),
        )
        .unwrap();
    assert_eq!(
        encoded_from_flags.decode_tlv_value().unwrap(),
        TlvValue::Unsigned(5)
    );
    let decoded_bitmap = registry
        .decode_attribute_owned_tlv_to_json(70, GLOBAL_ATTR_FEATURE_MAP, &encoded_from_flags)
        .unwrap();
    assert_eq!(decoded_bitmap, json!(5));

    // Also test generic bit0/bit3 boolean flags
    let encoded_generic_bits = registry
        .encode_attribute_json_to_tlv(
            UNIT_TESTING_CLUSTER_ID,
            0x0003,
            &json!({"bit0": true, "bit3": true, "bit1": false}),
        )
        .unwrap();
    assert_eq!(
        encoded_generic_bits.decode_tlv_value().unwrap(),
        TlvValue::Unsigned(9)
    );

    // 2. OctetString base64 and "hex:<hex>" round-trip
    let raw_bytes = [0xDE, 0xAD, 0xBE, 0xEF];
    let from_hex = registry
        .encode_attribute_json_to_tlv(UNIT_TESTING_CLUSTER_ID, 0x0019, &json!("hex:deadbeef"))
        .unwrap();
    let decoded_b64 = registry
        .decode_attribute_owned_tlv_to_json(UNIT_TESTING_CLUSTER_ID, 0x0019, &from_hex)
        .unwrap();
    assert_eq!(decoded_b64, json!(BASE64.encode(raw_bytes)));

    let from_b64 = registry
        .encode_attribute_json_to_tlv(UNIT_TESTING_CLUSTER_ID, 0x0019, &decoded_b64)
        .unwrap();
    assert_eq!(from_b64, from_hex);

    // Odd-length hex is rejected with InvalidByteEncoding
    let err = registry
        .encode_attribute_json_to_tlv(UNIT_TESTING_CLUSTER_ID, 0x0019, &json!("hex:abc"))
        .unwrap_err();
    assert!(matches!(err, CodecError::InvalidByteEncoding(_)));
}

#[test]
fn u64_and_128_bit_integers_and_unmodeled_fallback() {
    let registry = ClusterCodecRegistry::new();

    // Large 64-bit integer (> 2^53 - 1) on YeelightEnhancedColorEffectConfigV2Cluster effectId
    let big_u64: u64 = 0x1234_5678_9ABC_DEF0;
    let encoded_u64 = registry
        .encode_attribute_json_to_tlv(
            YEELIGHT_ENHANCED_COLOR_EFFECT_CONFIG_V2_CLUSTER_ID,
            0x1312_0000,
            &json!(big_u64),
        )
        .unwrap();
    let decoded_u64 = registry
        .decode_attribute_owned_tlv_to_json(
            YEELIGHT_ENHANCED_COLOR_EFFECT_CONFIG_V2_CLUSTER_ID,
            0x1312_0000,
            &encoded_u64,
        )
        .unwrap();
    assert_eq!(decoded_u64.as_u64(), Some(big_u64));
    let serialized = serde_json::to_string(&decoded_u64).unwrap();
    assert_eq!(serialized, big_u64.to_string());

    // Unmodeled cluster fallback preserves structs as tag-keyed JSON and encodes bytes as base64
    let unknown_cluster_id = 0x9999_fc99;
    let raw_tlv = TlvValue::Struct(vec![
        (0, TlvValue::Octets(vec![1, 2, 3])),
        (
            1,
            TlvValue::List(vec![
                (None, TlvValue::Unsigned(10)),
                (None, TlvValue::Utf8("abc".to_string())),
            ]),
        ),
    ]);
    let fallback_json = registry.decode_attribute_tlv_to_json(unknown_cluster_id, 1, &raw_tlv);
    assert_eq!(
        fallback_json,
        json!({
            "0": BASE64.encode([1, 2, 3]),
            "1": [10, "abc"]
        })
    );
}

#[test]
fn wildcard_attribute_path_expansion_and_node_derivation_helpers() {
    let registry = ClusterCodecRegistry::new();

    let mut attrs = BTreeMap::new();
    attrs.insert("0/29/0".to_string(), json!([{"0": 22, "1": 1}]));
    attrs.insert("0/29/1".to_string(), json!([29, 40]));
    attrs.insert("0/29/3".to_string(), json!([1, 2]));
    attrs.insert("0/40/1".to_string(), json!("Aqara"));
    attrs.insert("0/40/21".to_string(), json!(0x0104_0200_u64));
    attrs.insert("1/29/0".to_string(), json!([{"0": 14, "1": 1}])); // Aggregator 0x000e
    attrs.insert("1/29/3".to_string(), json!([2]));
    attrs.insert("1/6/0".to_string(), json!(true));
    attrs.insert("2/6/0".to_string(), json!(false));

    // Wildcard expansions with "*", 65535 (0xffff), and 4294967295 (0xffffffff)
    let all_on_off = expand_wildcard_attribute_path("*/6/0", &attrs).unwrap();
    assert_eq!(all_on_off.len(), 2);
    assert_eq!(all_on_off.get("1/6/0"), Some(&json!(true)));
    assert_eq!(all_on_off.get("2/6/0"), Some(&json!(false)));

    let numeric_wild = expand_wildcard_attribute_path("65535/6/4294967295", &attrs).unwrap();
    assert_eq!(numeric_wild, all_on_off);

    let ep0_basic = expand_wildcard_attribute_paths(&["0/40/*"], &attrs).unwrap();
    assert_eq!(ep0_basic.len(), 2);

    // EndpointTree-backed wildcard expansion
    let tree = EndpointTree {
        node_id: 1,
        endpoints: vec![EndpointDescriptorRecord {
            node_id: 1,
            endpoint_id: 1,
            device_types: vec![DeviceTypeEntry {
                device_type_id: 0x0100,
                revision: 1,
            }],
            server_clusters: vec![6],
            client_clusters: Vec::new(),
            parts_list: Vec::new(),
            tag_list: Vec::new(),
        }],
    };
    let expanded_paths = registry
        .expand_wildcard_paths_with_tree("1/6/*", Some(&tree), &attrs)
        .unwrap();
    assert!(expanded_paths.iter().any(|p| p.as_str() == "1/6/0"));
    assert!(expanded_paths.iter().any(|p| p.as_str() == "1/6/16385")); // 0x4001 onTime

    // Node derivation helpers
    assert!(is_bridge_node(&attrs));
    assert_eq!(determine_matter_version(&attrs), Some("1.4.2".to_string()));
    let parents = compute_endpoint_parents(&attrs);
    assert_eq!(parents.get("1"), Some(&0));
    assert_eq!(parents.get("2"), Some(&1));

    let ts = get_date_as_string(UNIX_EPOCH + Duration::from_millis(1_704_067_200_123));
    assert_eq!(ts, "2024-01-01T00:00:00.123000");
}

#[test]
fn diagnostic_snapshot_enforces_deny_unknown_fields_and_invariants() {
    let mut registry = ClusterCodecRegistry::new();
    let snap = registry.diagnostic_snapshot();
    snap.validate().unwrap();
    assert!(snap.standard_cluster_count >= 30);
    assert!(snap.custom_cluster_count >= 18);
    assert_eq!(
        snap.total_cluster_count,
        snap.standard_cluster_count + snap.custom_cluster_count
    );

    let json_str = serde_json::to_string(&snap).unwrap();
    let round_trip: ClusterCodecRegistrySnapshot = serde_json::from_str(&json_str).unwrap();
    assert_eq!(round_trip, snap);

    // Unknown fields must be rejected
    let mut raw_obj: serde_json::Value = serde_json::from_str(&json_str).unwrap();
    raw_obj
        .as_object_mut()
        .unwrap()
        .insert("unexpected_field".to_string(), json!(1));
    assert!(serde_json::from_value::<ClusterCodecRegistrySnapshot>(raw_obj).is_err());

    // Custom registration updates snapshot deterministically
    let custom =
        CustomClusterSchema::new_custom(0x1999_fc01, "SyntheticVendorCluster", Some(0x1999))
            .with_attributes(vec![CustomAttributeDef::read_write(
                0x0001,
                "syntheticValue",
                ClusterFieldType::UInt16,
            )])
            .with_commands(vec![CustomCommandDef::new(
                0x00,
                "syntheticPing",
                vec![ClusterFieldSchema::new(
                    0,
                    "nonce",
                    ClusterFieldType::UInt32,
                )],
            )])
            .with_events(vec![CustomEventDef::new(
                0x00,
                "syntheticPong",
                vec![ClusterFieldSchema::new(
                    0,
                    "nonce",
                    ClusterFieldType::UInt32,
                )],
            )]);
    registry.register_cluster(custom);
    let snap_after = registry.diagnostic_snapshot();
    snap_after.validate().unwrap();
    assert_eq!(
        snap_after.custom_cluster_count,
        snap.custom_cluster_count + 1
    );
}
