//! Shared harness for the suites in `crates/rs-matter-ws-controller/tests/`: the workspace root and
//! scratch directories under `<workspace>/target/`, removed on drop.
//!
//! A suite includes it with `mod support;`:
//!
//! ```ignore
//! mod support;
//!
//! use support::ScopedScratchDir;
//!
//! let scratch = ScopedScratchDir::new("my-suite");
//! fs::write(scratch.path().join("chip.json"), b"{}").expect("write chip.json");
//! ```
//!
//! It is the server-free counterpart of `crates/matter-rs-server/tests/support/mod.rs`, which these
//! suites cannot include: that harness imports `matter_rs_server`, and `matter-rs-server` depends
//! on `rs-matter-ws-controller`, never the reverse (ADR-0001). Its scratch directories use `std`
//! only; the helpers for the python-matter-server fixture set at its end also use `serde_json`,
//! `hex`, and the certificate types of `rs-matter-controller`.
//!
//! Scratch directories live under `target/test-scratch/` (or another directory under `target/`,
//! see [`ScopedScratchDir::new_in`]), and the module refuses a path outside `<workspace>/target/`.
//! So a test writes neither into `fixtures/`, which stays byte-identical
//! (`fixtures/compat/README.md`), nor into this crate's own `target/`, which git does not ignore.
//! No suite of this crate binds a Unix domain socket. One that needs to adds a short socket
//! directory here, as `support::ShortSocketDir` of the `matter-rs-server` harness does, because a
//! path under `target/` grows with the workspace path and can exceed `SUN_LEN`.
//!
//! Each file under `tests/` is its own crate and uses only part of this module, so the module
//! allows `dead_code` for itself. That keeps a suite down to the one `mod support;` line and needs
//! no support crate, which would be a manifest change (rule 8 of `docs/agents/parallel-work.md`).
#![allow(
    dead_code,
    reason = "each suite under tests/ is its own crate and uses only part of this module"
)]

use std::collections::BTreeMap;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use rs_matter_controller::rs_matter::cert::{DecodedMatterCert, MatterCertSubject};
use serde_json::{Value, json};

/// The workspace root, two levels above this crate's manifest directory.
pub fn workspace_root() -> PathBuf {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    manifest_dir
        .parent()
        .and_then(Path::parent)
        .unwrap_or_else(|| panic!("no workspace root above {}", manifest_dir.display()))
        .to_path_buf()
}

static SCRATCH_SEQ: AtomicU64 = AtomicU64::new(1);

/// A fresh directory `target/test-scratch/<prefix>-<pid>-<seq>`, removed with its contents on
/// drop.
pub struct ScopedScratchDir {
    path: PathBuf,
}

impl ScopedScratchDir {
    /// Create the directory, first removing one that an earlier process with the same ID left.
    pub fn new(prefix: &str) -> Self {
        Self::new_in("test-scratch", prefix)
    }

