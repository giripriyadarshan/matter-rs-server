# Let `MatterWsClient` Read Migrated Nodes Served With an `interview_version` Other Than 6

Status: needs-triage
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

Set at triage from the chosen fix. Candidates, at `36c6997`:

- `crates/rs-matter-ws-client/src/lib.rs`: `MatterNodeData::validate` and its doc comment (lines 1978-2008), and the doc comment of `interview_version` (line 1955)
- `crates/rs-matter-ws-controller/src/handler.rs`: only the construction at the end of `build_commissioned_node_data` (lines 3283-3296)
- `crates/rs-matter-ws-client/tests/ws_client_wire_models.rs`: new cases for the changed invariant
- `crates/matter-rs-server/tests/legacy_migration_fidelity_e2e.rs`: a new test, or `crates/matter-rs-server/tests/migrated_interview_version_e2e.rs` (new), using `crates/matter-rs-server/tests/support/mod.rs` read-only

## Acceptance criteria

- [ ] **The client reads migrated nodes.** A test migrates a scratch copy of `fixtures/compat/golden-storage/storage/` with one node stored at `interview_version` 7 and one at 5, through `MatterServer` + `MatterWsClient` + `VirtualFabricNetwork`, and asserts that `MatterWsClient::start_listening`, `get_nodes`, and `get_node` return both nodes with the `interview_version` that `/ws` serves (the stored value, unless triage chooses option 3) instead of failing. It never edits the committed set.
- [ ] **The server cannot serve what the client rejects.** A test or a type shows that `build_commissioned_node_data` builds only values that `MatterNodeData::validate` accepts.
- [ ] **Test first.** The tests are written first and fail before the fix (paste the failures into Comments).
- [ ] **No regression.** `legacy_migration_fidelity_e2e`, `compat_golden_storage_e2e`, `e2e_matter_server`, `ws_client_wire_models`, and `config_legacy_and_loaders` pass. Nothing under `fixtures/` changes.

## Verification

```sh
scripts/run-with-pinned-upstream.sh --upstream d7d3ae3 --name a41 \
    'test -p matter-rs-server --test legacy_migration_fidelity_e2e --test compat_golden_storage_e2e --test e2e_matter_server --no-fail-fast' \
    'test -p rs-matter-ws-client --test ws_client_wire_models --no-fail-fast' \
    'test -p rs-matter-ws-controller --test config_legacy_and_loaders --no-fail-fast' \
    'clippy -p rs-matter-ws-client -p rs-matter-ws-controller -p matter-rs-server --all-targets -- -D warnings'
(cd fixtures/compat/golden-storage && sha256sum -c SHA256SUMS)
```

Use the upstream commit that the brief names if it is not `d7d3ae3` (parallel-work rule 11).

## Notes

- **Severity.** Low: Home Assistant does not use `MatterWsClient`, but the repository's own end-to-end tests cannot read such a node through the primary testing seam.
- **Related.** [Ticket 42](42-persist-interview-version-after-reinterview.md) persists the version after a re-interview, which shortens the window in which this ticket's failure shows, but does not close it: a migrated node is served its stored version until its first re-interview.
- **Docs.** `CODING_STANDARDS.md` Section 3 (line 80), the ADR-0002 amendment (line 16), and the ADR-0003 Consequences (line 93) change with the fix; put proposed doc text in Comments.

## Comments
