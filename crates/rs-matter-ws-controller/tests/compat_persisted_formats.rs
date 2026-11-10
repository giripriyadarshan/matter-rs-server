//! Persisted-format known-answer vectors for the shared dependency major upgrades
//! (`.scratch/dependency-major-upgrades/spec.md`, Implementation Decision 6).
//!
//! Every expected literal in this suite was derived independently of the code under test: from a
//! published specification example, or with OpenSSL 3.6.5, Python 3.14 (`hashlib`, `hmac`,
//! `base64`, `json`, and `cryptography`), or coreutils `sha256sum` and `sha1sum`. The comment on
//! each vector records how. ECDSA signatures are only ever verified, never compared, so the
//! RFC 6979 change in newer `p256` releases cannot cause false failures. Never regenerate these
//! vectors in a change that also bumps a dependency version.
//!
//! File inputs live in scoped directories under the git-ignored workspace `target/test-scratch/`
//! and are removed on drop, so the suite writes nothing into the repository.

use std::error::Error;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use tokio::sync::Notify;

use rs_matter_controller::rs_matter::crypto::{
    CanonPkcPublicKeyRef, CanonPkcSignatureRef, compute_key_identifier,
    derive_compressed_fabric_id, sign_p256, verify_p256,
};
use rs_matter_controller::store::{ControllerStore, DclNetKind, MemoryControllerStore};
use rs_matter_ws_client::{MIN_SUPPORTED_SCHEMA_VERSION, SCHEMA_VERSION, ServerInfoMessage};
use rs_matter_ws_controller::{
    LegacyDataLoader, LegacyMigrationError, WebSocketSession, build_device_command_dedup_key,
    import_certificates_dir,
};

type TestResult = Result<(), Box<dyn Error>>;

// ============================================================================
// Shared Helpers
// ============================================================================

static SCRATCH_COUNTER: AtomicU64 = AtomicU64::new(1);

/// Scoped scratch directory under the git-ignored workspace `target/test-scratch/`, removed on drop.
struct ScopedScratchDir {
    path: PathBuf,
}

