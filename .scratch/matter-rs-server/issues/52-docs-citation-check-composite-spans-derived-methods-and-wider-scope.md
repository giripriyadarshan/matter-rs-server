# Extend the Docs Citation Check to Composite Spans, Derived Methods, and the Spec, Glossary, Deployment Notes, and Agent Guides

Status: needs-triage
Type: task
Blocked by: none

Follow [Parallel Work in One Shared Working Tree](../../../docs/agents/parallel-work.md).

## What to build

Found on 2026-11-11 in the closing comment of [ticket 45](45-docs-cite-only-existing-rust-items.md) ("Open questions and follow-ups", lines 202, 203, and 205) and its Notes ("Later scope", line 95), which leave three gaps in `schedule_1_docs_cite_only_existing_rust_items`. Line numbers below are in the working tree at `matter-rs-server@5c7d5a2`, read with upstream `matter-rs@0e4803e` on `## main`, clean; `repo_guardrails.rs` is [`crates/rs-matter-ws-client/tests/repo_guardrails.rs`](../../../crates/rs-matter-ws-client/tests/repo_guardrails.rs).

### 1. Composite spans are not read

`RustCitation::parse` (`repo_guardrails.rs`, lines 6002-6040) reads a span only when its whole text, without one trailing call-argument list and a trailing `!`, is one name or one `::` path, and returns `None` for any other: text after the argument list (lines 6012-6014) or a segment that is no identifier (lines 6032-6034). So no name inside a composite span is checked. Rust composites in the checked documents:

- [`CODING_STANDARDS.md`](../../../CODING_STANDARDS.md) Section 4: the six snapshot headings, `MatterServer::diagnostic_snapshot() -> MatterServerSnapshot` and its five peers (lines 101, 105, 107, 109, 111, and 113); `controller: MatterControllerSnapshot`, `ws_controller: WebSocketControllerSnapshot`, `ble_proxy: Option<BleProxyHubSnapshot>`, and `ota_uploads: Option<OtaUploadRegistrySnapshot>` (line 102); and `sessions: Vec<WebSocketSessionSnapshot>` (line 106).
- [ADR-0001](../../../docs/adr/0001-three-crate-workspace-cli-lifecycle-and-multi-listener-http-server.md) line 33: `Arc<RwLock<LogLevelState>>`. [ADR-0002](../../../docs/adr/0002-websocket-session-multiplexing-adaptive-backpressure-and-cluster-codec-registry.md) line 12: `cluster_status: Option<u8>` and `reason: Option<CommissionFailureReason>`; line 14: `attributes: AttributesData`.
- [ADR-0004](../../../docs/adr/0004-websocket-ble-proxy-ota-upload-tickets-and-background-services.md) line 15: `owners: HashMap<BtAddr, PeripheralOwner>`. The field has been `owners: Mutex<HashMap<String, PeripheralOwner>>` since `ble_proxy.rs` landed in `f6071cf` (`BleProxyHandlerInner`, `crates/rs-matter-ws-controller/src/ble_proxy.rs:1590`), and only upstream declares `BtAddr` (`crates/rs-matter-controller/src/rs_matter.rs`). Every name in the span resolves, so reading names alone would not catch this drift; comparing a `name: Type` span with the declared type of the field would.

Composites that are not Rust, and must stay unread: JSON and wire templates (ADR-0001 line 29, ADR-0002 line 27, ADR-0003 line 8, `AGENTS.md` line 16), CHIP SDK key templates (`ExampleOpCredsCAKey<N>`, ADR-0003 lines 20 and 118), a byte layout (`[opcode: u8, connection_handle: u16 BE, payload..]`, ADR-0004 line 18 and `CODING_STANDARDS.md` line 86), a commit subject (ADR-0001 line 48 and `CODING_STANDARDS.md` line 167), a BLE Proxy command (ADR-0004 line 14), and an expression (ADR-0004 line 21).

### 2. Methods that a derive or a trait default provides do not resolve

`RustItemIndex::scan_declarations` skips every attribute (lines 5559-5562), so a `#[derive(..)]` adds no member to its type, and a default method of a trait is no member of a type whose impl does not override it (ticket 45, line 203). Production code calls `MatterNodeData::deserialize(&event.data)` (`crates/rs-matter-ws-controller/src/node_updates.rs:154`), a method that `#[derive(Deserialize)]` provides (`crates/rs-matter-ws-client/src/lib.rs:1957-1959`), and the remediation comment of [ticket 43](43-node-updated-debounce-has-no-production-caller.md) cites it (line 370). A docs pass that carried that citation into ADR-0002 would fail on a method that exists. At `matter-rs-server@5c7d5a2` no checked document cites such a method: a search for `::default`, `::clone`, `::fmt`, `::eq`, `::cmp`, `::hash`, `::serialize`, and `::deserialize` found none.

