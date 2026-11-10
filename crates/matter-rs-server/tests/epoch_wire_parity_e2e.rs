//! Epoch-typed values on `/ws` through the primary testing seam (`MatterServer` +
//! `MatterWsClient` + `VirtualFabricNetwork`).
//!
//! Matter `epoch-us` and `epoch-s` values count microseconds and seconds since
//! 2000-01-01T00:00:00Z (Matter Core sections 7.19.2.3 and 7.19.2.4). matterjs-server
//! (`matter-js/matterjs-server@0bd06f2` on matter.js `0.18.0`) and python-matter-server
//! (`home-assistant-libs/python-matter-server@4c820ed` on CHIP SDK `v1.4.2.0`) serve them on `/ws`
//! exactly as a device reports them and send `/ws` input to the device unchanged
//! (`.scratch/matter-rs-server/research/05-epoch-typed-attribute-wire-representation.md`). These
//! tests apply device reports to the Attribute Cache of a commissioned virtual node and check every
//! message that carries an epoch-typed value. Every expected value is a literal: checked with
//! Python 3 `datetime` against the Matter epoch (each comment gives the expression), or the
//! reference servers' own output that research 05 recorded.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use matter_rs_server::{CliOptions, MatterServer, MatterServerBuilder};
use rs_matter_controller::domain::{Discriminator, Passcode};
use rs_matter_controller::onboarding::OnboardingPayload;
use rs_matter_controller::rs_matter::tlv::TlvValue;
use rs_matter_controller::subscription::{DecodedAttrReport, EventRecord, OwnedTlv};
use rs_matter_controller::virtual_net::{VirtualCommissionableDevice, VirtualFabricNetwork};
use rs_matter_ws_client::{ApiCommand, EventMessage, EventName, MatterWsClient, ServerErrorCode};
use rs_matter_ws_controller::custom_clusters::UNIT_TESTING_CLUSTER_ID;
use serde_json::json;
use tokio::sync::broadcast;

/// `0/56/0` (`TimeSynchronization.UTCTime`, epoch-us): 2024-11-05T08:49:37Z. Both reference
/// servers serve this raw value unchanged and send it unchanged in `SetUTCTime` (research 05
/// sections 2.6 and 3.5).
/// Python: (datetime(2024, 11, 5, 8, 49, 37, tzinfo=timezone.utc)
///     - datetime(2000, 1, 1, tzinfo=timezone.utc)) // timedelta(microseconds=1) == 784111777000000
const UTC_TIME_US: u64 = 784_111_777_000_000;

/// A later `0/56/0` report, one hour after [`UTC_TIME_US`]: 2024-11-05T09:49:37Z.
/// Python: (datetime(2024, 11, 5, 9, 49, 37, tzinfo=timezone.utc)
///     - datetime(2000, 1, 1, tzinfo=timezone.utc)) // timedelta(microseconds=1) == 784115377000000
const LATER_UTC_TIME_US: u64 = 784_115_377_000_000;

/// `0/56/7` (`TimeSynchronization.LocalTime`, epoch-us) at [`UTC_TIME_US`] in Europe/Berlin, whose
/// `TimeZone` offset is 3600 s and whose DST offset ended on 2024-10-27: 09:49:37 local time.
/// Python: (datetime(2024, 11, 5, 9, 49, 37, tzinfo=timezone.utc)
///     - datetime(2000, 1, 1, tzinfo=timezone.utc)) // timedelta(microseconds=1) == 784115377000000
const LOCAL_TIME_US: u64 = 784_115_377_000_000;

/// `0/56/6` `DSTOffsetStruct.ValidUntil` (epoch-us): 2024-10-27T01:00:00Z, the end of Central
/// European Summer Time in 2024.
/// Python: (datetime(2024, 10, 27, 1, 0, tzinfo=timezone.utc)
///     - datetime(2000, 1, 1, tzinfo=timezone.utc)) // timedelta(microseconds=1) == 783306000000000
const DST_VALID_UNTIL_US: u64 = 783_306_000_000_000;

/// `EnergyMeasurementStruct.StartTimestamp` (epoch-s): 2024-11-05T08:40:00Z. Both reference servers
/// serve it unchanged in `CumulativeEnergyMeasured` (research 05 sections 2.6 and 3.5).
/// Python: (datetime(2024, 11, 5, 8, 40, tzinfo=timezone.utc)
///     - datetime(2000, 1, 1, tzinfo=timezone.utc)) // timedelta(seconds=1) == 784111200
const ENERGY_START_S: u64 = 784_111_200;

