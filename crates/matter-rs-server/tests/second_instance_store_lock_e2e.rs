//! A Matter Server never falls back to an empty store (ticket 24): while Matter Server A runs,
//! a second Matter Server B on the same storage path fails to start, and so does a Matter Server
//! whose `controller.redb` is unreadable. Both fail with
//! `ServerError::ControllerStoreUnavailable` before they touch the storage directory.
//!
//! Both tests run on scratch copies of the committed golden storage set
//! (`fixtures/compat/golden-storage/`) under `target/test-scratch/` and leave `fixtures/`
//! byte-identical.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeMap;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use matter_rs_server::server::{ControllerStoreUnavailableReason, DEFAULT_SEAL_KEY_FILE};
use matter_rs_server::{CliOptions, MatterServer, MatterServerBuilder, ServerError};
use rs_matter_controller::virtual_net::VirtualFabricNetwork;
use rs_matter_ws_client::MatterWsClient;

const SERVER_ID: &str = "server-1-fff1";
const CONTROLLER_STORE_FILE: &str = "controller.redb";
/// Locked by the Matter Server that holds `controller.redb`, and records that server's PID.
const CONTROLLER_STORE_LOCK_FILE: &str = "controller.redb.lock";

/// What the removed fallback (`DirControllerStore`) created next to `controller.redb`.
const FALLBACK_STORE_ENTRIES: [&str; 6] = [
    "fabric.json",
    "nodes",
    "schema_info.json",
    "dcl",
    "ota",
    "rs_matter_kv",
];

static SCRATCH_SEQ: AtomicU64 = AtomicU64::new(1);

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("workspace root")
        .to_path_buf()
}

struct ScratchDir {
    path: PathBuf,
}

impl ScratchDir {
    fn new(prefix: &str) -> Self {
        let seq = SCRATCH_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = workspace_root()
            .join("target")
            .join("test-scratch")
            .join(format!("{prefix}-{}-{seq}", std::process::id()));
        if path.exists() {
            fs::remove_dir_all(&path).expect("clear stale scratch dir");
        }
        fs::create_dir_all(&path).expect("create scratch dir under target/test-scratch");
        Self { path }
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        drop(fs::remove_dir_all(&self.path));
    }
}

fn copy_dir_recursive(src: &Path, dst: &Path) {
    fs::create_dir_all(dst).expect("create copy destination");
    for entry in fs::read_dir(src).expect("read copy source") {
        let entry = entry.expect("dir entry");
        let target = dst.join(entry.file_name());
        if entry.file_type().expect("file type").is_dir() {
            copy_dir_recursive(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), &target).expect("copy fixture file");
        }
    }
}

/// Copy the committed golden `storage/` tree, with `seal-master.key.bin` as `seal-master.key`,
/// into `<scratch>/storage` and return that path.
fn copy_golden_storage(scratch: &ScratchDir) -> PathBuf {
    let set_dir = workspace_root()
        .join("fixtures")
        .join("compat")
        .join("golden-storage");
    let storage_dir = scratch.path.join("storage");
    copy_dir_recursive(&set_dir.join("storage"), &storage_dir);
    fs::copy(
        set_dir.join("seal-master.key.bin"),
        storage_dir.join(DEFAULT_SEAL_KEY_FILE),
    )
    .expect("copy seal key fixture to seal-master.key");
    storage_dir
}

fn local_options(storage_dir: &Path) -> CliOptions {
    CliOptions::parse_from([
        "matter-server",
        "--storage-path",
        storage_dir.to_str().expect("UTF-8 storage path"),
        "--port",
        "0",
        "--listen-address",
        "127.0.0.1",
    ])
    .expect("parse CLI options")
}

fn matter_server_builder(storage_dir: &Path) -> MatterServerBuilder {
    MatterServerBuilder::new(local_options(storage_dir))
        .with_virtual_network(Arc::new(VirtualFabricNetwork::new()))
}

#[derive(Debug, PartialEq, Eq)]
enum StorageEntry {
    Directory,
    File(Vec<u8>),
    /// A `controller.redb` that a running Matter Server owns and may write at any time.
    LiveStore,
}

