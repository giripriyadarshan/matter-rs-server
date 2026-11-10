//! Startup revocation sets, PAA certificates, and local OTA image directory loaders (`ADR-0003`).

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};

use rs_matter_controller::controller::MatterController;
use rs_matter_controller::dcl::{DEFAULT_PAA_CACHE_TTL, parse_colon_skid};
use rs_matter_controller::error::{ControllerError, DclError, OtaError, StorageError};
use rs_matter_controller::ota::OtaManager;
use rs_matter_controller::rs_matter::attest::X509DaaCert;
use rs_matter_controller::rs_matter::crypto::{
    CanonPkcPublicKeyRef, PKC_PUBKEY_LEN, compute_key_identifier,
};
use rs_matter_controller::rs_matter::ota::{OtaDigestType, OtaImageHeader};
use rs_matter_controller::store::{
    BoxFuture, ControllerStore, DclNetKind, DclRevocationRecord, FsOtaBlobStore,
    MemoryControllerStore, MemoryOtaBlobStore, OtaBlobStore, OtaImageMetadataRecord,
    OtaImageSource, PaaCertCacheRecord, compute_ota_digest,
};

const DEFAULT_SYNTHETIC_CRL_SIGNER_PEM: &str = "-----BEGIN CERTIFICATE-----\nTUFUVEVSLVJFVk9DQVRJT04tU0VULVNJR05FUg==\n-----END CERTIFICATE-----\n";

