//! Certificates of the Legacy Data Stores that python-matter-server 8.1.2 and the CHIP SDK it pins
//! wrote (`fixtures/compat/python-matter-server-8.1.2/`, ticket 32), as `ChipConfigData` decodes
//! them for first-start migration (ticket 28).
//!
//! Every certificate in `chip.json` decodes with the fields it holds: key identifiers, subject and
//! issuer, serial, validity, public key, and signature, compared with
//! `expected/fabric-certificates.json`, whose values Python `cryptography` and the CHIP SDK's TLV
//! reader derived (the set's `README.md`). A certificate without a key identifier is rejected
//! before migration writes anything, and a not-after of 0 (no well-defined expiration) stays 0 in
//! both forms. Each test reads scratch copies under `target/test-scratch/` and leaves `fixtures/`
//! byte-identical. No test reads the wall clock to judge the set's certificates, which expire on
//! 2030-12-30.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::fs;
use std::path::PathBuf;

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use rs_matter_controller::rs_matter::cert::DecodedMatterCert;
use rs_matter_controller::rs_matter::crypto::{
    CanonPkcPublicKeyRef, CanonPkcSignatureRef, verify_p256,
};
use rs_matter_controller::seal::PlaintextSeal;
use rs_matter_controller::store::{ControllerStore, MemoryControllerStore};
use rs_matter_ws_controller::config::{ConfigStorage, ServerIdResolver};
use rs_matter_ws_controller::legacy::{ChipConfigData, LegacyDataLoader, LegacyMigrationError};
use serde_json::{Value, json};

use support::{
    ScopedScratchDir, certificate_fields, expected_certificate_field, python_matter_server_set_dir,
    read_python_matter_server_expected,
};

/// The Home Assistant add-on storage: vendor 4939, Fabric 2 at Fabric index 1.
const STORAGE_HA: &str = "storage-ha";

/// The committed `chip.json` of `storage`, as JSON.
fn committed_chip_json(storage: &str) -> Value {
    let path = python_matter_server_set_dir()
        .join(storage)
        .join("chip.json");
    let bytes = fs::read(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    serde_json::from_slice(&bytes).unwrap_or_else(|e| panic!("parse {}: {e}", path.display()))
}

/// The bytes of the `sdk-config` entry `key`, decoded from base64 by the test itself.
fn sdk_value(chip_json: &Value, key: &str) -> Vec<u8> {
    let value = chip_json["sdk-config"][key]
        .as_str()
        .unwrap_or_else(|| panic!("sdk-config entry `{key}`"));
    BASE64
        .decode(value)
        .unwrap_or_else(|e| panic!("base64 of `{key}`: {e}"))
}

/// `chip_json` with the `sdk-config` entry `key` replaced by `bytes`.
fn with_sdk_value(chip_json: &Value, key: &str, bytes: &[u8]) -> Value {
    let mut edited = chip_json.clone();
    edited["sdk-config"][key] = json!(BASE64.encode(bytes));
    edited
}

/// Write `chip_json` as `<scratch>/<name>/chip.json` and return that file's path.
fn write_scratch_chip_json(scratch: &ScopedScratchDir, name: &str, chip_json: &Value) -> PathBuf {
    let dir = scratch.path().join(name);
    fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("create {}: {e}", dir.display()));
    let path = dir.join("chip.json");
    let bytes = serde_json::to_vec_pretty(chip_json).expect("serialize chip.json");
    fs::write(&path, bytes).unwrap_or_else(|e| panic!("write {}: {e}", path.display()));
    path
}

/// Copy the committed `chip.json` of `storage` byte for byte into `scratch` and load the copy.
fn load_scratch_copy(scratch: &ScopedScratchDir, storage: &str) -> ChipConfigData {
    let committed = python_matter_server_set_dir()
        .join(storage)
        .join("chip.json");
    let dir = scratch.path().join(storage);
    fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("create {}: {e}", dir.display()));
    let copy = dir.join("chip.json");
    fs::copy(&committed, &copy).unwrap_or_else(|e| panic!("copy to {}: {e}", copy.display()));
    ChipConfigData::load(&copy).unwrap_or_else(|e| panic!("load {storage}/chip.json: {e}"))
}

