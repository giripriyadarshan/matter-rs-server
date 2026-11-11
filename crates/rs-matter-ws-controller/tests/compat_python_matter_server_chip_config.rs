//! Real-format python-matter-server `chip.json` files through `ChipConfigData`, the Legacy Data
//! Store reader of first-start migration (ticket 32).
//!
//! `fixtures/compat/python-matter-server-8.1.2/` holds two `chip.json` files that python-matter-
//! server 8.1.2 and the CHIP SDK it pins (`home-assistant-chip-core` 2025.7.0) wrote in a sandbox:
//! `storage-ha` (vendor 4939, Fabric 2, started twice, plus two CASE session resumption records
//! written through the SDK's own `PersistentStorage.SetSdkKey`) and `storage-multi-fabric`
//! (Fabrics `(65521, 1)` and `(4939, 2)` of one Certificate Authority). The expectations in its
//! `expected/` files come from the SDK's TLV reader and Python `cryptography`, never from this
//! repository's code (the set's `README.md`). Each test reads a scratch copy under
//! `target/test-scratch/` and leaves `fixtures/` byte-identical. No test reads the wall clock to
//! judge the set's certificates, which expire on 2030-12-30.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::collections::BTreeSet;
use std::fs;

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use rs_matter_controller::rs_matter::cert::DecodedMatterCert;
use rs_matter_ws_controller::legacy::{
    ChipConfigData, ChipSessionResumptionEntry, LegacyMigrationError,
};
use serde_json::Value;

use support::{ScopedScratchDir, python_matter_server_set_dir, read_python_matter_server_expected};

/// The two storages of the set.
const STORAGES: [&str; 2] = ["storage-ha", "storage-multi-fabric"];

/// `sdk-config` keys that `ChipConfigData` may drop: CHIP SDK bookkeeping that this repository's
/// controller has no use for, namely the group message counters (`g/gcc`, `g/gdc`, raw 4-byte
/// values, not TLV), the group data fabric list (`g/gfl`), and the ICD client fabric list
/// (`g/icdfl`). A kept one must be kept verbatim.
const DROPPABLE_KEYS: [&str; 4] = ["g/gcc", "g/gdc", "g/gfl", "g/icdfl"];

/// A `chip.json` of the set, copied into `scratch`, loaded with `ChipConfigData::load`, and its
/// `sdk-config` values decoded from base64 by the test itself.
struct LoadedChipJson {
    config: ChipConfigData,
    sdk_config: Vec<(String, Vec<u8>)>,
}

fn load_scratch_chip_json(scratch: &ScopedScratchDir, storage: &str) -> LoadedChipJson {
    let committed = python_matter_server_set_dir()
        .join(storage)
        .join("chip.json");
    let committed_bytes =
        fs::read(&committed).unwrap_or_else(|e| panic!("read {}: {e}", committed.display()));
    let copy = scratch.path().join(format!("{storage}-chip.json"));
    fs::write(&copy, &committed_bytes).unwrap_or_else(|e| panic!("write {}: {e}", copy.display()));
    let config = ChipConfigData::load(&copy)
        .unwrap_or_else(|e| panic!("ChipConfigData::load {storage}/chip.json: {e:?}"));
    let root: Value = serde_json::from_slice(&committed_bytes).expect("chip.json is JSON");
    let sdk_config = root["sdk-config"]
        .as_object()
        .expect("sdk-config object")
        .iter()
        .map(|(key, value)| {
            let raw = BASE64
                .decode(value.as_str().expect("base64 string"))
                .expect("padded standard base64");
            (key.clone(), raw)
        })
        .collect();
    assert_eq!(
        fs::read(&committed).expect("re-read the committed chip.json"),
        committed_bytes,
        "{} must stay byte-identical",
        committed.display()
    );
    LoadedChipJson { config, sdk_config }
}

fn hex_of(value: &Value) -> Vec<u8> {
    hex::decode(value.as_str().expect("hex string")).expect("lowercase hex")
}

fn u64_of(value: &Value) -> u64 {
    value
        .as_u64()
        .unwrap_or_else(|| panic!("expected an unsigned integer, got {value}"))
}