/// Typed errors returned by startup directory loaders (`load_revocation_sets_dir`,
/// `import_certificates_dir`, and `import_ota_provider_dir`).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum StartupLoaderError {
    #[error("startup loader I/O error: {0}")]
    Io(String),

    #[error("startup loader storage error: {0}")]
    Storage(#[from] StorageError),

    #[error("startup loader DCL error: {0}")]
    Dcl(#[from] DclError),

    #[error("startup loader OTA error: {0}")]
    Ota(#[from] OtaError),

    #[error("startup loader controller error: {0}")]
    Controller(#[from] ControllerError),

    #[error("invalid PAA certificate in `{file}`: {reason}")]
    InvalidCertificate { file: String, reason: String },

    #[error("invalid revocation set in `{file}`: {reason}")]
    InvalidRevocationSet { file: String, reason: String },
}

/// Summary report returned by `load_revocation_sets_dir`.
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RevocationLoadReport {
    pub loaded_files: Vec<PathBuf>,
    pub skipped_invalid_files: Vec<PathBuf>,
    pub imported_revocation_records: usize,
}

/// Summary report returned by `import_certificates_dir`.
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CertificateImportReport {
    pub imported_files: Vec<PathBuf>,
    pub skipped_invalid_files: Vec<PathBuf>,
    pub imported_cert_count: usize,
    pub upgraded_to_prod_count: usize,
    pub preserved_prod_count: usize,
}

/// Summary report returned by `import_ota_provider_dir`.
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OtaImportReport {
    pub enabled: bool,
    pub imported_files: Vec<PathBuf>,
    pub skipped_invalid_files: Vec<PathBuf>,
    pub imported_records: Vec<OtaImageMetadataRecord>,
}

// ============================================================================
// 1. Revocation Sets Directory Loader (--revocation-sets-dir)
// ============================================================================

/// Load all sorted `*.json` revocation set files from `dir` into `store` (`DclRevocationRecord`),
/// following symlinks via `fs::metadata` and keeping all `*.json` files on disk (`ADR-0003`).
pub async fn load_revocation_sets_dir(
    dir: impl AsRef<Path>,
    store: &dyn ControllerStore,
) -> Result<RevocationLoadReport, StartupLoaderError> {
    let dir_path = dir.as_ref();
    if !dir_path.exists() {
        return Ok(RevocationLoadReport::default());
    }

    let mut entries = collect_sorted_dir_entries(dir_path)?;
    entries.retain(|path| {
        path.file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|name| name.to_ascii_lowercase().ends_with(".json"))
    });

    let mut report = RevocationLoadReport::default();

    for path in entries {
        let Ok(meta) = fs::metadata(&path) else {
            report.skipped_invalid_files.push(path);
            continue;
        };
        if !meta.is_file() {
            continue;
        }

        match parse_revocation_file(&path) {
            Ok(records) if !records.is_empty() => {
                let mut file_ok = true;
                for rec in &records {
                    if let Err(err) = rec.validate() {
                        tracing::warn!(
                            path = %path.display(),
                            error = %err,
                            "skipping revocation set file due to record validation failure"
                        );
                        file_ok = false;
                        break;
                    }
                }
                if file_ok {
                    for rec in &records {
                        store.upsert_dcl_revocation(rec).await?;
                        report.imported_revocation_records += 1;
                    }
                    report.loaded_files.push(path);
                } else {
                    report.skipped_invalid_files.push(path);
                }
            }
            Ok(_) => {
                report.skipped_invalid_files.push(path);
            }
            Err(err) => {
                tracing::warn!(
                    path = %path.display(),
                    error = %err,
                    "skipping invalid revocation set JSON file"
                );
                report.skipped_invalid_files.push(path);
            }
        }
    }

    Ok(report)
}

/// Controller-scoped convenience wrapper for [`load_revocation_sets_dir`].
pub async fn load_revocation_sets(
    controller: &MatterController,
    dir: impl AsRef<Path>,
) -> Result<RevocationLoadReport, StartupLoaderError> {
    load_revocation_sets_dir(dir, &**controller.store()).await
}

fn parse_revocation_file(path: &Path) -> Result<Vec<DclRevocationRecord>, StartupLoaderError> {
    let file_name = path.display().to_string();
    let content =
        fs::read_to_string(path).map_err(|e| StartupLoaderError::InvalidRevocationSet {
            file: file_name.clone(),
            reason: e.to_string(),
        })?;
    let val: serde_json::Value =
        serde_json::from_str(&content).map_err(|e| StartupLoaderError::InvalidRevocationSet {
            file: file_name.clone(),
            reason: e.to_string(),
        })?;

    let mut records = Vec::new();
    extract_revocation_records_from_json(&val, &file_name, &mut records)?;
    if records.is_empty() {
        return Err(StartupLoaderError::InvalidRevocationSet {
            file: file_name,
            reason: "no valid revocation entries found".to_string(),
        });
    }
    Ok(records)
}

fn extract_revocation_records_from_json(
    val: &serde_json::Value,
    file_name: &str,
    out: &mut Vec<DclRevocationRecord>,
) -> Result<(), StartupLoaderError> {
    if let Some(arr) = val.as_array() {
        for item in arr {
            extract_revocation_records_from_json(item, file_name, out)?;
        }
        return Ok(());
    }

    let obj = val
        .as_object()
        .ok_or_else(|| StartupLoaderError::InvalidRevocationSet {
            file: file_name.to_string(),
            reason: "expected JSON object or array".to_string(),
        })?;

    // Check DCL REST wrapper envelopes
    for wrapper_key in [
        "PkiRevocationDistributionPoint",
        "revocationSets",
        "revocation_sets",
        "points",
        "records",
    ] {
        if let Some(inner) = obj.get(wrapper_key) {
            return extract_revocation_records_from_json(inner, file_name, out);
        }
    }
    if let Some(by_issuer) = obj.get("pkiRevocationDistributionPointsByIssuerSubjectKeyID")
        && let Some(points) = by_issuer.get("points")
    {
        return extract_revocation_records_from_json(points, file_name, out);
    }

    if let Ok(rec) = serde_json::from_value::<DclRevocationRecord>(val.clone()) {
        out.push(rec);
        return Ok(());
    }

    let skid_str = obj
        .get("issuerSubjectKeyID")
        .or_else(|| obj.get("issuerSubjectKeyId"))
        .or_else(|| obj.get("issuer_subject_key_id"))
        .or_else(|| obj.get("issuer_ski"))
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| StartupLoaderError::InvalidRevocationSet {
            file: file_name.to_string(),
            reason: "missing issuerSubjectKeyId".to_string(),
        })?;
    let issuer_ski =
        parse_colon_skid(skid_str).map_err(|e| StartupLoaderError::InvalidRevocationSet {
            file: file_name.to_string(),
            reason: e.to_string(),
        })?;

    let mut serials = Vec::new();
    if let Some(arr) = obj
        .get("revokedSerialNumbers")
        .or_else(|| obj.get("revoked_serial_numbers"))
        .and_then(serde_json::Value::as_array)
    {
        for s in arr {
            if let Some(text) = s.as_str() {
                let trimmed = text.trim();
                if !trimmed.is_empty() {
                    serials.push(trimmed.to_string());
                }
            }
        }
    } else if let Some(single) = obj
        .get("serialNumber")
        .or_else(|| obj.get("serial_number"))
        .and_then(serde_json::Value::as_str)
    {
        let trimmed = single.trim();
        if !trimmed.is_empty() {
            serials.push(trimmed.to_string());
        }
    }

    if serials.is_empty() {
        return Err(StartupLoaderError::InvalidRevocationSet {
            file: file_name.to_string(),
            reason: "revokedSerialNumbers must not be empty".to_string(),
        });
    }

    let crl_signer_cert_pem = match obj
        .get("crlSignerCertificate")
        .or_else(|| obj.get("crl_signer_certificate"))
        .or_else(|| obj.get("crl_signer_cert_pem"))
        .and_then(serde_json::Value::as_str)
    {
        Some(pem) => {
            if !pem.contains("-----BEGIN CERTIFICATE-----") {
                return Err(StartupLoaderError::InvalidRevocationSet {
                    file: file_name.to_string(),
                    reason: "crlSignerCertificate must contain PEM certificate header".to_string(),
                });
            }
            pem.to_string()
        }
        None => DEFAULT_SYNTHETIC_CRL_SIGNER_PEM.to_string(),
    };

    let data_url = obj
        .get("dataURL")
        .or_else(|| obj.get("dataUrl"))
        .or_else(|| obj.get("data_url"))
        .and_then(serde_json::Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("https://revocation.local/crl")
        .to_string();

    let data_file_size = obj
        .get("dataFileSize")
        .or_else(|| obj.get("data_file_size"))
        .and_then(|v| {
            v.as_u64()
                .or_else(|| v.as_str().and_then(|s| s.trim().parse::<u64>().ok()))
        })
        .filter(|&sz| sz > 0);

    let data_digest = obj
        .get("dataDigest")
        .or_else(|| obj.get("data_digest"))
        .and_then(serde_json::Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string);

    let revocation_type = obj
        .get("revocationType")
        .or_else(|| obj.get("revocation_type"))
        .and_then(serde_json::Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
        .unwrap_or(1);

    let record = DclRevocationRecord {
        issuer_ski,
        serial_number: serials.join(","),
        crl_signer_cert_pem,
        data_url,
        data_file_size,
        data_digest,
        revocation_type,
        fetched_at: SystemTime::now(),
    };
    record
        .validate()
        .map_err(|e| StartupLoaderError::InvalidRevocationSet {
            file: file_name.to_string(),
            reason: e.to_string(),
        })?;
    out.push(record);
    Ok(())
}

// ============================================================================
// 2. PAA Certificates Directory Loader (--certificates-dir)
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PaaFileFormat {
    Der,
    Pem,
}

#[derive(Debug, Clone)]
struct ParsedPaaCert {
    subject_key_id: [u8; 20],
    der_bytes: Vec<u8>,
    subject: String,
    serial_number: String,
}

/// Validate and import `*.paa.der` and `*.paa.pem` (including `.prod.paa.{der,pem}`) from `dir`
/// into `store` (`PaaCertCacheRecord`), upgrading `TestNet` (`test`) to `MainNet` (`prod`) when
/// a `.prod.paa.*` file is imported, never downgrading `prod` to `test`, and unlinking each valid
/// file after import while leaving invalid files untouched (`ADR-0003`).
pub async fn import_certificates_dir(
    dir: impl AsRef<Path>,
    store: &dyn ControllerStore,
) -> Result<CertificateImportReport, StartupLoaderError> {
    let dir_path = dir.as_ref();
    if !dir_path.exists() {
        return Ok(CertificateImportReport::default());
    }

    let entries = collect_sorted_dir_entries(dir_path)?;
    let mut report = CertificateImportReport::default();

    for path in entries {
        let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let Some((is_prod, format)) = classify_paa_filename(file_name) else {
            continue;
        };
        let Ok(meta) = fs::metadata(&path) else {
            report.skipped_invalid_files.push(path);
            continue;
        };
        if !meta.is_file() {
            continue;
        }

        // Pre-validate all PAA certificates in the file before storing any
        let parsed_certs = match parse_and_validate_paa_file(&path, format) {
            Ok(certs) if !certs.is_empty() => certs,
            Ok(_) => {
                report.skipped_invalid_files.push(path);
                continue;
            }
            Err(err) => {
                tracing::warn!(
                    path = %path.display(),
                    error = %err,
                    "leaving invalid PAA certificate file in place without importing"
                );
                report.skipped_invalid_files.push(path);
                continue;
            }
        };

        let target_net = if is_prod {
            DclNetKind::MainNet
        } else {
            DclNetKind::TestNet
        };
        let now = SystemTime::now();
        let expires_at = now + DEFAULT_PAA_CACHE_TTL;

        for cert in parsed_certs {
            let existing = store.get_dcl_paa_cert(&cert.subject_key_id).await?;
            match existing {
                Some(ref existing_rec)
                    if existing_rec.dcl_net == DclNetKind::MainNet && !is_prod =>
                {
                    // Never downgrade an existing `prod` (MainNet) PAA certificate to `test` (TestNet)
                    report.preserved_prod_count += 1;
                }
                Some(ref existing_rec) => {
                    if existing_rec.dcl_net == DclNetKind::TestNet && is_prod {
                        report.upgraded_to_prod_count += 1;
                    }
                    let record = PaaCertCacheRecord {
                        subject_key_id: cert.subject_key_id,
                        der_bytes: cert.der_bytes,
                        subject: cert.subject,
                        serial_number: cert.serial_number,
                        is_root: true,
                        dcl_net: target_net,
                        fetched_at: now,
                        expires_at,
                    };
                    store.upsert_dcl_paa_cert(&record).await?;
                    report.imported_cert_count += 1;
                }
                None => {
                    let record = PaaCertCacheRecord {
                        subject_key_id: cert.subject_key_id,
                        der_bytes: cert.der_bytes,
                        subject: cert.subject,
                        serial_number: cert.serial_number,
                        is_root: true,
                        dcl_net: target_net,
                        fetched_at: now,
                        expires_at,
                    };
                    store.upsert_dcl_paa_cert(&record).await?;
                    report.imported_cert_count += 1;
                }
            }
        }

        fs::remove_file(&path).map_err(|e| StartupLoaderError::Io(e.to_string()))?;
        report.imported_files.push(path);
    }

    Ok(report)
}

/// Controller-scoped convenience wrapper for [`import_certificates_dir`].
pub async fn import_certificates(
    controller: &MatterController,
    dir: impl AsRef<Path>,
) -> Result<CertificateImportReport, StartupLoaderError> {
    import_certificates_dir(dir, &**controller.store()).await
}

fn classify_paa_filename(file_name: &str) -> Option<(bool, PaaFileFormat)> {
    let lower = file_name.to_ascii_lowercase();
    let (stem, format) = if let Some(s) = lower.strip_suffix(".paa.der") {
        (s, PaaFileFormat::Der)
    } else {
        let s = lower.strip_suffix(".paa.pem")?;
        (s, PaaFileFormat::Pem)
    };

    if stem.is_empty() {
        return None;
    }

    if let Some(prefix) = stem.strip_suffix(".prod") {
        if prefix.is_empty() {
            return None;
        }
        Some((true, format))
    } else {
        Some((false, format))
    }
}

fn parse_and_validate_paa_file(
    path: &Path,
    format: PaaFileFormat,
) -> Result<Vec<ParsedPaaCert>, StartupLoaderError> {
    let file_str = path.display().to_string();
    let raw_bytes = fs::read(path).map_err(|e| StartupLoaderError::InvalidCertificate {
        file: file_str.clone(),
        reason: e.to_string(),
    })?;

    match format {
        PaaFileFormat::Der => {
            let cert = parse_and_validate_single_paa_der(&raw_bytes, &file_str)?;
            Ok(vec![cert])
        }
        PaaFileFormat::Pem => {
            let pem_text = std::str::from_utf8(&raw_bytes).map_err(|e| {
                StartupLoaderError::InvalidCertificate {
                    file: file_str.clone(),
                    reason: format!("invalid UTF-8 in PEM file: {e}"),
                }
            })?;
            let der_blocks = extract_strict_certificate_pem_blocks(pem_text, &file_str)?;
            let mut certs = Vec::with_capacity(der_blocks.len());
            for der in der_blocks {
                certs.push(parse_and_validate_single_paa_der(&der, &file_str)?);
            }
            Ok(certs)
        }
    }
}

fn extract_strict_certificate_pem_blocks(
    pem_text: &str,
    file_str: &str,
) -> Result<Vec<Vec<u8>>, StartupLoaderError> {
    let mut blocks = Vec::new();
    let mut in_cert = false;
    let mut current_b64 = String::new();

    for line in pem_text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("-----BEGIN ") {
            if in_cert || rest != "CERTIFICATE-----" {
                return Err(StartupLoaderError::InvalidCertificate {
                    file: file_str.to_string(),
                    reason: format!("unexpected PEM header `{trimmed}`"),
                });
            }
            in_cert = true;
            current_b64.clear();
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("-----END ") {
            if !in_cert || rest != "CERTIFICATE-----" {
                return Err(StartupLoaderError::InvalidCertificate {
                    file: file_str.to_string(),
                    reason: format!("unexpected PEM footer `{trimmed}`"),
                });
            }
            in_cert = false;
            let decoded = BASE64.decode(current_b64.as_bytes()).map_err(|e| {
                StartupLoaderError::InvalidCertificate {
                    file: file_str.to_string(),
                    reason: format!("invalid base64 in PEM block: {e}"),
                }
            })?;
            if decoded.is_empty() {
                return Err(StartupLoaderError::InvalidCertificate {
                    file: file_str.to_string(),
                    reason: "empty PEM certificate block".to_string(),
                });
            }
            blocks.push(decoded);
            continue;
        }
        if in_cert {
            current_b64.push_str(trimmed);
        }
    }

    if in_cert || blocks.is_empty() {
        return Err(StartupLoaderError::InvalidCertificate {
            file: file_str.to_string(),
            reason: "no complete PEM CERTIFICATE blocks found".to_string(),
        });
    }

    Ok(blocks)
}

fn parse_and_validate_single_paa_der(
    der: &[u8],
    file_str: &str,
) -> Result<ParsedPaaCert, StartupLoaderError> {
    // 1. Check `rs-matter` X509DaaCert format (`\x30\x82\x44\x41...`)
    if der.len() >= 4 && &der[..4] == b"\x30\x82\x44\x41" {
        let daa =
            X509DaaCert::parse_der(der).map_err(|e| StartupLoaderError::InvalidCertificate {
                file: file_str.to_string(),
                reason: e.to_string(),
            })?;
        if !daa.is_ca {
            return Err(StartupLoaderError::InvalidCertificate {
                file: file_str.to_string(),
                reason: "PAA certificate must have CA=true".to_string(),
            });
        }
        daa.verify_signed_by(&daa)
            .map_err(|e| StartupLoaderError::InvalidCertificate {
                file: file_str.to_string(),
                reason: format!("PAA self-signature verification failed: {e}"),
            })?;
        return Ok(ParsedPaaCert {
            subject_key_id: daa.subject_key_id,
            der_bytes: der.to_vec(),
            subject: daa.subject_name,
            serial_number: daa.serial_number,
        });
    }

    // 2. Check standard ASN.1 DER X.509 PAA certificate (`0x30 ...`)
    parse_standard_x509_paa_der(der, file_str)
}

fn parse_standard_x509_paa_der(
    der: &[u8],
    file_str: &str,
) -> Result<ParsedPaaCert, StartupLoaderError> {
    if der.len() < 32 || der[0] != 0x30 {
        return Err(StartupLoaderError::InvalidCertificate {
            file: file_str.to_string(),
            reason: "invalid X.509 DER header".to_string(),
        });
    }
    let mut pos = 0usize;
    let (outer_tag, outer_body) = read_der_tlv(der, &mut pos, file_str)?;
    if outer_tag != 0x30 || pos != der.len() {
        return Err(StartupLoaderError::InvalidCertificate {
            file: file_str.to_string(),
            reason: "X.509 DER outer SEQUENCE length mismatch".to_string(),
        });
    }

    let mut inner_pos = 0usize;
    let (tbs_tag, tbs_body) = read_der_tlv(outer_body, &mut inner_pos, file_str)?;
    if tbs_tag != 0x30 || tbs_body.is_empty() {
        return Err(StartupLoaderError::InvalidCertificate {
            file: file_str.to_string(),
            reason: "X.509 DER missing tbsCertificate SEQUENCE".to_string(),
        });
    }

    // Extract serialNumber from tbsCertificate (after optional [0] version)
    let mut tbs_pos = 0usize;
    let (first_tag, first_body) = read_der_tlv(tbs_body, &mut tbs_pos, file_str)?;
    let serial_bytes = if first_tag == 0xA0 {
        let (ser_tag, ser_body) = read_der_tlv(tbs_body, &mut tbs_pos, file_str)?;
        if ser_tag != 0x02 {
            return Err(StartupLoaderError::InvalidCertificate {
                file: file_str.to_string(),
                reason: "X.509 DER missing INTEGER serialNumber".to_string(),
            });
        }
        ser_body
    } else if first_tag == 0x02 {
        first_body
    } else {
        return Err(StartupLoaderError::InvalidCertificate {
            file: file_str.to_string(),
            reason: "X.509 DER unexpected first element in tbsCertificate".to_string(),
        });
    };

    let serial_number = if serial_bytes.is_empty() {
        "01".to_string()
    } else {
        hex::encode(serial_bytes)
    };

    // Extract Subject Key Identifier extension (OID 2.5.29.14 = `55 1D 0E`) or derive from P-256 pubkey
    let subject_key_id = if let Some(skid) = find_x509_skid_extension(tbs_body, file_str)? {
        skid
    } else if let Some(pubkey) = find_x509_p256_pubkey(tbs_body) {
        compute_key_identifier(&pubkey)
    } else {
        return Err(StartupLoaderError::InvalidCertificate {
            file: file_str.to_string(),
            reason: "X.509 DER missing SubjectKeyIdentifier and P-256 public key".to_string(),
        });
    };

    if subject_key_id == [0u8; 20] {
        return Err(StartupLoaderError::InvalidCertificate {
            file: file_str.to_string(),
            reason: "X.509 DER has all-zero SubjectKeyIdentifier".to_string(),
        });
    }

    let subject = extract_printable_subject_from_tbs(tbs_body)
        .unwrap_or_else(|| format!("CN=Matter PAA {}", hex::encode(&subject_key_id[..4])));

    Ok(ParsedPaaCert {
        subject_key_id,
        der_bytes: der.to_vec(),
        subject,
        serial_number,
    })
}

fn read_der_tlv<'a>(
    bytes: &'a [u8],
    pos: &mut usize,
    file_str: &str,
) -> Result<(u8, &'a [u8]), StartupLoaderError> {
    let tag = *bytes
        .get(*pos)
        .ok_or_else(|| StartupLoaderError::InvalidCertificate {
            file: file_str.to_string(),
            reason: "EOF reading DER tag".to_string(),
        })?;
    *pos += 1;
    let first_len = *bytes
        .get(*pos)
        .ok_or_else(|| StartupLoaderError::InvalidCertificate {
            file: file_str.to_string(),
            reason: "EOF reading DER length".to_string(),
        })?;
    *pos += 1;
    let len = if (first_len & 0x80) == 0 {
        usize::from(first_len)
    } else {
        let count = usize::from(first_len & 0x7F);
        if count == 0 || count > 4 {
            return Err(StartupLoaderError::InvalidCertificate {
                file: file_str.to_string(),
                reason: "invalid DER length octets".to_string(),
            });
        }
        let octets = bytes.get(*pos..*pos + count).ok_or_else(|| {
            StartupLoaderError::InvalidCertificate {
                file: file_str.to_string(),
                reason: "EOF reading multi-byte DER length".to_string(),
            }
        })?;
        *pos += count;
        let mut acc = 0usize;
        for &b in octets {
            acc = (acc << 8) | usize::from(b);
        }
        acc
    };
    let body =
        bytes
            .get(*pos..*pos + len)
            .ok_or_else(|| StartupLoaderError::InvalidCertificate {
                file: file_str.to_string(),
                reason: "DER body exceeds buffer".to_string(),
            })?;
    *pos += len;
    Ok((tag, body))
}

/// Walk the DER `tbsCertificate` body (RFC 5280 Section 4.1) to its `[3]` extensions and return
/// the key identifier of the SubjectKeyIdentifier extension (OID 2.5.29.14), wherever it sits
/// among them. Returns `Ok(None)` when there is no such extension or its key identifier is not
/// 20 bytes, and rejects a structure the walk cannot follow instead of falling back to the
/// derived key identifier.
fn find_x509_skid_extension(
    tbs: &[u8],
    file_str: &str,
) -> Result<Option<[u8; 20]>, StartupLoaderError> {
    const SUBJECT_KEY_IDENTIFIER_OID: [u8; 3] = [0x55, 0x1D, 0x0E];
    let malformed = |reason: &str| StartupLoaderError::InvalidCertificate {
        file: file_str.to_string(),
        reason: format!("X.509 DER {reason}"),
    };

    let mut tbs_pos = 0usize;
    while tbs_pos < tbs.len() {
        // Only the `extensions` field of `tbsCertificate` carries the `[3]` tag
        let (field_tag, field) = read_der_tlv(tbs, &mut tbs_pos, file_str)?;
        if field_tag != 0xA3 {
            continue;
        }
        let mut field_pos = 0usize;
        let (extensions_tag, extensions) = read_der_tlv(field, &mut field_pos, file_str)?;
        if extensions_tag != 0x30 || field_pos != field.len() {
            return Err(malformed("extensions are not a single SEQUENCE"));
        }

        let mut extensions_pos = 0usize;
        while extensions_pos < extensions.len() {
            // Extension ::= SEQUENCE { extnID, critical BOOLEAN DEFAULT FALSE, extnValue }
            let (extension_tag, extension) =
                read_der_tlv(extensions, &mut extensions_pos, file_str)?;
            if extension_tag != 0x30 {
                return Err(malformed("extension is not a SEQUENCE"));
            }
            let mut extension_pos = 0usize;
            let (extn_id_tag, extn_id) = read_der_tlv(extension, &mut extension_pos, file_str)?;
            if extn_id_tag != 0x06 {
                return Err(malformed("extension does not start with an OID"));
            }
            if extn_id != SUBJECT_KEY_IDENTIFIER_OID {
                continue;
            }

            let (mut value_tag, mut extn_value) =
                read_der_tlv(extension, &mut extension_pos, file_str)?;
            if value_tag == 0x01 {
                (value_tag, extn_value) = read_der_tlv(extension, &mut extension_pos, file_str)?;
            }
            if value_tag != 0x04 || extension_pos != extension.len() {
                return Err(malformed(
                    "SubjectKeyIdentifier extnValue is not a single OCTET STRING",
                ));
            }
            // extnValue holds the DER of `SubjectKeyIdentifier ::= OCTET STRING`
            let mut value_pos = 0usize;
            let (key_id_tag, key_id) = read_der_tlv(extn_value, &mut value_pos, file_str)?;
            if key_id_tag != 0x04 || value_pos != extn_value.len() {
                return Err(malformed(
                    "SubjectKeyIdentifier is not a single OCTET STRING",
                ));
            }
            // Only a 20-byte key identifier counts; other lengths keep the derived one
            return Ok(<[u8; 20]>::try_from(key_id).ok());
        }
    }
    Ok(None)
}

fn find_x509_p256_pubkey(tbs: &[u8]) -> Option<[u8; PKC_PUBKEY_LEN]> {
    for i in 0..tbs.len().saturating_sub(3 + PKC_PUBKEY_LEN) {
        if tbs[i] == 0x03 && tbs[i + 1] == 0x42 && tbs[i + 2] == 0x00 && tbs[i + 3] == 0x04 {
            let slice = &tbs[i + 3..i + 3 + PKC_PUBKEY_LEN];
            if CanonPkcPublicKeyRef::try_from_slice(slice).is_ok()
                && let Ok(arr) = <[u8; PKC_PUBKEY_LEN]>::try_from(slice)
            {
                return Some(arr);
            }
        }
    }
    None
}

fn extract_printable_subject_from_tbs(tbs: &[u8]) -> Option<String> {
    // Look for UTF8String (0x0C) or PrintableString (0x13) after CommonName OID `06 03 55 04 03`
    let cn_oid: [u8; 5] = [0x06, 0x03, 0x55, 0x04, 0x03];
    let mut last_cn = None;
    for idx in 0..tbs.len().saturating_sub(cn_oid.len() + 3) {
        if tbs[idx..idx + cn_oid.len()] == cn_oid {
            let tag = tbs[idx + cn_oid.len()];
            let len = usize::from(tbs[idx + cn_oid.len() + 1]);
            let start = idx + cn_oid.len() + 2;
            if matches!(tag, 0x0C | 0x13 | 0x16)
                && start + len <= tbs.len()
                && let Ok(s) = std::str::from_utf8(&tbs[start..start + len])
            {
                let trimmed = s.trim();
                if !trimmed.is_empty() {
                    last_cn = Some(format!("CN={trimmed}"));
                }
            }
        }
    }
    last_cn
}

// ============================================================================
// 3. OTA Provider Directory Loader (--ota-provider-dir)
// ============================================================================

/// Pluggable target for [`import_ota_provider_dir`] supporting `OtaBlobStore`,
/// `(&dyn OtaBlobStore, &dyn ControllerStore)`, `OtaManager`, and `MatterController`.
pub trait OtaImportTarget: Send + Sync {
    /// Validate and import `image_bytes` into the target OTA blob store and metadata store.
    fn import_ota_bytes<'a>(
        &'a self,
        image_bytes: &'a [u8],
    ) -> BoxFuture<'a, Result<OtaImageMetadataRecord, StartupLoaderError>>;
}

async fn import_ota_into_blob_and_store(
    blob_store: &dyn OtaBlobStore,
    store: &dyn ControllerStore,
    image_bytes: &[u8],
) -> Result<OtaImageMetadataRecord, StartupLoaderError> {
    let (header, _) = OtaImageHeader::load(image_bytes).map_err(|e| {
        StartupLoaderError::Ota(OtaError::InnerDigestMismatch(format!(
            "OtaImageHeader::load failed: {e}"
        )))
    })?;
    let designator = format!(
        "{:04x}-{:04x}-v{}",
        header.vendor_id, header.product_id, header.software_version
    );
    let outer_digest = compute_ota_digest(OtaDigestType::Sha256, image_bytes)?;

    blob_store.put_stream(&designator, &[image_bytes]).await?;

    match blob_store
        .verify_and_commit(
            &designator,
            image_bytes.len() as u64,
            OtaDigestType::Sha256,
            &outer_digest,
            OtaImageSource::LocalFile,
            store,
        )
        .await
    {
        Ok(rec) => Ok(rec),
        Err(err) => {
            blob_store.remove(&designator).await.ok();
            Err(StartupLoaderError::Ota(err))
        }
    }
}

impl OtaImportTarget for dyn OtaBlobStore + '_ {
    fn import_ota_bytes<'a>(
        &'a self,
        image_bytes: &'a [u8],
    ) -> BoxFuture<'a, Result<OtaImageMetadataRecord, StartupLoaderError>> {
        Box::pin(async move {
            let mem_store = MemoryControllerStore::new();
            import_ota_into_blob_and_store(self, &mem_store, image_bytes).await
        })
    }
}

