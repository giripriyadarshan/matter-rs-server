//! The RCAC and ICAC that first-start migration re-mints from a python-matter-server Legacy Data
//! Store, as newly commissioned devices receive them and as migration reports them (ticket 28).
//!
//! Migration keeps the python-matter-server CA keys and certificate subjects, so a newly
//! commissioned device receives an RCAC and an ICAC with the subjects that Commissioned Nodes
//! commissioned by python-matter-server hold. But `rs-matter-controller` derives key identifiers
//! from a truncated SHA-256 where the CHIP SDK uses SHA-1, so the re-minted RCAC carries a
//! different subject key identifier: `LegacyMigrationReport` records both, and migration logs one
//! warning while they differ. Each test migrates a scratch copy under `target/test-scratch/`
//! through `MatterServer` + `MatterWsClient` + `VirtualFabricNetwork` and leaves `fixtures/`
//! byte-identical.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::path::Path;
use std::sync::Arc;

use matter_rs_server::MatterServerBuilder;
use rs_matter_controller::virtual_net::VirtualFabricNetwork;
use tracing::Level;

use support::{
    CapturedEvent, EventCapture, LocalMatterServer, ScopedScratchDir, SealKey, certificate_fields,
    commission_new_device, expected_certificate_field, golden_storage_dir, local_options_with,
    prepare_python_matter_server_storage, prepare_scratch_storage, python_matter_server_set_dir,
    read_python_matter_server_expected, snapshot_tree,
};

/// The Home Assistant add-on storage of the python-matter-server set: vendor 4939, Fabric 2 at
/// Fabric index 1.
const STORAGE_HA: &str = "storage-ha";

/// The subject key identifier of the RCAC that migration re-mints from `storage-ha`: the first 20
/// bytes of the SHA-256 of its public key, as `rs-matter-controller` derives key identifiers.
/// Derived with Python `hashlib` from the RCAC `public_key` of
/// `fixtures/compat/python-matter-server-8.1.2/expected/fabric-certificates.json`:
/// `hashlib.sha256(bytes.fromhex(public_key)).hexdigest()[:40]`.
const MIGRATED_HA_RCAC_SUBJECT_KEY_ID: &str = "96441f614b7427873dd1bd5fccb6092f7092385d";

/// The subject key identifier of the golden storage set's RCAC, which the upstream facade minted,
/// so migration re-mints it unchanged. Derived with Python `hashlib`, as above, from
/// `root_ca_public_key` of `fixtures/compat/golden-storage/expected/fabric-certificates.json`.
const GOLDEN_RCAC_SUBJECT_KEY_ID: &str = "178c60ea0498e3579c2d9ef442486385d653312e";

/// Start a Matter Server on a scratch copy of `storage-ha` as the Home Assistant add-on runs
/// python-matter-server, with `--vendorid 4939 --fabricid 2`, so it migrates the Legacy Data Store.
async fn start_storage_ha(storage_dir: &Path) -> LocalMatterServer {
    LocalMatterServer::start_with(
        MatterServerBuilder::new(local_options_with(
            storage_dir,
            &["--vendorid", "4939", "--fabricid", "2"],
        )),
        Arc::new(VirtualFabricNetwork::new()),
    )
    .await
}

/// The warnings of first-start migration about the RCAC key identifier gap.
fn rcac_key_identifier_warnings(capture: &EventCapture) -> Vec<CapturedEvent> {
    capture
        .migration_events(Level::WARN)
        .into_iter()
        .filter(|event| event.fields.contains_key("legacy_rcac_subject_key_id"))
        .collect()
}

/// A device commissioned after `storage-ha` is migrated receives an RCAC and an ICAC with the
/// python-matter-server CA keys and subjects: `matter-rcac-id` 1 and `matter-icac-id` 2 without a
/// Fabric ID, the ICAC issued by that RCAC.
#[tokio::test]
async fn python_matter_server_rcac_and_icac_keep_their_subjects_for_new_devices() {
    let fixture_bytes_before = snapshot_tree(&python_matter_server_set_dir());
    let expected =
        read_python_matter_server_expected("fabric-certificates.json")[STORAGE_HA]["1"].clone();
    let scratch = ScopedScratchDir::new("pms-rcac-subject");
    let storage_dir = prepare_python_matter_server_storage(scratch.path(), STORAGE_HA);
    let running = start_storage_ha(&storage_dir).await;
    let (rcac, icac, _) = commission_new_device(&running).await;
    running.server.stop().await.expect("stop MatterServer");

    let mut mismatches = Vec::new();
    for (name, certificate) in [("rcac", &rcac), ("icac", &icac)] {
        let served = certificate_fields(certificate);
        for field in ["subject", "issuer", "public_key"] {
            let expected_value = expected_certificate_field(&expected[name]["tlv"], field);
            if served[field] != expected_value {
                mismatches.push(format!(
                    "{name} `{field}`: the new device received {}, python-matter-server issued \
                     {expected_value}",
                    served[field]
                ));
            }
        }
    }
    assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
    assert!(
        snapshot_tree(&python_matter_server_set_dir()) == fixture_bytes_before,
        "fixtures/compat/python-matter-server-8.1.2/ must stay byte-identical"
    );
}

