//! Legacy Python Matter Server and `matterjs-server` migration (`ChipConfigData`, `LegacyDataLoader`, `LegacyDataInjector`, `LegacyDataWriter`).

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::Write as _;
use std::num::{NonZeroU8, NonZeroU64};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use tokio::sync::Notify;
use tokio::task::JoinHandle;

use rs_matter_controller::authority::{CertValidity, SelfManagedAuthority};
use rs_matter_controller::domain::{
    FabricIdentity, MAX_OPERATIONAL_NODE_ID, is_valid_operational_node_id,
};
use rs_matter_controller::error::{AuthorityError, ControllerError, SealError, StorageError};
use rs_matter_controller::rs_matter::cert::{
    DecodedMatterCert, MAX_CERT_TLV_LEN, MatterCertSubject, convert_x509_der_to_matter_tlv,
    r#gen::{CertBuilder, MatterCertType},
};
use rs_matter_controller::rs_matter::crypto::{
    CanonPkcPublicKey, CanonPkcPublicKeyRef, CanonPkcSecretKey, PKC_PRIVKEY_LEN, PKC_PUBKEY_LEN,
    PKC_SIGNATURE_LEN, compute_key_identifier, derive_compressed_fabric_id, public_key_from_secret,
};
use rs_matter_controller::rs_matter::onboard::{cac::Cac, noc::Noc};
use rs_matter_controller::rs_matter::tlv::TlvValue;
use rs_matter_controller::seal::{
    AAD_FABRIC_CAC, AAD_FABRIC_ICAC, AAD_FABRIC_IPK, AAD_FABRIC_NOC, SecretSeal,
};
use rs_matter_controller::store::{
    AttributeCachePersistencePolicy, AuthorityModeTag, CachedAttributeRecord,
    CommissionedNodeRecord, ControllerStore, DeviceTypeEntry, EndpointDescriptorRecord,
    FabricMetadataRecord, NodeLifecycleState, PersistedBasicInfo, SemanticTag,
};
use rs_matter_controller::subscription::{
    AttributeCache, DESCRIPTOR_ATTR_CLIENT_LIST, DESCRIPTOR_ATTR_DEVICE_TYPE_LIST,
    DESCRIPTOR_ATTR_PARTS_LIST, DESCRIPTOR_ATTR_SERVER_LIST, DESCRIPTOR_CLUSTER_ID, OwnedTlv,
};

use crate::codec::{ClusterCodecRegistry, CodecError};
use crate::config::{ConfigStorage, ConfigStorageError, ServerIdResolver};
use crate::custom_clusters::ClusterFieldType;

/// Standard CHIP SDK default plain Identity Protection Key (`"temporary ipk 01"`).
pub const CHIP_DEFAULT_IPK: &[u8; 16] = b"temporary ipk 01";

/// Default 30-second debounce delay for `LegacyDataWriter` write-backs (`ADR-0003`).
pub const DEFAULT_DEBOUNCE_DELAY: Duration = Duration::from_secs(30);

/// Default interview schema version written to legacy node records.
pub const LEGACY_INTERVIEW_VERSION: u32 = 6;

/// Typed errors returned by `ChipConfigData`, `LegacyDataLoader`, `LegacyDataInjector`, and `LegacyDataWriter`.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LegacyMigrationError {
    #[error("legacy storage I/O error: {0}")]
    Io(String),

    #[error("legacy JSON or base64 decode error: {0}")]
    Codec(String),

    #[error("legacy TLV decode error: {0}")]
    Tlv(String),

    #[error("legacy certificate error: {0}")]
    Certificate(String),

    #[error("legacy P-256 keypair error: {0}")]
    Keypair(String),

    #[error(
        "no matching fabric in chip.json for vendor_id=0x{vendor_id:04x}, fabric_id={fabric_id}"
    )]
    FabricNotFound { vendor_id: u16, fabric_id: u64 },

    #[error("missing group key set 0 (IPK) for fabric index {0} in chip.json")]
    MissingGroupKeySetZero(u8),

    #[error("missing CA credentials in chip.json for fabric index {0}")]
    MissingCaCredentials(u8),

    #[error("controller authority error during legacy migration: {0}")]
    Authority(#[from] AuthorityError),

    #[error("controller storage error during legacy migration: {0}")]
    Storage(#[from] StorageError),

    #[error("secret seal error during legacy migration: {0}")]
    Seal(#[from] SealError),

    #[error("config storage error during legacy migration: {0}")]
    Config(#[from] ConfigStorageError),

    #[error("controller error during legacy migration: {0}")]
    Controller(#[from] ControllerError),
}

/// Decoded `g/fidx` (`TlvFabricIndexList`) from `chip.json`.
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChipFabricIndexList {
    pub next_fabric_index: u8,
    pub fabric_indices: Vec<u8>,
}

/// Decoded `g/lkgt` (`TlvLastKnownGoodTime`) from `chip.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChipLastKnownGoodTime {
    pub epoch_seconds: u32,
}

/// Decoded entry in `g/sri` (`TlvSessionResumptionIndex`) or `g/s/<resumption_id>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChipSessionResumptionEntry {
    pub fabric_index: u8,
    pub node_id: u64,
}

/// Decoded `f/<hex_idx>/m` (`TlvFabricMetadata`) from `chip.json`.
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChipFabricMetadata {
    pub vendor_id: u16,
    pub label: String,
}

/// Single key entry inside `f/<hex_idx>/k/<idx>` (`TlvGroupKeySet`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChipGroupKeyEntry {
    pub start_time: u64,
    pub key_hash: u16,
    pub key: [u8; 16],
}

/// Decoded `f/<hex_idx>/k/<idx>` (`TlvGroupKeySet`) from `chip.json`.
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChipGroupKeySet {
    pub policy: u8,
    pub key_count: u8,
    pub keys: Vec<ChipGroupKeyEntry>,
    pub group_key_set_id: u16,
}

/// Decoded `f/<hex_idx>/s/<hex_node_id>` (`TlvSessionResumptionDetails`) from `chip.json`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChipSessionResumptionDetails {
    pub resumption_id: [u8; 16],
    pub shared_secret: [u8; 32],
    pub cat: [u8; 12],
}

/// Decoded P-256 keypair (`ExampleOpCredsCAKey<N>` or `ExampleOpCredsICAKey<N>`).
#[derive(Clone, PartialEq, Eq)]
pub struct ChipKeypair {
    pub public_key: CanonPkcPublicKey,
    pub secret_key: CanonPkcSecretKey,
}

impl std::fmt::Debug for ChipKeypair {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ChipKeypair")
            .field("public_key", &hex::encode(self.public_key.as_bytes()))
            .field("secret_key", &"<redacted>")
            .finish()
    }
}

/// Operational CA credential set (`ExampleOpCredsCAKey<N>`, `ExampleCARootCert<N>`, optional ICA).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChipCaCredentialSet {
    pub set_index: u32,
    pub root_ca_key: Option<ChipKeypair>,
    pub root_ca_cert_tlv: Option<Vec<u8>>,
    pub root_cert_id: Option<u64>,
    pub ica_key: Option<ChipKeypair>,
    pub ica_cert_tlv: Option<Vec<u8>>,
    pub ica_cert_id: Option<u64>,
    pub next_certificate_id: u64,
}

/// Per-fabric entries parsed from `f/<hex_idx>/...` in `chip.json`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ChipFabricEntry {
    pub fabric_index: u8,
    pub noc_tlv: Option<Vec<u8>>,
    pub icac_tlv: Option<Vec<u8>>,
    pub rcac_tlv: Option<Vec<u8>>,
    pub metadata: Option<ChipFabricMetadata>,
    pub group_key_sets: BTreeMap<u16, ChipGroupKeySet>,
    pub session_resumptions: BTreeMap<u64, ChipSessionResumptionDetails>,
    pub resumption_index_entries: Vec<ChipSessionResumptionEntry>,
    pub other_keys: BTreeMap<String, Vec<u8>>,
}

/// Resolved fabric configuration extracted from `ChipConfigData`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedChipFabricConfig {
    pub fabric_index: u8,
    pub fabric_id: u64,
    pub compressed_fabric_id: u64,
    pub controller_node_id: u64,
    pub vendor_id: u16,
    pub label: String,
    pub controller_cat_ids: Vec<u32>,
    pub rcac_id: u64,
    pub rcac_tlv: Vec<u8>,
    pub root_ca_key: ChipKeypair,
    pub icac_id: Option<u64>,
    pub icac_tlv: Option<Vec<u8>>,
    pub ica_key: Option<ChipKeypair>,
    pub ipk_epoch_key: [u8; 16],
    pub next_certificate_id: u64,
}

/// Parsed Python Matter Server `chip.json` (`sdk-config` + `repl-config`).
#[derive(Debug, Clone, Default)]
pub struct ChipConfigData {
    pub fabric_index_list: Option<ChipFabricIndexList>,
    pub last_known_good_time: Option<ChipLastKnownGoodTime>,
    pub session_resumption_index: Vec<ChipSessionResumptionEntry>,
    pub fabrics: BTreeMap<u8, ChipFabricEntry>,
    pub ca_credentials: BTreeMap<u32, ChipCaCredentialSet>,
    pub generic_keys: BTreeMap<String, Vec<u8>>,
    pub repl_config: Option<serde_json::Value>,
}

impl ChipConfigData {
    /// Load and parse `<storage_path>/chip.json` (or an explicit `chip.json` file path).
    pub fn load(path: impl AsRef<Path>) -> Result<Self, LegacyMigrationError> {
        let raw_path = path.as_ref();
        let file_path = if raw_path.is_dir() {
            raw_path.join("chip.json")
        } else {
            raw_path.to_path_buf()
        };
        let bytes = fs::read(&file_path).map_err(|e| LegacyMigrationError::Io(e.to_string()))?;
        Self::from_json_bytes(&bytes)
    }

    /// Parse `ChipConfigData` from raw UTF-8 JSON bytes.
    pub fn from_json_bytes(bytes: &[u8]) -> Result<Self, LegacyMigrationError> {
        let root: serde_json::Value = serde_json::from_slice(bytes)
            .map_err(|e| LegacyMigrationError::Codec(format!("invalid chip.json: {e}")))?;
        let obj = root.as_object().ok_or_else(|| {
            LegacyMigrationError::Codec("chip.json root must be an object".to_string())
        })?;

        let repl_config = obj.get("repl-config").cloned();
        let sdk_config = obj
            .get("sdk-config")
            .and_then(serde_json::Value::as_object)
            .ok_or_else(|| {
                LegacyMigrationError::Codec("chip.json missing `sdk-config` object".to_string())
            })?;

        let mut data = Self {
            repl_config,
            ..Self::default()
        };

        let mut deferred_resumptions = Vec::new();

        for (key, val) in sdk_config {
            let b64_str = val.as_str().ok_or_else(|| {
                LegacyMigrationError::Codec(format!(
                    "sdk-config key `{key}` value must be a base64 string"
                ))
            })?;
            let raw = BASE64.decode(b64_str.trim().as_bytes()).map_err(|e| {
                LegacyMigrationError::Codec(format!(
                    "invalid base64 for sdk-config key `{key}`: {e}"
                ))
            })?;

            if is_ignored_chip_key(key) {
                continue;
            }

            if key == "g/fidx" {
                data.fabric_index_list = Some(decode_fabric_index_list(&raw)?);
                continue;
            }
            if key == "g/lkgt" {
                data.last_known_good_time = Some(decode_last_known_good_time(&raw)?);
                continue;
            }
            if key == "g/sri" {
                data.session_resumption_index = decode_session_resumption_index(&raw)?;
                continue;
            }
            if key.starts_with("g/s/") {
                if let Ok(entry) = decode_session_resumption_entry(&raw) {
                    deferred_resumptions.push(entry);
                } else {
                    data.generic_keys.insert(key.clone(), raw);
                }
                continue;
            }

            if let Some(rest) = key.strip_prefix("f/")
                && let Some((hex_idx_str, sub_key)) = rest.split_once('/')
            {
                let fab_idx = u8::from_str_radix(hex_idx_str, 16).map_err(|e| {
                    LegacyMigrationError::Codec(format!(
                        "invalid fabric hex index `{hex_idx_str}` in `{key}`: {e}"
                    ))
                })?;
                let fabric_entry = data
                    .fabrics
                    .entry(fab_idx)
                    .or_insert_with(|| ChipFabricEntry {
                        fabric_index: fab_idx,
                        ..ChipFabricEntry::default()
                    });

                match sub_key {
                    "n" => {
                        let cert_tlv = parse_matter_or_der_cert(&raw)?;
                        fabric_entry.noc_tlv = Some(cert_tlv);
                    }
                    "i" => {
                        let cert_tlv = parse_matter_or_der_cert(&raw)?;
                        fabric_entry.icac_tlv = Some(cert_tlv);
                    }
                    "r" => {
                        let cert_tlv = parse_matter_or_der_cert(&raw)?;
                        fabric_entry.rcac_tlv = Some(cert_tlv);
                    }
                    "m" => {
                        fabric_entry.metadata = Some(decode_fabric_metadata(&raw)?);
                    }
                    _ if sub_key.starts_with("k/") => {
                        let key_idx_str = &sub_key[2..];
                        let key_idx = key_idx_str.parse::<u16>().map_err(|e| {
                            LegacyMigrationError::Codec(format!(
                                "invalid group key index `{key_idx_str}` in `{key}`: {e}"
                            ))
                        })?;
                        let key_set = decode_group_key_set(&raw)?;
                        fabric_entry.group_key_sets.insert(key_idx, key_set);
                    }
                    _ if sub_key.starts_with("s/") => {
                        let node_hex = &sub_key[2..];
                        if let Ok(node_id) = u64::from_str_radix(node_hex, 16)
                            && let Ok(details) = decode_session_resumption_details(&raw)
                        {
                            fabric_entry.session_resumptions.insert(node_id, details);
                            continue;
                        }
                        fabric_entry.other_keys.insert(sub_key.to_string(), raw);
                    }
                    _ => {
                        fabric_entry.other_keys.insert(sub_key.to_string(), raw);
                    }
                }
                continue;
            }

            if let Some(idx_str) = key.strip_prefix("ExampleOpCredsCAKey")
                && let Ok(set_idx) = idx_str.parse::<u32>()
            {
                let kp = parse_p256_keypair(&raw)?;
                let set =
                    data.ca_credentials
                        .entry(set_idx)
                        .or_insert_with(|| ChipCaCredentialSet {
                            set_index: set_idx,
                            root_ca_key: None,
                            root_ca_cert_tlv: None,
                            root_cert_id: None,
                            ica_key: None,
                            ica_cert_tlv: None,
                            ica_cert_id: None,
                            next_certificate_id: 2,
                        });
                set.root_ca_key = Some(kp);
                continue;
            }

            if let Some(idx_str) = key.strip_prefix("ExampleCARootCert")
                && let Ok(set_idx) = idx_str.parse::<u32>()
            {
                let cert_tlv = parse_matter_or_der_cert(&raw)?;
                let decoded = DecodedMatterCert::decode_tlv(&cert_tlv).map_err(|e| {
                    LegacyMigrationError::Certificate(format!(
                        "failed to decode RCAC TLV in `{key}`: {e}"
                    ))
                })?;
                let rcac_id = match decoded.subject {
                    MatterCertSubject::Rcac { rcac_id, .. } => rcac_id,
                    _ => 1,
                };
                let set =
                    data.ca_credentials
                        .entry(set_idx)
                        .or_insert_with(|| ChipCaCredentialSet {
                            set_index: set_idx,
                            root_ca_key: None,
                            root_ca_cert_tlv: None,
                            root_cert_id: None,
                            ica_key: None,
                            ica_cert_tlv: None,
                            ica_cert_id: None,
                            next_certificate_id: 2,
                        });
                set.root_ca_cert_tlv = Some(cert_tlv);
                set.root_cert_id = Some(rcac_id);
                if rcac_id.saturating_add(1) > set.next_certificate_id {
                    set.next_certificate_id = rcac_id.saturating_add(1);
                }
                continue;
            }

            if let Some(idx_str) = key.strip_prefix("ExampleOpCredsICAKey")
                && let Ok(set_idx) = idx_str.parse::<u32>()
            {
                let kp = parse_p256_keypair(&raw)?;
                let set =
                    data.ca_credentials
                        .entry(set_idx)
                        .or_insert_with(|| ChipCaCredentialSet {
                            set_index: set_idx,
                            root_ca_key: None,
                            root_ca_cert_tlv: None,
                            root_cert_id: None,
                            ica_key: None,
                            ica_cert_tlv: None,
                            ica_cert_id: None,
                            next_certificate_id: 2,
                        });
                set.ica_key = Some(kp);
                continue;
            }

            if let Some(idx_str) = key
                .strip_prefix("ExampleCAIntermediateCert")
                .or_else(|| key.strip_prefix("ExampleICACert"))
                && let Ok(set_idx) = idx_str.parse::<u32>()
            {
                let cert_tlv = parse_matter_or_der_cert(&raw)?;
                let decoded = DecodedMatterCert::decode_tlv(&cert_tlv).map_err(|e| {
                    LegacyMigrationError::Certificate(format!(
                        "failed to decode ICAC TLV in `{key}`: {e}"
                    ))
                })?;
                let icac_id = match decoded.subject {
                    MatterCertSubject::Icac { icac_id, .. } => icac_id,
                    _ => 2,
                };
                let set =
                    data.ca_credentials
                        .entry(set_idx)
                        .or_insert_with(|| ChipCaCredentialSet {
                            set_index: set_idx,
                            root_ca_key: None,
                            root_ca_cert_tlv: None,
                            root_cert_id: None,
                            ica_key: None,
                            ica_cert_tlv: None,
                            ica_cert_id: None,
                            next_certificate_id: 2,
                        });
                set.ica_cert_tlv = Some(cert_tlv);
                set.ica_cert_id = Some(icac_id);
                if icac_id >= set.next_certificate_id {
                    set.next_certificate_id = icac_id.saturating_add(1);
                }
                continue;
            }

            data.generic_keys.insert(key.clone(), raw);
        }

        for entry in deferred_resumptions {
            if let Some(fabric) = data.fabrics.get_mut(&entry.fabric_index) {
                fabric.resumption_index_entries.push(entry);
            }
        }

        Ok(data)
    }