impl OtaImportTarget for Arc<dyn OtaBlobStore> {
    fn import_ota_bytes<'a>(
        &'a self,
        image_bytes: &'a [u8],
    ) -> BoxFuture<'a, Result<OtaImageMetadataRecord, StartupLoaderError>> {
        Box::pin(async move {
            let mem_store = MemoryControllerStore::new();
            import_ota_into_blob_and_store(&**self, &mem_store, image_bytes).await
        })
    }
}

impl OtaImportTarget for FsOtaBlobStore {
    fn import_ota_bytes<'a>(
        &'a self,
        image_bytes: &'a [u8],
    ) -> BoxFuture<'a, Result<OtaImageMetadataRecord, StartupLoaderError>> {
        Box::pin(async move {
            let mem_store = MemoryControllerStore::new();
            import_ota_into_blob_and_store(self, &mem_store, image_bytes).await
        })
    }
}

impl OtaImportTarget for MemoryOtaBlobStore {
    fn import_ota_bytes<'a>(
        &'a self,
        image_bytes: &'a [u8],
    ) -> BoxFuture<'a, Result<OtaImageMetadataRecord, StartupLoaderError>> {
        Box::pin(async move {
            let mem_store = MemoryControllerStore::new();
            import_ota_into_blob_and_store(self, &mem_store, image_bytes).await
        })
    }
}