/// The public key of a certificate that `ChipConfigData` holds as Matter TLV.
fn tlv_public_key(tlv: Option<&Vec<u8>>, what: &str) -> String {
    let tlv = tlv.unwrap_or_else(|| panic!("{what} is held"));
    let certificate =
        DecodedMatterCert::decode_tlv(tlv).unwrap_or_else(|e| panic!("{what} decodes: {e:?}"));
    hex::encode(certificate.pubkey)
}

/// Where `ChipConfigData` holds the `sdk-config` key `key` of `storage`, checked against the
/// expectations; `None` when it holds it as expected.
fn key_problem(
    storage: &str,
    loaded: &LoadedChipJson,
    key: &str,
    raw: &[u8],
    expected: &Value,
    certificates: &Value,
) -> Option<String> {
    let config = &loaded.config;
    let held = match key {
        "g/fidx" => config.fabric_index_list.as_ref().is_some_and(|list| {
            u64::from(list.next_fabric_index)
                == u64_of(&expected["fabric_index_list"]["next_fabric_index"])
                && list
                    .fabric_indices
                    .iter()
                    .map(|i| u64::from(*i))
                    .collect::<Vec<_>>()
                    == expected["fabric_index_list"]["fabric_indices"]
                        .as_array()
                        .expect("fabric_indices")
                        .iter()
                        .map(u64_of)
                        .collect::<Vec<_>>()
        }),
        "g/lkgt" => config.last_known_good_time.as_ref().is_some_and(|time| {
            u64::from(time.epoch_seconds) == u64_of(&expected["last_known_good_time_epoch_s"])
        }),
        "g/sri" => !config.session_resumption_index.is_empty(),
        _ if key.starts_with("g/s/") => {
            let link = expected["session_resumption_links"]
                .as_array()
                .expect("session_resumption_links")
                .iter()
                .find(|link| link["key"] == key)
                .unwrap_or_else(|| panic!("{storage}: chip-config.json lists the link {key}"));
            let entry = ChipSessionResumptionEntry {
                fabric_index: u8::try_from(u64_of(&link["fabric_index"])).expect("u8"),
                node_id: u64_of(&link["node_id"]),
            };
            config
                .fabrics
                .get(&entry.fabric_index)
                .is_some_and(|fabric| fabric.resumption_index_entries.contains(&entry))
        }
        _ if key.starts_with("f/") => {
            let (index, sub_key) = key[2..].split_once('/').expect("f/<index>/<key>");
            let fabric_index = u8::from_str_radix(index, 16).expect("hex fabric index");
            let Some(fabric) = config.fabrics.get(&fabric_index) else {
                return Some(format!("{storage}: `{key}` has no fabric {fabric_index}"));
            };
            let expected_fabric = &expected["fabrics"][fabric_index.to_string()];
            let expected_certificates = &certificates[fabric_index.to_string()];
            match sub_key {
                "n" | "i" | "r" => {
                    let (held, name) = match sub_key {
                        "n" => (fabric.noc_tlv.as_ref(), "noc"),
                        "i" => (fabric.icac_tlv.as_ref(), "icac"),
                        _ => (fabric.rcac_tlv.as_ref(), "rcac"),
                    };
                    tlv_public_key(held, key)
                        == expected_certificates[name]["tlv"]["public_key"]
                            .as_str()
                            .expect("public_key")
                }
                "m" => fabric.metadata.as_ref().is_some_and(|metadata| {
                    u64::from(metadata.vendor_id) == u64_of(&expected_fabric["vendor_id"])
                        && metadata.label == expected_fabric["label"].as_str().expect("label")
                }),
                "k/0" => fabric.group_key_sets.get(&0).is_some_and(|set| {
                    // The SDK stores every epoch key slot of the set; the first `key_count`
                    // hold keys.
                    let expected_set = &expected_fabric["group_key_set_0"];
                    let expected_keys = expected_set["keys"].as_array().expect("keys");
                    u64::from(set.policy) == u64_of(&expected_set["policy"])
                        && u64::from(set.key_count) == u64_of(&expected_set["key_count"])
                        && set.keys.len() >= expected_keys.len()
                        && set
                            .keys
                            .iter()
                            .zip(expected_keys)
                            .all(|(key, expected_key)| {
                                key.start_time == u64_of(&expected_key["start_time"])
                                    && u64::from(key.key_hash) == u64_of(&expected_key["hash"])
                                    && key.key.to_vec() == hex_of(&expected_key["key"])
                            })
                }),
                _ if sub_key.starts_with("s/") => {
                    let node_id = u64::from_str_radix(&sub_key[2..], 16).expect("hex node ID");
                    fabric.session_resumptions.contains_key(&node_id)
                }
                _ => fabric
                    .other_keys
                    .get(sub_key)
                    .is_some_and(|kept| kept == raw),
            }
        }
        _ if key.starts_with("ExampleOpCredsCAKey") || key.starts_with("ExampleOpCredsICAKey") => {
            let is_root = key.starts_with("ExampleOpCredsCAKey");
            let index: u32 = key
                .trim_start_matches("ExampleOpCredsCAKey")
                .trim_start_matches("ExampleOpCredsICAKey")
                .parse()
                .expect("CA index");
            let expected_set = &expected["ca_credential_sets"][index.to_string()];
            config.ca_credentials.get(&index).is_some_and(|set| {
                let (keypair, expected_key) = if is_root {
                    (
                        set.root_ca_key.as_ref(),
                        &expected_set["root_ca_public_key"],
                    )
                } else {
                    (set.ica_key.as_ref(), &expected_set["ica_public_key"])
                };
                keypair.is_some_and(|keypair| keypair.public_key.0.to_vec() == hex_of(expected_key))
            })
        }
        _ if key.starts_with("ExampleCARootCert")
            || key.starts_with("ExampleCAIntermediateCert") =>
        {
            let is_root = key.starts_with("ExampleCARootCert");
            let index: u32 = key
                .trim_start_matches("ExampleCARootCert")
                .trim_start_matches("ExampleCAIntermediateCert")
                .parse()
                .expect("CA index");
            let expected_set = &expected["ca_credential_sets"][index.to_string()];
            let first_fabric = certificates
                .as_object()
                .and_then(|fabrics| fabrics.values().next())
                .expect("a Fabric in fabric-certificates.json");
            config.ca_credentials.get(&index).is_some_and(|set| {
                let (tlv, id, expected_id, name) = if is_root {
                    (
                        set.root_ca_cert_tlv.as_ref(),
                        set.root_cert_id,
                        &expected_set["rcac_id"],
                        "rcac",
                    )
                } else {
                    (
                        set.ica_cert_tlv.as_ref(),
                        set.ica_cert_id,
                        &expected_set["icac_id"],
                        "icac",
                    )
                };
                id == Some(u64_of(expected_id))
                    && tlv_public_key(tlv, key)
                        == first_fabric[name]["der"]["public_key"]
                            .as_str()
                            .expect("public_key")
            })
        }
        _ if DROPPABLE_KEYS.contains(&key) => {
            config.generic_keys.get(key).is_none_or(|kept| kept == raw)
        }
        _ => config.generic_keys.get(key).is_some_and(|kept| kept == raw),
    };
    (!held).then(|| format!("{storage}: `{key}` is not held as expected"))
}