/// Every directory and file under `dir` with the bytes of each file, except those of `live_store`.
fn snapshot_storage(dir: &Path, live_store: Option<&Path>) -> BTreeMap<PathBuf, StorageEntry> {
    fn walk(dir: &Path, live_store: Option<&Path>, out: &mut BTreeMap<PathBuf, StorageEntry>) {
        for entry in fs::read_dir(dir).expect("read storage dir") {
            let path = entry.expect("dir entry").path();
            if path.is_dir() {
                walk(&path, live_store, out);
                out.insert(path, StorageEntry::Directory);
            } else if Some(path.as_path()) == live_store {
                out.insert(path, StorageEntry::LiveStore);
            } else {
                let bytes = fs::read(&path).expect("read storage file");
                out.insert(path, StorageEntry::File(bytes));
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, live_store, &mut out);
    out
}

fn assert_storage_unchanged(
    before: &BTreeMap<PathBuf, StorageEntry>,
    after: &BTreeMap<PathBuf, StorageEntry>,
    failed_start: &str,
) {
    let added: Vec<&PathBuf> = after.keys().filter(|p| !before.contains_key(*p)).collect();
    let removed: Vec<&PathBuf> = before.keys().filter(|p| !after.contains_key(*p)).collect();
    let changed: Vec<&PathBuf> = before
        .iter()
        .filter(|(path, entry)| after.get(*path).is_some_and(|now| now != *entry))
        .map(|(path, _)| path)
        .collect();
    assert!(
        added.is_empty() && removed.is_empty() && changed.is_empty(),
        "{failed_start} changed the storage directory: added {added:?}, removed {removed:?}, \
         changed {changed:?}"
    );
}

fn fallback_store_entries(server_dir: &Path) -> Vec<&'static str> {
    FALLBACK_STORE_ENTRIES
        .into_iter()
        .filter(|name| server_dir.join(name).exists())
        .collect()
}

/// Server Info and the sorted Commissioned Node IDs that `server` serves to a new WebSocket Session.
async fn served_server_info_and_node_ids(server: &MatterServer) -> (serde_json::Value, Vec<u64>) {
    let client = MatterWsClient::connect(&server.ws_url().expect("ws url"))
        .await
        .expect("connect MatterWsClient");
    let server_info = serde_json::to_value(client.server_info()).expect("Server Info JSON");
    let mut node_ids: Vec<u64> = client
        .start_listening()
        .await
        .expect("start_listening")
        .iter()
        .map(|node| node.node_id)
        .collect();
    node_ids.sort_unstable();
    (server_info, node_ids)
}

#[tokio::test]
async fn second_matter_server_on_a_running_servers_storage_path_fails_and_changes_nothing() {
    let scratch = ScratchDir::new("second-instance-store-lock");
    let storage_dir = copy_golden_storage(&scratch);
    let server_dir = storage_dir.join(SERVER_ID);
    let store_path = server_dir.join(CONTROLLER_STORE_FILE);

    let server_a = matter_server_builder(&storage_dir)
        .start()
        .await
        .expect("start Matter Server A on a scratch copy of the golden storage");
    let (server_info_before, node_ids_before) = served_server_info_and_node_ids(&server_a).await;
    assert!(
        !node_ids_before.is_empty(),
        "A serves the migrated Commissioned Nodes"
    );
    let storage_before = snapshot_storage(&storage_dir, Some(&store_path));

    let err = match matter_server_builder(&storage_dir).start().await {
        Ok(_server_b) => panic!(
            "Matter Server B started on the storage path of running Matter Server A; fallback \
             store entries next to controller.redb: {:?}",
            fallback_store_entries(&server_dir)
        ),
        Err(err) => err,
    };
    let message = err.to_string();
    match err {
        ServerError::ControllerStoreUnavailable { path, reason } => {
            assert_eq!(path, store_path);
            assert_eq!(
                reason,
                ControllerStoreUnavailableReason::HeldByAnotherMatterServer {
                    holder_pid: Some(std::process::id()),
                }
            );
        }
        other => panic!("expected ServerError::ControllerStoreUnavailable, got {other:?}"),
    }
    assert!(
        message.contains(&store_path.display().to_string()),
        "the error names controller.redb: {message}"
    );
    assert!(
        message.contains(&format!("PID {}", std::process::id())),
        "the error names the process that holds the store: {message}"
    );

    assert_eq!(fallback_store_entries(&server_dir), Vec::<&str>::new());
    assert_storage_unchanged(
        &storage_before,
        &snapshot_storage(&storage_dir, Some(&store_path)),
        "the failed start of B",
    );
    let (server_info_after, node_ids_after) = served_server_info_and_node_ids(&server_a).await;
    assert_eq!(server_info_after, server_info_before, "A's Server Info");
    assert_eq!(node_ids_after, node_ids_before, "A's Commissioned Nodes");

    server_a.stop().await.expect("stop Matter Server A");
}

#[tokio::test]
async fn unreadable_controller_store_fails_startup_and_changes_nothing() {
    let scratch = ScratchDir::new("unreadable-controller-store");
    let storage_dir = copy_golden_storage(&scratch);
    let server_dir = storage_dir.join(SERVER_ID);
    let store_path = server_dir.join(CONTROLLER_STORE_FILE);
    let not_a_database = b"not a redb database\n".repeat(205);
    fs::write(&store_path, &not_a_database).expect("write non-database bytes to controller.redb");
    let storage_before = snapshot_storage(&storage_dir, None);

    let err = match matter_server_builder(&storage_dir).start().await {
        Ok(_server) => panic!(
            "a Matter Server started on an unreadable controller.redb; fallback store entries \
             next to it: {:?}",
            fallback_store_entries(&server_dir)
        ),
        Err(err) => err,
    };
    let message = err.to_string();
    match err {
        ServerError::ControllerStoreUnavailable {
            path,
            reason: ControllerStoreUnavailableReason::Unreadable { .. },
        } => assert_eq!(path, store_path),
        other => panic!(
            "expected ServerError::ControllerStoreUnavailable with an unreadable store, got {other:?}"
        ),
    }
    assert!(
        message.contains(&store_path.display().to_string()),
        "the error names controller.redb: {message}"
    );
    assert!(
        message.contains("unreadable"),
        "the error reports the file as unreadable: {message}"
    );

    assert_eq!(
        fs::read(&store_path).expect("read controller.redb"),
        not_a_database,
        "controller.redb keeps its bytes"
    );
    assert_eq!(fallback_store_entries(&server_dir), Vec::<&str>::new());
    assert_storage_unchanged(
        &storage_before,
        &snapshot_storage(&storage_dir, None),
        "the failed start",
    );
}

#[tokio::test]
async fn controller_store_locked_by_another_process_fails_startup_naming_its_pid() {
    let scratch = ScratchDir::new("store-locked-by-another-process");
    let storage_dir = copy_golden_storage(&scratch);
    let server_dir = storage_dir.join(SERVER_ID);
    let store_path = server_dir.join(CONTROLLER_STORE_FILE);
    // Hold the lock file the way a running Matter Server in process 4242 holds it.
    let mut lock_file =
        fs::File::create(server_dir.join(CONTROLLER_STORE_LOCK_FILE)).expect("create lock file");
    lock_file
        .write_all(b"4242\n")
        .expect("record the holder PID");
    lock_file.try_lock().expect("lock controller.redb.lock");
    let storage_before = snapshot_storage(&storage_dir, None);

    let err = match matter_server_builder(&storage_dir).start().await {
        Ok(_server) => panic!(
            "a Matter Server started while another process holds controller.redb.lock; fallback \
             store entries next to controller.redb: {:?}",
            fallback_store_entries(&server_dir)
        ),
        Err(err) => err,
    };
    let message = err.to_string();
    match err {
        ServerError::ControllerStoreUnavailable { path, reason } => {
            assert_eq!(path, store_path);
            assert_eq!(
                reason,
                ControllerStoreUnavailableReason::HeldByAnotherMatterServer {
                    holder_pid: Some(4242),
                }
            );
        }
        other => panic!("expected ServerError::ControllerStoreUnavailable, got {other:?}"),
    }
    assert!(
        message.contains("PID 4242"),
        "the error names the process that holds the store: {message}"
    );
    assert_storage_unchanged(
        &storage_before,
        &snapshot_storage(&storage_dir, None),
        "the failed start",
    );
    drop(lock_file);
}

#[tokio::test]
async fn matter_server_restarted_in_the_same_process_reopens_the_same_store() {
    let scratch = ScratchDir::new("in-process-restart-store");
    let storage_dir = copy_golden_storage(&scratch);
    let server_dir = storage_dir.join(SERVER_ID);

    let first = matter_server_builder(&storage_dir)
        .start()
        .await
        .expect("start the first Matter Server");
    assert!(first.legacy_migration_report().migrated);
    let served_before_restart = served_server_info_and_node_ids(&first).await;
    first.stop().await.expect("stop the first Matter Server");
    drop(first);

    let restarted = matter_server_builder(&storage_dir)
        .start()
        .await
        .expect("restart on the same storage path in this process");
    assert!(
        !restarted.legacy_migration_report().migrated,
        "the restart finds the migrated Fabric in controller.redb"
    );
    assert_eq!(
        served_server_info_and_node_ids(&restarted).await,
        served_before_restart,
        "the restarted Matter Server serves the same Server Info and Commissioned Nodes"
    );
    assert_eq!(fallback_store_entries(&server_dir), Vec::<&str>::new());
    restarted
        .stop()
        .await
        .expect("stop the restarted Matter Server");
}