/// `EnergyMeasurementStruct.EndTimestamp` (epoch-s): 2024-11-05T08:49:37Z. Both reference servers
/// serve it unchanged in `CumulativeEnergyMeasured` (research 05 sections 2.6 and 3.5).
/// Python: (datetime(2024, 11, 5, 8, 49, 37, tzinfo=timezone.utc)
///     - datetime(2000, 1, 1, tzinfo=timezone.utc)) // timedelta(seconds=1) == 784111777
const ENERGY_END_S: u64 = 784_111_777;

/// `0/145/5` `CumulativeEnergyResetStruct.ImportedResetTimestamp` (epoch-s): 2024-11-04T01:46:40Z.
/// Python: (datetime(2024, 11, 4, 1, 46, 40, tzinfo=timezone.utc)
///     - datetime(2000, 1, 1, tzinfo=timezone.utc)) // timedelta(seconds=1) == 784000000
const IMPORTED_RESET_S: u64 = 784_000_000;

/// `EnergyMeasurementStruct.Energy` in mWh, the energy of research 05's reference server output.
const ENERGY_MWH: i64 = 12_345_678;

/// ElectricalEnergyMeasurement (`0x0091`) event `CumulativeEnergyMeasured` (`0x00`).
const CUMULATIVE_ENERGY_MEASURED_EVENT_ID: u32 = 0x00;

/// An epoch-typed attribute on Endpoint 0: the TLV a device reports, and the tag-based JSON that
/// both reference servers serve for it, which holds the same epoch values.
struct EpochAttribute {
    path: &'static str,
    cluster_id: u32,
    attr_id: u32,
    reported: TlvValue,
    served: serde_json::Value,
}

/// `EnergyMeasurementStruct` of [`ENERGY_MWH`] between [`ENERGY_START_S`] and [`ENERGY_END_S`].
fn energy_measurement_tlv() -> TlvValue {
    TlvValue::Struct(vec![
        (0, TlvValue::Signed(ENERGY_MWH)),
        (1, TlvValue::Unsigned(ENERGY_START_S)),
        (2, TlvValue::Unsigned(ENERGY_END_S)),
    ])
}

fn epoch_attributes() -> Vec<EpochAttribute> {
    vec![
        EpochAttribute {
            path: "0/56/0",
            cluster_id: 0x0038,
            attr_id: 0x0000,
            reported: TlvValue::Unsigned(UTC_TIME_US),
            served: json!(UTC_TIME_US),
        },
        // `TimeZone`: one Europe/Berlin entry, valid from Matter epoch 0 (`ValidAt`).
        EpochAttribute {
            path: "0/56/5",
            cluster_id: 0x0038,
            attr_id: 0x0005,
            reported: TlvValue::List(vec![(
                None,
                TlvValue::Struct(vec![
                    (0, TlvValue::Signed(3600)),
                    (1, TlvValue::Unsigned(0)),
                    (2, TlvValue::Utf8("Europe/Berlin".to_string())),
                ]),
            )]),
            served: json!([{"0": 3600, "1": 0, "2": "Europe/Berlin"}]),
        },
        // `DSTOffset`: one hour of summer time from Matter epoch 0 (`ValidStarting`) until
        // `ValidUntil`.
        EpochAttribute {
            path: "0/56/6",
            cluster_id: 0x0038,
            attr_id: 0x0006,
            reported: TlvValue::List(vec![(
                None,
                TlvValue::Struct(vec![
                    (0, TlvValue::Signed(3600)),
                    (1, TlvValue::Unsigned(0)),
                    (2, TlvValue::Unsigned(DST_VALID_UNTIL_US)),
                ]),
            )]),
            served: json!([{"0": 3600, "1": 0, "2": DST_VALID_UNTIL_US}]),
        },
        EpochAttribute {
            path: "0/56/7",
            cluster_id: 0x0038,
            attr_id: 0x0007,
            reported: TlvValue::Unsigned(LOCAL_TIME_US),
            served: json!(LOCAL_TIME_US),
        },
        // `CumulativeEnergyImported`.
        EpochAttribute {
            path: "0/145/1",
            cluster_id: 0x0091,
            attr_id: 0x0001,
            reported: energy_measurement_tlv(),
            served: json!({"0": ENERGY_MWH, "1": ENERGY_START_S, "2": ENERGY_END_S}),
        },
        // `CumulativeEnergyReset`: imported energy reset, exported energy never reset.
        EpochAttribute {
            path: "0/145/5",
            cluster_id: 0x0091,
            attr_id: 0x0005,
            reported: TlvValue::Struct(vec![
                (0, TlvValue::Unsigned(IMPORTED_RESET_S)),
                (1, TlvValue::Null),
            ]),
            served: json!({"0": IMPORTED_RESET_S, "1": null}),
        },
    ]
}