impl<B, S> OtaImportTarget for (&B, &S)
where
    B: OtaBlobStore,
    S: ControllerStore,
{
    fn import_ota_bytes<'a>(
        &'a self,
        image_bytes: &'a [u8],
    ) -> BoxFuture<'a, Result<OtaImageMetadataRecord, StartupLoaderError>> {
        Box::pin(async move { import_ota_into_blob_and_store(self.0, self.1, image_bytes).await })
    }
}

impl OtaImportTarget for (&dyn OtaBlobStore, &dyn ControllerStore) {
    fn import_ota_bytes<'a>(
        &'a self,
        image_bytes: &'a [u8],
    ) -> BoxFuture<'a, Result<OtaImageMetadataRecord, StartupLoaderError>> {
        Box::pin(async move { import_ota_into_blob_and_store(self.0, self.1, image_bytes).await })
    }
}

impl OtaImportTarget for (Arc<dyn OtaBlobStore>, Arc<dyn ControllerStore>) {
    fn import_ota_bytes<'a>(
        &'a self,
        image_bytes: &'a [u8],
    ) -> BoxFuture<'a, Result<OtaImageMetadataRecord, StartupLoaderError>> {
        Box::pin(
            async move { import_ota_into_blob_and_store(&*self.0, &*self.1, image_bytes).await },
        )
    }
}