    /// Return ordered fabric indices present in `chip.json`.
    #[must_use]
    pub fn fabric_indices(&self) -> Vec<u8> {
        let mut indices = Vec::new();
        if let Some(ref fidx) = self.fabric_index_list {
            for &idx in &fidx.fabric_indices {
                if self.fabrics.contains_key(&idx) && !indices.contains(&idx) {
                    indices.push(idx);
                }
            }
        }
        for &idx in self.fabrics.keys() {
            if !indices.contains(&idx) {
                indices.push(idx);
            }
        }
        indices
    }

    /// Resolve a specific fabric index into a complete [`ResolvedChipFabricConfig`], verifying
    /// group key set `0` and returning `CHIP_DEFAULT_IPK`.
    pub fn get_fabric_config(
        &self,
        fabric_index: u8,
    ) -> Result<ResolvedChipFabricConfig, LegacyMigrationError> {
        let entry = self.fabrics.get(&fabric_index).ok_or_else(|| {
            LegacyMigrationError::Codec(format!(
                "fabric index {fabric_index} not found in chip.json"
            ))
        })?;

        let key_set_zero = entry
            .group_key_sets
            .get(&0)
            .ok_or(LegacyMigrationError::MissingGroupKeySetZero(fabric_index))?;
        if key_set_zero.keys.is_empty() {
            return Err(LegacyMigrationError::MissingGroupKeySetZero(fabric_index));
        }

        let noc_bytes = entry.noc_tlv.as_ref().ok_or_else(|| {
            LegacyMigrationError::Certificate(format!(
                "fabric {fabric_index} missing NOC (`f/{fabric_index:x}/n`)"
            ))
        })?;
        let noc_decoded = DecodedMatterCert::decode_tlv(noc_bytes).map_err(|e| {
            LegacyMigrationError::Certificate(format!("invalid NOC in fabric {fabric_index}: {e}"))
        })?;
        let (controller_node_id, fabric_id, controller_cat_ids) = match noc_decoded.subject {
            MatterCertSubject::Noc {
                node_id,
                fabric_id,
                cat_ids,
            } => (node_id, fabric_id, cat_ids),
            _ => {
                return Err(LegacyMigrationError::Certificate(format!(
                    "certificate at `f/{fabric_index:x}/n` is not a NOC"
                )));
            }
        };

        let rcac_bytes = entry.rcac_tlv.as_ref().ok_or_else(|| {
            LegacyMigrationError::Certificate(format!(
                "fabric {fabric_index} missing RCAC (`f/{fabric_index:x}/r`)"
            ))
        })?;
        let rcac_decoded = DecodedMatterCert::decode_tlv(rcac_bytes).map_err(|e| {
            LegacyMigrationError::Certificate(format!("invalid RCAC in fabric {fabric_index}: {e}"))
        })?;
        let rcac_id = match rcac_decoded.subject {
            MatterCertSubject::Rcac { rcac_id, .. } => rcac_id,
            _ => 0,
        };

        let ca_set = self
            .ca_credentials
            .values()
            .find(|set| {
                set.root_ca_key
                    .as_ref()
                    .is_some_and(|kp| kp.public_key.as_bytes() == &rcac_decoded.pubkey)
            })
            .or_else(|| self.ca_credentials.get(&u32::from(fabric_index)))
            .or_else(|| self.ca_credentials.values().next())
            .ok_or(LegacyMigrationError::MissingCaCredentials(fabric_index))?;

        let root_ca_key = ca_set
            .root_ca_key
            .clone()
            .ok_or(LegacyMigrationError::MissingCaCredentials(fabric_index))?;

        let (icac_id, icac_tlv, ica_key) =
            if let Some(icac_bytes) = entry.icac_tlv.as_ref().or(ca_set.ica_cert_tlv.as_ref()) {
                let icac_decoded = DecodedMatterCert::decode_tlv(icac_bytes).map_err(|e| {
                    LegacyMigrationError::Certificate(format!(
                        "invalid ICAC in fabric {fabric_index}: {e}"
                    ))
                })?;
                let id = match icac_decoded.subject {
                    MatterCertSubject::Icac { icac_id, .. } => icac_id,
                    _ => ca_set.ica_cert_id.unwrap_or(2),
                };
                (Some(id), Some(icac_bytes.clone()), ca_set.ica_key.clone())
            } else {
                (None, None, None)
            };

        let compressed_fabric_id =
            derive_compressed_fabric_id(CanonPkcPublicKeyRef(&rcac_decoded.pubkey), fabric_id)
                .map_err(|e| LegacyMigrationError::Certificate(e.to_string()))?;

        let vendor_id = entry
            .metadata
            .as_ref()
            .map(|m| m.vendor_id)
            .or_else(|| self.repl_vendor_id(fabric_index, fabric_id))
            .unwrap_or(0xFFF1);
        let label = entry
            .metadata
            .as_ref()
            .map(|m| m.label.clone())
            .unwrap_or_default();

        Ok(ResolvedChipFabricConfig {
            fabric_index,
            fabric_id,
            compressed_fabric_id,
            controller_node_id,
            vendor_id,
            label,
            controller_cat_ids,
            rcac_id: if rcac_id == 0 {
                ca_set.root_cert_id.unwrap_or(1)
            } else {
                rcac_id
            },
            rcac_tlv: rcac_bytes.clone(),
            root_ca_key,
            icac_id,
            icac_tlv,
            ica_key,
            ipk_epoch_key: *CHIP_DEFAULT_IPK,
            next_certificate_id: ca_set.next_certificate_id,
        })
    }

    /// Select the first fabric in `chip.json` matching `(target_vendor_id, target_fabric_id)`.
    pub fn select_fabric(
        &self,
        target_vendor_id: u16,
        target_fabric_id: u64,
    ) -> Result<(usize, ResolvedChipFabricConfig), LegacyMigrationError> {
        for (ordinal, fab_idx) in self.fabric_indices().into_iter().enumerate() {
            if let Ok(cfg) = self.get_fabric_config(fab_idx)
                && cfg.vendor_id == target_vendor_id
                && cfg.fabric_id == target_fabric_id
            {
                return Ok((ordinal, cfg));
            }
        }
        Err(LegacyMigrationError::FabricNotFound {
            vendor_id: target_vendor_id,
            fabric_id: target_fabric_id,
        })
    }

    fn repl_vendor_id(&self, fabric_index: u8, fabric_id: u64) -> Option<u16> {
        let ca_list = self.repl_config.as_ref()?.get("caList")?.as_object()?;
        for (key, entries) in ca_list {
            let matches_idx = key.parse::<u8>().ok() == Some(fabric_index);
            if let Some(arr) = entries.as_array() {
                for item in arr {
                    let fid = item.get("fabricId").and_then(serde_json::Value::as_u64);
                    let vid = item
                        .get("vendorId")
                        .and_then(serde_json::Value::as_u64)
                        .and_then(|v| u16::try_from(v).ok());
                    if (matches_idx || fid == Some(fabric_id)) && vid.is_some() {
                        return vid;
                    }
                }
            }
        }
        None
    }
}

fn is_ignored_chip_key(key: &str) -> bool {
    matches!(
        key,
        "g/fs/c" | "g/fs/n" | "g/gdc" | "g/gcc" | "g/gfl" | "g/icdfl"
    )
}

// ============================================================================
// Full Matter Core Spec Appendix A TLV & ASN.1 DER Decoders for chip.json
// ============================================================================

/// Decode any Matter Core Specification Appendix A TLV element (supporting 1/2/4/8-byte integers,
/// 1/2/4-byte strings/octets, structs `0x15`, arrays `0x16`, lists `0x17`, and anonymous/context/profile tags).
/// Single and double floats have no schema here, so they become the codec's schema-less float
/// marker.
pub fn decode_matter_tlv_any(bytes: &[u8]) -> Result<TlvValue, LegacyMigrationError> {
    let mut pos = 0usize;
    let (_tag, val) = decode_any_tlv_element(bytes, &mut pos)?;
    Ok(val)
}

fn decode_any_tlv_element(
    bytes: &[u8],
    pos: &mut usize,
) -> Result<(Option<u8>, TlvValue), LegacyMigrationError> {
    let ctrl = *bytes.get(*pos).ok_or_else(|| {
        LegacyMigrationError::Tlv("unexpected EOF reading TLV control byte".to_string())
    })?;
    *pos += 1;

    let tag_ctrl = ctrl & 0xE0;
    let elem_type = ctrl & 0x1F;

    if elem_type == 0x18 {
        return Err(LegacyMigrationError::Tlv(
            "unexpected end-of-container tag at root".to_string(),
        ));
    }

    let tag = match tag_ctrl {
        0x00 => None,
        0x20 => {
            let t = *bytes.get(*pos).ok_or_else(|| {
                LegacyMigrationError::Tlv("unexpected EOF reading 1-byte context tag".to_string())
            })?;
            *pos += 1;
            Some(t)
        }
        0x40 | 0x80 => {
            let slice = bytes.get(*pos..*pos + 2).ok_or_else(|| {
                LegacyMigrationError::Tlv("unexpected EOF reading 2-byte profile tag".to_string())
            })?;
            *pos += 2;
            Some(slice[0])
        }
        0x60 | 0xA0 => {
            let slice = bytes.get(*pos..*pos + 4).ok_or_else(|| {
                LegacyMigrationError::Tlv("unexpected EOF reading 4-byte profile tag".to_string())
            })?;
            *pos += 4;
            Some(slice[2])
        }
        0xC0 => {
            let slice = bytes.get(*pos..*pos + 6).ok_or_else(|| {
                LegacyMigrationError::Tlv("unexpected EOF reading 6-byte tag".to_string())
            })?;
            *pos += 6;
            Some(slice[4])
        }
        0xE0 => {
            let slice = bytes.get(*pos..*pos + 8).ok_or_else(|| {
                LegacyMigrationError::Tlv("unexpected EOF reading 8-byte tag".to_string())
            })?;
            *pos += 8;
            Some(slice[6])
        }
        _ => None,
    };

    let value = match elem_type {
        0x00 => {
            let b = *bytes
                .get(*pos)
                .ok_or_else(|| LegacyMigrationError::Tlv("EOF reading i8".to_string()))?;
            *pos += 1;
            TlvValue::Signed(i64::from(b as i8))
        }
        0x01 => {
            let s = bytes
                .get(*pos..*pos + 2)
                .ok_or_else(|| LegacyMigrationError::Tlv("EOF reading i16".to_string()))?;
            *pos += 2;
            TlvValue::Signed(i64::from(i16::from_le_bytes([s[0], s[1]])))
        }
        0x02 => {
            let s = bytes
                .get(*pos..*pos + 4)
                .ok_or_else(|| LegacyMigrationError::Tlv("EOF reading i32".to_string()))?;
            *pos += 4;
            TlvValue::Signed(i64::from(i32::from_le_bytes([s[0], s[1], s[2], s[3]])))
        }
        0x03 => {
            let s = bytes
                .get(*pos..*pos + 8)
                .ok_or_else(|| LegacyMigrationError::Tlv("EOF reading i64".to_string()))?;
            *pos += 8;
            TlvValue::Signed(i64::from_le_bytes([
                s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7],
            ]))
        }
        0x04 => {
            let b = *bytes
                .get(*pos)
                .ok_or_else(|| LegacyMigrationError::Tlv("EOF reading u8".to_string()))?;
            *pos += 1;
            TlvValue::Unsigned(u64::from(b))
        }
        0x05 => {
            let s = bytes
                .get(*pos..*pos + 2)
                .ok_or_else(|| LegacyMigrationError::Tlv("EOF reading u16".to_string()))?;
            *pos += 2;
            TlvValue::Unsigned(u64::from(u16::from_le_bytes([s[0], s[1]])))
        }
        0x06 => {
            let s = bytes
                .get(*pos..*pos + 4)
                .ok_or_else(|| LegacyMigrationError::Tlv("EOF reading u32".to_string()))?;
            *pos += 4;
            TlvValue::Unsigned(u64::from(u32::from_le_bytes([s[0], s[1], s[2], s[3]])))
        }
        0x07 => {
            let s = bytes
                .get(*pos..*pos + 8)
                .ok_or_else(|| LegacyMigrationError::Tlv("EOF reading u64".to_string()))?;
            *pos += 8;
            TlvValue::Unsigned(u64::from_le_bytes([
                s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7],
            ]))
        }
        0x08 => TlvValue::Bool(false),
        0x09 => TlvValue::Bool(true),
        0x0A => {
            let s = bytes
                .get(*pos..*pos + 4)
                .ok_or_else(|| LegacyMigrationError::Tlv("EOF reading f32".to_string()))?;
            *pos += 4;
            crate::codec::tlv_float_element_to_tlv_value(s)
                .ok_or_else(|| LegacyMigrationError::Tlv("f32 is not 4 bytes".to_string()))?
        }
        0x0B => {
            let s = bytes
                .get(*pos..*pos + 8)
                .ok_or_else(|| LegacyMigrationError::Tlv("EOF reading f64".to_string()))?;
            *pos += 8;
            crate::codec::tlv_float_element_to_tlv_value(s)
                .ok_or_else(|| LegacyMigrationError::Tlv("f64 is not 8 bytes".to_string()))?
        }
        0x0C..=0x0E => {
            let len = read_tlv_length(bytes, pos, elem_type - 0x0C)?;
            let data = bytes.get(*pos..*pos + len).ok_or_else(|| {
                LegacyMigrationError::Tlv("EOF reading UTF-8 payload".to_string())
            })?;
            *pos += len;
            let text = std::str::from_utf8(data)
                .map_err(|e| LegacyMigrationError::Tlv(format!("invalid UTF-8 in TLV: {e}")))?;
            TlvValue::Utf8(text.to_string())
        }
        0x10..=0x12 => {
            let len = read_tlv_length(bytes, pos, elem_type - 0x10)?;
            let data = bytes.get(*pos..*pos + len).ok_or_else(|| {
                LegacyMigrationError::Tlv("EOF reading Octets payload".to_string())
            })?;
            *pos += len;
            TlvValue::Octets(data.to_vec())
        }
        0x14 => TlvValue::Null,
        0x15 => {
            let mut fields = Vec::new();
            loop {
                let next_ctrl = *bytes.get(*pos).ok_or_else(|| {
                    LegacyMigrationError::Tlv("EOF inside TLV Struct".to_string())
                })?;
                if next_ctrl == 0x18 {
                    *pos += 1;
                    break;
                }
                let (field_tag, field_val) = decode_any_tlv_element(bytes, pos)?;
                fields.push((field_tag.unwrap_or(0), field_val));
            }
            TlvValue::Struct(fields)
        }
        0x16 | 0x17 => {
            let mut items = Vec::new();
            loop {
                let next_ctrl = *bytes.get(*pos).ok_or_else(|| {
                    LegacyMigrationError::Tlv("EOF inside TLV Array/List".to_string())
                })?;
                if next_ctrl == 0x18 {
                    *pos += 1;
                    break;
                }
                let item = decode_any_tlv_element(bytes, pos)?;
                items.push(item);
            }
            TlvValue::List(items)
        }
        other => {
            return Err(LegacyMigrationError::Tlv(format!(
                "unsupported TLV element type 0x{other:02x}"
            )));
        }
    };

    Ok((tag, value))
}