/// `node_event` data of a `CumulativeEnergyMeasured` event whose `EnergyImported` is
/// [`energy_measurement_tlv`], as matterjs-server serves it (research 05 section 2.6:
/// `{"energyImported":{"energy":12345678,"startTimestamp":784111200,"endTimestamp":784111777}}`;
/// python-matter-server serves the same three values, section 3.5).
fn cumulative_energy_measured_data() -> serde_json::Value {
    json!({
        "energyImported": {
            "energy": ENERGY_MWH,
            "startTimestamp": ENERGY_START_S,
            "endTimestamp": ENERGY_END_S
        }
    })
}

static NEXT_SCRATCH_ID: AtomicU64 = AtomicU64::new(1);

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("crate must live under <repo>/crates/matter-rs-server")
        .to_path_buf()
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

/// Start a Matter Server on a scratch storage path with `extra_args`, commission one virtual node
/// with `commission_with_code`, and return the server, a connected client, and the node ID.
async fn start_with_commissioned_node(
    scratch: &ScopedScratchDir,
    extra_args: &[&str],
) -> (Arc<MatterServer>, MatterWsClient, u64) {
    let vnet = Arc::new(VirtualFabricNetwork::new());
    let passcode = Passcode::try_new(20_202_021).expect("passcode");
    let mut device = VirtualCommissionableDevice::new_with_valid_attestation(
        "EPOCH-WIRE-PARITY-NODE",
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
    let server = MatterServerBuilder::new(options)
        .with_virtual_network(vnet)
        .start()
        .await
        .expect("start MatterServer");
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
    (server, client, node_id)
}

/// Apply a report of `value` at `0/<cluster_id>/<attr_id>` to the Attribute Cache, as a node's
/// subscription delivers it.
async fn apply_endpoint0_report(
    server: &MatterServer,
    node_id: u64,
    cluster_id: u32,
    attr_id: u32,
    data_version: u32,
    value: &TlvValue,
) {
    server
        .controller()
        .attribute_cache()
        .apply_attribute_report(
            node_id,
            DecodedAttrReport {
                endpoint_id: 0,
                cluster_id,
                attr_id,
                data_version,
                value_tlv: OwnedTlv::from_tlv_value(value).expect("report TLV"),
            },
            None,
        )
        .await
        .expect("apply attribute report");
}

/// Wait up to 5 seconds for the next Event Notification named `name` whose data `matches`.
async fn next_event(
    events: &mut broadcast::Receiver<EventMessage>,
    name: EventName,
    matches: impl Fn(&serde_json::Value) -> bool,
) -> Option<serde_json::Value> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        let message = tokio::time::timeout(remaining, events.recv())
            .await
            .ok()?
            .ok()?;
        if message.event == name && matches(&message.data) {
            return Some(message.data);
        }
    }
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

/// Record a mismatch when `served` differs from `expected`.
fn compare(
    mismatches: &mut Vec<String>,
    what: &str,
    served: Option<&serde_json::Value>,
    expected: &serde_json::Value,
) {
    if served != Some(expected) {
        let served = served.map_or_else(|| "nothing".to_string(), ToString::to_string);
        mismatches.push(format!("{what}: served {served}, expected {expected}"));
    }
}