// ============================================================================
// 1. Key inventory
// ============================================================================

/// Every `sdk-config` key that python-matter-server and the CHIP SDK wrote is accounted for:
/// decoded into its `ChipConfigData` field with the expected value, kept verbatim, or one of the
/// [`DROPPABLE_KEYS`]. Nothing else appears: no other Fabric, CA credential set, or raw key.
#[test]
fn python_matter_server_chip_json_key_inventory_is_accounted_for() {
    let scratch = ScopedScratchDir::new("pms-chip-inventory");
    let expected = read_python_matter_server_expected("chip-config.json");
    let certificates = read_python_matter_server_expected("fabric-certificates.json");
    for storage in STORAGES {
        let loaded = load_scratch_chip_json(&scratch, storage);
        let expected = &expected[storage];
        let keys: BTreeSet<&str> = loaded
            .sdk_config
            .iter()
            .map(|(key, _)| key.as_str())
            .collect();
        let expected_keys: BTreeSet<&str> = expected["sdk_config_keys"]
            .as_array()
            .expect("sdk_config_keys")
            .iter()
            .map(|key| key.as_str().expect("key"))
            .collect();
        assert_eq!(keys, expected_keys, "{storage}: sdk-config keys");

        let problems: Vec<String> = loaded
            .sdk_config
            .iter()
            .filter_map(|(key, raw)| {
                key_problem(storage, &loaded, key, raw, expected, &certificates[storage])
            })
            .collect();
        assert!(problems.is_empty(), "{}", problems.join("\n"));

        let fabric_indices: BTreeSet<String> =
            loaded.config.fabrics.keys().map(u8::to_string).collect();
        let expected_fabric_indices: BTreeSet<String> = expected["fabrics"]
            .as_object()
            .expect("fabrics")
            .keys()
            .cloned()
            .collect();
        assert_eq!(
            fabric_indices, expected_fabric_indices,
            "{storage}: Fabrics"
        );
        let ca_sets: BTreeSet<String> = loaded
            .config
            .ca_credentials
            .keys()
            .map(u32::to_string)
            .collect();
        let expected_ca_sets: BTreeSet<String> = expected["ca_credential_sets"]
            .as_object()
            .expect("ca_credential_sets")
            .keys()
            .cloned()
            .collect();
        assert_eq!(ca_sets, expected_ca_sets, "{storage}: CA credential sets");
        for key in loaded.config.generic_keys.keys() {
            assert!(
                keys.contains(&key.as_str()),
                "{storage}: generic key `{key}` is not in chip.json"
            );
        }
        assert_eq!(
            loaded.config.repl_config.as_ref(),
            Some(&expected["repl_config"]),
            "{storage}: repl-config"
        );
    }
}