/// Decode a certificate as `ChipConfigData` holds it.
fn decode(context: &str, tlv: Option<&Vec<u8>>) -> DecodedMatterCert {
    let tlv = tlv.unwrap_or_else(|| panic!("{context}: not in ChipConfigData"));
    DecodedMatterCert::decode_tlv(tlv).unwrap_or_else(|e| panic!("{context}: {e}"))
}

/// One line per field of `certificate` that differs from `expected`, one form of one certificate
/// in `expected/fabric-certificates.json`.
fn field_mismatches(
    context: &str,
    certificate: &DecodedMatterCert,
    expected: &Value,
) -> Vec<String> {
    certificate_fields(certificate)
        .into_iter()
        .filter_map(|(field, decoded)| {
            let expected_value = expected_certificate_field(expected, field);
            (decoded != expected_value).then(|| {
                format!("{context} `{field}`: decoded {decoded}, expected {expected_value}")
            })
        })
        .collect()
}

/// The DER encoding of the `tbsCertificate` of an X.509 certificate (RFC 5280 Section 4.1), header
/// included: the first element inside the outer SEQUENCE. The set's certificates use one- or
/// two-byte DER lengths.
fn tbs_bytes(der: &[u8]) -> &[u8] {
    fn sequence_header(bytes: &[u8]) -> (usize, usize) {
        assert_eq!(bytes[0], 0x30, "a DER SEQUENCE");
        match bytes[1] {
            len @ 0..=0x7F => (2, usize::from(len)),
            0x81 => (3, usize::from(bytes[2])),
            0x82 => (4, usize::from(u16::from_be_bytes([bytes[2], bytes[3]]))),
            other => panic!("unexpected DER length byte {other:#04x}"),
        }
    }
    let (outer_header, _) = sequence_header(der);
    let tbs = &der[outer_header..];
    let (tbs_header, tbs_len) = sequence_header(tbs);
    &tbs[..tbs_header + tbs_len]
}

/// `bytes` with the one occurrence of `from` replaced by `to`.
fn replace_once(bytes: &[u8], from: &[u8], to: &[u8]) -> Vec<u8> {
    let starts: Vec<usize> = bytes
        .windows(from.len())
        .enumerate()
        .filter_map(|(start, window)| (window == from).then_some(start))
        .collect();
    let [start] = starts.as_slice() else {
        panic!(
            "expected one {} in the certificate, found {}",
            hex::encode(from),
            starts.len()
        );
    };
    let mut edited = bytes[..*start].to_vec();
    edited.extend_from_slice(to);
    edited.extend_from_slice(&bytes[start + from.len()..]);
    edited
}

/// A Matter TLV certificate without its subject (`tag` 4) or authority (`tag` 5) key identifier:
/// the extension `[context tag, 20-byte octet string]` holding `key_id` becomes a future extension
/// (tag 6), which carries no key identifier (CHIP SDK `src/credentials/CHIPCert.h:81-86`).
fn tlv_without_key_identifier(tlv: &[u8], tag: u8, key_id: &str) -> Vec<u8> {
    let key_id = hex::decode(key_id).expect("hex key identifier");
    let element = |tag: u8| [&[0x30, tag, 0x14][..], &key_id].concat();
    replace_once(tlv, &element(tag), &element(6))
}

/// An X.509 DER certificate whose extension `2.5.29.<oid_arc>` (14 for the subject key
/// identifier, 35 for the authority key identifier) is renamed to certificate policies
/// (2.5.29.32), which carries no key identifier.
fn der_without_key_identifier(der: &[u8], oid_arc: u8) -> Vec<u8> {
    replace_once(
        der,
        &[0x06, 0x03, 0x55, 0x1D, oid_arc],
        &[0x06, 0x03, 0x55, 0x1D, 0x20],
    )
}

// ============================================================================
// 1. Each certificate decodes with the fields it holds
// ============================================================================