#[tokio::test]
async fn epoch_values_reported_by_a_commissioned_node_are_served_as_raw_matter_epoch() {
    let scratch = ScopedScratchDir::new("epoch-wire-parity-reports");
    let (server, client, node_id) = start_with_commissioned_node(&scratch, &[]).await;
    let mut events = client.subscribe_events();
    client.start_listening().await.expect("start_listening");

    let attributes = epoch_attributes();
    let mut mismatches = Vec::new();
    for attribute in &attributes {
        apply_endpoint0_report(
            &server,
            node_id,
            attribute.cluster_id,
            attribute.attr_id,
            7,
            &attribute.reported,
        )
        .await;
        let updated = next_event(&mut events, EventName::AttributeUpdated, |data| {
            data[1] == attribute.path
        })
        .await;
        compare(
            &mut mismatches,
            &format!("attribute_updated `{}`", attribute.path),
            updated.as_ref().map(|data| &data[2]),
            &attribute.served,
        );
    }

    let node = client
        .send_command(ApiCommand::GetNode, Some(json!({"node_id": node_id})))
        .await
        .expect("get_node");
    let nodes = client
        .send_command(ApiCommand::GetNodes, None)
        .await
        .expect("get_nodes");
    let listed_node = nodes
        .as_array()
        .and_then(|nodes| nodes.iter().find(|node| node["node_id"] == node_id))
        .cloned()
        .unwrap_or_default();
    let listening = client.start_listening().await.expect("start_listening");
    let listening_node = listening
        .iter()
        .find(|node| node.node_id == node_id)
        .map(|node| serde_json::to_value(node).expect("MatterNodeData JSON"))
        .unwrap_or_default();
    let paths: Vec<&str> = attributes.iter().map(|attribute| attribute.path).collect();
    let read = client
        .send_command(
            ApiCommand::ReadAttribute,
            Some(json!({"node_id": node_id, "attribute_path": paths})),
        )
        .await
        .expect("read_attribute");
    for attribute in &attributes {
        let path = attribute.path;
        for (what, served) in [
            ("get_node", node["attributes"].get(path)),
            ("get_nodes", listed_node["attributes"].get(path)),
            ("start_listening", listening_node["attributes"].get(path)),
            ("read_attribute", read.get(path)),
        ] {
            compare(
                &mut mismatches,
                &format!("{what} `{path}`"),
                served,
                &attribute.served,
            );
        }
    }

    // The event header `timestamp` is posix-ms (Unix milliseconds), not an epoch type.
    server
        .controller()
        .attribute_cache()
        .record_event(EventRecord {
            node_id,
            endpoint_id: 0,
            cluster_id: 0x0091,
            event_id: CUMULATIVE_ENERGY_MEASURED_EVENT_ID,
            event_number: 1,
            priority: 1,
            timestamp_epoch_ms: 1_730_796_577_123,
            payload_tlv: OwnedTlv::from_tlv_value(&TlvValue::Struct(vec![(
                0,
                energy_measurement_tlv(),
            )]))
            .expect("event TLV"),
        });
    let node_event = next_event(&mut events, EventName::NodeEvent, |data| {
        data["cluster_id"] == 0x0091 && data["event_id"] == CUMULATIVE_ENERGY_MEASURED_EVENT_ID
    })
    .await;
    compare(
        &mut mismatches,
        "node_event `CumulativeEnergyMeasured` data",
        node_event.as_ref().map(|data| &data["data"]),
        &cumulative_energy_measured_data(),
    );

    server.stop().await.expect("stop MatterServer");
    assert!(
        mismatches.is_empty(),
        "epoch-typed values served on /ws differ from the raw values the node reported:\n{}",
        mismatches.join("\n")
    );
}

#[tokio::test]
async fn raw_subscription_primes_and_reports_epoch_values_as_raw_matter_epoch() {
    let scratch = ScopedScratchDir::new("epoch-wire-parity-subscribe");
    let (server, client, node_id) =
        start_with_commissioned_node(&scratch, &["--disable-auto-subscription"]).await;
    apply_endpoint0_report(
        &server,
        node_id,
        0x0038,
        0x0000,
        7,
        &TlvValue::Unsigned(UTC_TIME_US),
    )
    .await;

    let mut events = client.subscribe_events();
    let primed = client
        .send_command(
            ApiCommand::Subscribe,
            Some(json!({
                "node_id": node_id,
                "attribute_paths": ["0/56/0"],
                "min_interval": 0,
                "max_interval": 60
            })),
        )
        .await
        .expect("subscribe");
    apply_endpoint0_report(
        &server,
        node_id,
        0x0038,
        0x0000,
        8,
        &TlvValue::Unsigned(LATER_UTC_TIME_US),
    )
    .await;
    let report = next_event(&mut events, EventName::SubscriptionReport, |data| {
        data["node_id"] == node_id && data["attributes"].get("0/56/0").is_some()
    })
    .await;
    server.stop().await.expect("stop MatterServer");

    assert_eq!(
        primed["attributes"]["0/56/0"],
        json!(UTC_TIME_US),
        "subscribe priming: {primed}"
    );
    assert_eq!(
        report.as_ref().map(|data| &data["attributes"]["0/56/0"]),
        Some(&json!(LATER_UTC_TIME_US)),
        "subscription_report: {report:?}"
    );
}