fn read_tlv_length(
    bytes: &[u8],
    pos: &mut usize,
    size_code: u8,
) -> Result<usize, LegacyMigrationError> {
    match size_code {
        0 => {
            let b = *bytes.get(*pos).ok_or_else(|| {
                LegacyMigrationError::Tlv("EOF reading 1-byte length".to_string())
            })?;
            *pos += 1;
            Ok(usize::from(b))
        }
        1 => {
            let s = bytes.get(*pos..*pos + 2).ok_or_else(|| {
                LegacyMigrationError::Tlv("EOF reading 2-byte length".to_string())
            })?;
            *pos += 2;
            Ok(usize::from(u16::from_le_bytes([s[0], s[1]])))
        }
        _ => {
            let s = bytes.get(*pos..*pos + 4).ok_or_else(|| {
                LegacyMigrationError::Tlv("EOF reading 4-byte length".to_string())
            })?;
            *pos += 4;
            let len_u32 = u32::from_le_bytes([s[0], s[1], s[2], s[3]]);
            usize::try_from(len_u32)
                .map_err(|_| LegacyMigrationError::Tlv("TLV length overflow".to_string()))
        }
    }
}

fn decode_fabric_index_list(raw: &[u8]) -> Result<ChipFabricIndexList, LegacyMigrationError> {
    let val = decode_matter_tlv_any(raw)?;
    let TlvValue::Struct(fields) = val else {
        return Err(LegacyMigrationError::Tlv(
            "g/fidx must be a TLV struct".to_string(),
        ));
    };
    let mut next_fabric_index = 1u8;
    let mut fabric_indices = Vec::new();
    for (tag, v) in fields {
        match (tag, v) {
            (0, TlvValue::Unsigned(u)) => {
                next_fabric_index = u8::try_from(u).unwrap_or(1);
            }
            (1, TlvValue::List(items)) => {
                for (_, item) in items {
                    if let TlvValue::Unsigned(idx) = item
                        && let Ok(b) = u8::try_from(idx)
                    {
                        fabric_indices.push(b);
                    }
                }
            }
            _ => {}
        }
    }
    Ok(ChipFabricIndexList {
        next_fabric_index,
        fabric_indices,
    })
}

fn decode_last_known_good_time(raw: &[u8]) -> Result<ChipLastKnownGoodTime, LegacyMigrationError> {
    let val = decode_matter_tlv_any(raw)?;
    let TlvValue::Struct(fields) = val else {
        return Err(LegacyMigrationError::Tlv(
            "g/lkgt must be a TLV struct".to_string(),
        ));
    };
    let mut epoch_seconds = 0u32;
    for (tag, v) in fields {
        if tag == 0
            && let TlvValue::Unsigned(u) = v
        {
            epoch_seconds = u32::try_from(u).unwrap_or(u32::MAX);
        }
    }
    Ok(ChipLastKnownGoodTime { epoch_seconds })
}

fn decode_session_resumption_index(
    raw: &[u8],
) -> Result<Vec<ChipSessionResumptionEntry>, LegacyMigrationError> {
    let val = decode_matter_tlv_any(raw)?;
    let TlvValue::List(items) = val else {
        return Err(LegacyMigrationError::Tlv(
            "g/sri must be a TLV array/list".to_string(),
        ));
    };
    let mut out = Vec::new();
    for (_, item) in items {
        if let TlvValue::Struct(fields) = item {
            let mut fabric_index = None;
            let mut node_id = None;
            for (tag, v) in fields {
                match (tag, v) {
                    (1, TlvValue::Unsigned(u)) => fabric_index = u8::try_from(u).ok(),
                    (2, TlvValue::Unsigned(u)) => node_id = Some(u),
                    _ => {}
                }
            }
            if let (Some(fabric_index), Some(node_id)) = (fabric_index, node_id) {
                out.push(ChipSessionResumptionEntry {
                    fabric_index,
                    node_id,
                });
            }
        }
    }
    Ok(out)
}

fn decode_session_resumption_entry(
    raw: &[u8],
) -> Result<ChipSessionResumptionEntry, LegacyMigrationError> {
    let val = decode_matter_tlv_any(raw)?;
    let TlvValue::Struct(fields) = val else {
        return Err(LegacyMigrationError::Tlv(
            "g/s/* must be a TLV struct".to_string(),
        ));
    };
    let mut fabric_index = None;
    let mut node_id = None;
    for (tag, v) in fields {
        match (tag, v) {
            (1, TlvValue::Unsigned(u)) => fabric_index = u8::try_from(u).ok(),
            (2, TlvValue::Unsigned(u)) => node_id = Some(u),
            _ => {}
        }
    }
    Ok(ChipSessionResumptionEntry {
        fabric_index: fabric_index.ok_or_else(|| {
            LegacyMigrationError::Tlv("g/s/* missing fabricIndex (tag 1)".to_string())
        })?,
        node_id: node_id.ok_or_else(|| {
            LegacyMigrationError::Tlv("g/s/* missing peerNodeId (tag 2)".to_string())
        })?,
    })
}

fn decode_fabric_metadata(raw: &[u8]) -> Result<ChipFabricMetadata, LegacyMigrationError> {
    let val = decode_matter_tlv_any(raw)?;
    let TlvValue::Struct(fields) = val else {
        return Err(LegacyMigrationError::Tlv(
            "f/*/m must be a TLV struct".to_string(),
        ));
    };
    let mut vendor_id = 0xFFF1u16;
    let mut label = String::new();
    for (tag, v) in fields {
        match (tag, v) {
            (0, TlvValue::Unsigned(u)) => {
                vendor_id = u16::try_from(u).unwrap_or(0xFFF1);
            }
            (1, TlvValue::Utf8(s)) => {
                label = s;
            }
            _ => {}
        }
    }
    Ok(ChipFabricMetadata { vendor_id, label })
}

fn decode_group_key_set(raw: &[u8]) -> Result<ChipGroupKeySet, LegacyMigrationError> {
    let val = decode_matter_tlv_any(raw)?;
    let TlvValue::Struct(fields) = val else {
        return Err(LegacyMigrationError::Tlv(
            "f/*/k/* must be a TLV struct".to_string(),
        ));
    };
    let mut policy = 0u8;
    let mut key_count = 0u8;
    let mut keys = Vec::new();
    let mut group_key_set_id = 0u16;

    for (tag, v) in fields {
        match (tag, v) {
            (1, TlvValue::Unsigned(u)) => policy = u8::try_from(u).unwrap_or(0),
            (2, TlvValue::Unsigned(u)) => key_count = u8::try_from(u).unwrap_or(0),
            (3, TlvValue::List(items)) => {
                for (_, item) in items {
                    if let TlvValue::Struct(kfields) = item {
                        let mut start_time = 0u64;
                        let mut key_hash = 0u16;
                        let mut key_opt = None;
                        for (ktag, kval) in kfields {
                            match (ktag, kval) {
                                (4, TlvValue::Unsigned(u)) => start_time = u,
                                (5, TlvValue::Unsigned(u)) => {
                                    key_hash = u16::try_from(u).unwrap_or(0)
                                }
                                (6, TlvValue::Octets(bytes)) => {
                                    if let Ok(arr) = <[u8; 16]>::try_from(bytes.as_slice()) {
                                        key_opt = Some(arr);
                                    }
                                }
                                _ => {}
                            }
                        }
                        if let Some(key) = key_opt {
                            keys.push(ChipGroupKeyEntry {
                                start_time,
                                key_hash,
                                key,
                            });
                        }
                    }
                }
            }
            (7, TlvValue::Unsigned(u)) => group_key_set_id = u16::try_from(u).unwrap_or(0),
            _ => {}
        }
    }
    Ok(ChipGroupKeySet {
        policy,
        key_count,
        keys,
        group_key_set_id,
    })
}

fn decode_session_resumption_details(
    raw: &[u8],
) -> Result<ChipSessionResumptionDetails, LegacyMigrationError> {
    let val = decode_matter_tlv_any(raw)?;
    let TlvValue::Struct(fields) = val else {
        return Err(LegacyMigrationError::Tlv(
            "f/*/s/* must be a TLV struct".to_string(),
        ));
    };
    let mut resumption_id = None;
    let mut shared_secret = None;
    let mut cat = [0u8; 12];

    for (tag, v) in fields {
        match (tag, v) {
            (3, TlvValue::Octets(b)) => {
                resumption_id = <[u8; 16]>::try_from(b.as_slice()).ok();
            }
            (4, TlvValue::Octets(b)) => {
                shared_secret = <[u8; 32]>::try_from(b.as_slice()).ok();
            }
            (5, TlvValue::Octets(b)) => {
                if let Ok(arr) = <[u8; 12]>::try_from(b.as_slice()) {
                    cat = arr;
                }
            }
            _ => {}
        }
    }
    Ok(ChipSessionResumptionDetails {
        resumption_id: resumption_id.ok_or_else(|| {
            LegacyMigrationError::Tlv("missing 16-byte resumptionId (tag 3)".to_string())
        })?,
        shared_secret: shared_secret.ok_or_else(|| {
            LegacyMigrationError::Tlv("missing 32-byte sharedSecret (tag 4)".to_string())
        })?,
        cat,
    })
}

/// Parse a P-256 keypair from either:
/// - 97-byte raw CHIP format (`0x04 || pubkey_xy(64) || privkey(32)`), or
/// - ASN.1 SEC1 DER (`0x30 ...`).
pub fn parse_p256_keypair(key_bytes: &[u8]) -> Result<ChipKeypair, LegacyMigrationError> {
    if key_bytes.is_empty() {
        return Err(LegacyMigrationError::Keypair(
            "empty P-256 keypair buffer".to_string(),
        ));
    }

    if key_bytes.len() == PKC_PUBKEY_LEN + PKC_PRIVKEY_LEN && key_bytes[0] == 0x04 {
        let pub_arr: [u8; PKC_PUBKEY_LEN] =
            key_bytes[..PKC_PUBKEY_LEN].try_into().map_err(|_| {
                LegacyMigrationError::Keypair("invalid 65-byte public key slice".to_string())
            })?;
        let priv_arr: [u8; PKC_PRIVKEY_LEN] =
            key_bytes[PKC_PUBKEY_LEN..].try_into().map_err(|_| {
                LegacyMigrationError::Keypair("invalid 32-byte secret key slice".to_string())
            })?;

        let _verified_pub = CanonPkcPublicKeyRef::try_from_slice(&pub_arr)
            .map_err(|e| LegacyMigrationError::Keypair(e.to_string()))?;
        let secret_key = CanonPkcSecretKey(priv_arr);
        let derived_pub = public_key_from_secret(secret_key.as_ref())
            .map_err(|e| LegacyMigrationError::Keypair(e.to_string()))?;
        if derived_pub.as_bytes() != &pub_arr {
            return Err(LegacyMigrationError::Keypair(
                "97-byte keypair public key does not match private scalar".to_string(),
            ));
        }
        return Ok(ChipKeypair {
            public_key: derived_pub,
            secret_key,
        });
    }

    if key_bytes[0] == 0x30 {
        let priv_arr = extract_sec1_private_scalar(key_bytes)?;
        let secret_key = CanonPkcSecretKey(priv_arr);
        let public_key = public_key_from_secret(secret_key.as_ref())
            .map_err(|e| LegacyMigrationError::Keypair(e.to_string()))?;
        return Ok(ChipKeypair {
            public_key,
            secret_key,
        });
    }

    Err(LegacyMigrationError::Keypair(format!(
        "unsupported P-256 keypair format (leading byte 0x{:02x}, len {})",
        key_bytes[0],
        key_bytes.len()
    )))
}