/// The Matter TLV certificates of every Fabric (`f/<idx>/r`, `f/<idx>/i`, and `f/<idx>/n`) decode
/// with their own key identifiers, subject, issuer, serial, validity, and public key, so no
/// non-root certificate names itself as its authority.
#[test]
fn sdk_tlv_certificates_decode_with_their_own_fields() {
    let certificates = read_python_matter_server_expected("fabric-certificates.json");
    let scratch = ScopedScratchDir::new("cert-chain-tlv");
    let mut mismatches = Vec::new();
    for (storage, fabrics) in certificates.as_object().expect("storages") {
        let config = load_scratch_copy(&scratch, storage);
        for (index, fabric) in fabrics.as_object().expect("Fabric indices") {
            let fabric_index: u8 = index.parse().expect("Fabric index");
            let entry = &config.fabrics[&fabric_index];
            for (name, letter, tlv) in [
                ("rcac", "r", entry.rcac_tlv.as_ref()),
                ("icac", "i", entry.icac_tlv.as_ref()),
                ("noc", "n", entry.noc_tlv.as_ref()),
            ] {
                let expected = &fabric[name]["tlv"];
                let source = format!("f/{index}/{letter}");
                assert_eq!(expected["source"], json!(source), "{storage} {name}");
                let context = format!("{storage} `{source}`");
                let decoded = decode(&context, tlv);
                mismatches.extend(field_mismatches(&context, &decoded, expected));
                if name != "rcac" && decoded.authority_key_id == decoded.subject_key_id {
                    mismatches.push(format!("{context}: names its own key as its authority"));
                }
            }
        }
    }
    assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
}

/// The X.509 DER CA certificates (`ExampleCARootCert1` and `ExampleCAIntermediateCert1`) decode
/// with their own fields and keep their signature: it verifies with the RCAC's key over the
/// certificate's own TBS bytes, and it is the signature that the TLV form of the same certificate
/// holds. Signatures are verified, never pinned (ADR-0005).
#[test]
fn sdk_der_ca_certificates_decode_with_their_own_fields_and_signature() {
    let certificates = read_python_matter_server_expected("fabric-certificates.json");
    let scratch = ScopedScratchDir::new("cert-chain-der");
    let mut mismatches = Vec::new();
    for (storage, fabrics) in certificates.as_object().expect("storages") {
        let config = load_scratch_copy(&scratch, storage);
        let chip_json = committed_chip_json(storage);
        for (index, fabric) in fabrics.as_object().expect("Fabric indices") {
            let fabric_index: u8 = index.parse().expect("Fabric index");
            let rcac_key: [u8; 65] =
                hex::decode(fabric["rcac"]["der"]["public_key"].as_str().expect("key"))
                    .expect("hex key")
                    .try_into()
                    .expect("65-byte key");
            for (name, prefix) in [
                ("rcac", "ExampleCARootCert"),
                ("icac", "ExampleCAIntermediateCert"),
            ] {
                let expected = &fabric[name]["der"];
                let source = expected["source"].as_str().expect("source");
                let set_index: u32 = source
                    .strip_prefix(prefix)
                    .and_then(|index| index.parse().ok())
                    .unwrap_or_else(|| panic!("{storage} {name} source `{source}`"));
                let ca_set = &config.ca_credentials[&set_index];
                let der_form = if name == "rcac" {
                    ca_set.root_ca_cert_tlv.as_ref()
                } else {
                    ca_set.ica_cert_tlv.as_ref()
                };
                let context = format!("{storage} `{source}` (Fabric index {index})");
                let decoded = decode(&context, der_form);
                mismatches.extend(field_mismatches(&context, &decoded, expected));

                let der = sdk_value(&chip_json, source);
                if verify_p256(
                    CanonPkcPublicKeyRef(&rcac_key),
                    tbs_bytes(&der),
                    CanonPkcSignatureRef(&decoded.signature),
                )
                .is_err()
                {
                    mismatches.push(format!(
                        "{context}: the decoded signature does not verify over the TBS bytes"
                    ));
                }
                let entry = &config.fabrics[&fabric_index];
                let tlv_form = if name == "rcac" {
                    entry.rcac_tlv.as_ref()
                } else {
                    entry.icac_tlv.as_ref()
                };
                let tlv_decoded = decode(&format!("{storage} TLV {name}"), tlv_form);
                if decoded.signature != tlv_decoded.signature {
                    mismatches.push(format!(
                        "{context}: signature {} differs from the TLV form's {}",
                        hex::encode(decoded.signature),
                        hex::encode(tlv_decoded.signature)
                    ));
                }
            }
        }
    }
    assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
}