impl ScopedScratchDir {
    fn new(prefix: &str) -> io::Result<Self> {
        let workspace_root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(Path::parent)
            .ok_or_else(|| io::Error::other("no workspace root above CARGO_MANIFEST_DIR"))?;
        let id = SCRATCH_COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = workspace_root
            .join("target")
            .join("test-scratch")
            .join(format!("{prefix}-{}-{id}", std::process::id()));
        if path.exists() {
            fs::remove_dir_all(&path)?;
        }
        fs::create_dir_all(&path)?;
        Ok(Self { path })
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for ScopedScratchDir {
    fn drop(&mut self) {
        drop(fs::remove_dir_all(&self.path));
    }
}

/// Decode a hex literal copied from `xxd -p`, `sha256sum`, OpenSSL, or Python output.
fn hex_bytes(hex: &str) -> Result<Vec<u8>, Box<dyn Error>> {
    if !hex.len().is_multiple_of(2) {
        return Err(format!("odd-length hex literal ({} chars)", hex.len()).into());
    }
    (0..hex.len())
        .step_by(2)
        .map(|i| Ok(u8::from_str_radix(&hex[i..i + 2], 16)?))
        .collect()
}

fn hex_array<const N: usize>(hex: &str) -> Result<[u8; N], Box<dyn Error>> {
    let bytes = hex_bytes(hex)?;
    <[u8; N]>::try_from(bytes.as_slice())
        .map_err(|_| format!("expected {N} bytes, got {}", bytes.len()).into())
}

/// Write `<storage_dir>/chip.json` in the Python Matter Server layout (`sdk-config` values are
/// base64 strings).
fn write_chip_json(
    storage_dir: &Path,
    sdk_config: serde_json::Map<String, serde_json::Value>,
) -> Result<(), Box<dyn Error>> {
    let chip_json = serde_json::json!({ "sdk-config": sdk_config, "repl-config": {} });
    fs::write(
        storage_dir.join("chip.json"),
        serde_json::to_vec_pretty(&chip_json)?,
    )?;
    Ok(())
}

// ============================================================================
// 1. Compressed Fabric ID (Matter Core Specification Example)
// ============================================================================

/// Root public key of the worked Compressed Fabric Identifier example in the Matter Core
/// Specification (Operational Discovery; cited as Section 4.3.2.2 by the upstream
/// `derive_compressed_fabric_id` doc comment). connectedhomeip carries the same bytes as
/// `kRootPublicKey` in `TestCompressedFabricIdentifier` (`src/crypto/tests/TestChipCryptoPAL.cpp`).
const SPEC_EXAMPLE_ROOT_PUBLIC_KEY_HEX: &str = concat!(
    "04",
    "4a9f42b1ca4840d37292bbc7f6a7e11e22200c976fc900dbc98a7a383a641cb8",
    "254a2e56d4e295a847943b4e3897c4a773e930277b4d9fbede8a052686bfacfa",
);

/// Fabric ID of the same specification example.
const SPEC_EXAMPLE_FABRIC_ID: u64 = 0x2906_C908_D115_D362;

/// Compressed Fabric Identifier published by the same specification example, reproduced
/// independently with Python `hmac` and `hashlib` as RFC 5869 HKDF-SHA256 (salt = the fabric ID
/// as 8 big-endian bytes, IKM = public key bytes 1..65, info = `"CompressedFabric"`, L = 8).
const SPEC_EXAMPLE_COMPRESSED_FABRIC_ID: u64 = 0x87E1_B004_E235_A130;

#[test]
fn compressed_fabric_id_matches_matter_core_spec_example() -> TestResult {
    let root_public_key = hex_bytes(SPEC_EXAMPLE_ROOT_PUBLIC_KEY_HEX)?;
    let compressed_fabric_id = derive_compressed_fabric_id(
        CanonPkcPublicKeyRef::try_from_slice(&root_public_key)?,
        SPEC_EXAMPLE_FABRIC_ID,
    )?;
    assert_eq!(
        compressed_fabric_id, SPEC_EXAMPLE_COMPRESSED_FABRIC_ID,
        "compressed fabric ID 0x{compressed_fabric_id:016X} drifted from the Matter Core Specification example"
    );
    Ok(())
}

// ============================================================================
// 2. Certificate Key Identifier and PEM Certificates Directory
// ============================================================================

/// Self-signed P-256 PAA certificate without SubjectKeyIdentifier and AuthorityKeyIdentifier
/// extensions, so the certificates-directory loader has to derive its key identifier. Generated
/// once with OpenSSL 3.6.5: `openssl req -x509 -new -key <fresh P-256 key> -sha256
/// -subj "/CN=matter-rs-server KAT PAA without SKID" -set_serial 0x0A11CE05
/// -not_before 20261110000000Z -not_after 99991231235959Z`, with an extension section holding
/// only `basicConstraints = critical, CA:TRUE, pathlen:1`, `keyUsage = critical, keyCertSign,
/// cRLSign`, `subjectKeyIdentifier = none`, and `authorityKeyIdentifier = none`. The notAfter
/// `99991231235959Z` is the X.509 "no well-defined expiration" value Matter uses, so the vector
/// never expires.
const PAA_WITHOUT_SKID_PEM: &str = "\
-----BEGIN CERTIFICATE-----
MIIBeTCCASCgAwIBAgIEChHOBTAKBggqhkjOPQQDAjAwMS4wLAYDVQQDDCVtYXR0
ZXItcnMtc2VydmVyIEtBVCBQQUEgd2l0aG91dCBTS0lEMCAXDTI2MTExMDAwMDAw
MFoYDzk5OTkxMjMxMjM1OTU5WjAwMS4wLAYDVQQDDCVtYXR0ZXItcnMtc2VydmVy
IEtBVCBQQUEgd2l0aG91dCBTS0lEMFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAE
JrzTOuqg/CoeSh5OLHe4gWNIZdLxW5A0RfFIQ1Qt5vrq85KEkltNwES1AHpI5/FW
Mdjp/jjZp5pfQ5Y6gwofsaMmMCQwEgYDVR0TAQH/BAgwBgEB/wIBATAOBgNVHQ8B
Af8EBAMCAQYwCgYIKoZIzj0EAwIDRwAwRAIgFnob1TpSpSbxE+T5eI1CQ4tW2vsI
6EABs1jowfmCWL8CIDP5IaDXViVCpJ2Uvl4dCgmG0ejt6iTOpnKilNNac/b4
-----END CERTIFICATE-----
";

/// DER of [`PAA_WITHOUT_SKID_PEM`] (`openssl x509 -outform DER | xxd -p`).
const PAA_WITHOUT_SKID_DER_HEX: &str = concat!(
    "3082017930820120a00302010202040a11ce05300a06082a8648ce3d0403",
    "023030312e302c06035504030c256d61747465722d72732d736572766572",
    "204b41542050414120776974686f757420534b49443020170d3236313131",
    "303030303030305a180f39393939313233313233353935395a3030312e30",
    "2c06035504030c256d61747465722d72732d736572766572204b41542050",
    "414120776974686f757420534b49443059301306072a8648ce3d02010608",
    "2a8648ce3d0301070342000426bcd33aeaa0fc2a1e4a1e4e2c77b8816348",
    "65d2f15b903445f14843542de6faeaf39284925b4dc044b5007a48e7f156",
    "31d8e9fe38d9a79a5f43963a830a1fb1a326302430120603551d130101ff",
    "040830060101ff020101300e0603551d0f0101ff040403020106300a0608",
    "2a8648ce3d04030203470030440220167a1bd53a52a526f113e4f9788d42",
    "438b56dafb08e84001b358e8c1f98258bf022033f921a0d7562542a49d94",
    "be5e1d0a0986d1e8edea24cea672a294d35a73f6f8",
);

/// Uncompressed SEC1 public key of [`PAA_WITHOUT_SKID_PEM`]
/// (`openssl x509 -noout -pubkey | openssl pkey -pubin -outform DER | tail -c 65 | xxd -p`).
const PAA_WITHOUT_SKID_PUBLIC_KEY_HEX: &str = concat!(
    "04",
    "26bcd33aeaa0fc2a1e4a1e4e2c77b881634865d2f15b903445f14843542de6fa",
    "eaf39284925b4dc044b5007a48e7f15631d8e9fe38d9a79a5f43963a830a1fb1",
);

/// Key identifier of the public key above: the first 20 bytes of `sha256sum` over its 65 bytes.
const PAA_WITHOUT_SKID_KEY_IDENTIFIER_HEX: &str = "cc1b5c9697f8a71019a2fbb817dfd606316db163";

/// `openssl x509 -noout -subject` of [`PAA_WITHOUT_SKID_PEM`].
const PAA_WITHOUT_SKID_SUBJECT: &str = "CN=matter-rs-server KAT PAA without SKID";

/// `openssl x509 -noout -serial` of [`PAA_WITHOUT_SKID_PEM`] (`0A11CE05`), lowercased.
const PAA_WITHOUT_SKID_SERIAL_HEX: &str = "0a11ce05";

/// Self-signed P-256 PAA certificate whose SubjectKeyIdentifier extension is followed by an
/// AuthorityKeyIdentifier extension, the extension order of the connectedhomeip test PAAs (for
/// example `credentials/test/attestation/Chip-Test-PAA-FFF1-Cert.pem`). Generated
/// like [`PAA_WITHOUT_SKID_PEM`] with another fresh P-256 key,
/// `-subj "/CN=matter-rs-server KAT PAA with SKID" -set_serial 0x1D2C3B4A`, and
/// `subjectKeyIdentifier = hash` plus `authorityKeyIdentifier = keyid:always`.
const PAA_WITH_SKID_PEM: &str = "\
-----BEGIN CERTIFICATE-----
MIIBtDCCAVqgAwIBAgIEHSw7SjAKBggqhkjOPQQDAjAtMSswKQYDVQQDDCJtYXR0
ZXItcnMtc2VydmVyIEtBVCBQQUEgd2l0aCBTS0lEMCAXDTI2MTExMDAwMDAwMFoY
Dzk5OTkxMjMxMjM1OTU5WjAtMSswKQYDVQQDDCJtYXR0ZXItcnMtc2VydmVyIEtB
VCBQQUEgd2l0aCBTS0lEMFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAEY9hwWZlq
3CMNJ54g5k8Ri6rpKp2TYyEB/zmc4nxpEsS/hTqtpiESFRTOQVpLTvtObmr/IirR
wUSU3jL9hjMSXaNmMGQwEgYDVR0TAQH/BAgwBgEB/wIBATAOBgNVHQ8BAf8EBAMC
AQYwHQYDVR0OBBYEFKTMU4K/G/TOREd9Az3Z6vBvOsU7MB8GA1UdIwQYMBaAFKTM
U4K/G/TOREd9Az3Z6vBvOsU7MAoGCCqGSM49BAMCA0gAMEUCICaZOUjzRqks89qf
ZhKPQZ/mjFP3J1+R2fwypvdNyLv9AiEAmaE9su/azfMoDEYK7vVNLMGWn0Yt1o8L
bt7PNmkt9GY=
-----END CERTIFICATE-----
";

/// DER of [`PAA_WITH_SKID_PEM`] (`openssl x509 -outform DER | xxd -p`).
const PAA_WITH_SKID_DER_HEX: &str = concat!(
    "308201b43082015aa00302010202041d2c3b4a300a06082a8648ce3d0403",
    "02302d312b302906035504030c226d61747465722d72732d736572766572",
    "204b415420504141207769746820534b49443020170d3236313131303030",
    "303030305a180f39393939313233313233353935395a302d312b30290603",
    "5504030c226d61747465722d72732d736572766572204b41542050414120",
    "7769746820534b49443059301306072a8648ce3d020106082a8648ce3d03",
    "01070342000463d87059996adc230d279e20e64f118baae92a9d93632101",
    "ff399ce27c6912c4bf853aada621121514ce415a4b4efb4e6e6aff222ad1",
    "c14494de32fd8633125da366306430120603551d130101ff040830060101",
    "ff020101300e0603551d0f0101ff040403020106301d0603551d0e041604",
    "14a4cc5382bf1bf4ce44477d033dd9eaf06f3ac53b301f0603551d230418",
    "30168014a4cc5382bf1bf4ce44477d033dd9eaf06f3ac53b300a06082a86",
    "48ce3d0403020348003045022026993948f346a92cf3da9f66128f419fe6",
    "8c53f7275f91d9fc32a6f74dc8bbfd02210099a13db2efdacdf3280c460a",
    "eef54d2cc1969f462dd68f0b6edecf36692df466",
);

/// SubjectKeyIdentifier extension value of [`PAA_WITH_SKID_PEM`] as `openssl x509 -noout -text`
/// prints it (OpenSSL derives it with RFC 5280 method 1; `sha1sum` over the 65-byte public key
/// agrees).
const PAA_WITH_SKID_SUBJECT_KEY_ID_HEX: &str = "a4cc5382bf1bf4ce44477d033dd9eaf06f3ac53b";

/// First 20 bytes of `sha256sum` over the public key of [`PAA_WITH_SKID_PEM`]: the derived key
/// identifier, which the loader must not use when the certificate declares its own.
const PAA_WITH_SKID_DERIVED_KEY_IDENTIFIER_HEX: &str = "56aa61c9940c7793ce7361001aa15427bea0ba58";

/// `openssl x509 -noout -subject` of [`PAA_WITH_SKID_PEM`].
const PAA_WITH_SKID_SUBJECT: &str = "CN=matter-rs-server KAT PAA with SKID";

/// `openssl x509 -noout -serial` of [`PAA_WITH_SKID_PEM`] (`1D2C3B4A`), lowercased.
const PAA_WITH_SKID_SERIAL_HEX: &str = "1d2c3b4a";

#[test]
fn certificate_key_identifier_is_truncated_sha256_of_public_key() -> TestResult {
    assert!(
        PAA_WITHOUT_SKID_DER_HEX.contains(PAA_WITHOUT_SKID_PUBLIC_KEY_HEX),
        "vector consistency: the public key literal must be the certificate's key"
    );
    let public_key = hex_bytes(PAA_WITHOUT_SKID_PUBLIC_KEY_HEX)?;
    assert_eq!(
        compute_key_identifier(&public_key),
        hex_array::<20>(PAA_WITHOUT_SKID_KEY_IDENTIFIER_HEX)?,
        "certificate key identifier drifted from truncated SHA-256"
    );
    Ok(())
}

#[tokio::test]
async fn certificates_dir_imports_pem_paa_certificates_under_their_key_identifiers() -> TestResult {
    let scratch = ScopedScratchDir::new("compat-certificates-dir")?;
    let certificates_dir = scratch.path().join("certificates");
    fs::create_dir_all(&certificates_dir)?;
    let bundle_path = certificates_dir.join("kat-bundle.paa.pem");
    fs::write(
        &bundle_path,
        format!("{PAA_WITHOUT_SKID_PEM}{PAA_WITH_SKID_PEM}"),
    )?;

    let store = MemoryControllerStore::new();
    let report = import_certificates_dir(&certificates_dir, &store).await?;
    assert_eq!(report.imported_files, vec![bundle_path.clone()]);
    assert!(report.skipped_invalid_files.is_empty());
    assert_eq!(report.imported_cert_count, 2);
    assert!(!bundle_path.exists(), "imported PEM files are unlinked");

    let without_skid = store
        .get_dcl_paa_cert(&hex_array(PAA_WITHOUT_SKID_KEY_IDENTIFIER_HEX)?)
        .await?
        .ok_or("PAA without SKID is not cached under its SHA-256 key identifier")?;
    assert_eq!(without_skid.der_bytes, hex_bytes(PAA_WITHOUT_SKID_DER_HEX)?);
    assert_eq!(without_skid.subject, PAA_WITHOUT_SKID_SUBJECT);
    assert_eq!(without_skid.serial_number, PAA_WITHOUT_SKID_SERIAL_HEX);
    assert!(without_skid.is_root);
    assert_eq!(without_skid.dcl_net, DclNetKind::TestNet);

    let with_skid = store
        .get_dcl_paa_cert(&hex_array(PAA_WITH_SKID_SUBJECT_KEY_ID_HEX)?)
        .await?
        .ok_or("PAA with SKID is not cached under its SubjectKeyIdentifier extension")?;
    assert_eq!(with_skid.der_bytes, hex_bytes(PAA_WITH_SKID_DER_HEX)?);
    assert_eq!(with_skid.subject, PAA_WITH_SKID_SUBJECT);
    assert_eq!(with_skid.serial_number, PAA_WITH_SKID_SERIAL_HEX);
    assert!(with_skid.is_root);
    assert_eq!(with_skid.dcl_net, DclNetKind::TestNet);
    assert!(
        store
            .get_dcl_paa_cert(&hex_array(PAA_WITH_SKID_DERIVED_KEY_IDENTIFIER_HEX)?)
            .await?
            .is_none(),
        "a declared SubjectKeyIdentifier must win over the derived key identifier"
    );
    Ok(())
}

// ============================================================================
// 3. `chip.json` P-256 Keys in Raw, SEC1, and PKCS#8 Form
// ============================================================================

/// Message OpenSSL signed with every key below (`printf '%s' '<message>' > msg.bin`, then
/// `openssl dgst -sha256 -sign <key> msg.bin`).
const ECDSA_MESSAGE: &[u8] = b"matter-rs-server compat_persisted_formats chip.json ECDSA message";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CaKeySlot {
    RootCa,
    Ica,
}

/// One `chip.json` `sdk-config` key vector. Every vector uses its own P-256 key from
/// `openssl genpkey -algorithm EC -pkeyopt ec_paramgen_curve:P-256`; Python `cryptography`
/// loaded each PEM key and agreed with every value below.
struct ChipJsonKeyVector {
    form: &'static str,
    sdk_config_key: &'static str,
    set_index: u32,
    slot: CaKeySlot,
    /// `base64 -w0` of the encoded keypair (padded standard alphabet, as `chip.json` stores it).
    encoded_base64: &'static str,
    /// Private scalar `d` (`openssl pkey -noout -text`, `priv:`).
    secret_key_hex: &'static str,
    /// Uncompressed SEC1 public key (`openssl pkey -pubout -outform DER | tail -c 65 | xxd -p`).
    public_key_hex: &'static str,
    /// `r || s` of OpenSSL's signature over [`ECDSA_MESSAGE`] (its DER converted with Python
    /// `cryptography`'s `decode_dss_signature`). A verification input only, never compared.
    openssl_signature_hex: &'static str,
}

const CHIP_JSON_KEY_VECTORS: [ChipJsonKeyVector; 4] = [
    // CHIP SDK raw 97-byte layout `0x04 || X || Y || d`, concatenated from the OpenSSL public
    // key and scalar. OpenSSL's signature for this key is low-S.
    ChipJsonKeyVector {
        form: "raw 97-byte",
        sdk_config_key: "ExampleOpCredsCAKey1",
        set_index: 1,
        slot: CaKeySlot::RootCa,
        encoded_base64: concat!(
            "BCdQCneqFV6vysPGMbCz6KEbpCiIeaMzGBIhSM2kNihUjugjPO382rSmW6v+2UBX",
            "DAlP+xvol2LjWwEP0D5ddqQB/eqEwMZoDlpNz8+Uos3X0yTMB9qTMm5J93GGNaVc",
            "wA==",
        ),
        secret_key_hex: "01fdea84c0c6680e5a4dcfcf94a2cdd7d324cc07da93326e49f7718635a55cc0",
        public_key_hex: concat!(
            "04",
            "27500a77aa155eafcac3c631b0b3e8a11ba4288879a33318122148cda4362854",
            "8ee8233cedfcdab4a65babfed940570c094ffb1be89762e35b010fd03e5d76a4",
        ),
        openssl_signature_hex: concat!(
            "e328f5f72702e365c11974c544eada321ad752284a2bb939efa2dce1ad7fb018",
            "0bddee7eb61a6b838d673cdc6398e2018e3ce0962c0014915399f335363bbc1d",
        ),
    },
    // SEC1 `ECPrivateKey` DER with the named-curve parameters `[0]` and the public key `[1]`
    // (`openssl ec -outform DER`), the layout `p256` 0.14 writes. High-S OpenSSL signature.
    ChipJsonKeyVector {
        form: "SEC1 with curve OID",
        sdk_config_key: "ExampleOpCredsICAKey1",
        set_index: 1,
        slot: CaKeySlot::Ica,
        encoded_base64: concat!(
            "MHcCAQEEIML8koF/OsVCfBTfTLBsfG4H2/WmV20vnRe2ke37YUaqoAoGCCqGSM49",
            "AwEHoUQDQgAE7W9EYVFzU+F8ZdgeamFJcOi1y3XMdrLYoVDawbJxR1z7RNxGd3LR",
            "z+09rt64ICBRVMUtsmnzA90Cw1ISf/0LRw==",
        ),
        secret_key_hex: "c2fc92817f3ac5427c14df4cb06c7c6e07dbf5a6576d2f9d17b691edfb6146aa",
        public_key_hex: concat!(
            "04",
            "ed6f4461517353e17c65d81e6a614970e8b5cb75cc76b2d8a150dac1b271475c",
            "fb44dc467772d1cfed3daedeb820205154c52db269f303dd02c352127ffd0b47",
        ),
        openssl_signature_hex: concat!(
            "a430f98dcb217dcfa512ab16368da20b539ea3f0345d2b5f84beb8e676a8214b",
            "e6aef1e360161a02549e43cadce85cab489d3fefe75d9ad8b92de44984ffb797",
        ),
    },
    // SEC1 `ECPrivateKey` DER without parameters but with the public key `[1]`, the layout
    // `p256` 0.13 writes: RFC 5915 `30 6b 02 01 01 04 20 <d> a1 44 03 42 00 <public key>`,
    // assembled with Python from the OpenSSL scalar and public key (`openssl asn1parse` confirms
    // the structure). High-S OpenSSL signature.
    ChipJsonKeyVector {
        form: "SEC1 without curve OID",
        sdk_config_key: "ExampleOpCredsCAKey2",
        set_index: 2,
        slot: CaKeySlot::RootCa,
        encoded_base64: concat!(
            "MGsCAQEEIFbyQJL/IjF1885jUclQEvKS0Y7VtUGUuvCau9FFe1qBoUQDQgAEj5Dc",
            "qEr3cw/j4qZvHbLZqubDX+V+URZm4eEcYmWVC2PyV22qf3cyMct5ihNGUP6zwzH7",
            "R4m9+8zu+Ke4lfUzcg==",
        ),
        secret_key_hex: "56f24092ff223175f3ce6351c95012f292d18ed5b54194baf09abbd1457b5a81",
        public_key_hex: concat!(
            "04",
            "8f90dca84af7730fe3e2a66f1db2d9aae6c35fe57e511666e1e11c6265950b63",
            "f2576daa7f773231cb798a134650feb3c331fb4789bdfbcceef8a7b895f53372",
        ),
        openssl_signature_hex: concat!(
            "ba42b887f5811ef5662248ffb3a2dbd7a91494ffe65af8f5598205bdd1a81f2c",
            "cd6b14815426d497f5ca2e1cb37e392437b410b747e96356b1315e6a704e0c89",
        ),
    },
    // PKCS#8 `PrivateKeyInfo` DER wrapping a parameterless SEC1 key with the public key
    // (`openssl pkey -outform DER`; its outer SEQUENCE uses a long-form length). High-S
    // OpenSSL signature.
    ChipJsonKeyVector {
        form: "PKCS#8",
        sdk_config_key: "ExampleOpCredsICAKey2",
        set_index: 2,
        slot: CaKeySlot::Ica,
        encoded_base64: concat!(
            "MIGHAgEAMBMGByqGSM49AgEGCCqGSM49AwEHBG0wawIBAQQgCQxav78G3D38iCvK",
            "TVqV6ZPzqDZjjRckET9ADwLUCp+hRANCAARbgRHIEsQdL21n8vtGsMHzuwZ68OUp",
            "938sL3+yxWo0QnsaSj3bGIO0Ah9KSnLFfdBSL0y+Y1VgizPId5MyyVYm",
        ),
        secret_key_hex: "090c5abfbf06dc3dfc882bca4d5a95e993f3a836638d1724113f400f02d40a9f",
        public_key_hex: concat!(
            "04",
            "5b8111c812c41d2f6d67f2fb46b0c1f3bb067af0e529f77f2c2f7fb2c56a3442",
            "7b1a4a3ddb1883b4021f4a4a72c57dd0522f4cbe6355608b33c8779332c95626",
        ),
        openssl_signature_hex: concat!(
            "d87548241cd4ff8a5d4098d0fac21a1378bc0fdedad2b7a66cac8fb34e6338a6",
            "b7dcafca511e92b97d10cb22b971443771de3bd28be8c49ca30048cfb098fe24",
        ),
    },
];

#[test]
fn legacy_chip_json_p256_keys_parse_in_raw_sec1_and_pkcs8_form() -> TestResult {
    let scratch = ScopedScratchDir::new("compat-chip-json-keys")?;
    write_chip_json(
        scratch.path(),
        CHIP_JSON_KEY_VECTORS
            .iter()
            .map(|v| (v.sdk_config_key.to_string(), v.encoded_base64.into()))
            .collect(),
    )?;

    let chip_config = LegacyDataLoader::new(scratch.path(), 0xFFF1, 1)
        .load_chip_config()?
        .ok_or("LegacyDataLoader did not find chip.json")?;
    assert_eq!(
        chip_config
            .ca_credentials
            .keys()
            .copied()
            .collect::<Vec<_>>(),
        vec![1, 2]
    );

    for vector in &CHIP_JSON_KEY_VECTORS {
        let form = vector.form;
        let set = chip_config
            .ca_credentials
            .get(&vector.set_index)
            .ok_or_else(|| format!("{form}: missing credential set {}", vector.set_index))?;
        let keypair = match vector.slot {
            CaKeySlot::RootCa => set.root_ca_key.as_ref(),
            CaKeySlot::Ica => set.ica_key.as_ref(),
        }
        .ok_or_else(|| format!("{form}: `{}` was not parsed", vector.sdk_config_key))?;

        let expected_public_key = hex_array::<65>(vector.public_key_hex)?;
        assert_eq!(
            keypair.secret_key.as_bytes(),
            &hex_array::<32>(vector.secret_key_hex)?,
            "{form}: private scalar"
        );
        assert_eq!(
            keypair.public_key.as_bytes(),
            &expected_public_key,
            "{form}: derived public key"
        );

        // A signature made with the parsed secret key verifies under OpenSSL's public key, and
        // fails for any other message, so the verification is not vacuous.
        let signature = sign_p256(keypair.secret_key.as_ref(), ECDSA_MESSAGE)?;
        verify_p256(
            CanonPkcPublicKeyRef::try_from_slice(&expected_public_key)?,
            ECDSA_MESSAGE,
            signature.as_ref(),
        )
        .map_err(|e| format!("{form}: signature by the parsed key does not verify: {e}"))?;
        assert!(
            verify_p256(
                CanonPkcPublicKeyRef(&expected_public_key),
                b"a different message",
                signature.as_ref(),
            )
            .is_err(),
            "{form}: verification must fail for a different message"
        );

        // OpenSSL's signature verifies under the parsed public key.
        let openssl_signature = hex_array::<64>(vector.openssl_signature_hex)?;
        verify_p256(
            keypair.public_key.as_ref(),
            ECDSA_MESSAGE,
            CanonPkcSignatureRef(&openssl_signature),
        )
        .map_err(|e| format!("{form}: OpenSSL signature does not verify: {e}"))?;
    }
    Ok(())
}

// ============================================================================
// 4. Strict Padded Standard base64 in `chip.json`
// ============================================================================

/// `sdk-config` values that must decode to exactly these bytes: the RFC 4648 Section 10 test
/// vectors (`BASE64("")` through `BASE64("foobar")`), plus `+/+/`, which needs both
/// non-alphanumeric symbols of the standard alphabet (Python
/// `base64.b64encode(bytes([0xfb, 0xff, 0xbf]))`).
const PADDED_STANDARD_BASE64_VECTORS: [(&str, &str, &[u8]); 8] = [
    ("kat-rfc4648-empty", "", b""),
    ("kat-rfc4648-f", "Zg==", b"f"),
    ("kat-rfc4648-fo", "Zm8=", b"fo"),
    ("kat-rfc4648-foo", "Zm9v", b"foo"),
    ("kat-rfc4648-foob", "Zm9vYg==", b"foob"),
    ("kat-rfc4648-fooba", "Zm9vYmE=", b"fooba"),
    ("kat-rfc4648-foobar", "Zm9vYmFy", b"foobar"),
    ("kat-standard-alphabet", "+/+/", &[0xfb, 0xff, 0xbf]),
];

/// `sdk-config` values strict padded standard base64 must reject: the RFC 4648 Section 10 vectors
/// with their `=` padding removed, and `-_-_`, the URL-safe spelling of `+/+/`. Python
/// `base64.b64decode(value, validate=True)` rejects each of them too.
const REJECTED_BASE64_VECTORS: [&str; 5] = ["Zg", "Zm8", "Zm9vYg", "Zm9vYmE", "-_-_"];

#[test]
fn legacy_chip_json_accepts_padded_standard_base64() -> TestResult {
    let scratch = ScopedScratchDir::new("compat-chip-json-base64-accepted")?;
    write_chip_json(
        scratch.path(),
        PADDED_STANDARD_BASE64_VECTORS
            .iter()
            .map(|(key, encoded, _)| (key.to_string(), (*encoded).into()))
            .collect(),
    )?;

    let chip_config = LegacyDataLoader::new(scratch.path(), 0xFFF1, 1)
        .load_chip_config()?
        .ok_or("LegacyDataLoader did not find chip.json")?;
    for (key, encoded, expected) in PADDED_STANDARD_BASE64_VECTORS {
        assert_eq!(
            chip_config.generic_keys.get(key).map(Vec::as_slice),
            Some(expected),
            "`{encoded}` must decode to {expected:02x?}"
        );
    }
    Ok(())
}

#[test]
fn legacy_chip_json_rejects_unpadded_and_url_safe_base64() -> TestResult {
    let scratch = ScopedScratchDir::new("compat-chip-json-base64-rejected")?;
    for (index, encoded) in REJECTED_BASE64_VECTORS.into_iter().enumerate() {
        let storage_dir = scratch.path().join(format!("vector-{index}"));
        fs::create_dir_all(&storage_dir)?;
        let mut sdk_config = serde_json::Map::new();
        sdk_config.insert("kat-rejected".to_string(), encoded.into());
        write_chip_json(&storage_dir, sdk_config)?;

        match LegacyDataLoader::new(&storage_dir, 0xFFF1, 1).load_chip_config() {
            Err(LegacyMigrationError::Codec(reason)) => assert!(
                reason.contains("invalid base64 for sdk-config key `kat-rejected`"),
                "`{encoded}` was rejected for another reason: {reason}"
            ),
            other => {
                return Err(
                    format!("`{encoded}` must be rejected as base64, got {other:?}").into(),
                );
            }
        }
    }
    Ok(())
}

// ============================================================================
// 5. Redacted InvokeDedupKey Digest
// ============================================================================

/// Fixed `device_command` payload for Group Key Management (cluster 63) `KeySetWrite` as a client
/// sends it: object keys unsorted, carrying a dummy epoch key that diagnostics must never show.
const KEY_SET_WRITE_PAYLOAD_JSON: &str = r#"{
  "groupKeySet": {
    "groupKeySetId": 42,
    "groupKeySecurityPolicy": 0,
    "epochKey0": "hex:d0d1d2d3d4d5d6d7d8d9dadbdcdddedf",
    "epochStartTime0": 2220000,
    "epochKey1": null,
    "epochStartTime1": null,
    "epochKey2": null,
    "epochStartTime2": null
  }
}"#;

/// The dummy epoch key inside [`KEY_SET_WRITE_PAYLOAD_JSON`].
const KEY_SET_WRITE_EPOCH_KEY_HEX: &str = "d0d1d2d3d4d5d6d7d8d9dadbdcdddedf";

/// Canonical form of [`KEY_SET_WRITE_PAYLOAD_JSON`] (object keys sorted, compact separators), from
/// Python `json.dumps(json.loads(payload), sort_keys=True, separators=(",", ":"))`.
const KEY_SET_WRITE_CANONICAL_PAYLOAD: &str = concat!(
    r#"{"groupKeySet":{"epochKey0":"hex:d0d1d2d3d4d5d6d7d8d9dadbdcdddedf","epochKey1":null,"#,
    r#""epochKey2":null,"epochStartTime0":2220000,"epochStartTime1":null,"#,
    r#""epochStartTime2":null,"groupKeySecurityPolicy":0,"groupKeySetId":42}}"#,
);

/// `printf '%s' "$KEY_SET_WRITE_CANONICAL_PAYLOAD" | sha256sum`, matching Python `hashlib.sha256`.
const KEY_SET_WRITE_PAYLOAD_SHA256_HEX: &str =
    "a9407ab3d9bb369dc056e5646bd0e72ad80cf530316a9a71bb8223a02f7345ce";

/// Redacted key for node 7, endpoint 0, cluster 63 in the documented
/// `<node_id>:<endpoint_id>:<cluster_id>:<command_name>:sha256:<hex>` form (the command name
/// lowercased to its alphanumerics), ending in the digest above.
const KEY_SET_WRITE_REDACTED_DEDUP_KEY: &str =
    "7:0:63:keysetwrite:sha256:a9407ab3d9bb369dc056e5646bd0e72ad80cf530316a9a71bb8223a02f7345ce";

fn kat_server_info() -> ServerInfoMessage {
    ServerInfoMessage {
        fabric_id: 1,
        compressed_fabric_id: 0x1122_3344_5566_7788,
        fabric_index: 1,
        schema_version: SCHEMA_VERSION,
        min_supported_schema_version: MIN_SUPPORTED_SCHEMA_VERSION,
        sdk_version: "matter-server/0.1.0 (rs-matter-controller/0.1.0)".to_string(),
        wifi_credentials_set: false,
        wifi_ssid: None,
        thread_credentials_set: false,
        bluetooth_enabled: false,
        ble_proxy_enabled: false,
        controller_node_id: Some(112_233),
    }
}

#[tokio::test]
async fn invoke_dedup_key_redacts_device_command_payload_to_known_sha256_digest() -> TestResult {
    let payload: serde_json::Value = serde_json::from_str(KEY_SET_WRITE_PAYLOAD_JSON)?;
    let dedup_key = build_device_command_dedup_key(7, 0, 63, "KeySetWrite", &payload);
    assert_eq!(dedup_key.payload_json, KEY_SET_WRITE_CANONICAL_PAYLOAD);
    assert_eq!(
        dedup_key.payload_sha256_hex(),
        KEY_SET_WRITE_PAYLOAD_SHA256_HEX
    );
    assert_eq!(dedup_key.to_string(), KEY_SET_WRITE_REDACTED_DEDUP_KEY);

    // The WebSocket Session diagnostic snapshot shows the same redacted key while in flight.
    let session = Arc::new(WebSocketSession::new(
        "sess-compat-dedup-kat",
        "loopback",
        &kat_server_info(),
    )?);
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let invoke = tokio::spawn({
        let session = Arc::clone(&session);
        let started = Arc::clone(&started);
        let release = Arc::clone(&release);
        async move {
            session
                .deduplicate_unicast_invoke(dedup_key, || async move {
                    started.notify_one();
                    release.notified().await;
                    Ok(serde_json::json!({"ok": true}))
                })
                .await
        }
    });
    started.notified().await;

    let snapshot = session.diagnostic_snapshot();
    assert_eq!(
        snapshot.in_flight_dedup_keys,
        vec![KEY_SET_WRITE_REDACTED_DEDUP_KEY.to_string()]
    );
    assert!(!serde_json::to_string(&snapshot)?.contains(KEY_SET_WRITE_EPOCH_KEY_HEX));

    release.notify_one();
    assert_eq!(invoke.await?, Ok(serde_json::json!({"ok": true})));
    assert!(
        session
            .diagnostic_snapshot()
            .in_flight_dedup_keys
            .is_empty()
    );
    Ok(())
}