impl OtaImportTarget for OtaManager {
    fn import_ota_bytes<'a>(
        &'a self,
        image_bytes: &'a [u8],
    ) -> BoxFuture<'a, Result<OtaImageMetadataRecord, StartupLoaderError>> {
        Box::pin(async move { Ok(self.import_local_image_bytes(image_bytes).await?) })
    }
}

impl OtaImportTarget for MatterController {
    fn import_ota_bytes<'a>(
        &'a self,
        image_bytes: &'a [u8],
    ) -> BoxFuture<'a, Result<OtaImageMetadataRecord, StartupLoaderError>> {
        Box::pin(async move {
            Ok(self
                .ota_manager()
                .import_local_image_bytes(image_bytes)
                .await?)
        })
    }
}

impl<T: OtaImportTarget + ?Sized> OtaImportTarget for &T {
    fn import_ota_bytes<'a>(
        &'a self,
        image_bytes: &'a [u8],
    ) -> BoxFuture<'a, Result<OtaImageMetadataRecord, StartupLoaderError>> {
        (**self).import_ota_bytes(image_bytes)
    }
}

/// Import local `.ota` files from `dir` into `ota_blob_store` (and `ControllerStore` when provided)
/// when `enable_test_net_dcl` is `true`, skipping `*.json` metadata files and `ota-uploads/`
/// staging directories, and unlinking each valid `.ota` file upon successful import (`ADR-0003`).
pub async fn import_ota_provider_dir<T: OtaImportTarget>(
    dir: impl AsRef<Path>,
    ota_blob_store: T,
    enable_test_net_dcl: bool,
) -> Result<OtaImportReport, StartupLoaderError> {
    if !enable_test_net_dcl {
        tracing::warn!(
            "--ota-provider-dir requires --enable-test-net-dcl; ignoring local OTA provider directory"
        );
        return Ok(OtaImportReport {
            enabled: false,
            ..OtaImportReport::default()
        });
    }

    let dir_path = dir.as_ref();
    if !dir_path.exists() {
        return Ok(OtaImportReport {
            enabled: true,
            ..OtaImportReport::default()
        });
    }

    let entries = collect_sorted_dir_entries(dir_path)?;
    let mut report = OtaImportReport {
        enabled: true,
        ..OtaImportReport::default()
    };

    for path in entries {
        let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if file_name == "ota-uploads" || file_name.starts_with('.') {
            continue;
        }
        let lower_name = file_name.to_ascii_lowercase();
        if lower_name.ends_with(".json") {
            continue;
        }
        let Ok(meta) = fs::metadata(&path) else {
            report.skipped_invalid_files.push(path);
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        if !lower_name.ends_with(".ota") {
            tracing::warn!(
                path = %path.display(),
                "skipping non-.ota file in OTA provider directory"
            );
            report.skipped_invalid_files.push(path);
            continue;
        }

        let Ok(bytes) = fs::read(&path) else {
            report.skipped_invalid_files.push(path);
            continue;
        };

        match ota_blob_store.import_ota_bytes(&bytes).await {
            Ok(rec) => {
                fs::remove_file(&path).map_err(|e| StartupLoaderError::Io(e.to_string()))?;
                report.imported_files.push(path);
                report.imported_records.push(rec);
            }
            Err(err) => {
                tracing::warn!(
                    path = %path.display(),
                    error = %err,
                    "failed to import local OTA image; leaving file on disk"
                );
                report.skipped_invalid_files.push(path);
            }
        }
    }

    Ok(report)
}

/// Controller-scoped convenience wrapper for [`import_ota_provider_dir`].
pub async fn load_ota_files(
    controller: &MatterController,
    dir: impl AsRef<Path>,
    enable_test_net_dcl: bool,
) -> Result<OtaImportReport, StartupLoaderError> {
    import_ota_provider_dir(dir, controller, enable_test_net_dcl).await
}

fn collect_sorted_dir_entries(dir: &Path) -> Result<Vec<PathBuf>, StartupLoaderError> {
    let mut paths = Vec::new();
    for entry in fs::read_dir(dir).map_err(|e| StartupLoaderError::Io(e.to_string()))? {
        let entry = entry.map_err(|e| StartupLoaderError::Io(e.to_string()))?;
        paths.push(entry.path());
    }
    paths.sort();
    Ok(paths)
}