    /// [`ScopedScratchDir::new`] in `target/<dir_name>/` instead of `target/test-scratch/`.
    /// Panics with the path when the stale directory cannot be removed, when the directory cannot
    /// be created, or when it would lie outside `<workspace>/target/`.
    pub fn new_in(dir_name: &str, prefix: &str) -> Self {
        let seq = SCRATCH_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = workspace_root()
            .join("target")
            .join(dir_name)
            .join(format!("{prefix}-{}-{seq}", std::process::id()));
        assert_under_target(&path);
        if path.exists() {
            fs::remove_dir_all(&path)
                .unwrap_or_else(|e| panic!("remove stale {}: {e}", path.display()));
        }
        fs::create_dir_all(&path).unwrap_or_else(|e| panic!("create {}: {e}", path.display()));
        Self { path }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for ScopedScratchDir {
    fn drop(&mut self) {
        drop(fs::remove_dir_all(&self.path));
    }
}

/// Panic unless `path` lies under `<workspace>/target/`, where scratch directories belong, with no
/// `..` component that could lead out of it.
fn assert_under_target(path: &Path) {
    let target_dir = workspace_root().join("target");
    assert!(
        path.starts_with(&target_dir) && !path.components().any(|c| c == Component::ParentDir),
        "{} is outside {}: tests write only to scratch directories under target/",
        path.display(),
        target_dir.display()
    );
}

// ============================================================================
// The python-matter-server 8.1.2 fixture set (ticket 32)
// ============================================================================

/// The python-matter-server 8.1.2 set, `fixtures/compat/python-matter-server-8.1.2/` (ticket 32):
/// Legacy Data Stores that python-matter-server 8.1.2 and the CHIP SDK it pins wrote, with their
/// expectations. Tests only read it.
pub fn python_matter_server_set_dir() -> PathBuf {
    workspace_root()
        .join("fixtures")
        .join("compat")
        .join("python-matter-server-8.1.2")
}

/// `expected/<file_name>` of the python-matter-server set, parsed as JSON.
pub fn read_python_matter_server_expected(file_name: &str) -> Value {
    let path = python_matter_server_set_dir()
        .join("expected")
        .join(file_name);
    let bytes = fs::read(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    serde_json::from_slice(&bytes).unwrap_or_else(|e| panic!("parse {}: {e}", path.display()))
}

/// A Matter distinguished name as sorted `[attribute, hex digits]` pairs, the form of the
/// python-matter-server set's `expected/fabric-certificates.json`.
pub fn sorted_dn(pairs: Vec<(&str, String)>) -> Value {
    let mut dn: Vec<(String, String)> = pairs
        .into_iter()
        .map(|(name, value)| (name.to_string(), value))
        .collect();
    dn.sort();
    json!(dn)
}

/// A distinguished name of `expected/fabric-certificates.json`, sorted as [`sorted_dn`] sorts.
pub fn sorted_expected_dn(dn: &Value) -> Value {
    let text = |value: &Value| {
        value
            .as_str()
            .unwrap_or_else(|| panic!("DN text expected, got {value}"))
            .to_string()
    };
    let mut pairs: Vec<(String, String)> = dn
        .as_array()
        .unwrap_or_else(|| panic!("DN array expected, got {dn}"))
        .iter()
        .map(|pair| (text(&pair[0]), text(&pair[1])))
        .collect();
    pairs.sort();
    json!(pairs)
}

/// The fields of a decoded certificate that `expected/fabric-certificates.json` also holds, named
/// as there. An ID reads as 16 uppercase hex digits and a CASE Authenticated Tag as 8, as the CHIP
/// SDK writes them in X.509 (`src/credentials/CHIPCert.h:49-50` at `v1.4.2.0`).
pub fn certificate_fields(certificate: &DecodedMatterCert) -> BTreeMap<&'static str, Value> {
    let id = |value: u64| format!("{value:016X}");
    let subject = match &certificate.subject {
        MatterCertSubject::Rcac { rcac_id, fabric_id } => {
            let mut dn = vec![("matter-rcac-id", id(*rcac_id))];
            dn.extend(fabric_id.map(|fabric| ("matter-fabric-id", id(fabric))));
            dn
        }
        MatterCertSubject::Icac { icac_id, fabric_id } => {
            let mut dn = vec![("matter-icac-id", id(*icac_id))];
            dn.extend(fabric_id.map(|fabric| ("matter-fabric-id", id(fabric))));
            dn
        }
        MatterCertSubject::Noc {
            node_id,
            fabric_id,
            cat_ids,
        } => {
            let mut dn = vec![
                ("matter-node-id", id(*node_id)),
                ("matter-fabric-id", id(*fabric_id)),
            ];
            dn.extend(
                cat_ids
                    .iter()
                    .map(|cat| ("matter-noc-cat", format!("{cat:08X}"))),
            );
            dn
        }
    };
    let mut issuer = Vec::new();
    issuer.extend(
        certificate
            .issuer_rcac_id
            .map(|rcac| ("matter-rcac-id", id(rcac))),
    );
    issuer.extend(
        certificate
            .issuer_icac_id
            .map(|icac| ("matter-icac-id", id(icac))),
    );
    BTreeMap::from([
        ("public_key", json!(hex::encode(certificate.pubkey))),
        ("subject", sorted_dn(subject)),
        ("issuer", sorted_dn(issuer)),
        ("serial", json!(hex::encode(&certificate.serial_num))),
        ("not_before_matter_epoch_s", json!(certificate.not_before)),
        ("not_after_matter_epoch_s", json!(certificate.not_after)),
        (
            "subject_key_identifier",
            json!(hex::encode(certificate.subject_key_id)),
        ),
        (
            "authority_key_identifier",
            json!(hex::encode(certificate.authority_key_id)),
        ),
    ])
}

/// The expected value of `field` in one form of one certificate of
/// `expected/fabric-certificates.json`, with a distinguished name sorted as [`sorted_dn`] sorts.
pub fn expected_certificate_field(expected: &Value, field: &str) -> Value {
    match field {
        "subject" | "issuer" => sorted_expected_dn(&expected[field]),
        _ => expected[field].clone(),
    }
}