// ============================================================================
// 2. CASE session resumption records
// ============================================================================

/// The two session resumption records of `storage-ha`, written through the SDK's own
/// `PersistentStorage.SetSdkKey` in the formats of `SimpleSessionResumptionStorage`, decode to
/// their index entries, their states (resumption ID, shared secret, and CATs), and their links,
/// whose keys hold `+`, `/`, and `=`.
#[test]
fn python_matter_server_chip_json_session_resumption_records_decode() {
    let scratch = ScopedScratchDir::new("pms-chip-sessions");
    let expected = &read_python_matter_server_expected("chip-config.json")["storage-ha"];
    let loaded = load_scratch_chip_json(&scratch, "storage-ha");
    let config = &loaded.config;

    let expected_index: Vec<ChipSessionResumptionEntry> = expected["session_resumption_index"]
        .as_array()
        .expect("session_resumption_index")
        .iter()
        .map(|entry| ChipSessionResumptionEntry {
            fabric_index: u8::try_from(u64_of(&entry["fabric_index"])).expect("u8"),
            node_id: u64_of(&entry["node_id"]),
        })
        .collect();
    assert_eq!(expected_index.len(), 2, "two session resumption records");
    assert_eq!(config.session_resumption_index, expected_index);

    let links = expected["session_resumption_links"]
        .as_array()
        .expect("session_resumption_links");
    assert_eq!(links.len(), 2);
    for link in links {
        let key = link["key"].as_str().expect("link key");
        assert!(
            key.contains('+') && key.contains('/') && key.ends_with('='),
            "`{key}` exercises the base64 characters of a resumption ID key"
        );
    }

    for (fabric_key, expected_fabric) in expected["fabrics"].as_object().expect("fabrics") {
        let fabric_index: u8 = fabric_key.parse().expect("fabric index");
        let fabric = &config.fabrics[&fabric_index];
        let expected_sessions = expected_fabric["session_resumptions"]
            .as_object()
            .expect("session_resumptions");
        let node_ids: Vec<u64> = fabric.session_resumptions.keys().copied().collect();
        let expected_node_ids: Vec<u64> = expected_sessions
            .keys()
            .map(|node| node.parse().expect("node ID"))
            .collect();
        assert_eq!(node_ids, expected_node_ids, "fabric {fabric_index} states");
        for (node_key, expected_session) in expected_sessions {
            let details = &fabric.session_resumptions[&node_key.parse::<u64>().expect("node")];
            assert_eq!(
                details.resumption_id.to_vec(),
                hex_of(&expected_session["resumption_id"])
            );
            assert_eq!(
                details.shared_secret.to_vec(),
                hex_of(&expected_session["shared_secret"])
            );
            assert_eq!(details.cat.to_vec(), hex_of(&expected_session["cats"]));
        }
        let mut entries = fabric.resumption_index_entries.clone();
        entries.sort_by_key(|entry| entry.node_id);
        let mut expected_entries: Vec<ChipSessionResumptionEntry> = links
            .iter()
            .filter(|link| u64_of(&link["fabric_index"]) == u64::from(fabric_index))
            .map(|link| ChipSessionResumptionEntry {
                fabric_index,
                node_id: u64_of(&link["node_id"]),
            })
            .collect();
        expected_entries.sort_by_key(|entry| entry.node_id);
        assert_eq!(entries, expected_entries, "fabric {fabric_index} links");
    }
}