// ============================================================================
// 2. What a certificate does not hold is never made up
// ============================================================================

/// A certificate without its subject or authority key identifier is rejected, never given a
/// derived one: loading fails with a certificate error that names the `chip.json` file, the
/// certificate, and the missing field, and migration fails before it writes anything.
#[tokio::test]
async fn certificate_without_a_key_identifier_is_rejected_before_migration_writes() {
    let certificates = read_python_matter_server_expected("fabric-certificates.json");
    let fabric = &certificates[STORAGE_HA]["1"];
    let key_id = |name: &str, field: &str| {
        fabric[name]["tlv"][field]
            .as_str()
            .expect("key identifier")
            .to_string()
    };
    let chip_json = committed_chip_json(STORAGE_HA);
    let cases = [
        (
            "f/1/i",
            "subject key identifier",
            tlv_without_key_identifier(
                &sdk_value(&chip_json, "f/1/i"),
                4,
                &key_id("icac", "subject_key_identifier"),
            ),
        ),
        (
            "f/1/n",
            "authority key identifier",
            tlv_without_key_identifier(
                &sdk_value(&chip_json, "f/1/n"),
                5,
                &key_id("noc", "authority_key_identifier"),
            ),
        ),
        (
            "ExampleCAIntermediateCert1",
            "subject key identifier",
            der_without_key_identifier(&sdk_value(&chip_json, "ExampleCAIntermediateCert1"), 14),
        ),
        (
            "ExampleCAIntermediateCert1",
            "authority key identifier",
            der_without_key_identifier(&sdk_value(&chip_json, "ExampleCAIntermediateCert1"), 35),
        ),
    ];

    let scratch = ScopedScratchDir::new("cert-chain-reject");
    for (case, (key, field, certificate)) in cases.iter().enumerate() {
        let path = write_scratch_chip_json(
            &scratch,
            &format!("case-{case}"),
            &with_sdk_value(&chip_json, key, certificate),
        );
        let context = format!("`{key}` without its {field}");
        match ChipConfigData::load(&path) {
            Err(LegacyMigrationError::Certificate(message)) => {
                for part in [
                    path.display().to_string(),
                    format!("`{key}`"),
                    field.to_string(),
                ] {
                    assert!(
                        message.contains(&part),
                        "{context}: the error `{message}` does not name {part}"
                    );
                }
            }
            Err(other) => panic!("{context}: expected a certificate error, got {other:?}"),
            Ok(_) => panic!("{context}: loaded without an error"),
        }
    }

    // Migration rejects the first case before it writes the Fabric, a node, or a setting.
    let storage_dir = scratch.path().join("storage");
    fs::create_dir_all(&storage_dir).expect("create scratch storage");
    for entry in
        fs::read_dir(python_matter_server_set_dir().join(STORAGE_HA)).expect("read storage-ha")
    {
        let entry = entry.expect("dir entry");
        let target = storage_dir.join(entry.file_name());
        fs::copy(entry.path(), &target)
            .unwrap_or_else(|e| panic!("copy to {}: {e}", target.display()));
    }
    let (key, field, certificate) = &cases[0];
    fs::write(
        storage_dir.join("chip.json"),
        serde_json::to_vec_pretty(&with_sdk_value(&chip_json, key, certificate))
            .expect("serialize chip.json"),
    )
    .expect("write scratch chip.json");
    let store = MemoryControllerStore::new();
    let config_storage =
        ConfigStorage::open(&storage_dir, ServerIdResolver::compute_server_id(2, 4939))
            .expect("open ConfigStorage");
    let settings_before = (config_storage.fabric_label(), config_storage.next_node_id());
    let migrated = LegacyDataLoader::new(&storage_dir, 4939, 2)
        .migrate_if_needed(
            &store,
            &PlaintextSeal::new_for_testing(),
            &config_storage,
            None,
        )
        .await;
    match migrated {
        Err(LegacyMigrationError::Certificate(message)) => {
            assert!(
                message.contains(&format!("`{key}`")) && message.contains(*field),
                "migration error `{message}`"
            );
        }
        Err(other) => panic!("migration with `{key}` without its {field}: {other:?}"),
        Ok(_) => panic!("migration with `{key}` without its {field} succeeded"),
    }
    assert!(store.load_fabric_metadata().await.expect("load").is_none());
    assert!(store.list_nodes().await.expect("list nodes").is_empty());
    assert_eq!(
        (config_storage.fabric_label(), config_storage.next_node_id()),
        settings_before,
        "the Fabric label and the next Node ID stay as they were"
    );
}