fn extract_sec1_private_scalar(der: &[u8]) -> Result<[u8; 32], LegacyMigrationError> {
    // Walk ASN.1 SEQUENCE (0x30) looking for the 32-byte OCTET STRING (0x04 0x20 <32 bytes>)
    let mut pos = 0usize;
    let (tag, seq_body) = read_asn1_element(der, &mut pos)?;
    if tag != 0x30 {
        return Err(LegacyMigrationError::Keypair(
            "SEC1 DER must start with ASN.1 SEQUENCE (0x30)".to_string(),
        ));
    }
    let mut inner_pos = 0usize;
    while inner_pos < seq_body.len() {
        let (elem_tag, elem_body) = read_asn1_element(seq_body, &mut inner_pos)?;
        if elem_tag == 0x04 {
            if let Ok(arr) = <[u8; 32]>::try_from(elem_body) {
                return Ok(arr);
            }
            // PKCS#8 PrivateKeyInfo wraps inner SEC1 ECPrivateKey inside OCTET STRING
            if elem_body.first() == Some(&0x30)
                && let Ok(arr) = extract_sec1_private_scalar(elem_body)
            {
                return Ok(arr);
            }
        }
    }
    Err(LegacyMigrationError::Keypair(
        "SEC1 DER missing 32-byte private key OCTET STRING".to_string(),
    ))
}

fn read_asn1_element<'a>(
    bytes: &'a [u8],
    pos: &mut usize,
) -> Result<(u8, &'a [u8]), LegacyMigrationError> {
    let tag = *bytes.get(*pos).ok_or_else(|| {
        LegacyMigrationError::Certificate("unexpected EOF reading ASN.1 tag".to_string())
    })?;
    *pos += 1;
    let first_len = *bytes.get(*pos).ok_or_else(|| {
        LegacyMigrationError::Certificate("unexpected EOF reading ASN.1 length".to_string())
    })?;
    *pos += 1;

    let len = if (first_len & 0x80) == 0 {
        usize::from(first_len)
    } else {
        let num_octets = usize::from(first_len & 0x7F);
        if num_octets == 0 || num_octets > 4 {
            return Err(LegacyMigrationError::Certificate(
                "unsupported ASN.1 length encoding".to_string(),
            ));
        }
        let octets = bytes.get(*pos..*pos + num_octets).ok_or_else(|| {
            LegacyMigrationError::Certificate("EOF reading multi-byte ASN.1 length".to_string())
        })?;
        *pos += num_octets;
        let mut acc = 0usize;
        for &b in octets {
            acc = (acc << 8) | usize::from(b);
        }
        acc
    };

    let body = bytes.get(*pos..*pos + len).ok_or_else(|| {
        LegacyMigrationError::Certificate("ASN.1 element body exceeds buffer".to_string())
    })?;
    *pos += len;
    Ok((tag, body))
}

/// Parse a certificate from either:
/// - Matter TLV (`0x15 ...`, either `rs-matter` canonical TLV or CHIP SDK Matter Spec 6.5.2 TLV), or
/// - ASN.1 DER (`0x30 ...`, either `rs-matter` X.509 DER wrapper or standard X.509 DER),
///   returning normalized canonical `DecodedMatterCert` TLV bytes (`<= MAX_CERT_TLV_LEN`).
pub fn parse_matter_or_der_cert(cert_bytes: &[u8]) -> Result<Vec<u8>, LegacyMigrationError> {
    let first = *cert_bytes.first().ok_or_else(|| {
        LegacyMigrationError::Certificate("certificate buffer must not be empty".to_string())
    })?;

    if first == 0x15 {
        if DecodedMatterCert::decode_tlv(cert_bytes).is_ok() {
            return Ok(cert_bytes.to_vec());
        }
        let converted = decode_chip_spec_tlv_cert(cert_bytes)?;
        return converted
            .encode_tlv()
            .map_err(|e| LegacyMigrationError::Certificate(e.to_string()));
    }

    if first == 0x30 {
        let mut out = [0u8; MAX_CERT_TLV_LEN];
        if let Ok(len) = convert_x509_der_to_matter_tlv(cert_bytes, &mut out) {
            return Ok(out[..len].to_vec());
        }
        let converted = decode_asn1_der_matter_cert(cert_bytes)?;
        return converted
            .encode_tlv()
            .map_err(|e| LegacyMigrationError::Certificate(e.to_string()));
    }

    Err(LegacyMigrationError::Certificate(format!(
        "unsupported certificate format leading byte 0x{first:02x} (expected 0x15 Matter TLV or 0x30 ASN.1 DER)"
    )))
}

fn decode_chip_spec_tlv_cert(bytes: &[u8]) -> Result<DecodedMatterCert, LegacyMigrationError> {
    let root = decode_matter_tlv_any(bytes)?;
    let TlvValue::Struct(fields) = root else {
        return Err(LegacyMigrationError::Certificate(
            "Matter TLV certificate root must be a Struct".to_string(),
        ));
    };

    let mut serial_num = vec![1u8];
    let mut issuer_rcac_id = None;
    let mut issuer_icac_id = None;
    let mut not_before = 700_000_000u32;
    let mut not_after = 1_331_152_000u32;
    let mut subj_node_id = None;
    let mut subj_icac_id = None;
    let mut subj_rcac_id = None;
    let mut subj_fabric_id = None;
    let mut subj_cat_ids = Vec::new();
    let mut pubkey = None;
    let mut subject_key_id = None;
    let mut authority_key_id = None;
    let mut signature = [0u8; PKC_SIGNATURE_LEN];

    for (tag, val) in fields {
        match (tag, val) {
            (1, TlvValue::Octets(s)) => serial_num = s,
            (3, TlvValue::List(dn)) => {
                for (dn_tag, dn_val) in dn {
                    match (dn_tag.unwrap_or(0), dn_val) {
                        (19, TlvValue::Unsigned(u)) => issuer_icac_id = Some(u),
                        (20, TlvValue::Unsigned(u)) => issuer_rcac_id = Some(u),
                        _ => {}
                    }
                }
            }
            (3, TlvValue::Struct(dn)) => {
                for (dn_tag, dn_val) in dn {
                    match (dn_tag, dn_val) {
                        (19, TlvValue::Unsigned(u)) => issuer_icac_id = Some(u),
                        (20, TlvValue::Unsigned(u)) => issuer_rcac_id = Some(u),
                        _ => {}
                    }
                }
            }
            (4, TlvValue::Unsigned(u)) => not_before = u32::try_from(u).unwrap_or(700_000_000),
            (5, TlvValue::Unsigned(u)) => {
                not_after = if u == 0 {
                    1_331_152_000
                } else {
                    u32::try_from(u).unwrap_or(1_331_152_000)
                };
            }
            (6, TlvValue::List(dn)) => {
                for (dn_tag, dn_val) in dn {
                    match (dn_tag.unwrap_or(0), dn_val) {
                        (17, TlvValue::Unsigned(u)) => subj_node_id = Some(u),
                        (19, TlvValue::Unsigned(u)) => subj_icac_id = Some(u),
                        (20, TlvValue::Unsigned(u)) => subj_rcac_id = Some(u),
                        (21, TlvValue::Unsigned(u)) => subj_fabric_id = Some(u),
                        (22, TlvValue::Unsigned(u)) => {
                            if let Ok(c) = u32::try_from(u) {
                                subj_cat_ids.push(c);
                            }
                        }
                        _ => {}
                    }
                }
            }
            (6, TlvValue::Struct(dn)) => {
                for (dn_tag, dn_val) in dn {
                    match (dn_tag, dn_val) {
                        (17, TlvValue::Unsigned(u)) => subj_node_id = Some(u),
                        (19, TlvValue::Unsigned(u)) => subj_icac_id = Some(u),
                        (20, TlvValue::Unsigned(u)) => subj_rcac_id = Some(u),
                        (21, TlvValue::Unsigned(u)) => subj_fabric_id = Some(u),
                        (22, TlvValue::Unsigned(u)) => {
                            if let Ok(c) = u32::try_from(u) {
                                subj_cat_ids.push(c);
                            }
                        }
                        _ => {}
                    }
                }
            }
            (9, TlvValue::Octets(pk)) => {
                pubkey = <[u8; PKC_PUBKEY_LEN]>::try_from(pk.as_slice()).ok();
            }
            (10, TlvValue::List(exts)) => {
                for (ext_tag, ext_val) in exts {
                    match (ext_tag.unwrap_or(0), ext_val) {
                        (2, TlvValue::Octets(skid)) => {
                            subject_key_id = <[u8; 20]>::try_from(skid.as_slice()).ok();
                        }
                        (3, TlvValue::Struct(akid_fields)) => {
                            for (atag, aval) in akid_fields {
                                if atag == 1
                                    && let TlvValue::Octets(akid) = aval
                                {
                                    authority_key_id = <[u8; 20]>::try_from(akid.as_slice()).ok();
                                }
                            }
                        }
                        (3, TlvValue::Octets(akid)) => {
                            authority_key_id = <[u8; 20]>::try_from(akid.as_slice()).ok();
                        }
                        _ => {}
                    }
                }
            }
            (10, TlvValue::Struct(exts)) => {
                for (ext_tag, ext_val) in exts {
                    match (ext_tag, ext_val) {
                        (2, TlvValue::Octets(skid)) => {
                            subject_key_id = <[u8; 20]>::try_from(skid.as_slice()).ok();
                        }
                        (3, TlvValue::Struct(akid_fields)) => {
                            for (atag, aval) in akid_fields {
                                if atag == 1
                                    && let TlvValue::Octets(akid) = aval
                                {
                                    authority_key_id = <[u8; 20]>::try_from(akid.as_slice()).ok();
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            (11, TlvValue::Octets(sig)) => {
                if let Ok(arr) = <[u8; PKC_SIGNATURE_LEN]>::try_from(sig.as_slice()) {
                    signature = arr;
                }
            }
            _ => {}
        }
    }

    let pubkey = pubkey.ok_or_else(|| {
        LegacyMigrationError::Certificate(
            "Matter TLV certificate missing 65-byte pubkey".to_string(),
        )
    })?;
    if not_after <= not_before {
        not_after = not_before.saturating_add(631_152_000);
    }

    let subject = if let Some(node_id) = subj_node_id {
        MatterCertSubject::Noc {
            node_id,
            fabric_id: subj_fabric_id.unwrap_or(1),
            cat_ids: subj_cat_ids,
        }
    } else if let Some(icac_id) = subj_icac_id {
        MatterCertSubject::Icac {
            icac_id,
            fabric_id: subj_fabric_id,
        }
    } else {
        MatterCertSubject::Rcac {
            rcac_id: subj_rcac_id.unwrap_or(1),
            fabric_id: subj_fabric_id,
        }
    };

    let skid = subject_key_id.unwrap_or_else(|| compute_key_identifier(&pubkey));
    let akid = authority_key_id.unwrap_or(skid);

    Ok(DecodedMatterCert {
        serial_num,
        issuer_rcac_id: issuer_rcac_id.or(subj_rcac_id),
        issuer_icac_id,
        not_before,
        not_after,
        subject,
        pubkey,
        subject_key_id: skid,
        authority_key_id: akid,
        signature,
    })
}

fn decode_asn1_der_matter_cert(der: &[u8]) -> Result<DecodedMatterCert, LegacyMigrationError> {
    let mut pos = 0usize;
    let (outer_tag, outer_body) = read_asn1_element(der, &mut pos)?;
    if outer_tag != 0x30 {
        return Err(LegacyMigrationError::Certificate(
            "X.509 DER certificate must start with SEQUENCE (0x30)".to_string(),
        ));
    }

    // Search for uncompressed P-256 public key bit string: `03 42 00 04 <64 bytes>`
    let pubkey = find_uncompressed_p256_pubkey_in_der(outer_body).ok_or_else(|| {
        LegacyMigrationError::Certificate(
            "X.509 DER certificate missing uncompressed P-256 public key".to_string(),
        )
    })?;

    // Extract Matter OIDs if present: `2B 06 01 04 01 82 A2 7C 01 <01..06>`
    // 1 = node-id, 3 = icac-id, 4 = rcac-id, 5 = fabric-id
    let mut rcac_id = None;
    let mut icac_id = None;
    let mut node_id = None;
    let mut fabric_id = None;

    let matter_oid_prefix: [u8; 9] = [0x2B, 0x06, 0x01, 0x04, 0x01, 0x82, 0xA2, 0x7C, 0x01];
    for idx in 0..outer_body.len().saturating_sub(matter_oid_prefix.len() + 3) {
        if outer_body[idx..idx + matter_oid_prefix.len()] == matter_oid_prefix {
            let attr_type = outer_body[idx + matter_oid_prefix.len()];
            let val_pos = idx + matter_oid_prefix.len() + 1;
            let mut cursor = val_pos;
            if let Ok((_vtag, vbody)) = read_asn1_element(outer_body, &mut cursor)
                && let Some(parsed_u64) = parse_asn1_oid_value_u64(vbody)
            {
                match attr_type {
                    1 => node_id = Some(parsed_u64),
                    3 => icac_id = Some(parsed_u64),
                    4 => {
                        if rcac_id.is_none() {
                            rcac_id = Some(parsed_u64);
                        }
                    }
                    5 => fabric_id = Some(parsed_u64),
                    _ => {}
                }
            }
        }
    }

    let subject = if let Some(nid) = node_id {
        MatterCertSubject::Noc {
            node_id: nid,
            fabric_id: fabric_id.unwrap_or(1),
            cat_ids: Vec::new(),
        }
    } else if let Some(iid) = icac_id {
        MatterCertSubject::Icac {
            icac_id: iid,
            fabric_id,
        }
    } else {
        MatterCertSubject::Rcac {
            rcac_id: rcac_id.unwrap_or(1),
            fabric_id,
        }
    };

    let skid = compute_key_identifier(&pubkey);

    Ok(DecodedMatterCert {
        serial_num: vec![1],
        issuer_rcac_id: Some(rcac_id.unwrap_or(1)),
        issuer_icac_id: None,
        not_before: 700_000_000,
        not_after: 1_331_152_000,
        subject,
        pubkey,
        subject_key_id: skid,
        authority_key_id: skid,
        signature: [0u8; PKC_SIGNATURE_LEN],
    })
}

fn find_uncompressed_p256_pubkey_in_der(der: &[u8]) -> Option<[u8; PKC_PUBKEY_LEN]> {
    for i in 0..der.len().saturating_sub(3 + PKC_PUBKEY_LEN) {
        if der[i] == 0x03 && der[i + 1] == 0x42 && der[i + 2] == 0x00 && der[i + 3] == 0x04 {
            let slice = &der[i + 3..i + 3 + PKC_PUBKEY_LEN];
            if CanonPkcPublicKeyRef::try_from_slice(slice).is_ok()
                && let Ok(arr) = <[u8; PKC_PUBKEY_LEN]>::try_from(slice)
            {
                return Some(arr);
            }
        }
    }
    None
}

fn parse_asn1_oid_value_u64(vbody: &[u8]) -> Option<u64> {
    if let Ok(s) = std::str::from_utf8(vbody) {
        let trimmed = s.trim();
        if let Ok(v) = u64::from_str_radix(trimmed, 16) {
            return Some(v);
        }
        if let Ok(v) = trimmed.parse::<u64>() {
            return Some(v);
        }
    }
    if vbody.len() <= 8 && !vbody.is_empty() {
        let mut acc = 0u64;
        for &b in vbody {
            acc = (acc << 8) | u64::from(b);
        }
        return Some(acc);
    }
    None
}

// ============================================================================
// Legacy Server File (<compressed_fabric_id>.json / <server_id>.json)
// ============================================================================

/// Vendor metadata entry stored in `<compressed_fabric_id>.json`.
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub struct LegacyVendorInfo {
    #[serde(default)]
    pub vendor_id: u16,
    #[serde(default)]
    pub vendor_name: String,
    #[serde(default)]
    pub company_legal_name: String,
    #[serde(default)]
    pub company_preferred_name: String,
    #[serde(default)]
    pub vendor_landing_page_url: String,
    #[serde(default)]
    pub creator: String,
}

/// Per-node record stored in `<compressed_fabric_id>.json`.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LegacyNodeData {
    #[serde(deserialize_with = "deserialize_u64_or_string")]
    pub node_id: u64,
    #[serde(default = "default_iso_timestamp")]
    pub date_commissioned: String,
    #[serde(default = "default_iso_timestamp")]
    pub last_interview: String,
    #[serde(
        default = "default_interview_version",
        deserialize_with = "deserialize_interview_version"
    )]
    pub interview_version: u32,
    #[serde(default)]
    pub available: bool,
    #[serde(default, rename = "is_bridge")]
    pub is_aggregator_node: bool,
    #[serde(default)]
    pub attributes: BTreeMap<String, serde_json::Value>,
    #[serde(default)]
    pub attribute_subscriptions: Vec<serde_json::Value>,
}

impl LegacyNodeData {
    /// The entry's `last_interview` as migration reads it: UTC, to the nanosecond, and
    /// 2024-01-01T00:00:00Z when it cannot be parsed (`ADR-0003`).
    #[must_use]
    pub fn last_interview_time(&self) -> SystemTime {
        parse_iso_timestamp(&self.last_interview)
    }
}

const fn default_interview_version() -> u32 {
    LEGACY_INTERVIEW_VERSION
}

fn deserialize_interview_version<'de, D>(deserializer: D) -> Result<u32, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::Deserialize as _;
    let val = Option::<serde_json::Value>::deserialize(deserializer)?;
    let Some(val) = val else {
        return Ok(0);
    };
    if val.is_null() {
        return Ok(0);
    }
    if let Some(n) = parse_bigint_aware_u64(&val) {
        return Ok(u32::try_from(n).unwrap_or(u32::MAX));
    }
    Err(serde::de::Error::custom(format!(
        "expected u32 interview_version or null, got {val}"
    )))
}

fn default_iso_timestamp() -> String {
    "2024-01-01T00:00:00.000000".to_string()
}

/// Top-level JSON structure of `<compressed_fabric_id>.json` and `<server_id>.json`.
#[derive(Debug, Clone, PartialEq, Default, serde::Serialize, serde::Deserialize)]
pub struct LegacyServerFile {
    #[serde(default)]
    pub vendor_info: BTreeMap<String, LegacyVendorInfo>,
    #[serde(default, deserialize_with = "deserialize_u64_or_string")]
    pub last_node_id: u64,
    #[serde(default, deserialize_with = "deserialize_legacy_server_nodes")]
    pub nodes: BTreeMap<String, LegacyNodeData>,
}

/// Read the `nodes` of a node file, skipping each `null` entry with a warning. python-matter-server
/// before 5.3.0 could leave one, and 5.3.0 and later remove it at start (`ADR-0003`).
fn deserialize_legacy_server_nodes<'de, D>(
    deserializer: D,
) -> Result<BTreeMap<String, LegacyNodeData>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::Deserialize as _;
    let entries = BTreeMap::<String, Option<LegacyNodeData>>::deserialize(deserializer)?;
    let mut nodes = BTreeMap::new();
    for (node_key, node_data) in entries {
        if let Some(node_data) = node_data {
            nodes.insert(node_key, node_data);
        } else {
            tracing::warn!(
                node_id = %node_key,
                "skipping a `null` node entry in a Legacy Data Store node file; python-matter-server 5.3.0 and later remove such entries at start"
            );
        }
    }
    Ok(nodes)
}