// ============================================================================
// 3. Fabric selection and compressed Fabric IDs
// ============================================================================

/// `select_fabric` finds each Fabric of both storages by vendor ID and Fabric ID: the
/// `chip.json` fabric index, the compressed Fabric ID that the CHIP SDK's
/// `GetCompressedFabricId()` returned, the controller Node ID of the controller NOC, the Fabric
/// label, the RCAC and ICAC IDs, and the default IPK epoch key whose operational key
/// `f/<index>/k/0` holds. Started with python-matter-server's defaults, the Home Assistant storage
/// selects no Fabric, where python-matter-server would create a second one.
#[test]
fn python_matter_server_chip_json_selects_each_fabric_with_its_compressed_fabric_id() {
    let scratch = ScopedScratchDir::new("pms-chip-fabrics");
    let server_info = read_python_matter_server_expected("server-info.json");
    let chip_config = read_python_matter_server_expected("chip-config.json");
    let certificates = read_python_matter_server_expected("fabric-certificates.json");
    for storage in STORAGES {
        let loaded = load_scratch_chip_json(&scratch, storage);
        let config = &loaded.config;
        let expected_fabrics = server_info[storage].as_array().expect("Fabrics");
        let expected_indices: Vec<u8> = expected_fabrics
            .iter()
            .map(|fabric| u8::try_from(u64_of(&fabric["chip_fabric_index"])).expect("u8"))
            .collect();
        assert_eq!(config.fabric_indices(), expected_indices, "{storage}");
        let ca_set = &chip_config[storage]["ca_credential_sets"]["1"];

        for (ordinal, expected) in expected_fabrics.iter().enumerate() {
            let vendor_id = u16::try_from(u64_of(&expected["vendor_id"])).expect("u16");
            let fabric_id = u64_of(&expected["fabric_id"]);
            let index_key = expected["chip_fabric_index"].to_string();
            let context = format!("{storage} Fabric {fabric_id} of vendor {vendor_id}");
            let (selected_ordinal, resolved) = config
                .select_fabric(vendor_id, fabric_id)
                .unwrap_or_else(|e| panic!("{context}: select_fabric: {e:?}"));
            assert_eq!(selected_ordinal, ordinal, "{context}");
            assert_eq!(
                u64::from(resolved.fabric_index),
                u64_of(&expected["chip_fabric_index"]),
                "{context}"
            );
            assert_eq!(resolved.vendor_id, vendor_id, "{context}");
            assert_eq!(resolved.fabric_id, fabric_id, "{context}");
            assert_eq!(
                resolved.compressed_fabric_id,
                u64_of(&expected["server_info"]["compressed_fabric_id"]),
                "{context}: compressed Fabric ID"
            );
            assert_eq!(
                resolved.controller_node_id,
                u64_of(&expected["server_info"]["controller_node_id"]),
                "{context}: controller Node ID"
            );
            assert_eq!(
                resolved.label,
                chip_config[storage]["fabrics"][&index_key]["label"]
                    .as_str()
                    .expect("label"),
                "{context}: Fabric label"
            );
            assert_eq!(resolved.rcac_id, u64_of(&ca_set["rcac_id"]), "{context}");
            assert_eq!(
                resolved.icac_id,
                Some(u64_of(&ca_set["icac_id"])),
                "{context}"
            );
            assert_eq!(
                resolved.root_ca_key.public_key.0.to_vec(),
                hex_of(&ca_set["root_ca_public_key"]),
                "{context}: Root CA key"
            );
            assert_eq!(
                resolved.ipk_epoch_key.to_vec(),
                hex_of(&certificates[storage][&index_key]["ipk"]["epoch_key"]),
                "{context}: IPK epoch key"
            );
        }
    }

    let loaded = load_scratch_chip_json(&scratch, "storage-ha");
    let defaults = loaded.config.select_fabric(0xFFF1, 1);
    assert!(
        matches!(
            defaults,
            Err(LegacyMigrationError::FabricNotFound {
                vendor_id: 0xFFF1,
                fabric_id: 1
            })
        ),
        "storage-ha holds no Fabric (0xFFF1, 1): {defaults:?}"
    );
}