/// A not-after of 0 is the Matter certificate format's "no well-defined expiration", which X.509
/// writes as `99991231235959Z` (CHIP SDK `src/credentials/CHIPCert.cpp:1038-1062` at `v1.4.2.0`),
/// so both forms decode it as 0, never as a substituted date.
#[test]
fn no_well_defined_expiration_decodes_as_not_after_zero_in_both_forms() {
    let certificates = read_python_matter_server_expected("fabric-certificates.json");
    let rcac = &certificates[STORAGE_HA]["1"]["rcac"];
    let not_before = &rcac["tlv"]["not_before_matter_epoch_s"];
    let not_after: u32 = rcac["tlv"]["not_after_matter_epoch_s"]
        .as_u64()
        .and_then(|seconds| seconds.try_into().ok())
        .expect("not-after seconds");
    let chip_json = committed_chip_json(STORAGE_HA);

    // TLV: tag 5, an unsigned 32-bit integer (control byte 0x26), little-endian.
    let tlv = replace_once(
        &sdk_value(&chip_json, "f/1/r"),
        &[&[0x26, 0x05][..], &not_after.to_le_bytes()].concat(),
        &[0x26, 0x05, 0, 0, 0, 0],
    );

    // DER: the not-after UTCTime becomes GeneralizedTime `99991231235959Z`, two bytes longer, so
    // the lengths of `Validity` (one byte), `tbsCertificate`, and the certificate (two bytes each)
    // grow by 2.
    let rfc3339 = rcac["der"]["not_after"].as_str().expect("not_after");
    let utc_time: String = rfc3339[2..].chars().filter(char::is_ascii_digit).collect();
    let utc_time = format!("{utc_time}Z");
    let der = sdk_value(&chip_json, "ExampleCARootCert1");
    let from = [&[0x17, 0x0D][..], utc_time.as_bytes()].concat();
    let start = der
        .windows(from.len())
        .position(|window| window == from.as_slice())
        .expect("not-after UTCTime");
    let mut der = replace_once(
        &der,
        &from,
        &[&[0x18, 0x0F][..], b"99991231235959Z"].concat(),
    );
    let validity = start - 17;
    assert_eq!((der[validity], der[validity + 2]), (0x30, 0x17), "Validity");
    der[validity + 1] += 2;
    for header in [0, 4] {
        assert_eq!(der[header..header + 2], [0x30, 0x82], "two-byte length");
        let length = u16::from_be_bytes([der[header + 2], der[header + 3]]) + 2;
        der[header + 2..header + 4].copy_from_slice(&length.to_be_bytes());
    }

    let edited = with_sdk_value(
        &with_sdk_value(&chip_json, "f/1/r", &tlv),
        "ExampleCARootCert1",
        &der,
    );
    let scratch = ScopedScratchDir::new("cert-chain-expiration");
    let path = write_scratch_chip_json(&scratch, STORAGE_HA, &edited);
    let config = ChipConfigData::load(&path)
        .unwrap_or_else(|e| panic!("load chip.json without expiration: {e}"));
    for (form, tlv) in [
        ("TLV `f/1/r`", config.fabrics[&1].rcac_tlv.as_ref()),
        (
            "DER `ExampleCARootCert1`",
            config.ca_credentials[&1].root_ca_cert_tlv.as_ref(),
        ),
    ] {
        let decoded = decode(form, tlv);
        assert_eq!(decoded.not_after, 0, "{form} not-after");
        assert_eq!(json!(decoded.not_before), *not_before, "{form} not-before");
    }
}