fn set_utc_time_command(node_id: u64, payload: serde_json::Value) -> serde_json::Value {
    json!({
        "node_id": node_id,
        "endpoint_id": 0,
        "cluster_id": 56,
        "command_name": "SetUTCTime",
        "payload": payload
    })
}

#[tokio::test]
async fn raw_matter_epoch_input_reaches_the_node_unchanged_and_negative_input_is_rejected() {
    let scratch = ScopedScratchDir::new("epoch-wire-parity-input");
    let (server, client, node_id) = start_with_commissioned_node(&scratch, &[]).await;

    // The virtual node's `SetUTCTime` stores the first unsigned field of the request as `0/56/0`
    // (upstream `rs-matter-controller` `clusters.rs`), so `read_attribute` shows the `UTCTime`
    // that the server sent. The second request changes the stored value, so the third request,
    // which uses the `utcTime` key, shows its own effect. `granularity` 3 is
    // `MillisecondsGranularity`.
    for (payload, stored) in [
        (
            json!({"UTCTime": UTC_TIME_US, "granularity": 3}),
            UTC_TIME_US,
        ),
        (
            json!({"UTCTime": LATER_UTC_TIME_US, "granularity": 3}),
            LATER_UTC_TIME_US,
        ),
        (
            json!({"utcTime": UTC_TIME_US, "granularity": 3}),
            UTC_TIME_US,
        ),
    ] {
        client
            .send_command(
                ApiCommand::DeviceCommand,
                Some(set_utc_time_command(node_id, payload.clone())),
            )
            .await
            .unwrap_or_else(|err| panic!("SetUTCTime {payload} rejected: {err:?}"));
        assert_eq!(
            read_attribute_value(&client, node_id, "0/56/0").await,
            json!(stored),
            "read_attribute `0/56/0` after SetUTCTime {payload}"
        );
    }

    let rejected = client
        .send_command(
            ApiCommand::DeviceCommand,
            Some(set_utc_time_command(
                node_id,
                json!({"UTCTime": -1, "granularity": 3}),
            )),
        )
        .await
        .expect_err("SetUTCTime with a negative UTCTime must be rejected");
    assert_eq!(
        rejected.server_error_code(),
        ServerErrorCode::InvalidArguments,
        "{rejected:?}"
    );
    assert_eq!(
        read_attribute_value(&client, node_id, "0/56/0").await,
        json!(UTC_TIME_US),
        "a rejected SetUTCTime must send nothing"
    );

    // UnitTesting (`0xFFF1FC05`) `epoch_us` (`0x0020`, the CHIP SDK's `test-cluster.xml`).
    let epoch_us_path = format!("1/{UNIT_TESTING_CLUSTER_ID}/32");
    client
        .send_command(
            ApiCommand::WriteAttribute,
            Some(
                json!({"node_id": node_id, "attribute_path": epoch_us_path, "value": UTC_TIME_US}),
            ),
        )
        .await
        .expect("write_attribute UnitTesting epoch_us");
    assert_eq!(
        read_attribute_value(&client, node_id, &epoch_us_path).await,
        json!(UTC_TIME_US),
        "read_attribute `{epoch_us_path}` after write_attribute"
    );
    let rejected = client
        .send_command(
            ApiCommand::WriteAttribute,
            Some(json!({"node_id": node_id, "attribute_path": epoch_us_path, "value": -1})),
        )
        .await
        .expect_err("write_attribute of a negative epoch_us must be rejected");
    assert_eq!(
        rejected.server_error_code(),
        ServerErrorCode::InvalidArguments,
        "{rejected:?}"
    );
    assert_eq!(
        read_attribute_value(&client, node_id, &epoch_us_path).await,
        json!(UTC_TIME_US),
        "a rejected write_attribute must send nothing"
    );

    server.stop().await.expect("stop MatterServer");
}