fn deserialize_u64_or_string<'de, D>(deserializer: D) -> Result<u64, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::Deserialize as _;
    let val = serde_json::Value::deserialize(deserializer)?;
    parse_bigint_aware_u64(&val).ok_or_else(|| {
        serde::de::Error::custom(format!("expected u64 integer or numeric string, got {val}"))
    })
}

fn parse_bigint_aware_u64(val: &serde_json::Value) -> Option<u64> {
    if let Some(n) = val.as_u64() {
        return Some(n);
    }
    if let Some(s) = val.as_str() {
        let trimmed = s.trim();
        if let Some(rest) = trimmed.strip_prefix('\u{e000}')
            && let Some((_marker, num_part)) = rest.split_once(':')
        {
            return num_part.trim().parse::<u64>().ok();
        }
        return trimmed.parse::<u64>().ok();
    }
    None
}

/// Extract the most common non-empty `fabric_label` from nodes' `"0/62/5"` (`CurrentFabricIndex`)
/// and `"0/62/1"` (`OperationalCredentials.Fabrics` tag `"254"` -> tag `"5"`).
#[must_use]
pub fn extract_most_common_fabric_label(server_file: &LegacyServerFile) -> Option<String> {
    let mut counts: HashMap<String, usize> = HashMap::new();
    let mut first_seen_order: Vec<String> = Vec::new();

    for node in server_file.nodes.values() {
        let Some(current_fab_idx) = node
            .attributes
            .get("0/62/5")
            .and_then(parse_bigint_aware_u64)
        else {
            continue;
        };
        let Some(fabrics_arr) = node
            .attributes
            .get("0/62/1")
            .and_then(serde_json::Value::as_array)
        else {
            continue;
        };

        for entry in fabrics_arr {
            let Some(obj) = entry.as_object() else {
                continue;
            };
            let entry_fab_idx = obj
                .get("254")
                .or_else(|| obj.get("fabricIndex"))
                .or_else(|| obj.get("fabric_index"))
                .and_then(parse_bigint_aware_u64);
            if entry_fab_idx == Some(current_fab_idx)
                && let Some(label) = obj
                    .get("5")
                    .or_else(|| obj.get("label"))
                    .and_then(serde_json::Value::as_str)
            {
                let trimmed = label.trim();
                if !trimmed.is_empty() {
                    if !counts.contains_key(trimmed) {
                        first_seen_order.push(trimmed.to_string());
                    }
                    *counts.entry(trimmed.to_string()).or_insert(0) += 1;
                }
            }
        }
    }

    let mut best: Option<(String, usize)> = None;
    for label in first_seen_order {
        let count = counts.get(&label).copied().unwrap_or(0);
        if best
            .as_ref()
            .is_none_or(|(_, best_count)| count > *best_count)
        {
            best = Some((label, count));
        }
    }
    best.map(|(label, _)| label)
}

/// Summary report returned after `LegacyDataLoader::migrate_if_needed`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LegacyMigrationReport {
    pub migrated: bool,
    pub server_id: String,
    pub compressed_fabric_id: Option<u64>,
    pub controller_node_id: Option<u64>,
    pub rotated_noc_key_id: Option<String>,
    pub loaded_from_main_file: bool,
    pub loaded_from_backup_file: bool,
    pub most_common_fabric_label: Option<String>,
    pub next_node_id: u64,
    pub imported_node_ids: Vec<u64>,
    pub nodes_requiring_reinterview: Vec<u64>,
    pub node_interview_versions: BTreeMap<u64, u32>,
    pub imported_endpoint_count: usize,
    pub imported_attribute_count: usize,
}

/// Injects migrated `ChipConfigData` credentials and `LegacyServerFile` nodes into `ControllerStore`
/// and `AttributeCache` (`ADR-0003`).
#[derive(Debug, Default, Clone, Copy)]
pub struct LegacyDataInjector;

impl LegacyDataInjector {
    /// python-matter-server's re-interview rule (`device_controller.py` of 8.1.2): a node is
    /// re-interviewed when its stored `interview_version` is not [`LEGACY_INTERVIEW_VERSION`]
    /// (`6`) or when it holds no attributes (`ADR-0003`).
    #[must_use]
    pub const fn requires_reinterview(interview_version: u32, has_attributes: bool) -> bool {
        interview_version != LEGACY_INTERVIEW_VERSION || !has_attributes
    }

    /// Return the deterministic sorted list of valid operational `node_id`s in `server_file` whose
    /// node file entries [`Self::requires_reinterview`] selects for re-interview (`ADR-0003`).
    #[must_use]
    pub fn nodes_requiring_reinterview(server_file: &LegacyServerFile) -> Vec<u64> {
        let mut nodes = Vec::new();
        for (node_key, node_data) in &server_file.nodes {
            let node_id = if node_data.node_id != 0 {
                node_data.node_id
            } else {
                node_key.parse::<u64>().unwrap_or(0)
            };
            if !is_valid_operational_node_id(node_id) {
                continue;
            }
            if Self::requires_reinterview(
                node_data.interview_version,
                !node_data.attributes.is_empty(),
            ) {
                nodes.push(node_id);
            }
        }
        nodes.sort_unstable();
        nodes.dedup();
        nodes
    }

    /// Return the map of valid operational `node_id` to migrated `interview_version` from `server_file`.
    #[must_use]
    pub fn node_interview_versions(server_file: &LegacyServerFile) -> BTreeMap<u64, u32> {
        let mut versions = BTreeMap::new();
        for (node_key, node_data) in &server_file.nodes {
            let node_id = if node_data.node_id != 0 {
                node_data.node_id
            } else {
                node_key.parse::<u64>().unwrap_or(0)
            };
            if !is_valid_operational_node_id(node_id) {
                continue;
            }
            versions.insert(node_id, node_data.interview_version);
        }
        versions
    }
    /// Rotate the Controller's ephemeral P-256 Operational Certificate (NOC) under the migrated
    /// RCAC/ICAC chain, seal all keys with `SecretSeal`, and persist `FabricMetadataRecord` to `store`.
    pub async fn inject_fabric_credentials(
        store: &dyn ControllerStore,
        seal: &dyn SecretSeal,
        fabric_cfg: &ResolvedChipFabricConfig,
    ) -> Result<(SelfManagedAuthority, FabricMetadataRecord, Noc), LegacyMigrationError> {
        let validity = CertValidity::default_operational();

        // Construct `Cac` from the migrated root secret key so `SelfManagedAuthority::from_metadata`
        // verifies `rcac_ref.verify_signed_by(&rcac_ref)` while preserving the exact RCAC public key
        // and `compressed_fabric_id`.
        let cac = Cac::from_secret_key(
            fabric_cfg.rcac_id,
            Some(fabric_cfg.fabric_id),
            fabric_cfg.root_ca_key.secret_key.clone(),
            validity.not_before,
            validity.not_after,
        )
        .map_err(|e| LegacyMigrationError::Certificate(e.to_string()))?;

        let fabric_id_nz = NonZeroU64::new(fabric_cfg.fabric_id).ok_or_else(|| {
            LegacyMigrationError::Certificate("fabric_id must be non-zero".to_string())
        })?;
        let controller_node_id_nz =
            NonZeroU64::new(fabric_cfg.controller_node_id).ok_or_else(|| {
                LegacyMigrationError::Certificate("controller_node_id must be non-zero".to_string())
            })?;
        let fab_idx_nz = NonZeroU8::new(fabric_cfg.fabric_index).ok_or_else(|| {
            LegacyMigrationError::Certificate("fabric_index must be non-zero".to_string())
        })?;

        let identity = FabricIdentity::try_from_rcac_pubkey(
            fabric_id_nz,
            cac.public_key(),
            controller_node_id_nz,
            fab_idx_nz,
            fabric_cfg.vendor_id,
            fabric_cfg.controller_cat_ids.clone(),
        )?;

        let (authority_mode, sealed_icac_key, icac_tlv) =
            if let (Some(icac_id), Some(ica_kp)) = (fabric_cfg.icac_id, &fabric_cfg.ica_key) {
                let signed_icac_tlv = CertBuilder::build(
                    &icac_id.to_be_bytes(),
                    MatterCertType::Icac {
                        icac_id,
                        fabric_id: Some(fabric_cfg.fabric_id),
                    },
                    Some(fabric_cfg.rcac_id),
                    None,
                    validity.not_before,
                    validity.not_after,
                    ica_kp.public_key.as_ref(),
                    cac.public_key(),
                    cac.secret_key(),
                )
                .map_err(|e| LegacyMigrationError::Certificate(e.to_string()))?;
                let sealed_key = seal.seal(AAD_FABRIC_ICAC, ica_kp.secret_key.as_bytes())?;
                (
                    AuthorityModeTag::SelfManagedWithIcac,
                    Some(sealed_key),
                    Some(signed_icac_tlv),
                )
            } else {
                (AuthorityModeTag::SelfManagedDirectRoot, None, None)
            };

        let cac_tlv_bytes = cac
            .to_tlv_bytes()
            .map_err(|e| LegacyMigrationError::Certificate(e.to_string()))?;
        let sealed_cac_tlv = Some(seal.seal(AAD_FABRIC_CAC, &cac_tlv_bytes)?);
        let sealed_ipk_epoch_key = seal.seal(AAD_FABRIC_IPK, &fabric_cfg.ipk_epoch_key)?;

        // Issue a temporary direct NOC first to construct `SelfManagedAuthority::from_metadata`,
        // then call `authority.issue_controller_noc` so 1-tier and 2-tier signing paths are used.
        let bootstrap_noc = cac
            .issue_controller_noc(
                &1u64.to_be_bytes(),
                fabric_cfg.controller_node_id,
                fabric_cfg.fabric_id,
                &fabric_cfg.controller_cat_ids,
                validity.not_before,
                validity.not_after,
            )
            .map_err(|e| LegacyMigrationError::Certificate(e.to_string()))?;
        let bootstrap_noc_bytes = bootstrap_noc
            .to_tlv_bytes()
            .map_err(|e| LegacyMigrationError::Certificate(e.to_string()))?;

        let initial_meta = FabricMetadataRecord {
            identity: identity.clone(),
            next_node_id: if fabric_cfg.controller_node_id == 1 {
                2
            } else {
                1
            },
            authority_mode,
            sealed_cac_tlv: sealed_cac_tlv.clone(),
            sealed_icac_key: sealed_icac_key.clone(),
            rcac_tlv: cac.rcac_tlv().to_vec(),
            icac_tlv: icac_tlv.clone(),
            sealed_controller_noc_tlv: seal.seal(AAD_FABRIC_NOC, &bootstrap_noc_bytes)?,
            sealed_ipk_epoch_key: sealed_ipk_epoch_key.clone(),
        };

        // For 2-tier, `bootstrap_noc` is signed by RCAC, so sign the final rotated Controller NOC
        // with the ICAC (or RCAC for 1-tier) and seal it into `FabricMetadataRecord`.
        let rotated_noc = if let (Some(icac_id), Some(ica_kp), Some(icac_bytes)) =
            (fabric_cfg.icac_id, &fabric_cfg.ica_key, &icac_tlv)
        {
            let (noc_sk, noc_pk) = rs_matter_controller::rs_matter::crypto::generate_p256_keypair()
                .map_err(|e| LegacyMigrationError::Certificate(e.to_string()))?;
            let noc_tlv = CertBuilder::build(
                &fabric_cfg.next_certificate_id.to_be_bytes(),
                MatterCertType::Noc {
                    node_id: fabric_cfg.controller_node_id,
                    fabric_id: fabric_cfg.fabric_id,
                    cat_ids: fabric_cfg.controller_cat_ids.clone(),
                },
                None,
                Some(icac_id),
                validity.not_before,
                validity.not_after,
                noc_pk.as_ref(),
                ica_kp.public_key.as_ref(),
                ica_kp.secret_key.as_ref(),
            )
            .map_err(|e| LegacyMigrationError::Certificate(e.to_string()))?;
            Noc::from_parts(noc_sk, noc_pk, noc_tlv, Some(icac_bytes.clone()))
        } else {
            drop(initial_meta);
            cac.issue_controller_noc(
                &fabric_cfg.next_certificate_id.to_be_bytes(),
                fabric_cfg.controller_node_id,
                fabric_cfg.fabric_id,
                &fabric_cfg.controller_cat_ids,
                validity.not_before,
                validity.not_after,
            )
            .map_err(|e| LegacyMigrationError::Certificate(e.to_string()))?
        };

        let rotated_noc_bytes = rotated_noc
            .to_tlv_bytes()
            .map_err(|e| LegacyMigrationError::Certificate(e.to_string()))?;
        let sealed_controller_noc_tlv = seal.seal(AAD_FABRIC_NOC, &rotated_noc_bytes)?;

        let final_meta = FabricMetadataRecord {
            identity,
            next_node_id: if fabric_cfg.controller_node_id == 1 {
                2
            } else {
                1
            },
            authority_mode,
            sealed_cac_tlv,
            sealed_icac_key,
            rcac_tlv: cac.rcac_tlv().to_vec(),
            icac_tlv,
            sealed_controller_noc_tlv,
            sealed_ipk_epoch_key,
        };

        let (authority, verified_meta, verified_noc) =
            SelfManagedAuthority::from_metadata(final_meta, seal)?;
        store.save_fabric_metadata(&verified_meta).await?;
        Ok((authority, verified_meta, verified_noc))
    }

