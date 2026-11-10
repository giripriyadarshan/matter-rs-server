# Keep Test Unix Domain Socket Paths Within SUN_LEN Wherever the Workspace Sits

Status: closed
Type: task
Blocked by: none

Follow [Parallel Work in One Shared Working Tree](../../../docs/agents/parallel-work.md).

## What to build

Found on 2026-11-10 by agent A36 while verifying [ticket 36](36-shared-golden-storage-test-harness.md) in the pinned layout (its Step 3 comment), with upstream `matter-rs@d7d3ae3`; it fails the same way on the untouched `794b968`. Line numbers below are at `794b968`.

A Unix domain socket path must fit in `sockaddr_un.sun_path`: 108 bytes on Linux with the terminating NUL, so at most 107 bytes of path (104 on macOS). `std` and `mio` refuse a longer path at bind and connect with `path must be shorter than SUN_LEN`, and the Matter Server rightly fails to start on it. The tests put their sockets in scratch directories under `<workspace>/target/`, so every socket path grows with the workspace path:

- **`cli_dashboard_and_logging.rs`:** `prepare_unix_socket_path_handles_missing_stale_active_and_regular_files` (lines 631-659) binds a `UnixListener` at `<workspace>/target/test-scratch/unix-sock-<pid>-<seq>/matter.sock` (lines 632-633 and 639). That is the workspace root plus 46 to 52 bytes, depending on the pid, so the test fails once the root is longer than 55 bytes with a 7-digit pid (`/proc/sys/kernel/pid_max` is 4194304 here).
- **`e2e_matter_server.rs`:** `ScopedE2eDir` (lines 50-86) keeps its scratch directories under `target/e2e/` only "so Unix domain socket paths stay well within SUN_LEN" (line 65). Section 1 listens on `<scratch>/matter.sock` (line 324) and section 6 on `<scratch>/shutdown.sock` (line 1879) through `--listen-address`, so they fail at startup once the root is longer than about 70 and 68 bytes. Section 7 writes a regular file at `<scratch>/occupied.sock` (line 2046), which `prepare_unix_socket_path` rejects before any bind, so it passes only because the server checks the file type first.

Any contributor with a long home path hits it, and so does the pinned verification layout of Wave 5 (copies at `target/pin/matter-rs-server-<name>`, whose roots are 66 bytes and longer): A36's pinned baseline at `794b968` had `cli_dashboard_and_logging` 9 passed and 1 failed with `bind active UnixListener: ... "path must be shorter than SUN_LEN"`. Ticket 36's `ScopedScratchDir::new_in("e2e", ..)` keeps the same coupling, because every directory under `target/` grows with the workspace path.

Fix it in the tests:

- **One helper.** Add `ShortSocketDir` to `crates/matter-rs-server/tests/support/mod.rs` (additive; ticket 36 froze the module's API): a uniquely named, short directory directly under `std::env::temp_dir()`, whose path does not depend on the workspace path. `CODING_STANDARDS.md` Section 5 already describes the seam's socket as `--listen-address <temp_dir>/matter.sock`. The temporary directory is shared with other processes and users, so the helper never deletes what it did not create: it creates its directory exclusively and takes the next name when one exists (where `ScopedScratchDir::new` removes a stale directory under `target/`), and on drop it removes the directory only while it is still the one it created.
- **Every socket.** Use it for every Unix domain socket path that a `matter-rs-server` suite creates: the `cli_dashboard_and_logging.rs` test above and sections 1, 6, and 7 of `e2e_matter_server.rs`.
- **Unchanged.** Production code keeps its checks: the 108-byte limit is correct behavior. Test names, the intent of their bodies, and the test counts (10 and 12) stay the same.

## File ownership

- `crates/matter-rs-server/tests/support/mod.rs`: additive only (the new helper), plus the doc comments that would otherwise send socket users to a directory under `target/`
- `crates/matter-rs-server/tests/cli_dashboard_and_logging.rs`: the imports and the scratch directory line of `prepare_unix_socket_path_handles_missing_stale_active_and_regular_files`
- `crates/matter-rs-server/tests/e2e_matter_server.rs`: the imports, the doc comment of `ScopedE2eDir`, and the socket path lines of sections 1, 6, and 7
- No manifest, no production code, nothing under `fixtures/` or `docs/`, and no `CODING_STANDARDS.md` (see Comments)

## Acceptance criteria

- [x] Every Unix domain socket path that a `matter-rs-server` suite creates lies in a `ShortSocketDir` under `std::env::temp_dir()`, so its length does not depend on the workspace path.
- [x] `ShortSocketDir` creates a uniquely named directory, never deletes a directory it did not create, and removes its own directory on drop.
- [x] The `support/mod.rs` change is additive: every existing item keeps its signature and behavior.
- [x] Production code is unchanged, and test names and counts stay the same (`cli_dashboard_and_logging` 10, `e2e_matter_server` 12).
- [x] In the pinned layout, a copy at a deliberately deep path with a private target directory fails `cli_dashboard_and_logging` and `e2e_matter_server` with `794b968`'s versions of this ticket's files and passes them with this ticket's versions.
- [x] Clippy `-D warnings` on the `matter-rs-server` test targets and `rustfmt --edition 2024 --check` on the three files are clean.

## Verification

```sh
# The brief's hand-made copy beside the pin target/pin/matter-rs (d7d3ae3, read-only), which rule 11
# tolerates for A39 in Wave 5; TMPDIR outside the copy, because agents may not write under /tmp.
PIN=/home/gp/Projects/matter-rs-server/target/pin
COPY=$PIN/matter-rs-server-a39-with-a-deliberately-long-directory-name-for-socket-paths
mkdir -p "$PIN/tmp-a39" && rsync -a --delete --exclude target/ ./ "$COPY"/
(cd "$COPY" && TMPDIR=$PIN/tmp-a39 CARGO_TARGET_DIR=$PIN/target-a39 cargo test --offline --locked -p matter-rs-server --test cli_dashboard_and_logging --test e2e_matter_server --no-fail-fast)
(cd "$COPY" && TMPDIR=$PIN/tmp-a39 CARGO_TARGET_DIR=$PIN/target-a39 cargo clippy --offline --locked -p matter-rs-server --tests -- -D warnings)
rm -rf "$COPY" "$PIN/target-a39" && rmdir "$PIN/tmp-a39"
rustfmt --edition 2024 --check crates/matter-rs-server/tests/support/mod.rs crates/matter-rs-server/tests/cli_dashboard_and_logging.rs crates/matter-rs-server/tests/e2e_matter_server.rs

# From now on (rule 11): the script's copy root is deeper still (136 bytes).
scripts/run-with-pinned-upstream.sh --upstream d7d3ae3 --name a39-with-a-deliberately-long-directory-name-for-socket-paths \
    'test --offline --locked -p matter-rs-server --test cli_dashboard_and_logging --test e2e_matter_server --no-fail-fast' \
    'clippy --offline --locked -p matter-rs-server --tests -- -D warnings'
```

## Notes

- **No new test.** The two suites are the test: in a deep workspace they fail without the change and pass with it. A test of the helper itself would only restate it.
- **Other crates.** No suite in `crates/rs-matter-ws-client/tests/` or `crates/rs-matter-ws-controller/tests/` binds a Unix domain socket; `ble_proxy_and_ota_upload.rs` only passes socket path strings to `normalize_peer_ip` and `reserve_ticket`.
- **Out of scope.** The scratch directories of `ScopedScratchDir` stay under `target/`: their paths have no length limit short of `PATH_MAX`.

## Comments

On 2026-11-10, every Unix domain socket path that a `matter-rs-server` suite creates lies in a `ShortSocketDir` under `std::env::temp_dir()`, so its length no longer depends on the workspace path; production code is unchanged. Verified pinned at upstream `matter-rs@d7d3ae3`, in copies whose roots are 123 and 136 bytes. Line numbers below are in the working tree.

- **Files changed:**
  - `crates/matter-rs-server/tests/support/mod.rs`, additive: `ShortSocketDir` (lines 185-294, all `#[cfg(unix)]`) with `new(prefix)`, `path()`, `socket_path(file_name)`, and `Drop`.
    - `new` creates `<temp_dir>/mrs-<prefix>-<pid>-<seq>` with `fs::DirBuilder` and mode `0o700`, never `create_dir_all`, so an existing name fails instead of being adopted; it then takes the next sequence number and leaves that directory alone (up to 1,000 tries). It panics on a prefix that is not 1 to 16 ASCII letters, digits, or `-`, and on a temporary directory that is not an absolute UTF-8 path without a comma, because `--listen-address` takes a Unix socket path only when it starts with `/` and splits its value on commas (`cli.rs:1332` at `794b968`).
    - `socket_path` joins a plain file name (no `/` or comma, not `.` or `..`) and checks the result with `std::os::unix::net::SocketAddr::from_pathname`, the same check as `bind`. A `TMPDIR` that is too long therefore fails there, with the path, its length, and "set TMPDIR to a shorter directory such as /tmp", instead of inside server startup.
    - The drop removes the directory with its contents only while `symlink_metadata` still shows a directory with the device and inode that `new` recorded; a directory or symlink that replaced it stays.
    - Doc comments: the module documentation gains one sentence naming `ShortSocketDir` as the one helper that writes outside `target/`, and `ScopedScratchDir::new_in` points socket users to it instead of recommending itself for socket paths "within `SUN_LEN`". No existing item changed its signature or behavior.
  - `crates/matter-rs-server/tests/cli_dashboard_and_logging.rs`: the import (line 33); in `prepare_unix_socket_path_handles_missing_stale_active_and_regular_files`, `ShortSocketDir::new("unix-sock")` and `socket_path("matter.sock")` (lines 598-599) replace `ScopedScratchDir::new("unix-sock")` and `path().join("matter.sock")`. The regular file of step 4 sits in the same directory.
  - `crates/matter-rs-server/tests/e2e_matter_server.rs`: the import (lines 51-54); the doc comment of `ScopedE2eDir` (lines 56-57), which no longer says that `target/e2e/` keeps socket paths short; sections 1 and 6 add `let socket_dir = ShortSocketDir::new("s1")` (`"s6"`) and take `matter.sock` (`shutdown.sock`) from it (lines 305-307 and 1861-1863); section 7 takes `occupied.sock` from `ShortSocketDir::new("s7")` (lines 2030-2031). Storage, logs, and every other scratch path stay under `target/e2e/`.
  - This ticket.
- **Pinned runs as the brief asked** (19:11 to 19:16): a hand-made copy at `target/pin/matter-rs-server-a39-with-a-deliberately-long-directory-name-for-socket-paths` (root 123 bytes), beside the read-only clone `target/pin/matter-rs`, which rule 11 tolerates for A39 in Wave 5. The copy is an `rsync -a --delete --exclude target/` of the working tree at 19:11 (33 paths changed against `794b968`, other agents' in-flight edits included), built with `--offline --locked` and the fresh private `CARGO_TARGET_DIR=target/pin/target-a39`. Before and after every run below, the pin's HEAD was `d7d3ae303dba` with no changed or untracked path, and each run held the pin lock `target/pin/.pin.lock` shared, as the script then did. The copy and its target dir are deleted.
  - **Before**, with `794b968`'s versions of this ticket's files (the two suites from `git show 794b968:...`, and no `tests/support/mod.rs`, as at `794b968`): `cargo test -p matter-rs-server --test cli_dashboard_and_logging --test e2e_matter_server --no-fail-fast` gave `cli_dashboard_and_logging` 9 passed and 1 failed (`prepare_unix_socket_path_handles_missing_stale_active_and_regular_files`: `bind active UnixListener: Error { kind: InvalidInput, message: "path must be shorter than SUN_LEN" }`) and `e2e_matter_server` 10 passed and 2 failed (`e2e_multi_listener_ws_greeting_health_dashboard_and_dynamic_logging` and `e2e_graceful_shutdown_broadcast_503_refusal_unix_unlink_and_diagnostic_snapshot`, both `start MatterServer: Io("failed to bind Unix socket ...: path must be shorter than SUN_LEN")`, for example at `.../target/e2e/s6-260359-5/shutdown.sock`). Section 7 passed, as the ticket predicted.
  - **After**, the same copy with only this ticket's three files copied in with fresh modification times (rule 12; both test binaries were rebuilt, at 19:12:45 and 19:12:47): `cli_dashboard_and_logging` 10 passed, `e2e_matter_server` 12 passed.
  - `cargo clippy -p matter-rs-server --tests -- -D warnings` (the lib, the bins, and all 13 suites): clean. `cargo +1.92 check -p matter-rs-server --tests`: clean; the helper needs nothing newer than Rust 1.70.
  - For information, `cargo test -p matter-rs-server --no-fail-fast` in the same copy: 69 passed and 2 ignored across the lib and the 13 suites, so no other suite depends on the workspace path length.
  - A throwaway probe suite in the copy only, deleted with it, exercised the helper: it skipped pre-existing `mrs-probe-<pid>-1` and `-2` and left them and their files untouched, created `-3` with mode `0o700`, bound a socket there, and removed it on drop; it left a directory and a symlink that had replaced its directory, and the symlink's target, in place; and it panicked on the prefixes `bad,prefix` and `a-prefix-longer-than-16` and on the socket file names `../escape.sock`, `a,b.sock`, and a 120-byte name.
  - With `TMPDIR` inside the deep copy, the socket test failed with the helper's message, `Unix domain socket path .../target/tmp-long/mrs-unix-sock-267026-1/matter.sock (174 bytes) cannot be bound: path must be shorter than SUN_LEN; set TMPDIR to a shorter directory such as /tmp`, and left no directory behind.
- **Pinned run through the script** (19:19 to 19:20, rule 11 as amended during this ticket): `scripts/run-with-pinned-upstream.sh --upstream d7d3ae3 --name a39-with-a-deliberately-long-directory-name-for-socket-paths` with the two commands of Verification. It reported the pin `target/pin/d7d3ae303dba/matter-rs` clean and detached at `d7d3ae3` (its `main`: `438b937`), and the working tree on `794b968` with 36 changed paths, copied to a root of 136 bytes: `cli_dashboard_and_logging` 10 passed, `e2e_matter_server` 12 passed, Clippy clean. The script deleted its copy and target dir.
- **`TMPDIR` in these runs.** Agents in this environment may not write under `/tmp`, so every run set `TMPDIR` to a directory under the main working tree's `target/` (53 and 49 bytes, outside the copies, deleted afterwards); it was empty after every run, so each `ShortSocketDir` was removed on drop, and `/tmp` holds no `mrs-*` entry. Without `TMPDIR`, `std::env::temp_dir()` is `/tmp`, and socket paths are about 40 bytes (`/tmp/mrs-unix-sock-<pid>-<seq>/matter.sock`); the gate's `cargo test --workspace` creates and removes such directories under `/tmp`.
- **Working tree** (19:17; it compiles no upstream code; upstream `matter-rs` was clean `main` at `438b937`): `cargo test -p rs-matter-ws-client --test repo_guardrails`: 25 passed, including ticket 36's `matter_rs_server_suites_reuse_the_shared_test_support_helpers` and the dash and link checks. `rustfmt --edition 2024 --check` on the three files: clean. No em or en dash in the four files. This ticket changed no manifest, production file, or file under `fixtures/`.
- **Deviations:**
  - The two doc comments in `support/mod.rs` change wording, not only add it, because they recommended the coupling that this ticket removes; the API change is additive.
  - Three test bodies of `e2e_matter_server.rs` gain one `let socket_dir = ...` line each, and four socket path lines change across the two suites; test names, counts, and what each test checks are unchanged.
  - The cargo commands add `--no-fail-fast`, so that the second suite still runs when the first fails, and `--offline --locked`, so that the copies build exactly `794b968`'s `Cargo.lock` without network access.
- **Not done:** ticket 36's Step 4 comment proposes, as a follow-up for this ticket, an additive `support` helper that adds a commissionable device after a caller's change, so that `add_device_off_the_network` and `add_root_endpoint_only_commissionable_device` become thin wrappers. Those suites are not this ticket's files, and the helper would stay unused without them, so it needs a ticket that owns them.
- **Proposed doc text** (for the Chief of Staff):
  - `CODING_STANDARDS.md` Section 5, first sub-bullet, after "or temporary Unix domain socket (`--listen-address <temp_dir>/matter.sock`)": "(in the `matter-rs-server` suites, a path from `ShortSocketDir::socket_path` in `crates/matter-rs-server/tests/support/mod.rs`, never one under `target/`, whose paths grow with the workspace path and can exceed `SUN_LEN`)".
  - Ticket 36's proposed Section 5 sentence "Use `ScopedScratchDir::new_in` for a suite that needs short paths." would now mislead; use "Put Unix domain sockets in a `ShortSocketDir`." instead.
- **Open questions:**
  - Should the gate run once from a copy with a long root, as here, so that new path-length coupling fails at the gate instead of on a contributor's machine? A copy name of about 60 characters suffices.
  - Should the scratch-dir lifecycle entry of `SUPPORT_HELPERS` in `repo_guardrails.rs` (ticket 36's tail) also name `support::ShortSocketDir`, so that a suite that re-implements a socket directory is pointed to it? A test body that joins a socket name onto a `ScopedScratchDir` path stays unchecked, because that guardrail skips test functions.
- **Upstream items:** none.
