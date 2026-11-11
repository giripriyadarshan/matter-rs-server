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
//! on `rs-matter-ws-controller`, never the reverse (ADR-0001). This one uses `std` only.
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

use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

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