### 3. Four guides are not read

The live test reads `docs/adr/*.md` and the two guides of `DOCS_CITING_RUST_ITEMS` (line 4940), `AGENTS.md` and `CODING_STANDARDS.md` (line 6717). Ticket 45 left `.scratch/matter-rs-server/spec.md`, `GLOSSARY.md`, `docs/deployment.md`, and `docs/agents/*.md` for later (line 95), and kept tickets and the wiki out as dated history. A rough scan (Notes) found 740 candidate spans in the four: 636 in [`spec.md`](../spec.md), 50 in [`GLOSSARY.md`](../../../GLOSSARY.md), 50 in [`docs/deployment.md`](../../../docs/deployment.md), 4 in [`docs/agents/parallel-work.md`](../../../docs/agents/parallel-work.md), and none in the other three pages of `docs/agents/`. At least 8 resolve nowhere:

- `spec.md` line 117: `high_water`, twice. Ticket 45 corrected the same name in ADR-0002 (line 21 at `matter-rs-server@5c7d5a2`) to `high_water_bytes` (`WebSocketSessionSnapshot`, `crates/rs-matter-ws-controller/src/session.rs:809`, and `SessionState`, line 991); the spec still carries the stale one.
- `spec.md` line 37: `ExampleOpCredsCAKey1`, `ExampleCARootCert1`, `ExampleOpCredsICAKey1`, and `ExampleCAIntermediateCert1`, the CHIP SDK key names of `chip.json` in the Legacy Data Store, which need a `NON_ITEM_NAMES` entry each (`ReferenceImplementation`) or a rule of their own.
- `spec.md` line 246: `TimeSynchronization::setUtcTime`, a Matter command in lowerCamelCase written as a path, which the data-name rule does not admit (the Chief of Staff's condition, ticket 45, line 167).
- `docs/agents/parallel-work.md` line 9: `CARGO_TARGET_DIR`, an environment variable that no production source reads (`EnvironmentVariable`).

The scan accepts a path when each segment is declared somewhere, so the real check, which resolves segment by segment, may find more.

### Candidate design; triage decides

1. **Composite spans.** Read each name and path inside a span that parses as a Rust type (`Option<BleProxyHubSnapshot>`), a field with its type (`name: Type`), or a signature (`path() -> Type`) as a single citation, and leave the non-Rust forms above unread; a template such as `ExampleOpCredsCAKey<N>` parses as a generic type too, so triage sets the rule that tells them apart. Optionally, compare a `name: Type` span with the declared type of the field, which catches ADR-0004 line 15; the struct is not always clear, since ADR-0002 line 9 writes the wire envelope of `CommandMessage` in Rust syntax, matching `RawCommandMessage` (`crates/rs-matter-ws-client/src/lib.rs:1614-1618`), not `CommandMessage`, whose `command` is an `ApiCommand` (line 1628).
2. **Derived methods.** A table of the derives and the methods each provides (`Clone`, `Debug`, `Default`, `PartialEq`, `PartialOrd`, `Ord`, `Hash`, serde's `Serialize` and `Deserialize`, and the `Error` derive of `thiserror`), read from each `#[derive(..)]` of a type; and for `impl Trait for Type`, the default methods of a trait that the index declares.
3. **Scope.** The four sources join `DOCS_CITING_RUST_ITEMS`, the failure message names them (lines 6781-6784), and the live test asserts that it read each one. Each failing span is fixed (`high_water`), admitted by a `NON_ITEM_NAMES` entry with its rule and origin, or marked as historical, in the same change.
4. **Not proposed.** The fixture READMEs under `fixtures/compat/`, which describe python-matter-server and CHIP SDK artifacts: the same scan found 37 of their 169 candidate spans resolving nowhere.

### Proposed doc text

For the docs pass; the closing comment gives the final text.

- `CODING_STANDARDS.md` Section 5, the first sub-bullet of **Citing Rust Items in the ADRs and Guides (Schedule 1)** (line 131): replace "in `docs/adr/*.md`, `AGENTS.md`, and `CODING_STANDARDS.md`" with "in `docs/adr/*.md`, `AGENTS.md`, `CODING_STANDARDS.md`, `GLOSSARY.md`, `docs/deployment.md`, `docs/agents/*.md`, and `.scratch/matter-rs-server/spec.md`", and append "Inside a span that is a Rust type, a field with its type, or a signature, each name and path is read the same way."
- The second sub-bullet (line 132): after "or a type that an inherent `impl` names" insert ", and a method that a `#[derive(..)]` of the type or the default body of a trait it implements provides".
- The same list of documents in the guardrail bullet (line 124) and in item 1 of the Chief-of-Staff Schedules of `AGENTS.md` (line 20).

## File ownership

Candidates at `matter-rs-server@5c7d5a2`; triage sets the exhaustive list:

- The docs-citation block of `repo_guardrails.rs` (lines 4935-7408) or, after [ticket 51](51-split-repo-guardrails-into-suites-per-concern.md), the suite that holds it.
- `.scratch/matter-rs-server/spec.md` line 117, and each other line of the four sources that the check flags and triage lists, only where a span is fixed or marked.
- This ticket.
- Read-only: every other file; no manifest, and nothing under `fixtures/` or any `src/`.

## Acceptance criteria

- [ ] **Composites.** The check reads the names inside Rust composite spans and passes each non-Rust composite form listed above. `bite_` tests show a renamed type inside `X::diagnostic_snapshot() -> XSnapshot` and inside `name: Option<Type>` failing with the file, line, and name, and each non-Rust form passing.
- [ ] **Derived methods.** A method that a derive or a trait default provides resolves on the type. `bite_` tests cover `MatterNodeData::deserialize` behind a synthetic `#[derive(Deserialize)]`, a trait default, and a method that neither provides, which still fails.
- [ ] **Four more sources.** The live test reads `spec.md`, `GLOSSARY.md`, `docs/deployment.md`, and `docs/agents/*.md`, asserts that it read each, and passes: `high_water` is fixed, and every other failing span is fixed, admitted with its rule and origin, or marked.
- [ ] **Existing bites.** Ticket 45's twelve `bite_docs_cite_check_*` tests pass with every assertion.
- [ ] **Clean.** Clippy `-D warnings` and `rustfmt --edition 2024 --check` are clean on the changed files, no manifest changes, and no em or en dash appears.

## Verification

```sh
scripts/run-with-pinned-upstream.sh --upstream 438b937 --name a52 \
    'test -p rs-matter-ws-client --test repo_guardrails' \
    'clippy -p rs-matter-ws-client --all-targets -- -D warnings'
CARGO_TARGET_DIR=target/agent-52 cargo test -p rs-matter-ws-client --test repo_guardrails docs_cite
rustfmt --edition 2024 --check crates/rs-matter-ws-client/tests/repo_guardrails.rs
```

After ticket 51, name the suite that holds the check instead of `repo_guardrails`. The check reads upstream sources, so the pinned run is the one that counts (parallel-work rules 10 and 11). Use the upstream commit that the brief names if it is not `438b937`, and delete `target/agent-52` afterwards.

## Notes

- **Severity.** Low: documents and a test-only guardrail. But Workflow step 2 of `AGENTS.md` sends every agent to `spec.md` before it writes code, and the spec still names `high_water`.
- **Scan method** (rough heuristics, not the guardrail). Code spans outside fenced blocks, shaped as `RustCitation::parse` reads them; declarations found by regular expressions in the `.rs` files of the workspace and of upstream `crates/rs-matter-controller/` at `matter-rs@0e4803e`, after stripping comments and literals; data names from the whole string literals of `crates/*/src/` above a column-0 `#[cfg(test)]`; and the exemptions of `NON_ITEM_NAMES`, `FORBIDDEN_GLOSSARY_SYNONYMS`, and the crate names of `Cargo.lock`. On the documents the check reads today, it reports no failure among 1,523 candidates, as the live check does. The script stays in the ticket writer's session folder; nothing was written to the tree.
- **Without this ticket.** A docs pass can correct ADR-0004 line 15 and `spec.md` line 117 at any time.
- **Order.** After ticket 51, so that this ticket owns the suite of the check whole. If [ticket 56](56-agent-facing-documents-within-the-read-limit.md) moves sections of `CODING_STANDARDS.md` to pages of their own, the check reads those pages too.

## Comments