/// `storage-ha`, migrated as the Home Assistant add-on runs python-matter-server, reports the
/// subject key identifier of the python-matter-server RCAC (`f/1/r`, the SHA-1 of its key) next
/// to the different one of the re-minted RCAC, and logs exactly one warning that names both.
#[tokio::test]
async fn python_matter_server_rcac_key_identifier_gap_is_reported_and_warned_once() {
    let fixture_bytes_before = snapshot_tree(&python_matter_server_set_dir());
    let legacy_rcac_subject_key_id = read_python_matter_server_expected("fabric-certificates.json")
        [STORAGE_HA]["1"]["rcac"]["tlv"]["subject_key_identifier"]
        .as_str()
        .expect("RCAC subject key identifier")
        .to_string();

    let scratch = ScopedScratchDir::new("pms-rcac-key-id");
    let storage_dir = prepare_python_matter_server_storage(scratch.path(), STORAGE_HA);
    let capture = EventCapture::default();
    let _subscriber = capture.install();
    let running = start_storage_ha(&storage_dir).await;
    let report = running.server.legacy_migration_report().clone();
    running.server.stop().await.expect("stop MatterServer");

    assert!(
        report.migrated,
        "first start migrates the Legacy Data Store"
    );
    assert_eq!(
        report.legacy_rcac_subject_key_id.map(hex::encode),
        Some(legacy_rcac_subject_key_id.clone()),
        "the report records the python-matter-server RCAC's subject key identifier"
    );
    assert_eq!(
        report
            .migrated_rcac_subject_key_id
            .map(hex::encode)
            .as_deref(),
        Some(MIGRATED_HA_RCAC_SUBJECT_KEY_ID),
        "the report records the re-minted RCAC's subject key identifier; if it now equals the \
         python-matter-server one, upstream issues CHIP SDK key identifiers and the gap is closed"
    );
    let warnings = rcac_key_identifier_warnings(&capture);
    let [warning] = warnings.as_slice() else {
        panic!("expected one RCAC key identifier warning, got {warnings:?}");
    };
    assert_eq!(
        warning.field("legacy_rcac_subject_key_id"),
        legacy_rcac_subject_key_id
    );
    assert_eq!(
        warning.field("migrated_rcac_subject_key_id"),
        MIGRATED_HA_RCAC_SUBJECT_KEY_ID
    );
    assert_eq!(warning.field("fabric_id"), "2");
    assert!(
        snapshot_tree(&python_matter_server_set_dir()) == fixture_bytes_before,
        "fixtures/compat/python-matter-server-8.1.2/ must stay byte-identical"
    );
}

/// The golden storage set, whose RCAC the upstream facade minted, reports the same subject key
/// identifier for the Legacy Data Store's RCAC and the re-minted one, and logs no warning about it.
#[tokio::test]
async fn golden_storage_rcac_key_identifier_is_reported_unchanged_without_a_warning() {
    let fixture_bytes_before = snapshot_tree(&golden_storage_dir());
    let scratch = ScopedScratchDir::new("golden-rcac-key-id");
    let storage_dir = prepare_scratch_storage(scratch.path(), SealKey::CommittedRaw);
    let capture = EventCapture::default();
    let _subscriber = capture.install();
    let running =
        LocalMatterServer::start(&storage_dir, Arc::new(VirtualFabricNetwork::new())).await;
    let report = running.server.legacy_migration_report().clone();
    running.server.stop().await.expect("stop MatterServer");

    assert!(
        report.migrated,
        "first start migrates the Legacy Data Store"
    );
    assert_eq!(
        report
            .legacy_rcac_subject_key_id
            .map(hex::encode)
            .as_deref(),
        Some(GOLDEN_RCAC_SUBJECT_KEY_ID)
    );
    assert_eq!(
        report
            .migrated_rcac_subject_key_id
            .map(hex::encode)
            .as_deref(),
        Some(GOLDEN_RCAC_SUBJECT_KEY_ID)
    );
    let warnings = rcac_key_identifier_warnings(&capture);
    assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
    assert!(
        snapshot_tree(&golden_storage_dir()) == fixture_bytes_before,
        "the golden storage fixture set must stay byte-identical"
    );
}
