# Return a Typed `thiserror` Error From `NodeAvailabilityHost` Instead of a `String`

Status: needs-triage
Type: task
Blocked by: none

Follow [Parallel Work in One Shared Working Tree](../../../docs/agents/parallel-work.md).

## What to build

Found on 2026-11-11 by the Chief of Staff while reviewing Wave 6: the review remediation of [ticket 43](43-node-updated-debounce-has-no-production-caller.md) (item 3, "Typed error and one helper") gave its own host trait, `NodeUpdatesHost`, a typed error, and left the host trait of the connectivity watcher of [ticket 30](30-migrated-nodes-reported-available-at-startup.md) returning a `String`, "which stays, as the ruling allows". Filed on 2026-11-11 by the Chief of Staff's ticket writer TW1. Line numbers are at `matter-rs-server@5c7d5a2`, with upstream pin `matter-rs@438b937`.

[CODING_STANDARDS.md](../../../CODING_STANDARDS.md) Section 2 (line 56) requires recoverable failures to propagate "via typed `thiserror` error enums". The connectivity watcher's host trait does not:

- `NodeAvailabilityHost::node_updated` (`crates/rs-matter-ws-controller/src/node_availability.rs:52-60`, in the trait at lines 47-65) returns `impl Future<Output = Result<Option<EventMessage>, String>> + Send`.
- Its one implementation, `impl NodeAvailabilityHost for WebSocketControllerHandler` (`crates/rs-matter-ws-controller/src/handler.rs:1720-1750`), turns two typed errors into text in `node_updated` (lines 1726-1742): the `ServerCommandError` of `served_node_data` (line 1734) and the `WsClientError` of `EventMessage::node_updated` (line 1741), each with `.map_err(|e| e.to_string())`. With `crates/matter-rs-server/src/server.rs:310` (Notes), these are the only such calls in production sources.
- Its one reader, `WatchedNodes::apply` (`node_availability.rs:287-334`), tells a frame from no frame (lines 317-324) and logs the error with `%error` (lines 326-333), so it needs only the error's `Display`.

The remediation of ticket 43 shows the shape:

- `NodeUpdatesHost::node_data` (`crates/rs-matter-ws-controller/src/node_updates.rs:310-316`) returns `Result<Option<MatterNodeData>, ServerCommandError>`, from the helper that both host impls share, `WebSocketControllerHandler::served_node_data` (`handler.rs:1752-1767`).
- `NodeUpdates::flush_node` (`node_updates.rs:652-684`) calls `EventMessage::node_updated` itself and logs a failure of each step with its own message (lines 655-677).

What must not change:

- `a_change_whose_node_updated_cannot_be_built_is_logged_and_still_reaches_later_frames` (`crates/matter-rs-server/tests/node_availability_e2e.rs:957-1020`) removes the stored record of node 5, so `served_node_data` fails with `ServerCommandError::NodeNotExists`. It pins one warning from the target `rs_matter_ws_controller::node_availability` whose field `node_id` is `5` and whose field `error` is `Node 5 does not exist` (lines 999-1009), the `Display` of `NodeNotExists` (`handler.rs:368-369`), and that the WebSocket Session still records the new `available` without a frame. So the availability path keeps warning for a node that no longer exists, unlike `NodeUpdatesHost::node_data`, which maps `NodeNotExists` to `None` (`handler.rs:1780-1786`).
- `migrated_node_with_corrupt_data_is_left_out_without_failing_the_other_nodes` (`crates/matter-rs-server/tests/migrated_interview_version_e2e.rs:224-315`) pins that the watcher does not warn about a node that [ticket 41](41-ws-client-rejects-migrated-interview-versions.md) leaves out of `/ws` (lines 300-310).

Candidate fixes; triage chooses:

1. **The shape of ticket 43.** The host returns the node's served `MatterNodeData`, with `ServerCommandError` as its error, straight from `served_node_data`, and `WatchedNodes::apply` sets `available`, builds the `node_updated`, and logs a `WsClientError` with its own message, as `NodeUpdates::flush_node` does. The handler's `node_updated` shrinks to one call, and no new type is needed.
2. **Keep the method and type its error as `ServerCommandError`**, converting the `WsClientError` through `From<WsClientError> for ServerCommandError` (`handler.rs:719-733`), which files a serialization failure under `InvalidArguments`, a wire code for a value that never reaches the wire.
3. **A crate-private enum in `node_availability.rs`**, for example with one `#[error(transparent)]` variant for each source error, so that the logged text stays. The list of Section 2 (line 56) names 11 of the 17 `thiserror` enums under `crates/*/src/` (`CliError`, `LoggingError`, `ServiceError`, `SessionError`, `StartupLoaderError`, and `TestNodeError` are not on it), so triage decides whether a new crate-private enum joins it.

## File ownership

Set at triage from the chosen fix. Candidates, at `matter-rs-server@5c7d5a2`:

- `crates/rs-matter-ws-controller/src/node_availability.rs`: the trait method `node_updated` with its doc comment (lines 52-60), `WatchedNodes::apply` with its doc comment (lines 287-334), and, for candidate 3, the new enum and the `use` block (lines 5-17).
- `crates/rs-matter-ws-controller/src/handler.rs`: `node_updated` in `impl NodeAvailabilityHost for WebSocketControllerHandler` (lines 1726-1742). `served_node_data` (lines 1752-1767) and `impl NodeUpdatesHost` (lines 1774-1801) stay as they are.
- No test file: the two tests above pass as they are.
- Proposed doc text in Comments, only if candidate 3's enum joins the list of `CODING_STANDARDS.md` line 56.

## Acceptance criteria

- [ ] **Typed.** `NodeAvailabilityHost` and its implementation keep no `String` error: the two `grep` commands of Verification print nothing.
- [ ] **Same behavior.** `a_change_whose_node_updated_cannot_be_built_is_logged_and_still_reaches_later_frames` and `migrated_node_with_corrupt_data_is_left_out_without_failing_the_other_nodes` pass unchanged, so the warning keeps its target, fields, and text, and a node that `/ws` leaves out still gets no warning from the watcher.
- [ ] **Doc comments.** The doc comments of the trait method and of `WatchedNodes::apply` name the typed error and say where each failure is logged.
- [ ] **No regression.** `node_availability_e2e`, `node_structure_updates_e2e`, `migrated_interview_version_e2e`, and `ws_session_and_controller_handler` pass, Clippy `-D warnings` is clean, and no manifest changes (`thiserror` is already a dependency, `crates/rs-matter-ws-controller/Cargo.toml:22`).

## Verification

```sh
scripts/run-with-pinned-upstream.sh --upstream 438b937 --name a53 \
    'test -p matter-rs-server --test node_availability_e2e --test node_structure_updates_e2e --test migrated_interview_version_e2e --no-fail-fast' \
    'test -p rs-matter-ws-controller --test ws_session_and_controller_handler --no-fail-fast' \
    'clippy -p rs-matter-ws-controller -p matter-rs-server --all-targets -- -D warnings'
grep -n 'String>' crates/rs-matter-ws-controller/src/node_availability.rs
grep -n 'map_err(|e| e.to_string())' crates/rs-matter-ws-controller/src/handler.rs
rustfmt --edition 2024 --check crates/rs-matter-ws-controller/src/node_availability.rs crates/rs-matter-ws-controller/src/handler.rs
```

Use the upstream commit that the brief names if it is not `438b937` (parallel-work rule 11). `rustfmt --check` reads all of the shared `handler.rs`; only the changed lines must be clean (parallel-work rule 2).

## Notes

- **Severity.** Low: the error is only logged, its text stays, and nothing on `/ws` changes.
- **Out of scope.** The public log-level API also returns `String` errors: `LogLevelController::set_log_levels` and `normalize_log_level_str` (`handler.rs:264-275` and `277-289`), implemented by `AtomicLogLevelController` (from line 316) and by `DynamicLogController` (`crates/matter-rs-server/src/server.rs:299-312`, whose line 310 turns a typed error into text). Typing them changes public API, so they need a ticket of their own if wanted.
- **No guardrail.** A token check for `String` errors in production sources would flag the log-level API above until it is typed or exempted; triage may propose one with that exemption.

## Comments
