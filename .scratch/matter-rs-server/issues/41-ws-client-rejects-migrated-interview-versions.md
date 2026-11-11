# Let `MatterWsClient` Read Migrated Nodes Served With an `interview_version` Other Than 6

Status: closed
Type: task
Blocked by: none

Follow [Parallel Work in One Shared Working Tree](../../../docs/agents/parallel-work.md).

## What to build

Found on 2026-11-10 by [ticket 31](31-legacy-migration-fidelity-gaps.md): its Notes ("For a later ticket", recorded at the Chief of Staff's request) and its closing comment ("Open questions and follow-ups") name it as a candidate ticket. `36c6997` records the gap in the ticket 31 amendment of Architectural Guardrail 1 in [ADR-0002](../../../docs/adr/0002-websocket-session-multiplexing-adaptive-backpressure-and-cluster-codec-registry.md) (line 16) and in the Consequences of the node fidelity amendment of [ADR-0003](../../../docs/adr/0003-config-storage-legacy-python-migration-and-startup-artifact-ingestion.md) (line 93). Line numbers below are at `36c6997`, with upstream `matter-rs@d7d3ae3`.

- **The client accepts only 6.** `MatterNodeData::validate` (`crates/rs-matter-ws-client/src/lib.rs:1980-2008`) rejects every `interview_version` other than `INTERVIEW_VERSION` (`6`, line 33) with `WsClientError::InvalidNodeData("interview_version <n> must equal 6")` (lines 1996-2001). Every deserialization runs it: `MatterNodeData` deserializes through `RawMatterNodeData` (`#[serde(try_from = "RawMatterNodeData")]`, line 1947), whose `TryFrom` calls `validate` (lines 2011-2035, the call at line 2032). [CODING_STANDARDS.md](../../../CODING_STANDARDS.md) Section 3 (line 80) states the invariant.
- **The server serves the stored version.** Since ticket 31 (`f06c020`), a Commissioned Node migrated from the Legacy Data Store is served its stored `interview_version` until its re-interview, as python-matter-server serves it (ADR-0003 line 76). `build_commissioned_node_data` (`crates/rs-matter-ws-controller/src/handler.rs:3175`) reads it from `node_interview_version` (lines 2048-2058) at line 3283. Such a node is queued for re-interview because its version is not 6. python-matter-server wrote versions 1 to 5 before 5.1.0 and 7 in 5.4.0 and 5.4.1 ([research 04](../research/04-python-matter-server-legacy-data-formats.md) section 3.6).
- **The server builds what the client rejects.** `build_commissioned_node_data` builds its `MatterNodeData` with a struct literal (lines 3285-3296), not through `MatterNodeData::try_new` (`lib.rs:1973-1976`), and serialization does not validate (`into = "RawMatterNodeData"`, line 1947). So nothing on the server checks the invariant that the client enforces.
- **So the client fails.** `MatterWsClient::start_listening` (`lib.rs:4520-4523`), `get_nodes` (lines 4540-4547), and `get_node` (lines 4550-4558) fail with `InvalidNodeData` on any result that holds such a node, until the node's re-interview finishes. While [ticket 42](42-persist-interview-version-after-reinterview.md) is open, that happens again after every restart. A client that parses a `diagnostics` result as `DiagnosticsResult` (`lib.rs:2640-2649`, `nodes: Vec<MatterNodeData>`) fails the same way.

Who is affected:

- **This repository's suites.** Ticket 31's item F test reads the re-interview queue through `MatterServer::ws_controller()` (`crates/matter-rs-server/tests/legacy_migration_fidelity_e2e.rs:337` and `:366`) instead of calling `start_listening`, because the client rejects version 7 (ticket 31 Notes). Every later end-to-end test of a migrated node at another version meets the same limit.
- **Embedders and tools built on `rs-matter-ws-client`.** Home Assistant does not use this client (ticket 31 Notes).

Candidate fixes; triage chooses, possibly combined:

1. **Accept every served version in the client.** `MatterNodeData::validate` accepts any `interview_version` that `/ws` can serve, `INTERVIEW_VERSION` stays the version this server serves after an interview, and `CODING_STANDARDS.md` Section 3 and the ADR-0002 amendment change with it. Triage checks what python-matter-server's own client accepts (`matter_server/common/models.py#L76-L92` at `home-assistant-libs/python-matter-server@8dd49d5`, research 04 section 3.3).
2. **Build `MatterNodeData` on the server only through a validated constructor**, so the server cannot serve what its client rejects (the Pit-of-Success rule of `CODING_STANDARDS.md` Section 3). Option 1 needs this too, unless it drops the check altogether.
3. **Serve 6 for every node and keep the stored version internal.** This reverts ticket 31's parity decision (ADR-0003 line 76), so it needs an ADR-0003 amendment.

## File ownership

Exhaustive for agent A41 (Wave 6), set at triage on 2026-11-10 at `matter-rs-server@ac9937e` (upstream pin `matter-rs@438b937`). Every line range below is of `ac9937e`, whose code is unchanged since `36c6997`.

- `crates/rs-matter-ws-client/src/lib.rs` (no other Wave 6 ticket edits this file):
  - the doc comment of `INTERVIEW_VERSION` (line 32), and two new constants, `MAX_INTERVIEW_VERSION` and `UNKNOWN_INTERVIEW_VERSION`, inserted after line 33;
  - the doc comment of the `interview_version` field of `MatterNodeData` (line 1955);
  - in `MatterNodeData::validate`, only its doc comment (lines 1978-1979) and its `interview_version` check (lines 1996-2001).
  - Unchanged: `RawMatterNodeData` (lines 1924-1943), the rest of `MatterNodeData` and of `impl MatterNodeData` (lines 1945-2009), the `TryFrom` and `From` impls (lines 2011-2052), `DiagnosticsResult` (lines 2639-2649), and `MatterWsClient::start_listening`, `get_nodes`, and `get_node` (lines 4519-4558).
- `crates/rs-matter-ws-controller/src/handler.rs`:
  - only the end of `WebSocketControllerHandler::build_commissioned_node_data` (lines 3283-3296): the `interview_version` binding and the `MatterNodeData` construction. It names the new constants by path (`rs_matter_ws_client::MAX_INTERVIEW_VERSION`), so the `use rs_matter_ws_client::{..}` block (lines 42-56) stays unchanged.
  - Not edited, owned by other Wave 6 tickets as the Chief of Staff's roster and their tickets list them: ticket 42 (A42) `ReinterviewNodeProcessorTask::process_node` (lines 1612-1635), `cmd_interview_node` (lines 4363-4397), and the seeding and re-interview queue functions from `set_legacy_data_writer` to `queue_node_reinterview` (lines 1849-2034), whichever of them its triage claims; ticket 43 (A43) the snapshot count (around line 1382), the AttributeCache bridge (lines 2291-2320), and `schedule_node_updated`, `emit_endpoint_added`, and `emit_endpoint_removed` (lines 2567-2598).
  - Not edited, unowned: `node_interview_version` (lines 2048-2059), `test_node_to_matter_node_data` (lines 2985-3006), and `collect_all_nodes` (lines 3299-3335).
  - Added in Phase B for condition 3 of the Chief of Staff's approval (closing comment, deviation 1), unowned by any other Wave 6 ticket: new private items inserted after `build_commissioned_node_data` (after line 3297): the associated constants `UNKNOWN_INTERVIEW_VERSION_WARNING` and `NODE_LEFT_OUT_WARNING` and the methods `served_interview_version`, `first_node_data_warning`, `node_left_out`, and `node_data_warnings`; and, in `impl NodeAvailabilityHost for WebSocketControllerHandler`, only `node_updated` (lines 1693-1700).
  - Added in the review remediation of 2026-11-11, as the Chief of Staff assigned it: a new enum `NodeDataWarning` before `HandlerMutableState` (line 1585), its new field `node_data_warnings` (after line 1594) and that field's initializer in `new` (after line 1792); the helper block above, where `leave_node_out` is new and the two constants and `node_data_warnings` are gone; `test_node_to_matter_node_data` (lines 2985-3006), replaced by `served_test_node_data`; and that function's four call sites: the Test Node event bridge in `spawn_event_bridges` (lines 2200-2211), `collect_all_nodes` (line 3331), `cmd_get_node` (line 4356), and `cmd_import_test_node` (lines 4747-4752). Not edited from then on: the two host impls, which ticket 43 (A43) owns (live lines 1690-1745 at the remediation's start); `node_left_out` keeps its signature for them.
- `crates/rs-matter-ws-controller/src/test_nodes.rs` (added in the review remediation of 2026-11-11; no other Wave 6 ticket edits it): the `use` block (lines 3-9), a new `impl TestNodeData` after the struct (after line 72), and `TestNodeCommandHandler::import_test_node` with its doc comment (lines 417-526).
- `crates/rs-matter-ws-controller/src/node_availability.rs` (added in Phase B, deviation 1; no other Wave 6 ticket edits it): the doc comment and return type of `NodeAvailabilityHost::node_updated` (lines 52-58), and in `WatchedNodes::apply` only its doc comment (lines 290-293) and the `for_each_session` match (lines 314-321).
- `crates/rs-matter-ws-client/tests/ws_client_wire_models.rs`: one new test appended after line 1068. The imports (lines 6-25), the helpers, and the nine existing tests stay unchanged.
- `crates/matter-rs-server/tests/migrated_interview_version_e2e.rs` (new): four tests (the third added for condition 3, the fourth in the review remediation), using `crates/matter-rs-server/tests/support/mod.rs` read-only.
- Released: `crates/matter-rs-server/tests/legacy_migration_fidelity_e2e.rs` stays unchanged (see the triage comment, test plan), so the test that A42 appends at its end is its only Wave 6 change.
- Not edited: `CODING_STANDARDS.md`, `docs/adr/0002-*.md`, `docs/adr/0003-*.md`, and `docs/deployment.md` (proposed doc text goes in the closing comment), every manifest, everything under `fixtures/`, and upstream.

## Acceptance criteria

- [x] **The client reads migrated nodes.** A test migrates a scratch copy of `fixtures/compat/golden-storage/storage/` with one node stored at `interview_version` 7 and one at 5, through `MatterServer` + `MatterWsClient` + `VirtualFabricNetwork`, and asserts that `MatterWsClient::start_listening`, `get_nodes`, and `get_node` return both nodes with the `interview_version` that `/ws` serves (the stored value, unless triage chooses option 3) instead of failing. It never edits the committed set.
- [x] **The server cannot serve what the client rejects.** A test or a type shows that `build_commissioned_node_data` builds only values that `MatterNodeData::validate` accepts.
- [x] **Test first.** The tests are written first and fail before the fix (paste the failures into Comments).
- [x] **No regression.** `legacy_migration_fidelity_e2e`, `compat_golden_storage_e2e`, `e2e_matter_server`, `ws_client_wire_models`, and `config_legacy_and_loaders` pass. Nothing under `fixtures/` changes.

## Verification

```sh
scripts/run-with-pinned-upstream.sh --upstream 438b937 --name a41 \
    'test -p matter-rs-server --test migrated_interview_version_e2e --test legacy_migration_fidelity_e2e --test compat_golden_storage_e2e --test migrated_node_attributes_e2e --test node_availability_e2e --test e2e_matter_server --no-fail-fast' \
    'test -p rs-matter-ws-client --test ws_client_wire_models --test repo_guardrails --no-fail-fast' \
    'test -p rs-matter-ws-controller --test config_legacy_and_loaders --test ws_session_and_controller_handler --no-fail-fast' \
    'clippy -p rs-matter-ws-client -p rs-matter-ws-controller -p matter-rs-server --all-targets -- -D warnings'
(cd fixtures/compat/golden-storage && sha256sum -c SHA256SUMS)
```

Use the upstream commit that the brief names if it is not `438b937` (parallel-work rule 11). Updated at triage on 2026-11-10 from `d7d3ae3` to the Wave 6 pin, with the new suite and the suites that read `build_commissioned_node_data` (`migrated_node_attributes_e2e`, `node_availability_e2e`, `ws_session_and_controller_handler`) or check the new suite's use of `support` (`repo_guardrails`).

## Notes

- **Severity.** Low: Home Assistant does not use `MatterWsClient`, but the repository's own end-to-end tests cannot read such a node through the primary testing seam.
- **Related.** [Ticket 42](42-persist-interview-version-after-reinterview.md) persists the version after a re-interview, which shortens the window in which this ticket's failure shows, but does not close it: a migrated node is served its stored version until its first re-interview.
- **Docs.** `CODING_STANDARDS.md` Section 3 (line 80), the ADR-0002 amendment (line 16), and the ADR-0003 Consequences (line 93) change with the fix; put proposed doc text in Comments.

## Comments

### On 2026-11-10, triage by agent A41 (Wave 6, Phase A)

Base `matter-rs-server@ac9937e`, whose code is unchanged since `36c6997`, so every line number under What to build still holds; upstream pin `matter-rs@438b937`. No test ran in Phase A. `PMS` is `home-assistant-libs/python-matter-server@8dd49d5` (tag 8.1.2), as in [research 04](../research/04-python-matter-server-legacy-data-formats.md). Every python-matter-server line below was fetched again on 2026-11-10 from `raw.githubusercontent.com` at the commit or tag named.

**Findings re-verified at `ac9937e`.** All four hold as stated. Two additions:
- `/ws` can serve any `u16` today, not only the 1 to 7 that python-matter-server wrote:
  - the loader reads a stored version as `u32`, a stored `null` as `0`, and a missing key as `6` (`default_interview_version` and `deserialize_interview_version`, `crates/rs-matter-ws-controller/src/legacy.rs` lines 1656-1678);
  - `apply_legacy_migration` and `seed_from_legacy_server_file` record it as `u16`, and a value above 65535 as `6` (`handler.rs` lines 1875 and 1910); `apply_legacy_migration` records `0` for a queued node without a reported version (line 1885);
  - `queue_node_reinterview` records any `u16` (lines 2010-2034);
  - Test Nodes are always served `INTERVIEW_VERSION` (`test_node_to_matter_node_data`, lines 2985-3006), so they are not affected.
- Event Notifications do not fail: `EventMessage` keeps `data` as JSON and validates only `attribute_updated` (`lib.rs` lines 2211-2234). Only a consumer that parses a `node_added` or `node_updated` payload as `MatterNodeData` meets the rejection.

**Evidence for the accepted range.**
1. python-matter-server's own client accepts any integer.
   - `MatterNodeData.interview_version: int` (PMS `matter_server/common/models.py#L76-L92`, the field at `#L82`).
   - Its client parses every node non-strictly with `dataclass_from_dict` (`matter_server/client/client.py#L157`, `#L176`, `#L606-L607`, `#L634-L637`, and `#L697-L699`). For an `int` field, `parse_value` checks only `isinstance(value, int)` (`matter_server/common/helpers/util.py#L261-L265`), and also takes a numeric string (`#L231-L232`) and, non-strict, `null` (`#L208-L209`).
   - Its `MatterNode` model never reads the field (`matter_server/client/models/node.py`).
2. python-matter-server wrote 1 to 7 and nothing else (research 04 section 3.6). Spot-checked: `SCHEMA_VERSION` is 1 at 1.0.0 (`matter_server/server/const.py#L3`) and 2.1.1, 2 at 3.0.0, 3 at 3.3.0, 4 at 3.6.0 and 4.0.2, 5 at 5.0.3, 6 at 5.3.1, and 7 at 5.4.0 and 5.4.1 (`matter_server/common/const.py#L5`), each written as `interview_version=SCHEMA_VERSION` by `matter_server/server/device_controller.py`. `DATA_MODEL_SCHEMA_VERSION = 6` from 5.5.0 to 8.1.2 and at PMS-HEAD `4c820ed` (`matter_server/server/const.py#L12`).
3. python-matter-server also serves 0, and never writes it.
   - A node entry that its strict load rejects becomes a node with `interview_version=0` and no attributes (PMS `device_controller.py#L201-L217`), which `get_nodes` serves (`#L281-L287`) until its re-interview stores 6 (`#L641` and `#L654`).
   - Its other node writes need a subscription (`#L1210` and `#L1519`) or an available node (`read_attribute`, `#L741-L742` and `#L796-L798`), which such a node reaches only after that re-interview.
4. matterjs-server serves a constant 6 ([research 01](../research/01-matterjs-server-websocket-and-http-contract.md) section 1.4, `ControllerCommandHandler.ts:1111`).

**Decision: options 1 and 2 combined, with `MatterNodeData` accepting an `interview_version` from 0 to 7; option 3 rejected.**
- **Client** (`rs-matter-ws-client`):
  - New `MAX_INTERVIEW_VERSION: u16 = 7` and `UNKNOWN_INTERVIEW_VERSION: u16 = 0` next to `INTERVIEW_VERSION`, which stays 6 and is documented as the version that `/ws` serves after an interview.
  - `MatterNodeData::validate` rejects only `interview_version > MAX_INTERVIEW_VERSION`, with `InvalidNodeData("interview_version <n> must be at most 7")`. Every deserialization through `RawMatterNodeData` (`start_listening`, `get_nodes`, `get_node`, `DiagnosticsResult`) and `try_new` then accept 0 to 7. The field stays `u16`.
  - Why this range: 1 to 7 are every version that python-matter-server wrote, 0 is the only other one it served (evidence 2 and 3), and this server already records 0 (a stored `null`, `apply_legacy_migration`). So the bound rejects no value that a real Legacy Data Store or a reference server produces, and `MatterNodeData` stays constrained (`CODING_STANDARDS.md` Section 3) instead of taking any integer as python-matter-server's client does.
- **Server** (`build_commissioned_node_data`):
  - Serves the recorded version when it is at most `MAX_INTERVIEW_VERSION`, else `UNKNOWN_INTERVIEW_VERSION`, the version that python-matter-server serves for a node entry it cannot load.
  - Builds the value through `MatterNodeData::try_new`. A failure is logged as a warning naming the node and returned as `ServerCommandError::stack_error`, as the function returns its store errors (question 3). So `/ws` serves no Commissioned Node that `MatterWsClient` rejects.
  - Unchanged: the recorded version (`node_interview_version`, which `config_legacy_and_loaders` reads), the seeding, and the re-interview rule, which still compares the stored value with 6, so a node stored at 8 stays queued and is served 6 after its re-interview.
- **One deviation from python-matter-server:** a stored version above 7, which no release wrote (only a hand-edited or foreign node file holds one), is served as 0 instead of as stored. python-matter-server's client, and so Home Assistant, reads 0 like any other integer.

**Rejected alternatives:**
- Accept every `u16`: matches python-matter-server's client, but drops the constraint, against `CODING_STANDARDS.md` Section 3 and the Chief of Staff's prior.
- Accept only 1 to 7: rejects the 0 that this server already serves for a stored `null` and that python-matter-server serves for an entry it cannot load.
- Clamp a version above 7 to 7 or 6: claims an interview at a data model schema that the node never had; 6 also hides that the node is queued.
- Map at the loader (`deserialize_interview_version`) or in `node_interview_version`: changes the migration report and the recorded version that tests and the re-interview rule read, in `legacy.rs` (A40 and A42) or next to A42's seeding. The mapping belongs where `/ws` builds the value.
- A newtype field (`interview_version: InterviewVersion`) or private `MatterNodeData` fields: no struct literal could hold an invalid value, but every `MatterNodeData` literal changes: `test_node_to_matter_node_data` (`handler.rs` line 2998), `ws_session_and_controller_handler.rs` line 86 and the comparisons in `config_legacy_and_loaders.rs` lines 1442-1457 (suites that A44 restructures), `node_availability_e2e.rs` line 548, and `ws_client_wire_models.rs` line 58. A candidate follow-up once no wave edits those suites.
- Option 3 (serve 6 for every node): matches matterjs-server, but reverts ticket 31's parity decision (ADR-0003 line 76), needs an ADR-0003 amendment, and the Chief of Staff's prior rejects it.

**Ownership:** File ownership above, rewritten at this triage. Verification now uses the Wave 6 pin and adds the new suite and the suites that read `build_commissioned_node_data`.

**Test plan** (each test is run first against the unchanged code, and its failure is pasted at close):
1. `ws_client_wire_models.rs`, new `matter_node_data_accepts_interview_versions_0_to_7`: for each version from 0 to 7, a literal node JSON deserializes as `MatterNodeData` keeping its version, and `MatterNodeData::try_new` accepts the sample node with it; for 8 and 65535, both fail with `WsClientError::InvalidNodeData` naming the version. Before the change it fails at version 0.
2. `migrated_interview_version_e2e.rs`, new `matter_ws_client_reads_migrated_nodes_at_their_stored_interview_versions`: a scratch copy of `fixtures/compat/golden-storage/storage/` with node 5 stored at 7 (python-matter-server 5.4.0 and 5.4.1) and node 6 at 5 (5.0.0 to 5.0.3). `start_listening`, `get_nodes`, `get_node` for each node, and `diagnostics` parsed as `DiagnosticsResult` all return node 5 at 7 and node 6 at 5, and the committed set stays byte-identical. Before the change `start_listening` fails with `interview_version 7 must equal 6`.
3. Same suite, new `migrated_nodes_stored_at_an_unknown_interview_version_are_served_0`: node 5 stored at 8, which no python-matter-server release wrote, and node 6 at `null`, which the loader reads as 0. `start_listening` and `get_node` serve both at 0, and `ws_controller().nodes_requiring_reinterview()` still holds both. Before the change `start_listening` fails with `interview_version 8 must equal 6`.
- `legacy_migration_fidelity_e2e.rs` stays unchanged. Its `ws_controller()` reads (lines 337, 340, and 366) read the re-interview queue and the re-interview processor snapshot, which no `/ws` command exposes, so they cannot move to the primary testing seam. The served version that ticket 31 could not read through `MatterWsClient` is pinned once, by test 2.

**Proposed doc text, where** (the text itself goes under "Proposed doc text" in the closing comment):
- `CODING_STANDARDS.md` Section 3, line 80: `interview_version <= MAX_INTERVIEW_VERSION` (7) instead of `interview_version == 6`, and the Matter Server builds every Commissioned Node's `MatterNodeData` through `MatterNodeData::try_new`.
- ADR-0002 Guardrail 1, line 16: replace the last sentence of the ticket 31 amendment with a ticket 41 amendment (the range, `INTERVIEW_VERSION` after an interview, 0 for a recorded version above 7, `try_new`).
- ADR-0003 node fidelity amendment: append the rule for a stored version above 7 to the Decision bullet at line 76, and replace the Consequence at line 93.
- `docs/deployment.md` line 40: one sentence on the versions that `/ws` serves for migrated nodes. For W46: `.scratch/wiki/pit-of-success-standards.md` line 31 records `interview_version == 6` as of `9af34c6`, which calls for a new dated entry rather than an edit.

**Coordination:**
- A42 ([ticket 42](42-persist-interview-version-after-reinterview.md)): the test that it appends to `legacy_migration_fidelity_e2e.rs` can read a version 7 node through `MatterWsClient` once this lands; until then any `MatterWsClient` read of such a node fails. Nothing here touches its regions.
- A43 ([ticket 43](43-node-updated-debounce-has-no-production-caller.md)): no overlap; its `node_updated` emitters receive only validated values from `build_commissioned_node_data`.
- A44 and A45: no overlap. The new suite uses only `support` (`matter_rs_server_suites_reuse_the_shared_test_support_helpers`), and the doc text will cite only items that exist (ticket 45).

**Related, not in scope** (candidate follow-ups):
- `import_test_node` keeps a dump's attribute keys unchecked (`crates/rs-matter-ws-controller/src/test_nodes.rs` lines 451-454), and `test_node_to_matter_node_data` builds with a struct literal, so a Test Node imported with a key such as `*/6/0` is served and `MatterWsClient` rejects the whole node list. One of its callers is the Test Node event bridge next to A43's region (`handler.rs` lines 2200-2211).
- A node entry without an `interview_version` key is read as 6 (`default_interview_version`), so it is not re-interviewed, while python-matter-server's strict load rejects it and re-interviews it at version 0 (PMS `device_controller.py#L201-L217`). No python-matter-server release wrote such an entry.

**Questions for the Chief of Staff:**
1. Approve the range 0 to 7, with a recorded version above 7 served as 0, the one deviation from python-matter-server, for versions that no release wrote?
2. A stored version above 65535 is recorded as 6 (`u16::try_from(raw_ver).unwrap_or(INTERVIEW_VERSION)`, `handler.rs` line 1875 in `apply_legacy_migration` and line 1910 in `seed_from_legacy_server_file`), so `/ws` serves 6 while the node stays queued. `unwrap_or(u16::MAX)` in both lines would route it through the 0 rule. My default is to leave both lines (next to or in A42's seeding) and state the case in the proposed ADR-0003 Consequences. Or do you assign these two one-token edits, and to whom?
3. Other validation failures fail closed: a Commissioned Node whose `MatterNodeData` fails `validate` for another reason is left out of node lists with a warning, and `get_node` answers `SDKStackError` (7). Today `/ws` serves it, `MatterWsClient` rejects the whole list, and Home Assistant, which does not validate, shows it. The only such input I found is a stored Attribute Path with a wildcard-valued segment (for example endpoint 65535), which migration's `parse_concrete_attribute_path` accepts (`legacy.rs` lines 2410-2419) and no device reports. Accept, or serve such a node without its invalid attributes?

On 2026-11-10, the Chief of Staff approved A41's triage (options 1 and 2 combined) with three conditions. First, the client accepts `interview_version` 0 to 7 (`MAX_INTERVIEW_VERSION`), `INTERVIEW_VERSION` stays 6, and the server serves a stored version above 7 as 0 with one warning per node and process that names the stored version. Second, the seeding lines that record a stored version above 65535 as 6 (`handler.rs` lines 1875 and 1910 at `ac9937e`) belong to [ticket 42](42-persist-interview-version-after-reinterview.md), which is asked to record such a version so that the node is re-interviewed and served as 0. Third, leaving a node that fails another `MatterNodeData` invariant out of node lists and events is accepted only as a safety net for corrupt data, with one warning per node and process that names the node ID and the invariant, and with a test showing that such a node does not fail `start_listening` or `get_nodes` for the other nodes wherever the primary testing seam can build one.

### On 2026-11-10, closing comment by agent A41 (Wave 6, Phase B)

Done as triaged, with the Chief of Staff's three conditions of 2026-11-10.

**Files changed** (only the regions under File ownership, which Phase B extended as deviation 1 describes):
- `crates/rs-matter-ws-client/src/lib.rs`:
  - new `MAX_INTERVIEW_VERSION` (`7`) and `UNKNOWN_INTERVIEW_VERSION` (`0`) after `INTERVIEW_VERSION`, which stays `6` and is documented as the version served after an interview;
  - `MatterNodeData::validate` rejects only `interview_version > MAX_INTERVIEW_VERSION`, with `interview_version <n> must be at most 7`; the doc comments of `validate` and of the `interview_version` field follow.
- `crates/rs-matter-ws-controller/src/handler.rs`:
  - the end of `build_commissioned_node_data`: it serves `served_interview_version(node_id)` and builds through `MatterNodeData::try_new`. On a failure it logs one warning per node and process (fields `node_id` and `invariant`) and returns `ServerCommandError::stack_error`, which `/ws` answers as `SDKStackError` (7).
  - new private items after it: `served_interview_version` (the recorded version when it is at most 7, else 0, with one warning per node and process, fields `node_id` and `stored_interview_version`), `first_node_data_warning`, `node_left_out`, `node_data_warnings` (a process-wide set keyed by compressed Fabric ID, Node ID, and warning), and the two warning constants;
  - `NodeAvailabilityHost::node_updated` returns `Ok(None)` for a node that `/ws` leaves out.
- `crates/rs-matter-ws-controller/src/node_availability.rs`: `NodeAvailabilityHost::node_updated` returns `Result<Option<EventMessage>, String>`, and `WatchedNodes::apply` records a left-out node's new availability without a frame and without a warning of its own, as it already recorded an unbuildable `node_updated`, which keeps its warning.
- `crates/rs-matter-ws-client/tests/ws_client_wire_models.rs`: new `matter_node_data_accepts_interview_versions_0_to_7`.
- `crates/matter-rs-server/tests/migrated_interview_version_e2e.rs` (new): `matter_ws_client_reads_migrated_nodes_at_their_stored_interview_versions`, `migrated_nodes_stored_at_an_unknown_interview_version_are_served_0`, and `migrated_node_with_corrupt_data_is_left_out_without_failing_the_other_nodes`.
- This ticket: File ownership (Phase B additions), the acceptance checklist, this comment, and the status.
- Unchanged: `legacy_migration_fidelity_e2e.rs`, `tests/support/mod.rs`, the seeding lines (ticket 42), the docs, every manifest, and `fixtures/`.

**How each condition is met:**
1. `served_interview_version` serves a recorded version above 7 as 0 with one warning per node and process that names it. `migrated_nodes_stored_at_an_unknown_interview_version_are_served_0` pins it: node 5 stored at 8 is served 0 by `start_listening`, `get_nodes`, and `get_node`, with exactly one warning naming node 5 and `stored_interview_version` 8 although each command built it; node 6 stored at `null` (read as 0) is served 0 without a warning; both stay queued for re-interview. The warning names the recorded version, which is the stored one up to 65535; ticket 42 now records a stored version above 65535 as 65535 (live `handler.rs` lines 1885 and 1936), so such a node is served 0 and its warning names 65535.
2. The seeding lines are untouched; A42 changed them.
3. A node that fails another invariant:
   - Lists: `collect_all_nodes` already skips a node whose build fails, so `start_listening`, `get_nodes`, and `diagnostics` serve the others; `get_node` answers `SDKStackError`.
   - Events: every event that carries a Commissioned Node's `MatterNodeData` is built by `build_commissioned_node_data`: `node_added` after commissioning, `node_updated` after `interview_node`, `register_icd`, and `unregister_icd`, and the availability `node_updated` of the connectivity watcher. So none carries a left-out node. The command paths return the error to their caller and log nothing more. The watcher logged a warning at every failed build, so it now records a left-out node's availability without a frame and without a warning (deviation 1).
   - One warning per node and process names the node ID and the invariant (fields `node_id` and `invariant`).
   - The seam builds such a node: `migrated_node_with_corrupt_data_is_left_out_without_failing_the_other_nodes` gives golden node 6 the Attribute Path `65535/6/0` on the wildcard endpoint, which migration stores (`parse_concrete_attribute_path` accepts it). `start_listening` and `get_nodes` serve node 5 only; `get_node(6)` answers `SDKStackError`; after three missed reports on each node, a `node_updated` announces node 5 unavailable and none carries node 6; exactly one warning names node 6 and `65535/6/0` across every build; and the watcher logs nothing. The other event paths share the build that this test covers.

**Test-first failures** (before any source change, upstream `3e41606`):

```text
ws_client_wire_models, matter_node_data_accepts_interview_versions_0_to_7:
panicked at crates/rs-matter-ws-client/tests/ws_client_wire_models.rs:1093:33:
interview_version 0 must deserialize: invalid matter node data: interview_version 0 must equal 6

migrated_interview_version_e2e: 0 passed; 3 failed
matter_ws_client_reads_migrated_nodes_at_their_stored_interview_versions:
  left: {"diagnostics": Err("invalid matter node data: interview_version 7 must equal 6"), "get_node 5": Err("JSON error: invalid matter node data: interview_version 7 must equal 6"), "get_node 6": Err("JSON error: invalid matter node data: interview_version 5 must equal 6"), "get_nodes": Err("JSON error: invalid matter node data: interview_version 7 must equal 6"), "start_listening": Err("JSON error: invalid matter node data: interview_version 7 must equal 6")}
 right: {"diagnostics": Ok({5: 7, 6: 5}), "get_node 5": Ok({5: 7}), "get_node 6": Ok({6: 5}), "get_nodes": Ok({5: 7, 6: 5}), "start_listening": Ok({5: 7, 6: 5})}
migrated_nodes_stored_at_an_unknown_interview_version_are_served_0: start_listening
  left: Err("JSON error: invalid matter node data: interview_version 8 must equal 6")
 right: Ok({5: 0, 6: 0})
migrated_node_with_corrupt_data_is_left_out_without_failing_the_other_nodes: start_listening
  left: Err("JSON error: invalid matter node data: invalid attribute key `65535/6/0`: invalid attribute path: concrete attribute path cannot contain wildcards: `*/6/0`")
 right: Ok({5: 6})
```

The event part of the corrupt-data test, written after the `build_commissioned_node_data` change and run before the watcher change, failed on the watcher's second warning:

```text
the connectivity watcher must not warn again about node 6: [CapturedEvent { level: Level(Warn), target: "rs_matter_ws_controller::node_availability", fields: {"available": "false", "error": "Node 6 cannot be served: invalid matter node data: invalid attribute key `65535/6/0`: invalid attribute path: concrete attribute path cannot contain wildcards: `*/6/0`", "message": "cannot build the node_updated that announces a Commissioned Node's new availability; every WebSocket Session records the new value without a frame", "node_id": "6"} }]
```

**Results** on the live tree between 23:50 and 23:55, upstream `/home/gp/Projects/matter-rs` on `main` at `3e41606` with no dirty path, and `git -C /home/gp/Projects/matter-rs diff --name-only 438b937 HEAD -- crates/rs-matter-controller ':(glob)**/Cargo.toml' ':(glob)**/Cargo.lock'` printing nothing (verified, per the Chief of Staff's note); `MATTER_RS_UPSTREAM_COMMIT` unset. The tree held A40's, A42's, A44's, and A45's edits in progress.
- `cargo test -p matter-rs-server --test migrated_interview_version_e2e --test legacy_migration_fidelity_e2e --test compat_golden_storage_e2e --test migrated_node_attributes_e2e --test node_availability_e2e --test e2e_matter_server --no-fail-fast`: 3 passed; 9 passed; 2 passed and 1 ignored; 2 passed; 13 passed; 12 passed. The new suite also passed six repeated runs and one `--test-threads=1` run.
- `cargo test -p rs-matter-ws-controller --test config_legacy_and_loaders --test ws_session_and_controller_handler --no-fail-fast`: 7 passed; 10 passed. A first attempt stopped on `cannot find function json_number_to_tlv_value in module crate::codec`, A40's edit in progress; the retry a minute later built.
- `cargo test -p rs-matter-ws-client --test ws_client_wire_models --test repo_guardrails --no-fail-fast`: 10 passed; 43 passed and 1 failed. The failure, `workspace_toolchain_edition_and_msrv_invariants`, names `repo_guardrails.rs` lines 3372 and 5251, the blocks that A44 and A45 are writing, not a file of mine. An earlier run's link failure named ticket 46 (W46) and is gone. `matter_rs_server_suites_reuse_the_shared_test_support_helpers`, the typography check, and the link check pass with the new suite and this ticket.
- `cargo clippy -p rs-matter-ws-client -p rs-matter-ws-controller -p matter-rs-server --all-targets -- -D warnings`: clean.
- `rustfmt --edition 2024 --check`: clean on all five changed sources. I ran `rustfmt` on the new suite only (`tests/support/mod.rs` kept its sha256 `ebf2a4a8...`); the other four were formatted by hand.
- `sha256sum -c SHA256SUMS` in `fixtures/compat/golden-storage/`: OK, and `git status` lists nothing under it.

**Deviations:**
1. **Ownership extended for condition 3's events.** The watcher warned at every failed build, so a left-out node's invariant came back at each availability change (the intermediate failure above). Meeting "the same rule for events" needed the watcher (`node_availability.rs`: the trait method and `apply`), the handler's `node_updated` of `impl NodeAvailabilityHost`, and new private items after `build_commissioned_node_data`. No Wave 6 ticket owns these regions: A43's triage inserts its debounce host after `impl NodeAvailabilityHost` and leaves it unchanged. An unbuildable `node_updated` for another reason still warns at every change, as ticket 30 tests.
2. **"Once per node and process" is literal.** The record is a process-wide `static` in `node_data_warnings`, keyed by compressed Fabric ID, Node ID, and warning. In production one handler lives per process. Tests in one binary share it, so each test of the new suite expects its warning for a different node or warning, as the suite's doc comment says.
3. **`node_left_out` means "left out at some point in this process".** If such a node's data were later repaired and a later build failed for another reason, such as a store read error, the watcher would record that change without its warning. The record keeps a global lock off every successful build.
4. **One test more than triaged.** The three planned tests keep their planned names; `migrated_node_with_corrupt_data_is_left_out_without_failing_the_other_nodes` is new for condition 3.

#### Proposed doc text

For the docs pass. Links are written as code spans of repository paths, so this ticket holds no link that resolves only from the target file; link them relative to that file when applying, as the earlier amendments do.

1. `CODING_STANDARDS.md` Section 3, line 80: replace the `MatterNodeData` bullet with:

   > `MatterNodeData` (`MatterNodeData::try_new` / `MatterNodeData::validate`, `#[serde(try_from = "RawMatterNodeData")]`, `#[serde(deny_unknown_fields)]`): enforces non-zero `node_id`, `interview_version <= MAX_INTERVIEW_VERSION` (`7`, the highest version that python-matter-server wrote; `INTERVIEW_VERSION`, `6`, is the version served after an interview), non-empty `date_commissioned` and `last_interview`, and validated concrete `AttributePath` keys in `attributes`. The Matter Server builds every Commissioned Node's `MatterNodeData` through `MatterNodeData::try_new` (`build_commissioned_node_data`), so `/ws` serves nothing that `MatterWsClient` rejects: a recorded `interview_version` above `MAX_INTERVIEW_VERSION` is served as `UNKNOWN_INTERVIEW_VERSION` (`0`), and a node that breaks another invariant, which only corrupt stored data can cause, is left out of node lists and events with one warning per node and process (`ADR-0002`, ticket 41).

2. ADR-0002, Architectural Guardrail 1: delete the last sentence of the ticket 31 amendment at line 16 ("`MatterNodeData::validate` in `rs-matter-ws-client` still accepts only `6`, so `MatterWsClient` cannot parse a migrated node served with another `interview_version` until its re-interview (a candidate ticket that ticket 31 records)."), and add this bullet after the ticket 34 amendment at line 17:

   > **Amendment (2026-11-10, ticket 41, `.scratch/matter-rs-server/issues/41-ws-client-rejects-migrated-interview-versions.md`):** `MatterNodeData::validate` accepts an `interview_version` from `0` to `MAX_INTERVIEW_VERSION` (`7`): python-matter-server wrote `1` to `7`, and it serves `0` (`UNKNOWN_INTERVIEW_VERSION`) for a stored node entry that it cannot load. `INTERVIEW_VERSION` (`6`) stays the version served after an interview. `build_commissioned_node_data` builds every Commissioned Node's `MatterNodeData` through `MatterNodeData::try_new`, so `/ws` serves no node that `MatterWsClient` rejects. It serves a recorded version above `7` as `0`, with one warning per node and process that names the version. It leaves a node whose `MatterNodeData` breaks another invariant, which only corrupt stored data can cause (for example an Attribute Path on the wildcard endpoint `65535`), out of `start_listening`, `get_nodes`, `diagnostics`, and every event, with one warning per node and process that names the node and the invariant: `get_node` answers it with `SDKStackError` (`7`), and the connectivity watcher records its availability without a frame. `crates/rs-matter-ws-client/tests/ws_client_wire_models.rs` (`matter_node_data_accepts_interview_versions_0_to_7`) and `crates/matter-rs-server/tests/migrated_interview_version_e2e.rs` enforce it.

3. ADR-0003, the 2026-11-10 node fidelity amendment:
   - Decision, last bullet (line 76): replace "Until its re-interview, `/ws` serves its stored `interview_version`." with "Until its re-interview, `/ws` serves its stored `interview_version`, or `0` (`UNKNOWN_INTERVIEW_VERSION`) for a stored version above `7`, which no python-matter-server release wrote (ticket 41)."
   - Consequences, last bullet (line 93): replace it with "`MatterWsClient` reads every `interview_version` that `/ws` serves, `0` to `7` (ticket 41, `.scratch/matter-rs-server/issues/41-ws-client-rejects-migrated-interview-versions.md`). A stored version above `7`, which only a hand-edited or foreign node file holds, is served as `0` with one warning per node and process, where python-matter-server serves it as stored; the node is still re-interviewed, because the rule reads the stored version, and ticket 42 records a stored version above `65535` so that it is served as `0` too."
4. `docs/deployment.md`, the migration bullet at line 40: append "A migrated node is served the `interview_version` it was stored with until its re-interview, and a stored version above 7, which no python-matter-server release wrote, is served as 0 with one warning. A Commissioned Node whose stored data breaks the wire format, for example an attribute on endpoint 65535, is left out of node lists and events with one warning that names it (ticket 41, `.scratch/matter-rs-server/issues/41-ws-client-rejects-migrated-interview-versions.md`)."
5. For W46: `.scratch/wiki/pit-of-success-standards.md` line 31 records `interview_version == 6` as of `9af34c6`; a new dated entry, not an edit, records the change. `.scratch/matter-rs-server/spec.md` user story 9 describes an interviewed node and needs no change.

**Open questions and follow-ups** (candidates, unchanged from the triage):
- Test Node import keeps a dump's attribute keys unchecked (`test_nodes.rs` lines 451-454 at `ac9937e`), and `test_node_to_matter_node_data` builds with a struct literal, so a Test Node imported with a key such as `*/6/0` still makes `MatterWsClient` reject the whole node list.
- A node entry without an `interview_version` key is read as 6 and not re-interviewed, while python-matter-server re-interviews it at version 0.
- A newtype `interview_version` field, or private `MatterNodeData` fields, would make an invalid value unconstructible everywhere once no wave edits the suites that build `MatterNodeData` literals.

### On 2026-11-11, review remediation by agent A41 (Wave 6)

The Chief of Staff's review of 2026-11-11 named three fixes; all are done, and the status stays closed.

**1. Per-handler warning state.**
- A new enum `NodeDataWarning` (`UnknownInterviewVersion`, `NodeLeftOut`) keys a new field of `HandlerMutableState`, `node_data_warnings: BTreeSet<(u64, NodeDataWarning)>`. `first_node_data_warning` and `node_left_out` read it through the handler's `state`.
- The process-wide `static` of `node_data_warnings` and the two `&'static str` warning constants are gone, and so is the Fabric in the key, since a handler serves one Controller.
- Production runs one handler per process, so each warning is still logged once per node and process; in tests each Matter Server keeps its own record. The suite's doc comment no longer asks its tests to warn about different nodes.
- `node_left_out(&self, node_id: u64) -> bool` keeps its signature for the two host impls that ticket 43 (A43) owns. I did not touch them (live lines 1690-1745 when the remediation started; the enum and the field above them move them down by 13 lines).

**2. Test Nodes are validated too, so the claim holds for every node `/ws` serves.**
- One conversion: `TestNodeData::into_matter_node_data` (`test_nodes.rs`) builds what the handler's struct literal built (`interview_version` `INTERVIEW_VERSION`; `is_bridge`, `matter_version`, and `endpoint_parents` falling back to the attributes through `crate::codec`) and validates it with `MatterNodeData::try_new`.
- `import_test_node` applies it to every node of a dump before it stores any, and answers `InvalidArguments` with `Invalid dump format: node entry <n> cannot be served: <invariant>`. It now stores a dump's nodes only once all of them pass, so its older format errors (an entry that is not an object, or has no attributes object) no longer leave the earlier nodes of the dump stored either.
- The handler serves Test Nodes only through `served_test_node_data`, which replaces `test_node_to_matter_node_data`: a node that fails is left out by the same `leave_node_out` as a Commissioned Node (one warning per node and handler naming the node and the invariant; `get_node` answers `SDKStackError`). Its four callers are the Test Node event bridge (`node_added`, `node_updated`), `collect_all_nodes`, `cmd_get_node`, and the `node_added` of `cmd_import_test_node`.
- After an import, nothing that the seam offers can make a stored Test Node invalid: `write_attribute` stores only a concrete canonical Attribute Path, `interview_node` only sets the version, and nothing changes a Test Node's dates or Node ID. So the left-out path of Test Nodes is a safety net that no test reaches through the seam; the new test pins the rejection at import.
- New test `import_test_node_rejects_node_data_that_matter_ws_client_rejects`: two dumps, each with a valid node and one node carrying `*/6/0` or an empty `last_interview`, are answered `InvalidArguments` naming `` `*/6/0` `` and `last_interview must not be empty`, and store neither node. A valid node, which carries the `interview_version` 2 of Home Assistant's own fixtures, then imports under `TEST_NODE_START` and is served at 6 by `start_listening` and `get_node`.
- Its test-first failure, before the `test_nodes.rs` and handler changes:

```text
import_test_node must answer InvalidArguments naming the broken invariant: [("`*/6/0`", false, "Ok(Null)"), ("last_interview must not be empty", false, "Ok(Null)")]
```

**3.** Lines 1690-1745 of `handler.rs` are untouched.

**Files changed in this remediation:** `handler.rs` (the enum, the field and its initializer, the helper block after `build_commissioned_node_data` with the new `leave_node_out`, `served_test_node_data`, and its four call sites), `test_nodes.rs` (the `use` block, `impl TestNodeData`, and `import_test_node`), `migrated_interview_version_e2e.rs` (module doc, `TEST_NODE_START` import, the new test), and this ticket (File ownership and this comment). File ownership lists each region.

**Results.** Upstream moved during the remediation: `/home/gp/Projects/matter-rs` is on `main` at `e65bd8d`, dirty only under `.scratch/`, and `git -C /home/gp/Projects/matter-rs diff --name-only 438b937 HEAD -- crates/rs-matter-controller ':(glob)**/Cargo.toml' ':(glob)**/Cargo.lock'` prints ten files of `crates/rs-matter-controller` (commits `8b03366`, `e8d9dd7`, `baf2322`, `9f23d27`, and `6408f20`: snapshot counters and DCL and attestation serde-boundary validation). By the Chief of Staff's note and rule 10, every result below, taken between 01:27 and 01:36 on the live tree with other agents' edits in progress, is therefore unverified against `438b937`. The brief rules out the pinned script for me and upstream's `main` will not return to `438b937`, so the pinned gate decides; `MATTER_RS_UPSTREAM_COMMIT` stayed unset.
- `cargo test -p matter-rs-server --test migrated_interview_version_e2e --test legacy_migration_fidelity_e2e --test compat_golden_storage_e2e --test migrated_node_attributes_e2e --test node_availability_e2e --test e2e_matter_server --test cli_dashboard_and_logging --no-fail-fast`: 4 passed; 9 passed; 2 passed and 1 ignored; 2 passed; 13 passed; 12 passed; 10 passed. The new suite also passed four more runs and one `--test-threads=1` run.
- `cargo test -p rs-matter-ws-controller --test config_legacy_and_loaders --test ws_session_and_controller_handler --test services_thread_testnodes_and_camera --no-fail-fast`: 7 passed; 10 passed; 16 passed. With `e2e_matter_server`, `cli_dashboard_and_logging`, and `ws_session_and_controller_handler`, these are every suite that imports Test Nodes.
- `cargo test -p rs-matter-ws-client --test ws_client_wire_models --test repo_guardrails --no-fail-fast`: 10 passed; 53 passed and 1 ignored.
- `cargo clippy -p rs-matter-ws-client -p rs-matter-ws-controller -p matter-rs-server --all-targets -- -D warnings`: clean.
- `rustfmt --edition 2024 --check`: clean on `handler.rs` (my one diff formatted by hand), `test_nodes.rs`, `node_availability.rs`, `lib.rs`, `ws_client_wire_models.rs`, and the suite.
- `sha256sum -c SHA256SUMS` in `fixtures/compat/golden-storage/`: OK, and `git status` lists nothing under it.

#### Proposed doc text (final; supersedes the closing comment's)

For the docs pass. Links are written as code spans of repository paths; link them relative to the target file when applying, as the earlier amendments do.

1. `CODING_STANDARDS.md` Section 3, line 80: replace the `MatterNodeData` bullet with:

   > `MatterNodeData` (`MatterNodeData::try_new` / `MatterNodeData::validate`, `#[serde(try_from = "RawMatterNodeData")]`, `#[serde(deny_unknown_fields)]`): enforces non-zero `node_id`, `interview_version <= MAX_INTERVIEW_VERSION` (`7`, the highest version that python-matter-server wrote; `INTERVIEW_VERSION`, `6`, is the version served after an interview), non-empty `date_commissioned` and `last_interview`, and validated concrete `AttributePath` keys in `attributes`. The Matter Server builds every `MatterNodeData` that it serves through `MatterNodeData::try_new`: `build_commissioned_node_data` for a Commissioned Node, and `TestNodeData::into_matter_node_data` for a Test Node, which `import_test_node` also applies before it stores one. So `/ws` serves nothing that `MatterWsClient` rejects: a recorded `interview_version` above `MAX_INTERVIEW_VERSION` is served as `UNKNOWN_INTERVIEW_VERSION` (`0`), `import_test_node` answers `InvalidArguments` for a dump with a node that fails, and any other node that fails, which only corrupt data can cause, is left out of node lists and events with one warning per node and process (`ADR-0002`, ticket 41).

2. ADR-0002, Architectural Guardrail 1: delete the last sentence of the ticket 31 amendment at line 16 ("`MatterNodeData::validate` in `rs-matter-ws-client` still accepts only `6`, so `MatterWsClient` cannot parse a migrated node served with another `interview_version` until its re-interview (a candidate ticket that ticket 31 records)."), and add this bullet after the ticket 34 amendment at line 17:

   > **Amendment (2026-11-10, ticket 41, `.scratch/matter-rs-server/issues/41-ws-client-rejects-migrated-interview-versions.md`):** `MatterNodeData::validate` accepts an `interview_version` from `0` to `MAX_INTERVIEW_VERSION` (`7`): python-matter-server wrote `1` to `7`, and it serves `0` (`UNKNOWN_INTERVIEW_VERSION`) for a stored node entry that it cannot load. `INTERVIEW_VERSION` (`6`) stays the version served after an interview, and every Test Node is served it. The Matter Server builds every `MatterNodeData` that it serves through `MatterNodeData::try_new` (`build_commissioned_node_data` for a Commissioned Node, `TestNodeData::into_matter_node_data` for a Test Node), so `/ws` serves no node that `MatterWsClient` rejects. It serves a recorded version above `7` as `0`, with one warning per node and process that names the version. `import_test_node` answers `InvalidArguments` for a dump with a node whose `MatterNodeData` breaks an invariant, before it stores any node of the dump. Any other node that breaks one, which only corrupt data can cause (for example a migrated Attribute Path on the wildcard endpoint `65535`), is left out of `start_listening`, `get_nodes`, `diagnostics`, and every event, with one warning per node and process that names the node and the invariant: `get_node` answers it with `SDKStackError` (`7`), and the connectivity watcher records its availability without a frame. `crates/rs-matter-ws-client/tests/ws_client_wire_models.rs` (`matter_node_data_accepts_interview_versions_0_to_7`) and `crates/matter-rs-server/tests/migrated_interview_version_e2e.rs` enforce it.

3. ADR-0003, the 2026-11-10 node fidelity amendment:
   - Decision, last bullet (line 76): replace "Until its re-interview, `/ws` serves its stored `interview_version`." with "Until its re-interview, `/ws` serves its stored `interview_version`, or `0` (`UNKNOWN_INTERVIEW_VERSION`) for a stored version above `7`, which no python-matter-server release wrote (ticket 41)."
   - Consequences, last bullet (line 93): replace it with "`MatterWsClient` reads every `interview_version` that `/ws` serves, `0` to `7` (ticket 41, `.scratch/matter-rs-server/issues/41-ws-client-rejects-migrated-interview-versions.md`). A stored version above `7`, which only a hand-edited or foreign node file holds, is served as `0` with one warning per node and process, where python-matter-server serves it as stored; the node is still re-interviewed, because the rule reads the stored version, and ticket 42 records a stored version above `65535` so that it is served as `0` too."
4. `docs/deployment.md`, the migration bullet at line 40: append "A migrated node is served the `interview_version` it was stored with until its re-interview, and a stored version above 7, which no python-matter-server release wrote, is served as 0 with one warning. A node whose stored data breaks the wire format, for example an attribute on endpoint 65535, is left out of node lists and events with one warning that names it, and `import_test_node` rejects a diagnostics dump with such a node (ticket 41, `.scratch/matter-rs-server/issues/41-ws-client-rejects-migrated-interview-versions.md`)."
5. For W46: `.scratch/wiki/pit-of-success-standards.md` line 31 records `interview_version == 6` as of `9af34c6`; a new dated entry, not an edit, records the change. `.scratch/matter-rs-server/spec.md` user story 9 describes an interviewed node and needs no change.

**Open questions and follow-ups:** the closing comment's first one (Test Node keys) is resolved here; the other two stand.

On 2026-11-10, the Chief of Staff accepted deviation 1 of the closing comment (the `Option` that `NodeAvailabilityHost::node_updated` in `crates/rs-matter-ws-controller/src/node_availability.rs` returns, so a node left out of `/ws` gets no second warning), since no Wave 6 ticket owns those lines, and told A43, whose debounce rework of [ticket 43](43-node-updated-debounce-has-no-production-caller.md) builds on that signature.