    /// Import all nodes, endpoints, and cached attributes from `LegacyServerFile` into `store`
    /// and optional `attribute_cache`.
    pub async fn inject_node_data(
        store: &dyn ControllerStore,
        attribute_cache: Option<&AttributeCache>,
        server_file: &LegacyServerFile,
        fabric_index: u8,
        default_vendor_id: u16,
    ) -> Result<(Vec<u64>, usize, usize), LegacyMigrationError> {
        let mut imported_node_ids = Vec::new();
        let mut total_endpoints = 0usize;
        let mut total_attributes = 0usize;
        let registry = ClusterCodecRegistry::new();

        for (node_key, node_data) in &server_file.nodes {
            let node_id = if node_data.node_id != 0 {
                node_data.node_id
            } else {
                node_key.parse::<u64>().unwrap_or(0)
            };
            if !is_valid_operational_node_id(node_id) {
                continue;
            }

            let basic_info = extract_persisted_basic_info(&node_data.attributes, default_vendor_id);
            let user_label = node_data
                .attributes
                .get("0/40/5")
                .and_then(serde_json::Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let is_icd_lit = detect_lit_icd(&node_data.attributes);
            let commissioned_at = parse_iso_timestamp(&node_data.date_commissioned);
            let last_seen_at = Some(parse_iso_timestamp(&node_data.last_interview));

            let node_record = CommissionedNodeRecord {
                node_id,
                lifecycle_state: NodeLifecycleState::Operational,
                basic_info,
                noc_tlv: Vec::new(),
                icac_tlv: None,
                fabric_index: Some(fabric_index),
                assigned_cat_ids: Vec::new(),
                attestation_receipt: None,
                icd_registration: None,
                last_known_addresses: Vec::new(),
                mrp_parameters: None,
                tcp_supported: false,
                is_icd_lit,
                commissioned_at,
                last_seen_at,
                user_label,
            };
            store.upsert_node(&node_record).await?;
            if !node_data.attribute_subscriptions.is_empty() {
                let dropped = serde_json::Value::Array(node_data.attribute_subscriptions.clone());
                tracing::info!(
                    node_id,
                    attribute_subscriptions = %dropped,
                    "not migrating the attribute_subscriptions of a Legacy Data Store node: this server subscribes to every attribute of a Commissioned Node and serves attribute_subscriptions as []"
                );
            }

            let endpoints = extract_endpoint_descriptors(node_id, &node_data.attributes);
            for ep in &endpoints {
                store.upsert_endpoint(ep).await?;
                total_endpoints += 1;
            }

            let now = SystemTime::now();
            let mut cluster_seen = BTreeMap::new();
            for (path_str, json_val) in &node_data.attributes {
                let Some((endpoint_id, cluster_id, attr_id)) =
                    parse_concrete_attribute_path(path_str)
                else {
                    continue;
                };
                let owned_tlv = if is_legacy_attribute_error_marker(json_val) {
                    // python-matter-server's client reads an error marker as a present `None`, so
                    // cache `null` directly: the registry rejects `null` for non-nullable types.
                    let Ok(null_tlv) = OwnedTlv::from_tlv_value(&TlvValue::Null) else {
                        continue;
                    };
                    null_tlv
                } else {
                    let Some(owned_tlv) = convert_tag_based_json_to_owned_tlv(
                        &registry,
                        node_id,
                        endpoint_id,
                        cluster_id,
                        attr_id,
                        json_val,
                    ) else {
                        continue;
                    };
                    owned_tlv
                };

                cluster_seen.insert((endpoint_id, cluster_id), 1u32);
                let attr_rec = CachedAttributeRecord {
                    node_id,
                    endpoint_id,
                    cluster_id,
                    attr_id,
                    tlv_bytes: owned_tlv.into_bytes(),
                    data_version: 1,
                    updated_at: now,
                };
                store
                    .put_attribute(
                        &attr_rec,
                        AttributeCachePersistencePolicy::AllSubscribedAttributes,
                    )
                    .await?;
                total_attributes += 1;
            }

            for ((endpoint_id, cluster_id), data_version) in cluster_seen {
                store
                    .put_cluster_data_version(node_id, endpoint_id, cluster_id, data_version)
                    .await?;
            }

            if let Some(cache) = attribute_cache {
                cache.hydrate_node(node_id).await?;
            }

            imported_node_ids.push(node_id);
        }

        imported_node_ids.sort_unstable();
        Ok((imported_node_ids, total_endpoints, total_attributes))
    }
}

fn extract_persisted_basic_info(
    attributes: &BTreeMap<String, serde_json::Value>,
    default_vendor_id: u16,
) -> PersistedBasicInfo {
    let vendor_name = attributes
        .get("0/40/1")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("Unknown")
        .to_string();
    let vendor_id = attributes
        .get("0/40/2")
        .and_then(parse_bigint_aware_u64)
        .and_then(|v| u16::try_from(v).ok())
        .filter(|&v| v != 0)
        .unwrap_or(if default_vendor_id == 0 {
            0xFFF1
        } else {
            default_vendor_id
        });
    let product_name = attributes
        .get("0/40/3")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("Unknown")
        .to_string();
    let product_id = attributes
        .get("0/40/4")
        .and_then(parse_bigint_aware_u64)
        .and_then(|v| u16::try_from(v).ok())
        .filter(|&v| v != 0)
        .unwrap_or(1);
    let hardware_version = attributes
        .get("0/40/7")
        .and_then(parse_bigint_aware_u64)
        .and_then(|v| u16::try_from(v).ok())
        .unwrap_or(0);
    let software_version = attributes
        .get("0/40/9")
        .and_then(parse_bigint_aware_u64)
        .and_then(|v| u32::try_from(v).ok())
        .unwrap_or(1);
    let software_version_string = attributes
        .get("0/40/10")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("1.0")
        .to_string();
    let serial_number = attributes
        .get("0/40/15")
        .and_then(serde_json::Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    PersistedBasicInfo {
        vendor_id,
        product_id,
        vendor_name,
        product_name,
        serial_number,
        hardware_version,
        software_version,
        software_version_string,
    }
}

fn detect_lit_icd(attributes: &BTreeMap<String, serde_json::Value>) -> bool {
    let operating_mode = attributes.get("0/70/8").and_then(parse_bigint_aware_u64);
    let feature_map = attributes
        .get("0/70/65532")
        .and_then(parse_bigint_aware_u64)
        .unwrap_or(0);
    let spec_version = attributes
        .get("0/40/21")
        .and_then(parse_bigint_aware_u64)
        .unwrap_or(0);

    operating_mode == Some(1) && (feature_map & (1 << 2)) != 0 && spec_version >= 0x0104_0000
}

fn extract_endpoint_descriptors(
    node_id: u64,
    attributes: &BTreeMap<String, serde_json::Value>,
) -> Vec<EndpointDescriptorRecord> {
    let mut endpoints_by_id: BTreeMap<u16, EndpointDescriptorRecord> = BTreeMap::new();

    for (path_str, val) in attributes {
        let Some((ep_id, cluster_id, attr_id)) = parse_concrete_attribute_path(path_str) else {
            continue;
        };
        let ep_entry = endpoints_by_id
            .entry(ep_id)
            .or_insert_with(|| EndpointDescriptorRecord {
                node_id,
                endpoint_id: ep_id,
                device_types: Vec::new(),
                server_clusters: Vec::new(),
                client_clusters: Vec::new(),
                parts_list: Vec::new(),
                tag_list: Vec::new(),
            });

        if cluster_id == DESCRIPTOR_CLUSTER_ID {
            match attr_id {
                DESCRIPTOR_ATTR_DEVICE_TYPE_LIST => {
                    if let Some(arr) = val.as_array() {
                        for item in arr {
                            if let Some(obj) = item.as_object() {
                                let dt_id = obj
                                    .get("0")
                                    .or_else(|| obj.get("deviceType"))
                                    .or_else(|| obj.get("device_type_id"))
                                    .and_then(parse_bigint_aware_u64)
                                    .and_then(|v| u32::try_from(v).ok());
                                let rev = obj
                                    .get("1")
                                    .or_else(|| obj.get("revision"))
                                    .and_then(parse_bigint_aware_u64)
                                    .and_then(|v| u16::try_from(v).ok())
                                    .unwrap_or(1);
                                if let Some(device_type_id) = dt_id {
                                    ep_entry.device_types.push(DeviceTypeEntry {
                                        device_type_id,
                                        revision: rev,
                                    });
                                }
                            }
                        }
                    }
                }
                DESCRIPTOR_ATTR_SERVER_LIST => {
                    if let Some(arr) = val.as_array() {
                        for item in arr {
                            if let Some(cl) =
                                parse_bigint_aware_u64(item).and_then(|v| u32::try_from(v).ok())
                                && !ep_entry.server_clusters.contains(&cl)
                            {
                                ep_entry.server_clusters.push(cl);
                            }
                        }
                    }
                }
                DESCRIPTOR_ATTR_CLIENT_LIST => {
                    if let Some(arr) = val.as_array() {
                        for item in arr {
                            if let Some(cl) =
                                parse_bigint_aware_u64(item).and_then(|v| u32::try_from(v).ok())
                                && !ep_entry.client_clusters.contains(&cl)
                            {
                                ep_entry.client_clusters.push(cl);
                            }
                        }
                    }
                }
                DESCRIPTOR_ATTR_PARTS_LIST => {
                    if let Some(arr) = val.as_array() {
                        for item in arr {
                            if let Some(part) =
                                parse_bigint_aware_u64(item).and_then(|v| u16::try_from(v).ok())
                                && !ep_entry.parts_list.contains(&part)
                            {
                                ep_entry.parts_list.push(part);
                            }
                        }
                    }
                }
                4 => {
                    if let Some(arr) = val.as_array() {
                        for item in arr {
                            if let Some(obj) = item.as_object() {
                                let mfg_code = obj
                                    .get("0")
                                    .and_then(parse_bigint_aware_u64)
                                    .and_then(|v| u16::try_from(v).ok());
                                let namespace_id = obj
                                    .get("1")
                                    .and_then(parse_bigint_aware_u64)
                                    .and_then(|v| u8::try_from(v).ok())
                                    .unwrap_or(0);
                                let tag = obj
                                    .get("2")
                                    .and_then(parse_bigint_aware_u64)
                                    .and_then(|v| u8::try_from(v).ok())
                                    .unwrap_or(0);
                                let label = obj
                                    .get("3")
                                    .and_then(serde_json::Value::as_str)
                                    .map(str::to_string);
                                ep_entry.tag_list.push(SemanticTag {
                                    mfg_code,
                                    namespace_id,
                                    tag,
                                    label,
                                });
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }

    if endpoints_by_id.is_empty() {
        endpoints_by_id.insert(
            0,
            EndpointDescriptorRecord {
                node_id,
                endpoint_id: 0,
                device_types: vec![DeviceTypeEntry {
                    device_type_id: 0x0016,
                    revision: 2,
                }],
                server_clusters: vec![DESCRIPTOR_CLUSTER_ID, 0x0028],
                client_clusters: Vec::new(),
                parts_list: Vec::new(),
                tag_list: Vec::new(),
            },
        );
    }

    endpoints_by_id.into_values().collect()
}

fn parse_concrete_attribute_path(path: &str) -> Option<(u16, u32, u32)> {
    let mut parts = path.split('/');
    let ep = parts.next()?.parse::<u16>().ok()?;
    let cl = parts.next()?.parse::<u32>().ok()?;
    let at = parts.next()?.parse::<u32>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((ep, cl, at))
}

/// Return `true` for an error marker: python-matter-server 5.0.0 and later store a failed read as
/// `{"TLVValue": null, "Reason": "InteractionModelError: ..."}` (`ADR-0003`).
fn is_legacy_attribute_error_marker(val: &serde_json::Value) -> bool {
    let Some(obj) = val.as_object() else {
        return false;
    };
    obj.contains_key("TLVValue") || obj.contains_key("Reason")
}

/// Convert a tag-based JSON value from `<compressed_fabric_id>.json` into an [`OwnedTlv`].
///
/// Descriptor lists keep their dedicated conversion. An attribute that `registry` models is
/// converted by [`ClusterCodecRegistry::encode_attribute_json_to_tlv`], so its base64 octet strings
/// become bytes. If the registry rejects a list attribute, each element is converted on its own:
/// through the registry when it accepts the element, schema-less otherwise. Unmodeled attributes
/// and other rejected values keep the schema-less conversion: `codec::encode_json_schema_less` in
/// its `Migration` mode, which never rejects a value. `node_id` and `endpoint_id` only name the
/// value in rejection warnings.
pub fn convert_tag_based_json_to_owned_tlv(
    registry: &ClusterCodecRegistry,
    node_id: u64,
    endpoint_id: u16,
    cluster_id: u32,
    attr_id: u32,
    val: &serde_json::Value,
) -> Option<OwnedTlv> {
    if cluster_id == DESCRIPTOR_CLUSTER_ID {
        match attr_id {
            DESCRIPTOR_ATTR_PARTS_LIST => {
                if let Some(arr) = val.as_array() {
                    let parts: Vec<u16> = arr
                        .iter()
                        .filter_map(parse_bigint_aware_u64)
                        .filter_map(|v| u16::try_from(v).ok())
                        .collect();
                    if let Ok(tlv) = OwnedTlv::from_u16_list(&parts) {
                        return Some(tlv);
                    }
                }
            }
            DESCRIPTOR_ATTR_SERVER_LIST | DESCRIPTOR_ATTR_CLIENT_LIST => {
                if let Some(arr) = val.as_array() {
                    let list: Vec<u32> = arr
                        .iter()
                        .filter_map(parse_bigint_aware_u64)
                        .filter_map(|v| u32::try_from(v).ok())
                        .collect();
                    if let Ok(tlv) = OwnedTlv::from_u32_list(&list) {
                        return Some(tlv);
                    }
                }
            }
            _ => {}
        }
    }

    if let Some(attr_def) = registry.attribute(cluster_id, attr_id) {
        match registry.encode_attribute_json_to_tlv(cluster_id, attr_id, val) {
            Ok(tlv) => return Some(tlv),
            Err(err) => {
                let attribute_path = format!("{endpoint_id}/{cluster_id}/{attr_id}");
                if let Some(elements) = val.as_array()
                    && matches!(
                        attr_def.field_type.non_null_type(),
                        ClusterFieldType::Array(_)
                    )
                {
                    return convert_list_per_element(
                        registry,
                        node_id,
                        &attribute_path,
                        cluster_id,
                        attr_id,
                        elements,
                    );
                }
                tracing::warn!(
                    node_id,
                    attribute_path = %attribute_path,
                    error = %err,
                    "Cluster Codec Registry rejected a migrated attribute value; keeping the schema-less conversion"
                );
            }
        }
    }

    let tlv_val =
        crate::codec::encode_json_schema_less(val, crate::codec::SchemaLessMode::Migration).ok()?;
    OwnedTlv::from_tlv_value(&tlv_val).ok()
}

/// Convert the elements of a list attribute that `registry` rejected as a whole, in order: each
/// through the registry when it accepts the element, schema-less otherwise. Logs each rejected
/// element once.
fn convert_list_per_element(
    registry: &ClusterCodecRegistry,
    node_id: u64,
    attribute_path: &str,
    cluster_id: u32,
    attr_id: u32,
    elements: &[serde_json::Value],
) -> Option<OwnedTlv> {
    let mut items = Vec::with_capacity(elements.len());
    for (element_index, element) in elements.iter().enumerate() {
        let item = match encode_list_element_with_registry(registry, cluster_id, attr_id, element) {
            Ok(item) => item,
            Err(err) => {
                tracing::warn!(
                    node_id,
                    attribute_path = %attribute_path,
                    element_index,
                    error = %err,
                    "Cluster Codec Registry rejected an element of a migrated list attribute; keeping the schema-less conversion for that element"
                );
                crate::codec::encode_json_schema_less(
                    element,
                    crate::codec::SchemaLessMode::Migration,
                )
                .ok()?
            }
        };
        items.push((None, item));
    }
    OwnedTlv::from_tlv_value(&TlvValue::List(items)).ok()
}

/// Encode one element of a list attribute with `registry`, which encodes only whole attribute
/// values: encode a one-element list and take its item.
fn encode_list_element_with_registry(
    registry: &ClusterCodecRegistry,
    cluster_id: u32,
    attr_id: u32,
    element: &serde_json::Value,
) -> Result<TlvValue, CodecError> {
    let one_element_list = serde_json::Value::Array(vec![element.clone()]);
    let tlv = registry.encode_attribute_json_to_tlv(cluster_id, attr_id, &one_element_list)?;
    let decoded = tlv
        .decode_tlv_value()
        .map_err(|err| CodecError::TlvDecode(err.to_string()))?;
    if let TlvValue::List(items) = decoded
        && let Ok([(_, item)]) = <[(Option<u8>, TlvValue); 1]>::try_from(items)
    {
        return Ok(item);
    }
    Err(CodecError::TlvDecode(
        "the registry did not encode a one-element list".to_string(),
    ))
}

fn parse_iso_timestamp(iso: &str) -> SystemTime {
    // Parse a "YYYY-MM-DDTHH:MM:SS" prefix and an optional ".<digits>" fraction, kept to the
    // nanosecond (python-matter-server writes microseconds, `ADR-0003`), as UTC; fall back to
    // 2024-01-01T00:00:00Z.
    let bytes = iso.trim().as_bytes();
    if bytes.len() >= 19
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && (bytes[10] == b'T' || bytes[10] == b' ')
        && bytes[13] == b':'
        && bytes[16] == b':'
    {
        let year = std::str::from_utf8(&bytes[0..4])
            .ok()
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(2024);
        let month = std::str::from_utf8(&bytes[5..7])
            .ok()
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(1)
            .clamp(1, 12);
        let day = std::str::from_utf8(&bytes[8..10])
            .ok()
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(1)
            .clamp(1, 31);
        let hour = std::str::from_utf8(&bytes[11..13])
            .ok()
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0)
            .clamp(0, 23);
        let minute = std::str::from_utf8(&bytes[14..16])
            .ok()
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0)
            .clamp(0, 59);
        let second = std::str::from_utf8(&bytes[17..19])
            .ok()
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0)
            .clamp(0, 59);

        let days_since_epoch = days_from_civil(year, month, day);
        let total_secs = days_since_epoch
            .saturating_mul(86_400)
            .saturating_add(hour * 3_600)
            .saturating_add(minute * 60)
            .saturating_add(second);
        let mut nanos = 0u32;
        if bytes.get(19) == Some(&b'.') {
            let mut place = 100_000_000u32;
            for &digit in bytes
                .iter()
                .skip(20)
                .take_while(|b| b.is_ascii_digit())
                .take(9)
            {
                nanos += u32::from(digit - b'0') * place;
                place /= 10;
            }
        }
        return UNIX_EPOCH + Duration::new(total_secs, nanos);
    }
    UNIX_EPOCH + Duration::from_secs(1_704_067_200)
}

fn days_from_civil(year: u64, month: u64, day: u64) -> u64 {
    let y = if month <= 2 {
        year.saturating_sub(1)
    } else {
        year
    };
    let era = y / 400;
    let yoe = y - era * 400;
    let mp = if month > 2 { month - 3 } else { month + 9 };
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    (era * 146_097 + doe).saturating_sub(719_468)
}

/// First-start Legacy Data Store migration loader (`chip.json`, `<compressed_fabric_id>.json`,
/// `<compressed_fabric_id>.json.backup`, and `<server_id>.json`, `ADR-0003`).
#[derive(Debug, Clone)]
pub struct LegacyDataLoader {
    storage_path: PathBuf,
    vendor_id: u16,
    fabric_id: u64,
}

impl LegacyDataLoader {
    /// Create a new `LegacyDataLoader` targeting `storage_path` and `(vendor_id, fabric_id)`.
    #[must_use]
    pub fn new(storage_path: impl AsRef<Path>, vendor_id: u16, fabric_id: u64) -> Self {
        Self {
            storage_path: storage_path.as_ref().to_path_buf(),
            vendor_id,
            fabric_id,
        }
    }

    /// Return the configured `storage_path`.
    #[must_use]
    pub fn storage_path(&self) -> &Path {
        &self.storage_path
    }

    /// Return `true` if `storage_path` contains legacy Python Matter Server (`chip.json`)
    /// or `matterjs-server` (`<server_id>.json` / `server.json`) migration files.
    #[must_use]
    pub fn has_legacy_files(&self) -> bool {
        if self.storage_path.join("chip.json").is_file()
            || self.storage_path.join("server.json").is_file()
        {
            return true;
        }
        let server_id = ServerIdResolver::compute_server_id(self.fabric_id, self.vendor_id);
        self.storage_path
            .join(format!("{server_id}.json"))
            .is_file()
    }

    /// Parse `chip.json` in `storage_path` if present.
    pub fn load_chip_config(&self) -> Result<Option<ChipConfigData>, LegacyMigrationError> {
        let chip_path = self.storage_path.join("chip.json");
        if !chip_path.is_file() {
            return Ok(None);
        }
        ChipConfigData::load(&chip_path).map(Some)
    }

    /// Load `<storage_path>/<compressed_fabric_id>.json`, falling back to
    /// `<storage_path>/<compressed_fabric_id>.json.backup` if the main file is missing or corrupt.
    /// Returns `(server_file, loaded_from_main_file)`.
    pub fn load_server_file_by_compressed_fabric_id(
        &self,
        compressed_fabric_id: u64,
    ) -> Result<Option<(LegacyServerFile, bool)>, LegacyMigrationError> {
        let main_path = self
            .storage_path
            .join(format!("{compressed_fabric_id}.json"));
        let backup_path = self
            .storage_path
            .join(format!("{compressed_fabric_id}.json.backup"));

        let mut main_err: Option<LegacyMigrationError> = None;
        if main_path.is_file() {
            match Self::parse_server_file(&main_path) {
                Ok(file) => return Ok(Some((file, true))),
                Err(err) => {
                    tracing::warn!(
                        path = %main_path.display(),
                        error = %err,
                        "failed to parse main legacy server file; attempting .backup fallback"
                    );
                    main_err = Some(err);
                }
            }
        }

        if backup_path.is_file() {
            let file = Self::parse_server_file(&backup_path)?;
            return Ok(Some((file, false)));
        }

        if let Some(err) = main_err {
            return Err(err);
        }

        Ok(None)
    }

    /// Alias for [`Self::load_server_file_by_compressed_fabric_id`].
    pub fn load_server_file_with_backup(
        &self,
        compressed_fabric_id: u64,
    ) -> Result<Option<(LegacyServerFile, bool)>, LegacyMigrationError> {
        self.load_server_file_by_compressed_fabric_id(compressed_fabric_id)
    }

    /// Load `<storage_path>/<server_id>.json` when migrating from a `matterjs-server` layout.
    pub fn load_server_id_file(
        &self,
        server_id: &str,
    ) -> Result<Option<LegacyServerFile>, LegacyMigrationError> {
        let candidate = self.storage_path.join(format!("{server_id}.json"));
        if candidate.is_file() {
            return Self::parse_server_file(&candidate).map(Some);
        }
        let default_candidate = self.storage_path.join("server.json");
        if default_candidate.is_file() {
            return Self::parse_server_file(&default_candidate).map(Some);
        }
        Ok(None)
    }

    fn parse_server_file(path: &Path) -> Result<LegacyServerFile, LegacyMigrationError> {
        let raw = fs::read_to_string(path).map_err(|e| LegacyMigrationError::Io(e.to_string()))?;
        let normalized = preprocess_bigint_json(&raw);
        serde_json::from_str::<LegacyServerFile>(&normalized).map_err(|e| {
            LegacyMigrationError::Codec(format!(
                "failed to parse legacy server file `{}`: {e}",
                path.display()
            ))
        })
    }

    /// Run first-start migration into `store`, `config_storage`, and optional `attribute_cache`
    /// when `store.load_fabric_metadata().await?` is `None`.
    pub async fn migrate_if_needed(
        &self,
        store: &dyn ControllerStore,
        seal: &dyn SecretSeal,
        config_storage: &ConfigStorage,
        attribute_cache: Option<&AttributeCache>,
    ) -> Result<LegacyMigrationReport, LegacyMigrationError> {
        let server_id =
            ServerIdResolver::resolve(&self.storage_path, self.fabric_id, self.vendor_id, None)?;

        if store.load_fabric_metadata().await?.is_some() {
            return Ok(LegacyMigrationReport {
                migrated: false,
                server_id,
                next_node_id: config_storage.next_node_id(),
                ..LegacyMigrationReport::default()
            });
        }

        if let Some(chip_config) = self.load_chip_config()? {
            let (_ordinal, fabric_cfg) =
                chip_config.select_fabric(self.vendor_id, self.fabric_id)?;

            let (authority, mut meta, _noc) =
                LegacyDataInjector::inject_fabric_credentials(store, seal, &fabric_cfg).await?;
            let auth_snap = authority.snapshot()?;

            let mut loaded_from_main = false;
            let mut loaded_from_backup = false;
            let server_file_opt = match self
                .load_server_file_by_compressed_fabric_id(fabric_cfg.compressed_fabric_id)?
            {
                Some((file, from_main)) => {
                    loaded_from_main = from_main;
                    loaded_from_backup = !from_main;
                    Some(file)
                }
                None => self.load_server_id_file(&server_id)?,
            };

            let mut most_common_label = None;
            let mut imported_node_ids = Vec::new();
            let mut nodes_requiring_reinterview = Vec::new();
            let mut node_interview_versions = BTreeMap::new();
            let mut imported_endpoint_count = 0usize;
            let mut imported_attribute_count = 0usize;

            if let Some(ref server_file) = server_file_opt {
                most_common_label = extract_most_common_fabric_label(server_file);
                if let Some(ref label) = most_common_label {
                    config_storage.set_migrated_fabric_label_if_default(label)?;
                }

                if server_file.last_node_id > 0 {
                    let target_next = server_file
                        .last_node_id
                        .saturating_add(10)
                        .min(MAX_OPERATIONAL_NODE_ID);
                    let updated_next = config_storage.advance_next_node_id(target_next)?;
                    if updated_next > meta.next_node_id {
                        meta.next_node_id = updated_next;
                        store.save_fabric_metadata(&meta).await?;
                    }
                }

                nodes_requiring_reinterview =
                    LegacyDataInjector::nodes_requiring_reinterview(server_file);
                node_interview_versions = LegacyDataInjector::node_interview_versions(server_file);

                let (nodes, eps, attrs) = LegacyDataInjector::inject_node_data(
                    store,
                    attribute_cache,
                    server_file,
                    fabric_cfg.fabric_index,
                    self.vendor_id,
                )
                .await?;
                imported_node_ids = nodes;
                imported_endpoint_count = eps;
                imported_attribute_count = attrs;
            }

            return Ok(LegacyMigrationReport {
                migrated: true,
                server_id,
                compressed_fabric_id: Some(fabric_cfg.compressed_fabric_id),
                controller_node_id: Some(fabric_cfg.controller_node_id),
                rotated_noc_key_id: Some(auth_snap.current_noc_key_id),
                loaded_from_main_file: loaded_from_main,
                loaded_from_backup_file: loaded_from_backup,
                most_common_fabric_label: most_common_label,
                next_node_id: config_storage.next_node_id(),
                imported_node_ids,
                nodes_requiring_reinterview,
                node_interview_versions,
                imported_endpoint_count,
                imported_attribute_count,
            });
        }

        // Check if a standalone `<server_id>.json` (`matterjs-server` export) exists without `chip.json`
        if let Some(server_file) = self.load_server_id_file(&server_id)? {
            let most_common_label = extract_most_common_fabric_label(&server_file);
            if let Some(ref label) = most_common_label {
                config_storage.set_migrated_fabric_label_if_default(label)?;
            }
            if server_file.last_node_id > 0 {
                let target_next = server_file
                    .last_node_id
                    .saturating_add(10)
                    .min(MAX_OPERATIONAL_NODE_ID);
                config_storage.advance_next_node_id(target_next)?;
            }
            let nodes_requiring_reinterview =
                LegacyDataInjector::nodes_requiring_reinterview(&server_file);
            let node_interview_versions = LegacyDataInjector::node_interview_versions(&server_file);
            let (imported_node_ids, imported_endpoint_count, imported_attribute_count) =
                LegacyDataInjector::inject_node_data(
                    store,
                    attribute_cache,
                    &server_file,
                    1,
                    self.vendor_id,
                )
                .await?;

            return Ok(LegacyMigrationReport {
                migrated: true,
                server_id,
                compressed_fabric_id: None,
                controller_node_id: None,
                rotated_noc_key_id: None,
                loaded_from_main_file: true,
                loaded_from_backup_file: false,
                most_common_fabric_label: most_common_label,
                next_node_id: config_storage.next_node_id(),
                imported_node_ids,
                nodes_requiring_reinterview,
                node_interview_versions,
                imported_endpoint_count,
                imported_attribute_count,
            });
        }

        Ok(LegacyMigrationReport {
            migrated: false,
            server_id,
            next_node_id: config_storage.next_node_id(),
            ..LegacyMigrationReport::default()
        })
    }
}

fn preprocess_bigint_json(raw: &str) -> String {
    // Strip `\uE000<hex>:` markers if pre-wrapped by matterjs-server json-utils
    if !raw.contains("\\uE000") && !raw.contains("\\ue000") && !raw.contains('\u{e000}') {
        return raw.to_string();
    }
    raw.replace("\\uE000", "\u{e000}")
        .replace("\\ue000", "\u{e000}")
}

// ============================================================================
// LegacyDataWriter (30-Second Debounced Write-Back & Backup Rotation)
// ============================================================================

/// Whether a node file entry stored at `interview_version` holds its attributes in the data format
/// of python-matter-server's data model version 6: raw TLV values, which 5.0.0 introduced at
/// version 5. Its bumps to 6 (5.1.0) and 7 (5.4.0) changed only the API, and versions 1 to 4 hold
/// older formats that python-matter-server must re-interview (`ADR-0003`).
const fn holds_raw_tlv_attribute_values(interview_version: u32) -> bool {
    matches!(interview_version, 5..=7)
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum LegacyWriteTask {
    Add {
        node_id: u64,
        date_commissioned: String,
    },
    Remove {
        node_id: u64,
    },
    Interviewed {
        node_id: u64,
        last_interview: String,
    },
}

#[derive(Debug)]
struct LegacyWriterState {
    pending_tasks: Vec<LegacyWriteTask>,
    timer_active: bool,
    loaded_from_main_file: bool,
    flush_count: u64,
}

/// Synchronizes node additions, removals, and interviews back to
/// `<storage_path>/<compressed_fabric_id>.json` with a 30-second non-resetting debounce timer,
/// shutdown `flush()`, and `.backup` rotation (`ADR-0003`).
#[derive(Clone)]
pub struct LegacyDataWriter {
    storage_path: PathBuf,
    compressed_fabric_id: u64,
    debounce_delay: Duration,
    state: Arc<Mutex<LegacyWriterState>>,
    flush_notify: Arc<Notify>,
    active_timer: Arc<Mutex<Option<JoinHandle<()>>>>,
}

impl std::fmt::Debug for LegacyDataWriter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        f.debug_struct("LegacyDataWriter")
            .field("storage_path", &self.storage_path)
            .field("compressed_fabric_id", &self.compressed_fabric_id)
            .field("debounce_delay", &self.debounce_delay)
            .field("pending_tasks", &guard.pending_tasks.len())
            .field("loaded_from_main_file", &guard.loaded_from_main_file)
            .field("flush_count", &guard.flush_count)
            .finish()
    }
}

impl LegacyDataWriter {
    /// Create a new `LegacyDataWriter` for `<storage_path>/<compressed_fabric_id>.json`.
    #[must_use]
    pub fn new(
        storage_path: impl AsRef<Path>,
        compressed_fabric_id: u64,
        loaded_from_main_file: bool,
    ) -> Self {
        Self {
            storage_path: storage_path.as_ref().to_path_buf(),
            compressed_fabric_id,
            debounce_delay: DEFAULT_DEBOUNCE_DELAY,
            state: Arc::new(Mutex::new(LegacyWriterState {
                pending_tasks: Vec::new(),
                timer_active: false,
                loaded_from_main_file,
                flush_count: 0,
            })),
            flush_notify: Arc::new(Notify::new()),
            active_timer: Arc::new(Mutex::new(None)),
        }
    }

    /// Override the debounce delay (default `DEFAULT_DEBOUNCE_DELAY = 30s`).
    #[must_use]
    pub fn with_debounce_delay(mut self, delay: Duration) -> Self {
        self.debounce_delay = delay;
        self
    }

    /// Return the path to `<storage_path>/<compressed_fabric_id>.json`.
    #[must_use]
    pub fn main_file_path(&self) -> PathBuf {
        self.storage_path
            .join(format!("{}.json", self.compressed_fabric_id))
    }

    /// Return the path to `<storage_path>/<compressed_fabric_id>.json.backup`.
    #[must_use]
    pub fn backup_file_path(&self) -> PathBuf {
        self.storage_path
            .join(format!("{}.json.backup", self.compressed_fabric_id))
    }

    /// Return the number of pending tasks currently queued.
    #[must_use]
    pub fn pending_task_count(&self) -> usize {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pending_tasks
            .len()
    }

    /// Return the total number of completed write-back flushes.
    #[must_use]
    pub fn flush_count(&self) -> u64 {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .flush_count
    }

    /// Queue a commissioned node addition and arm the non-resetting debounce timer if not already running.
    pub fn queue_addition(&self, node_id: u64, date_commissioned: impl Into<String>) {
        self.enqueue_task(LegacyWriteTask::Add {
            node_id,
            date_commissioned: date_commissioned.into(),
        });
    }

    /// Queue a node removal and arm the non-resetting debounce timer if not already running.
    pub fn queue_removal(&self, node_id: u64) {
        self.enqueue_task(LegacyWriteTask::Remove { node_id });
    }

    /// Queue a completed interview of `node_id` at `last_interview` and arm the non-resetting
    /// debounce timer if not already running. The write records it as python-matter-server does at
    /// interview, as `interview_version` 6 and `last_interview`, in a node file entry stored at
    /// version 5, 6, or 7, and leaves any other entry unchanged (`ADR-0003`).
    pub fn queue_interview(&self, node_id: u64, last_interview: impl Into<String>) {
        self.enqueue_task(LegacyWriteTask::Interviewed {
            node_id,
            last_interview: last_interview.into(),
        });
    }

    fn enqueue_task(&self, task: LegacyWriteTask) {
        let runtime_handle = tokio::runtime::Handle::try_current().ok();
        let handle = {
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            guard.pending_tasks.push(task);
            if guard.timer_active {
                None
            } else if let Some(handle) = runtime_handle {
                guard.timer_active = true;
                Some(handle)
            } else {
                None
            }
        };

        if let Some(handle) = handle {
            let writer = self.clone();
            let delay = self.debounce_delay;
            let join = handle.spawn(async move {
                tokio::time::sleep(delay).await;
                if let Err(err) = writer.apply_pending_tasks() {
                    tracing::warn!(
                        compressed_fabric_id = writer.compressed_fabric_id,
                        error = %err,
                        "failed to flush legacy server file in background debounce task"
                    );
                }
            });
            let mut timer_guard = self.active_timer.lock().unwrap_or_else(|e| e.into_inner());
            *timer_guard = Some(join);
        }
    }

    /// Immediately cancel any active debounce timer and flush all queued node additions, removals,
    /// and interviews to disk.
    pub async fn flush(&self) -> Result<(), LegacyMigrationError> {
        self.flush_now()
    }

    /// Synchronously cancel any active debounce timer and flush all queued node additions,
    /// removals, and interviews to disk.
    pub fn flush_now(&self) -> Result<(), LegacyMigrationError> {
        let prev_handle = {
            let mut timer_guard = self.active_timer.lock().unwrap_or_else(|e| e.into_inner());
            timer_guard.take()
        };
        if let Some(handle) = prev_handle {
            handle.abort();
        }
        self.apply_pending_tasks()
    }

    fn apply_pending_tasks(&self) -> Result<(), LegacyMigrationError> {
        let (tasks, loaded_from_main) = {
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            guard.timer_active = false;
            if guard.pending_tasks.is_empty() {
                return Ok(());
            }
            let drained = std::mem::take(&mut guard.pending_tasks);
            (drained, guard.loaded_from_main_file)
        };

        if let Err(err) = self.write_tasks_to_disk(&tasks, loaded_from_main) {
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let mut restored = tasks;
            restored.append(&mut guard.pending_tasks);
            guard.pending_tasks = restored;
            return Err(err);
        }

        {
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            guard.flush_count = guard.flush_count.saturating_add(1);
        }
        self.flush_notify.notify_waiters();
        Ok(())
    }

    fn write_tasks_to_disk(
        &self,
        tasks: &[LegacyWriteTask],
        loaded_from_main: bool,
    ) -> Result<(), LegacyMigrationError> {
        let main_path = self.main_file_path();
        let backup_path = self.backup_file_path();

        if fs::metadata(&main_path).is_ok_and(|m| m.is_dir()) {
            return Err(LegacyMigrationError::Io(format!(
                "legacy server file path `{}` is a directory",
                main_path.display()
            )));
        }
        if fs::metadata(&backup_path).is_ok_and(|m| m.is_dir()) {
            return Err(LegacyMigrationError::Io(format!(
                "legacy backup server file path `{}` is a directory",
                backup_path.display()
            )));
        }

        let loader = LegacyDataLoader::new(&self.storage_path, 0xFFF1, 1);
        let mut server_file =
            match loader.load_server_file_with_backup(self.compressed_fabric_id)? {
                Some((existing, _)) => existing,
                None => LegacyServerFile::default(),
            };

        // An addition or a removal always writes; an interview writes only when it changes an
        // entry, so a batch of interviews that changes none neither creates the node file nor
        // rotates it.
        let mut changed = tasks
            .iter()
            .any(|task| !matches!(task, LegacyWriteTask::Interviewed { .. }));
        for task in tasks {
            match task {
                LegacyWriteTask::Add {
                    node_id,
                    date_commissioned,
                } => {
                    let key = node_id.to_string();
                    server_file.nodes.insert(
                        key,
                        LegacyNodeData {
                            node_id: *node_id,
                            date_commissioned: date_commissioned.clone(),
                            last_interview: date_commissioned.clone(),
                            interview_version: LEGACY_INTERVIEW_VERSION,
                            available: false,
                            is_aggregator_node: false,
                            attributes: BTreeMap::new(),
                            attribute_subscriptions: Vec::new(),
                        },
                    );
                    if *node_id > server_file.last_node_id {
                        server_file.last_node_id = *node_id;
                    }
                }
                LegacyWriteTask::Remove { node_id } => {
                    let key = node_id.to_string();
                    server_file.nodes.remove(&key);
                }
                LegacyWriteTask::Interviewed {
                    node_id,
                    last_interview,
                } => {
                    if let Some(entry) = server_file.nodes.get_mut(&node_id.to_string())
                        && holds_raw_tlv_attribute_values(entry.interview_version)
                    {
                        entry.interview_version = LEGACY_INTERVIEW_VERSION;
                        entry.last_interview.clone_from(last_interview);
                        changed = true;
                    }
                }
            }
        }
        if !changed {
            return Ok(());
        }

        if let Some(parent) = main_path.parent() {
            fs::create_dir_all(parent).map_err(|e| LegacyMigrationError::Io(e.to_string()))?;
        }

        let payload = serde_json::to_vec_pretty(&server_file)
            .map_err(|e| LegacyMigrationError::Codec(e.to_string()))?;
        let tmp_path = main_path.with_file_name(format!(".{}.json.tmp", self.compressed_fabric_id));
        let mut file =
            fs::File::create(&tmp_path).map_err(|e| LegacyMigrationError::Io(e.to_string()))?;
        file.write_all(&payload)
            .map_err(|e| LegacyMigrationError::Io(e.to_string()))?;
        file.sync_all()
            .map_err(|e| LegacyMigrationError::Io(e.to_string()))?;
        drop(file);

        // Rotate `<compressed_fabric_id>.json` -> `<compressed_fabric_id>.json.backup` only when
        // the initial load succeeded from the main `.json` file (`loaded_from_main_file == true`).
        if loaded_from_main && main_path.is_file() {
            if backup_path.exists() {
                fs::remove_file(&backup_path).ok();
            }
            fs::rename(&main_path, &backup_path)
                .map_err(|e| LegacyMigrationError::Io(e.to_string()))?;
        }

        fs::rename(&tmp_path, &main_path).map_err(|e| LegacyMigrationError::Io(e.to_string()))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_data_writer_queue_outside_runtime_does_not_wedge_timer_active() {
        let writer = LegacyDataWriter::new("unused-legacy-writer-path", 0x1234, false)
            .with_debounce_delay(Duration::from_secs(3600));

        writer.queue_addition(1, "2026-11-09T00:00:00Z");
        writer.queue_removal(1);
        assert_eq!(writer.pending_task_count(), 2);
        assert!(
            !writer
                .state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .timer_active
        );

        let rt_res = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build();
        assert!(rt_res.is_ok());
        if let Ok(rt) = rt_res {
            rt.block_on(async {
                writer.queue_addition(2, "2026-11-09T00:00:01Z");
                assert_eq!(writer.pending_task_count(), 3);
                assert!(
                    writer
                        .state
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .timer_active
                );
                let timer_handle = writer
                    .active_timer
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .take();
                assert!(timer_handle.is_some());
                if let Some(handle) = timer_handle {
                    handle.abort();
                }
            });
        }
    }
}
