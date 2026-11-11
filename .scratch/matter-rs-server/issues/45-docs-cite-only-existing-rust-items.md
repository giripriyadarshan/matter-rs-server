# Fail the Guardrails When the ADRs, AGENTS.md, or CODING_STANDARDS.md Cite a Rust Item That Does Not Exist

Status: closed
Type: task
Blocked by: none

Follow [Parallel Work in One Shared Working Tree](../../../docs/agents/parallel-work.md).

## What to build

Found on 2026-11-10 by the Chief of Staff's tracker while filing tickets 40 to 44 (`42930a6`): `36c6997`, the docs commit of Wave 5, cites three things that the code of the same commit no longer has. `a50a386` corrected these three on 2026-11-10; this ticket keeps the next such drift from landing unnoticed. Line numbers below are at `36c6997` and still hold at `a50a386`, with upstream `matter-rs@d7d3ae3`.

- **A renamed function.** [ADR-0003](../../../docs/adr/0003-config-storage-legacy-python-migration-and-startup-artifact-ingestion.md) line 107 says that attributes "are rebuilt from records only by `commissioning_session_attributes`". [Ticket 34](34-migrated-nodes-served-synthesized-attributes.md) named the method so in its Phase B comment (line 183) and renamed it to `attributes_rebuilt_from_records` in its review remediation comment (line 232; `crates/rs-matter-ws-controller/src/handler.rs:3034`).
- **A moved function.** [ADR-0002](../../../docs/adr/0002-websocket-session-multiplexing-adaptive-backpressure-and-cluster-codec-registry.md) line 88 places `next_node_availability` "in `crates/rs-matter-ws-controller/src/handler.rs`". [Ticket 30](30-migrated-nodes-reported-available-at-startup.md)'s review remediation moved it to `crates/rs-matter-ws-controller/src/node_availability.rs:36`, and `handler.rs` only re-exports it (lines 1683-1685).
- **A changed behavior.** ADR-0002 line 91 says that `get_icd_state` replies, "which name no node, are not aligned". The same remediation aligned them: `handle_command` stamps the `IcdStateData` replies of `get_icd_state`, `register_icd`, and `unregister_icd` with the request's node ID (`handler.rs:2810-2821`), and `WebSocketSession::send_result_message_for_node` aligns them (`crates/rs-matter-ws-controller/src/session.rs:1460-1470`). Ticket 30's remediation comment proposed the corrections for lines 88 and 91 (its second "Proposed doc text", line 394), and `36c6997` did not apply them.

Only the first is a name that no longer exists. The second is caught only if the check also compares a cited file with the file that declares the item (design item 4 below), and the third is a behavior claim that no identifier check can see (Notes).

**More of the same.** A throwaway scan on 2026-11-10 (method in Notes; nothing committed) found six more names in these sources that no Rust source of the workspace at `36c6997` or of upstream `rs-matter-controller` at `matter-rs@d7d3ae3` declares. `a50a386` left them as they are:

- [ADR-0001](../../../docs/adr/0001-three-crate-workspace-cli-lifecycle-and-multi-listener-http-server.md) line 24: `remove_stale_socket(&path)`; the function is `prepare_unix_socket_path` (`crates/matter-rs-server/src/cli.rs:1788`).
- [CODING_STANDARDS.md](../../../CODING_STANDARDS.md) line 109: `ClusterCodecRegistrySnapshot` "reports" `custom_vendor_cluster_count`, `wago_window_covering_extension_registered`, and `total_registered_clusters`; its fields are `standard_cluster_count`, `custom_cluster_count`, `total_cluster_count`, `total_attribute_count`, `total_command_count`, `total_event_count`, `standard_cluster_ids`, and `custom_cluster_ids` (`crates/rs-matter-ws-controller/src/codec.rs:441-450`).
- CODING_STANDARDS.md line 111: `ConfigStorageSnapshot` "reports" `has_default_wifi_credentials` and `has_default_thread_credentials`; its fields are `wifi_credentials_set` and `thread_credentials_set` (`crates/rs-matter-ws-controller/src/config.rs:922` and `924`, in lines 916-928).
- Borderline: ADR-0002 line 19 calls the high-water mark `high_water`; the snapshot field is `high_water_bytes` (`session.rs:814`).

User-visible impact:

- **Agents follow these documents as the contract.** `AGENTS.md` (Workflow step 2) sends every agent to `CODING_STANDARDS.md` and the ADRs before it writes code. A stale name sends an agent to an item that does not exist, or to the wrong file, and a docs pass can bring a renamed item back into the documents, as `36c6997` did with `commissioning_session_attributes`.
- **Nothing flags it today.** `repo_guardrails` checks these files for broken relative links and em or en dashes, and the schedule list of `AGENTS.md` against the wiki, but not whether the Rust items they cite exist.

Candidate design; triage decides:

1. **Scope.** Every backticked span outside fenced code blocks in `docs/adr/*.md`, `AGENTS.md`, and `CODING_STANDARDS.md` that looks like a Rust function, type, module, constant, field, or variant name: snake_case with an underscore, PascalCase with two humps, SCREAMING_CASE with an underscore, each optionally followed by call arguments, or a `::` path of such names.
2. **Resolution.** A name resolves when a Rust source declares it (`fn`, `struct`, `enum`, `trait`, `type`, `mod`, `const`, `static`, `macro_rules!`, an enum variant, or a struct field) in `crates/**/*.rs`, or in the sources of the upstream `rs-matter-controller` package that `cargo metadata` resolves (`upstream_controller_manifests`, `crates/rs-matter-ws-client/tests/repo_guardrails.rs:266`). A `::` path resolves only segment by segment (a type, then its variant, field, or method): a last-segment check accepts `AnyType::Unix` whenever some enum has a `Unix` variant.
3. **Historical names.** An explicit, local marker for a name that a dated amendment cites on purpose, for example an HTML comment on the same line, `<!-- historical: commissioning_session_attributes -->`, which renders as nothing. A marked name that resolves again is itself a violation, so markers cannot outlive their reason. Alternative: a table of (document, name, reason) in the guardrail.
4. **Optional: cited files.** When a sentence pairs an item with a `.rs` path ("`X` in `path/to/file.rs`"), that file must declare `X`, not only re-export it. This catches ADR-0002 line 88.
5. **Pure, with bite tests.** As parallel-work rule 5 and `CODING_STANDARDS.md` Section 5 require: a pure function over the document texts, the declared names, and the exemption vocabularies returns one violation per span, naming the file, the line, the name, and how to fix or mark it; a live test runs it on the tree, and permanent synthetic `bite_` tests prove it without touching the tree.

Expected false-positive sources. The scan found 1263 candidate spans: 845 resolve in the workspace, 146 only in upstream `rs-matter-controller`, and 272 resolve nowhere. The 272 fall into these groups:

- **68: the forbidden synonyms that `CODING_STANDARDS.md` Section 1 lists** (`gateway_daemon`, `json_converter`, `mock_device`), which must not exist. The array of `zero_forbidden_glossary_synonyms_in_production_identifiers` (`repo_guardrails.rs:779-849`) could become a shared constant that both checks read.
- **51: PascalCase names that are not Rust items here.** These are Matter specification names (clusters, attributes, commands, and events such as `PartsList`, `SetUTCTime`, `NetworkInterfaces`, and `MeasuredValue`), names from the CHIP SDK and matter.js (`TlvFabricMetadata`, `TlvEpochS`), a glossary identifier that no type uses yet (`CameraStreamSession`), and operating system names (`LockFile`).
- **50: wire names**, string literals in `rs-matter-ws-client`: commands and their aliases (`get_log_level`, `update_node`), events (`endpoint_removed`, `subscription_report`), and BLE Proxy commands (`discover_services`). The guardrail runs inside `rs-matter-ws-client`'s tests, so `ApiCommand::from_str` (`crates/rs-matter-ws-client/src/lib.rs:1505`) and `EventName::from_str` (line 2133) can recognize command and event names exactly.
- **43: SCREAMING_CASE names that are not constants.** These are the environment variables of the CLI flags (`STORAGE_PATH`, `THREAD_REST_PROBE_PORT`), other environment variables (`MATTER_RS_UPSTREAM_COMMIT`, `SSL_CERT_FILE`, `CARGO_MANIFEST_DIR`), and protocol names (`NO_COMMAND_RESPONSE`, `SUN_LEN`). CLI flags themselves (`--storage-path`) do not look like identifiers.
- **23: std and third-party paths** (`File::try_lock`, `std::env::set_var`, `serde_json::from_slice`, `CryptoProvider::install_default`, `clippy::unwrap_used`).
- **4: test target names**, the file stems of suites (`compat_golden_storage_e2e`).
- **33 other snake_case spans**, which hold the seven stale names and the borderline `high_water` above, and these other names: parameter names (`build_fn`), third-party methods cited alone (`tls_certs_only` of `reqwest`'s `ClientBuilder`), crate names (`rand_core`), lints (`unsafe_code`), rustfmt keys (`style_edition`), std functions cited alone (`symlink_metadata`), reference-server names (`subscribe_attribute`), and route and wire arguments (`ticket_id`).
- **Upstream items.** Without upstream resolution, the 146 upstream-only spans would fail. With it, the check reads the upstream sources at the commit that the build resolves, and an upstream rename can fail it without a change here, like any upstream drift (Schedule 6). A pinned run reads the pinned clone (ticket 38, parallel-work rule 11).

Each exemption should be a named rule or vocabulary with its reason, never a catch-all.

## File ownership

Set at triage on 2026-11-10 from the chosen design (triage comment below). Exhaustive, at `matter-rs-server@ac9937e`:

- `crates/rs-matter-ws-client/tests/repo_guardrails.rs`, two regions only:
  - The forbidden-synonym array of `zero_forbidden_glossary_synonyms_in_production_identifiers` (lines 779-849) and the loop that reads it (line 865). The array moves, with the same 69 entries in the same order, into the shared constant `FORBIDDEN_GLOSSARY_SYNONYMS`, declared directly above the test (between lines 769 and 771); the loop reads the constant, and the rest of the test is unchanged.
  - A new block appended at the very end of the file, after ticket 36's block (lines 2203-2827, A44's for ticket 44), under its own section header `// Docs cite only existing Rust items (ticket 45)`: the Rust lexer and declaration index, the pure checker, the `NON_ITEM_NAMES` table, a `cargo metadata` helper, the live test `schedule_1_docs_cite_only_existing_rust_items`, and the `bite_docs_cite_check_*` tests. Code that ticket 44 appends goes above this header. The block uses fully qualified paths or function-local `use` items, so the file's imports (lines 3-6) stay untouched.
- `docs/adr/0001-three-crate-workspace-cli-lifecycle-and-multi-listener-http-server.md` line 24: `remove_stale_socket(&path)` becomes `prepare_unix_socket_path(&path)` (`crates/matter-rs-server/src/cli.rs:1788`).
- `docs/adr/0002-websocket-session-multiplexing-adaptive-backpressure-and-cluster-codec-registry.md` line 19: both `high_water` become `high_water_bytes` (`SessionState`, `crates/rs-matter-ws-controller/src/session.rs:1001`, and `WebSocketSessionSnapshot`, line 814).
- `CODING_STANDARDS.md`:
  - line 39: `CameraStreamSession` leaves item 31, which keeps `CameraStreamSessionManager` (no type has had that name since `9af34c6`; the session type is the private `TrackedCameraSession`, `crates/rs-matter-ws-controller/src/camera.rs:2155`), unless the Chief of Staff prefers a marker (Questions).
  - line 109: the three stale fields become the eight fields of `ClusterCodecRegistrySnapshot` (`crates/rs-matter-ws-controller/src/codec.rs:441-450`).
  - line 111: `has_default_wifi_credentials` and `has_default_thread_credentials` become `wifi_credentials_set` and `thread_credentials_set` (`crates/rs-matter-ws-controller/src/config.rs:922` and `924`), in the struct's order.
- This ticket file.
- Nothing else: no manifest, nothing under `fixtures/`, no other document or source, and no doc text beyond the names above. Proposed doc text for the `AGENTS.md` Schedule 1 entry, `CODING_STANDARDS.md` Section 5, and the Schedule 1 section of `.scratch/wiki/schedules.md` goes in Comments for the docs pass.

## Acceptance criteria

- [ ] **One pure check.** A pure checker and a live test in `crates/rs-matter-ws-client/tests/repo_guardrails.rs` (for example `docs_cite_only_existing_rust_items`) fail on every backticked identifier-like span in `docs/adr/*.md`, `AGENTS.md`, and `CODING_STANDARDS.md` that resolves to no item of the workspace or of the upstream `rs-matter-controller` that `cargo metadata` resolves. Each violation names the file, the line, the name, and how to fix or mark it.
- [ ] **Full paths.** A `::` path resolves segment by segment, not by its last segment alone.
- [ ] **Historical names.** A name marked as historical passes, a marked name that resolves fails, and the marker is explicit and next to the citation (or in the triaged table, with a reason).
- [ ] **Named exemptions.** Each false-positive source above passes through a named rule or vocabulary with its reason.
- [ ] **Green when it lands.** The live check passes on the tree: every stale name above is fixed, by a docs pass or in this change, or marked as historical.
- [ ] **Bites.** Permanent pure `bite_` tests (parallel-work rule 5) cover a renamed function as at ADR-0003 line 107, a renamed snapshot field as at `CODING_STANDARDS.md` line 109, a wrong path segment, a marked historical name that passes, a marked name that resolves, one passing case for each exemption, and, if triage adopts design item 4, a function cited with the file that only re-exports it, as at ADR-0002 line 88.
- [ ] **Clean.** Clippy `-D warnings` and `rustfmt --edition 2024 --check` are clean, and no manifest changes.

## Verification

```sh
scripts/run-with-pinned-upstream.sh --upstream d7d3ae3 --name a45 \
    'test -p rs-matter-ws-client --test repo_guardrails' \
    'clippy -p rs-matter-ws-client --all-targets -- -D warnings'
CARGO_TARGET_DIR=target/agent-45 cargo test -p rs-matter-ws-client --test repo_guardrails
rustfmt --edition 2024 --check crates/rs-matter-ws-client/tests/repo_guardrails.rs
```

`repo_guardrails` compiles no upstream code, but this check reads upstream sources, so the pinned run is the one that counts (parallel-work rules 10 and 11). Use the upstream commit that the brief names if it is not `d7d3ae3`, and delete `target/agent-45` afterwards.

## Notes

- **Severity.** Low: documents only, but they are the documents every agent reads before writing code.
- **Behavior claims stay out of reach.** ADR-0002 line 91 cites only names that exist. Catching that kind of drift takes the docs pass applying each ticket's latest proposed doc text, here ticket 30's second proposal, not a token check.
- **Scan method** (rough heuristics, not the guardrail). Candidates: backticked spans outside fenced code blocks, call arguments stripped, matching the shapes of design item 1. Declared names: the declarations of design item 2 found by regular expressions in `crates/**/*.rs` at `36c6997` (3969 names) and in `crates/rs-matter-controller/**/*.rs` at `matter-rs@d7d3ae3` (2418 names), read with `git show`. Paths were resolved by their last segment only. The scan resolved wire names against string literals in `crates/rs-matter-ws-client/src/lib.rs`, test target names against suite file stems, and forbidden synonyms against the guardrail's array.
- **Later scope.** `.scratch/matter-rs-server/spec.md`, `GLOSSARY.md`, `docs/deployment.md`, and `docs/agents/*.md` could join. Tickets and the wiki are dated history that cites former names on purpose, so they stay out.
- **Schedule.** Triage names the schedule that owns the check: Schedule 1, with the link check, or Schedule 4, with the ADR invariants. The `AGENTS.md` wording follows.

## Comments

On 2026-11-10, A45 triaged this ticket (Wave 6, Phase A) at `matter-rs-server@ac9937e`, with upstream `matter-rs@438b937` (`## main`, clean). The status stays for the Chief of Staff to set.

**Findings re-verified.** A throwaway Python prototype of the design below, kept in the session folder (nothing written to the tree), read every document and `.rs` file with `git show` at `ac9937e` (49 workspace files) and at upstream `438b937` (29 files under `crates/rs-matter-controller/`). The ticket's line numbers hold at `ac9937e`. `a50a386` fixed ADR-0003 line 107 and ADR-0002 lines 88 and 91. Still stale: ADR-0001 line 24 (`remove_stale_socket(&path)`; the function is `prepare_unix_socket_path`, `cli.rs:1788`), ADR-0002 line 19 (`high_water`, twice; `SessionState::high_water_bytes`, `session.rs:1001`, and `WebSocketSessionSnapshot::high_water_bytes`, line 814), and CODING_STANDARDS.md lines 109 (three fields, `codec.rs:441-450`) and 111 (two fields, `config.rs:922` and `924`). New: CODING_STANDARDS.md line 39 cites `CameraStreamSession`, which no source has declared since `9af34c6`. Not stale: `subscribe_attribute` (ADR-0003 line 80) is python-matter-server's removed command, and `InteractionReportData` (ADR-0002 line 31) and `TlvFabricMetadata` (ADR-0003 line 20) are matterjs-server names (`packages/ws-client/src/models/model.ts` and `packages/matter-server/src/converter/TlvSchemas.ts`).

**Decisions.**

1. **Candidates (design item 1, as proposed).** In `docs/adr/*.md`, `AGENTS.md`, and `CODING_STANDARDS.md`: every inline code span outside fenced code blocks (``` or ~~~, indented or not) whose whole text, after one trailing call-argument group `(...)` and a trailing macro `!` are stripped, is one name shaped snake_case with an underscore, SCREAMING_CASE with an underscore, or PascalCase with two or more capitals and a lowercase letter, or a `::` path of two or more identifiers (`r#` allowed). Composite spans (`name: Type`, `A -> B`, `Vec<T>`; 26 at `ac9937e`) stay out, as later scope.
2. **Resolution (design item 2).** A Rust lexer (comments, strings, raw strings, byte and char literals, lifetimes) feeds a declaration index of every `.rs` file of the workspace members and of the upstream `rs-matter-controller` package that `cargo metadata` resolves (`upstream_controller_manifests`): `fn`, `struct`, `enum`, `union`, `trait`, `type`, `mod` (inline, file, crate root, and test target), `const`, `static`, `macro_rules!`, enum variants, struct and struct-variant fields, function parameters, and every type that an inherent `impl` names (only the declaring crate can write one, so this admits macro-generated types such as upstream's `TimeSynchronization`). A single name resolves when anything declares it. A path resolves segment by segment: its first segment is a crate, module, or type of the index; after a module comes an item the module declares or re-exports with `pub use`; after a type comes its variant, its field, or an associated `fn`, `const`, or `type` of its inherent impls, trait impls, or trait body, followed through `type` aliases (`ListenTarget = ResolvedBindTarget`, `WebServer = MatterServer`). Modules are keyed by name, not by full path; no document needs more.
3. **Historical marker (design item 3).** `<!-- historical: NAME -->` on the citation's line, where NAME is the citation without call arguments (one marker per name, any number per line). A marked name passes only while nothing else admits it: a marked name that resolves or passes an exemption fails ("remove the marker"), and so does a marker that names no citation on its line. Once the stale names are fixed, `ac9937e` needs no marker. Rejected: a (document, name, reason) table in the guardrail, which drifts from the lines it describes and makes every amendment edit the guardrail.
4. **Cited files (design item 4, adopted).** For the exact pattern "`X` in `P.rs`" (a candidate span, ` in `, a span ending in `.rs`), `P.rs` must declare the last segment of `X`; a `use` re-export does not count, and the violation lists the files that do declare it. `P.rs` is a repository-relative workspace path, or an upstream path as upstream's repository spells it (`crates/rs-matter-controller/...`). `ac9937e` has nine such pairs, all correct; at `36c6997` the rule flags ADR-0002 line 88.
5. **Pure, with bites (design item 5).** `RustItemIndex::from_sources(&[RustSource])` and `docs_rust_citation_violations(documents, &index, &exemptions)` are pure; the live test feeds them the tree and `cargo metadata`. Each failing citation yields one violation (duplicates on a line collapsed) naming the file, the line, the citation, why it fails (for a path, the segment and up to 12 members of the type it searched), and how to fix it: cite the current name, append `<!-- historical: NAME -->` for a former name cited on purpose, or add a name from outside Rust to `NON_ITEM_NAMES` with its rule and origin.

**Exemptions**, each a named rule with its reason, tried only after no declaration resolves the citation:

- **`FORBIDDEN_GLOSSARY_SYNONYMS`** (the shared constant, adopted): `CODING_STANDARDS.md` Section 1 cites these because they must not exist. One array now serves both checks, and a compound synonym that Section 1 adds without adding it to the array fails here.
- **Data names** (derived): the name, or for a PascalCase name its lowerCamelCase form (an acronym counts as one word, so `SetUTCTime` becomes `setUtcTime`), is a whole string literal in a production source of the workspace (`crates/*/src/`, above a column-0 `#[cfg(test)]`). Wire names (commands, aliases, events, BLE Proxy commands and events, argument keys such as `only_available`), CLI environment variables, and the Cluster Codec Registry's cluster, attribute, command, and event names are data, not items; reading them from the code keeps a renamed one failing. Test literals are excluded because tests spell stale names on purpose, and upstream literals because they admit nothing at `ac9937e`.
- **External crate paths** (derived): a single name or a path's first segment that is a crate `cargo metadata` resolves outside the workspace and upstream, or `std`, `core`, or `alloc`. Their items are out of scope.
- **Primitive type paths** (derived): `f32::from_bits`.
- **`NON_ITEM_NAMES`**: a table of (name, rule, origin), 34 entries at `ac9937e`, whose rules are the variants of an enum, each documenting its reason. An entry also admits paths that start with it (`File::try_lock`). An entry that no document cites, or that a declaration shadows, fails ("remove the entry"), so entries cannot outlive their citations.
  - `ExternalRustItem`, a std or third-party item cited without its crate path (12): `File`, `FileType`, `RwLock`, `io`, `remove_file`, `symlink_metadata` (std); `Client`, `ClientBuilder`, `tls_certs_merge`, `tls_certs_only` (`reqwest`); `CryptoProvider`, `install_default` (`rustls`).
  - `Toolchain`, Rust syntax, lints, and tool keys (5): `macro_rules`, `expr_2021`, `unsafe_code`, `clippy`, `style_edition`.
  - `EnvironmentVariable`, one that no production source reads (5): `CARGO_MANIFEST_DIR`, `GIT_DIR`, `SSL_CERT_FILE`, `SSL_CERT_DIR`, `MATTER_RS_UPSTREAM_COMMIT`.
  - `MatterSpecification`, a name the Cluster Codec Registry does not spell as data (4): `InvokeRequest`, `KeySetReadResponse`, `NO_COMMAND_RESPONSE`, `INVALID_IN_STATE`.
  - `ReferenceImplementation`, a name another Matter implementation gives its own item (6): `subscribe_attribute` (python-matter-server), `InteractionReportData` and `TlvFabricMetadata` (matterjs-server), `TlvEpochS` and `TlvEpochUs` (matter.js), `TLVReader` (CHIP SDK).
  - `OperatingSystem` (2): `LockFile` (Windows), `SUN_LEN` (POSIX).
- Test target names need no rule: an integration test's file stem is its crate root, a declared module.

**Schedule.** Schedule 1, beside its sibling, the relative link check: both verify cheaply, in every `cargo test`, that what a document points at exists. The live test is `schedule_1_docs_cite_only_existing_rust_items`. Rejected: Schedule 4, which runs the full gate and verifies ADR invariants in code, while this check reads documents. Since the check reads upstream sources, an upstream rename can fail it without a change here, which Schedule 6 explains; a pinned run reads the pin (parallel-work rules 10 and 11).

**Evidence** (prototype, `ac9937e` with upstream `438b937`). 1289 candidate spans: 1010 resolve as declarations (776 single names in the workspace, 139 only upstream, 95 paths segment by segment), 116 as data names, 69 as forbidden synonyms, 18 as external crate paths, 6 as primitive type paths, and 61 through `NON_ITEM_NAMES`; 9 fail, the eight stale names above (`high_water` twice). After the doc fixes in File ownership: zero violations and zero markers. History: at each of the 13 commits that changed these documents since `04dcfb9`, the design flags the same eight stale names, and at `36c6997` also `commissioning_session_attributes` and `next_node_availability` with `handler.rs`, the two drifts of What to build. The data-name rule never admitted a name that another of those commits declares as an item, except `endpoint_added` and `commission_with_code`, which are wire names too. Cost: one `cargo metadata` call (the toolchain guardrail already makes one) and lexing about 127,000 lines, well under a second.

**Rejected alternatives.**

- `ApiCommand::from_str` and `EventName::from_str` as the wire-name oracle: they miss BLE Proxy names, argument keys, CLI environment variables, and registry names, and would couple this test to `lib.rs`, which A43 edits in this wave. The data-name rule covers all of them from the code.
- A hand-kept list of Matter specification names: the data-name rule admits 37 PascalCase cluster, attribute, command, and event names from the code, leaving four `MatterSpecification` entries.
- Last-segment path resolution, as the ticket's scan did: it accepts `AnyType::Unix` whenever some enum has a `Unix` variant.
- Verifying external items against the Cargo registry sources and `rust-src`: slow, and `rust-src` is not always installed.
- Spans in `spec.md`, `GLOSSARY.md`, `docs/deployment.md`, and `docs/agents/*.md`: later scope, as Notes say.

**Test plan (Phase B).** Pure, permanent bites:

1. `bite_docs_cite_check_rejects_a_renamed_function` (ADR-0003 line 107 at `36c6997`: `commissioning_session_attributes` against `attributes_rebuilt_from_records`), asserting the file, the line, the name, the marker text, and the `NON_ITEM_NAMES` hint.
2. `bite_docs_cite_check_rejects_a_renamed_snapshot_field` (CODING_STANDARDS.md line 109).
3. `bite_docs_cite_check_resolves_paths_segment_by_segment`: `ServerErrorCode::Unix` fails although another enum has a `Unix` variant, naming the type and its members; an alias, a `pub use`, a raw-identifier module path, and a macro-generated type with an inherent impl pass.
4. `bite_docs_cite_check_accepts_marked_historical_names`.
5. `bite_docs_cite_check_rejects_markers_that_resolve_or_name_no_citation`.
6. `bite_docs_cite_check_rejects_an_item_cited_with_a_file_that_only_reexports_it` (ADR-0002 line 88 at `36c6997`), and accepts the declaring file.
7. `bite_docs_cite_check_accepts_each_named_exemption`: one passing case each for data names (exact and lowerCamelCase), external crate paths, primitive type paths, forbidden synonyms, and every `NON_ITEM_NAMES` rule.
8. `bite_docs_cite_check_rejects_unused_or_shadowed_non_item_names`.
9. `bite_docs_cite_check_reads_only_identifier_spans_outside_fenced_code`.
10. `bite_docs_cite_check_index_ignores_comments_strings_and_test_literals`.

The live test `schedule_1_docs_cite_only_existing_rust_items` also asserts that it read at least one ADR, `AGENTS.md`, `CODING_STANDARDS.md`, upstream sources, and candidate spans, so it cannot pass vacuously. Commands, each result recorded with upstream's branch and HEAD: `CARGO_TARGET_DIR=target/agent-45 cargo test -p rs-matter-ws-client --test repo_guardrails docs_cite`, the same with the filter `zero_forbidden_glossary_synonyms`, the whole `repo_guardrails` suite once, and `cargo clippy -p rs-matter-ws-client --all-targets -- -D warnings`; `target/agent-45` is deleted afterwards. Because `repo_guardrails.rs` is shared, I format my code in isolation with the repository's `rustfmt.toml` and check that `rustfmt --edition 2024 --check` reports no hunk inside my two regions; hunks elsewhere belong to their owners and are reported, not fixed.

**Proposed doc text** (drafts; the closing comment gives the final text):

- `AGENTS.md`, the Schedule 1 entry, after "by number and name;": "every Rust item that `docs/adr/*.md`, `AGENTS.md`, and `CODING_STANDARDS.md` cite in backticks, against the declarations of the workspace and of upstream `rs-matter-controller` (`<!-- historical: NAME -->` marks a former name cited on purpose);".
- `CODING_STANDARDS.md` Section 5, the `repo_guardrails.rs` bullet: add to the Schedule 1 parenthetical "and the resolution of every Rust item that `docs/adr/*.md`, `AGENTS.md`, and `CODING_STANDARDS.md` cite in backticks, in `schedule_1_docs_cite_only_existing_rust_items`", plus a sub-bullet for authors: cite current names; a path resolves segment by segment; "`X` in `P.rs`" requires `P.rs` to declare `X`; mark a former name cited on purpose with `<!-- historical: NAME -->`; and admit a name from outside Rust through `NON_ITEM_NAMES` with its rule and origin.
- `.scratch/wiki/schedules.md`, the Schedule 1 section (its owner's): the same check.

**Questions for the Chief of Staff.**

1. `CameraStreamSession` (CODING_STANDARDS.md line 39): drop it from item 31, as proposed, or keep it with a marker? Renaming the private `TrackedCameraSession` to `CameraStreamSession` could be a follow-up ticket.
2. ADR-0001 line 24 also cites `tokio::net::UnixStream::connect` and `tokio::fs::remove_file`, while `prepare_unix_socket_path` calls std's `UnixStream::connect` and `fs::remove_file` (`cli.rs:1805` and `1808`). External paths pass this check. May I correct them in the same edit, or does the docs pass take them?
3. Unused `NON_ITEM_NAMES` entries fail, so a docs pass that removes an entry's last citation needs the entry removed from `repo_guardrails.rs`, which it does not own. Acceptable?
4. Tickets 40 and 43 may rename or retire items that ADR-0002 and ADR-0003 cite; this check then fails until the docs pass applies their proposed text. Should that docs pass land before the gate that first includes this check?

On 2026-11-10, the Chief of Staff approved A45's triage (Schedule 1, `schedule_1_docs_cite_only_existing_rust_items`, segment-by-segment resolution, the `<!-- historical: NAME -->` marker, design item 4 for the exact form "`X` in `P.rs`", and the named exemptions) with one condition and four answers. Condition: the exemption for names that occur as string literals in workspace production code must not cover a span written as a call (`name(...)`) or as a `::` path, since wire names are cited bare. Answers: replace `CameraStreamSession` with an item that exists or with the plain glossary term Camera Stream Session, whichever keeps the sentence true; fix the tokio paths of ADR-0001 line 24 within that line; unused exemption entries failing is approved, for the same reason a marked name that resolves again fails; and the docs pass lands after the gate and the review remediation, not before, and must pass this check, so its failure messages must say how to fix or mark each span.

On 2026-11-11, A45 finished Phase B (Wave 6) on the approved triage, the Chief of Staff's condition, and the four answers. No manifest changed, nothing under `fixtures/`, and no file beyond those below.

**Files changed.**

- `crates/rs-matter-ws-client/tests/repo_guardrails.rs`, in the two owned regions only:
  - Lines 771-844: `FORBIDDEN_GLOSSARY_SYNONYMS`, the 69 entries of the former local array of `zero_forbidden_glossary_synonyms_in_production_identifiers`, moved verbatim by one scripted edit that asserted the original text first. The test (line 847) reads the constant at line 868 and is otherwise unchanged.
  - Lines 3280-5683, appended after ticket 36's block under `// Docs cite only existing Rust items (Schedule 1, ticket 45)`: `NON_ITEM_NAMES` (34 entries) with `NonItemRule`, the Rust lexer `lex_rust`, the declaration index `RustItemIndex::from_sources`, `RustCitation::parse`, `admit_rust_citation`, the pure checker `docs_rust_citation_violations`, the source and `cargo metadata` helpers, the live test `schedule_1_docs_cite_only_existing_rust_items`, and 11 `bite_docs_cite_check_*` tests. The file's imports are untouched.
- `docs/adr/0001-three-crate-workspace-cli-lifecycle-and-multi-listener-http-server.md` line 24: `prepare_unix_socket_path(&path)` for `remove_stale_socket(&path)`, and, per answer 2, `std::os::unix::net::UnixStream::connect(&path)` and `std::fs::remove_file(&path)` for the tokio paths (`cli.rs:1805` and `1808`).
- `docs/adr/0002-websocket-session-multiplexing-adaptive-backpressure-and-cluster-codec-registry.md` line 19: `high_water_bytes`, twice.
- `CODING_STANDARDS.md` line 39: per answer 1, `TrackedCameraSession` (`camera.rs:2155`, the struct that holds each active Camera Stream Session of `CameraStreamSessionManager`) replaces `CameraStreamSession`, which keeps item 31 true; line 109: the eight fields of `ClusterCodecRegistrySnapshot`; line 111: `wifi_credentials_set` and `thread_credentials_set`, in the struct's order.
- This ticket.

**Tests.** Every run below had upstream `/home/gp/Projects/matter-rs` on `## main` at `3e41606` (`git -C /home/gp/Projects/matter-rs --no-optional-locks status --short --branch` and `rev-parse --short HEAD`), and `git -C /home/gp/Projects/matter-rs diff --name-only 438b937 HEAD -- crates/rs-matter-controller ':(glob)**/Cargo.toml' ':(glob)**/Cargo.lock'` printed nothing, so per the Chief of Staff's note of 2026-11-10 the results count as verified; `MATTER_RS_UPSTREAM_COMMIT` was unset.

1. `CARGO_TARGET_DIR=target/agent-45 cargo test -p rs-matter-ws-client --test repo_guardrails docs_cite` before the doc fixes: the 11 bites passed, and the live test failed with exactly the eight stale names of the triage (nine spans; the two `high_water` on one line collapse into one message), as the prototype predicted.
2. The same command after the doc fixes: 12 passed.
3. The whole `repo_guardrails` suite: the first run passed 43 and failed `workspace_toolchain_edition_and_msrv_invariants` on two tokens of my block (Deviation 1); after that fix and the later ones, 44 passed and 0 failed in 2.12 s, `zero_forbidden_glossary_synonyms_in_production_identifiers` and `schedule_1_markdown_relative_links_resolve_across_repository` included.
4. `CARGO_TARGET_DIR=target/agent-45 cargo clippy -p rs-matter-ws-client --all-targets -- -D warnings`: clean; a verbose run confirmed that clippy re-checked the edited file.
5. `rustfmt --edition 2024 --check crates/rs-matter-ws-client/tests/repo_guardrails.rs`: no diff anywhere in the file. I formatted my block in isolation with the repository's `rustfmt.toml` before appending it, so no other region was reformatted.

No manifest changed, and the code uses no language feature or std API newer than the MSRV (let chains are stable since 1.88, and `clippy::incompatible_msrv` passed), so I did not run the MSRV check. `target/agent-45` is deleted.

**Deviations from the triage.**

1. The Edition 2024 hygiene check of `workspace_toolchain_edition_and_msrv_invariants` rejects the tokens `expr_2021` and `r#gen` (outside `cert::`) anywhere in member sources, string literals included. So the `NON_ITEM_NAMES` entry and the synthetic upstream module of a bite are assembled with `concat!`, as that check assembles its own needles.
2. Markers are read only outside code spans: an HTML comment inside a code span is literal text, so a document can show the marker syntax in backticks, as the proposed doc text below does. A bite line proves it.
3. A line that opens with three backticks but holds another backtick is inline code, not a fence, as in CommonMark; a bite line proves it.
4. `use` counts as a re-export only at item position or after `pub`, so `use<..>` capture syntax is not read as one, and `const` after `*`, `<`, or `,` (a raw pointer or a const generic parameter) declares nothing.
5. A path may start with `crate::`, `self::`, or `super::`, which resolution skips.
6. The Chief of Staff's condition: a data name admits only a bare single name. `bite_docs_cite_check_admits_data_names_only_as_bare_production_literals` shows that `get_icd_state` passes while `get_icd_state()`, `ApiCommand::get_icd_state`, and an unknown path fail, and that literals of tests, of upstream, and below a column-0 `#[cfg(test)]` admit nothing. The message for a call says to cite the data name bare. This makes 11 bites, one more than planned.

**Open questions and follow-ups.**

- Composite spans (`name: Type`, `A -> B`, `Vec<T>`; 26 at `ac9937e`, most of them in CODING_STANDARDS.md Section 4) stay unchecked; a later ticket could split them into names.
- A method that only a derive or a trait default provides, such as `Default::default` behind `#[derive(Default)]`, does not resolve on the deriving type; no document cites one yet.
- `cargo_metadata_with_resolve` repeats the `cargo metadata` call of `workspace_toolchain_edition_and_msrv_invariants`; one shared helper could serve both, outside this ticket's regions.
- Later scope, as Notes say: `spec.md`, `GLOSSARY.md`, `docs/deployment.md`, and `docs/agents/*.md`.
- Glossary alignment candidate: renaming the private `TrackedCameraSession` to `CameraStreamSession` would let item 31 name the term's own identifier.
- For the docs pass: every failure names the document, the line, the citation, why it fails, and its fixes (the current name, the exact marker to append, or a `NON_ITEM_NAMES` entry; for a data name cited as a call, the bare form; for a path, the segment and what its scope declares). Removing the last citation of a `NON_ITEM_NAMES` entry fails until the entry is removed too. Write the shape names snake_case, SCREAMING_CASE, PascalCase, and lowerCamelCase without backticks: in backticks the first two are citations that resolve to nothing.

### Proposed doc text

For the docs pass, which owns `AGENTS.md` and `CODING_STANDARDS.md` beyond the lines above. A dry run found that every identifier-like span in this text resolves in the current tree.

- `AGENTS.md`, item 1 of the Chief-of-Staff Schedules (line 20), keeping the name that `schedule_1_agents_md_schedule_list_matches_wiki_schedule_headings` compares: "1. **Schedule 1 (Wiki Lint & Link Check)**: Verify `.scratch/wiki/*.md` index coverage, explicit `On YYYY-MM-DD` dates, and git commit citations; relative Markdown links in every `*.md` outside `target/` and `.git/`; this list against the schedule headings of `.scratch/wiki/schedules.md`, by number and name; every Rust name that `docs/adr/*.md`, `AGENTS.md`, and `CODING_STANDARDS.md` cite in backticks, against the declarations of the workspace and of upstream `rs-matter-controller` and the named exemptions; and zero em/en dashes across the repository."
- `CODING_STANDARDS.md` Section 5, the `tests/repo_guardrails.rs` bullet (line 119): replace "and the match of the Chief-of-Staff Schedules list in `AGENTS.md` with the schedule headings of `.scratch/wiki/schedules.md`, by number and name, in `schedule_1_agents_md_schedule_list_matches_wiki_schedule_headings`)" with "the match of the Chief-of-Staff Schedules list in `AGENTS.md` with the schedule headings of `.scratch/wiki/schedules.md`, by number and name, in `schedule_1_agents_md_schedule_list_matches_wiki_schedule_headings`, and the resolution of every Rust name that `docs/adr/*.md`, `AGENTS.md`, and `CODING_STANDARDS.md` cite in backticks in `schedule_1_docs_cite_only_existing_rust_items`)".
- `CODING_STANDARDS.md` Section 5, a new bullet after the **Guardrail Design Rule** bullets, "**Citing Rust Items in the ADRs and Guides (Schedule 1)**:", with these sub-bullets:
  - "From 2026-11-11 on, `schedule_1_docs_cite_only_existing_rust_items` reads every inline code span outside fenced code blocks in `docs/adr/*.md`, `AGENTS.md`, and `CODING_STANDARDS.md` whose whole text, without one trailing call-argument group and a trailing `!`, is a snake_case or SCREAMING_CASE name with an underscore, a PascalCase name with two capitals, or a `::` path, and fails unless the citation resolves."
  - "A name resolves when a Rust source of a workspace member, or of the upstream `rs-matter-controller` package that `cargo metadata` resolves, declares it: an item, an enum variant, a struct or struct-variant field, a function parameter, a module, or a type that an inherent `impl` names. A path resolves segment by segment, through `pub use` re-exports and `type` aliases: `ServerErrorCode::InvalidArguments` resolves because `ServerErrorCode` has that variant, not because some enum has a variant of that name."
  - "The form "`X` in `P.rs`" also requires `P.rs` to declare `X`; a `use` re-export does not count."
  - "A name that no Rust source declares passes only through a named exemption: a whole string literal of the workspace's production code, cited bare (wire names, environment variables, and the Cluster Codec Registry's Matter names, a PascalCase name also in its lowerCamelCase form); an external crate path (`std::..`, `<crate>::..`) or a primitive type path; a synonym of `FORBIDDEN_GLOSSARY_SYNONYMS`; or an entry of `NON_ITEM_NAMES` in `crates/rs-matter-ws-client/tests/repo_guardrails.rs`, with its rule and origin. An entry that admits no citation fails, so remove an entry together with its last citation."
  - "Mark a former name that a dated amendment cites on purpose with `<!-- historical: NAME -->` on the same line, NAME being the citation without call arguments or `r#`. A marked name that resolves again, or a marker that names no citation of its line, fails."
- `.scratch/wiki/schedules.md` (its owner's): record the new check in the Scope of Schedule 1.

On 2026-11-11, A45 remediated the Chief of Staff's review of this ticket, inside the two owned regions of `crates/rs-matter-ws-client/tests/repo_guardrails.rs` only. The block now runs from line 4649 (its section header; ticket 46's block above moved it) to the end of the file (line 7122). The status stays closed.

**Changes by review item.**

1. Macro citations. `RustCitation` records the form of each citation in `CitationForm` (`Bare`, `Call`, or `Macro`, the last for `name!` and `name!(..)`, line 5696), where `RustCitation::parse` used to drop the `!` unrecorded. The data-name exemption admits only `CitationForm::Bare`, and paths never, so `get_icd_state!` and `get_icd_state!(node_id)` now fail like `get_icd_state()`, with the fix "cite the data name bare, as `get_icd_state`". The new `bite_docs_cite_check_admits_no_data_name_cited_as_a_macro` (line 6934) asserts the form that `parse` records for the four spellings, and that a declared macro, cited as `define_cluster_handle!` or `define_cluster_handle!(..)`, still passes.
2. No bare `bool` discriminants remain. The path scopes are `Vec<(RustDeclaration, &str)>` with `RustDeclaration::Module` or `RustDeclaration::Type`. `package_rust_sources` takes `kind_of: impl Fn(&Path) -> RustSourceKind` instead of `upstream: bool`: the workspace passes `workspace_source_kind` (line 6313, production under `src/`), and upstream passes `|_| RustSourceKind::Upstream`. No new type was needed. To keep the names apart, the admission variant `CitationAdmission::NonItemName` is now `NonItemEntry`.
3. Entries name their line. `NON_ITEM_NAMES` (line 4713) holds `NonItemName` values (line 4690) built by `non_item_name!` (line 4698), which records `line!()` of its own invocation. An entry that admits no citation now fails as `crates/rs-matter-ws-client/tests/repo_guardrails.rs:<line>: the NON_ITEM_NAMES entry ...`. The unused-entry bite asserts the synthetic lines 41 and 42. The live test also checks that every entry's recorded line holds its `non_item_name!(` invocation, which also verifies `DOCS_CITE_GUARDRAIL_PATH`. The 34 entries and their order are unchanged, rewritten from tuples by one scripted edit that asserted all 34.
4. The lexer and the `cargo metadata` helpers stay as they are; the notes for the follow-up are below.

The block was formatted through a copy in the session folder. Only my block was spliced back, after checking that the text above it was byte-identical and unchanged since the read. `rustfmt --edition 2024 --check` on the whole file then reported no diff.

**Tests and upstream state.** Upstream `/home/gp/Projects/matter-rs` was on `## main` at `e65bd8d`. Its uncommitted changes were all under `.scratch/`, none under `crates/rs-matter-controller/` or in any `Cargo.toml` or `Cargo.lock`, and `e65bd8d` is reachable from `main`. `git -C /home/gp/Projects/matter-rs diff --name-only 438b937 HEAD -- crates/rs-matter-controller ':(glob)**/Cargo.toml' ':(glob)**/Cargo.lock'` listed six `src/` files and four `tests/` files. Under the Chief of Staff's note of 2026-11-10, that makes rule 10 apply as written: these live-tree results are unverified, and the pinned gate stays with the Chief of Staff, as the brief says.

- `CARGO_TARGET_DIR=target/agent-45 cargo test -p rs-matter-ws-client --test repo_guardrails`: 53 passed, 0 failed, 1 ignored (not mine), including my 12 bites and `schedule_1_docs_cite_only_existing_rust_items`.
- `CARGO_TARGET_DIR=target/agent-45 cargo clippy -p rs-matter-ws-client --all-targets -- -D warnings`: clean. `rs-matter-ws-client` builds no upstream code, so this result does not depend on upstream.
- Evidence that the pinned result matches. A dry run with the triage prototype compared upstream's declarations at `438b937` and `e65bd8d`: `e65bd8d` adds 39 names and removes none, and no backticked citation of the current documents resolves only through an added name or an added type member. So the check passes at `438b937` as it does at `e65bd8d`. The bites read no upstream source.

`target/agent-45` is deleted.

**Notes for the follow-up** (a shared `crates/rs-matter-ws-client/tests/support` module, and splitting `repo_guardrails.rs` by concern):

- Duplicates to merge:
  - `repo_root` and `collect_files` (both suites).
  - `cargo metadata`: `cargo_metadata_with_resolve` here, the inline call of `workspace_toolchain_edition_and_msrv_invariants`, and `workspace_metadata` of `dependency_guardrails.rs`, which caches the same `--offline --locked --filter-platform` call in a `OnceLock`. One cached helper with `host_target_triple` would serve all three.
  - `upstream_controller_manifests` and `UPSTREAM_CONTROLLER_PACKAGE`, next to `UPSTREAM_PACKAGE` and the member helpers of `dependency_guardrails.rs`.
- One lexer. `dependency_guardrails.rs` has its own `lex_rust`, whose tokens carry kind, text, and line. A shared lexer with lines, literal kinds, and a raw-identifier flag would serve both suites. Here, `r#type` lexes as plain `type`. It cannot form a declaration, but a flag would make that explicit. Line numbers would let this check point at declarations too. And `split_cfg_test` of `dependency_guardrails.rs` gates `#[cfg(test)]` by token, which could replace this block's cut of production literals at the first column-0 `#[cfg(test)]` line.
- Splitting the file:
  - This block moves as one unit, from its section header to its end, for example into `tests/docs_citation_guardrails.rs`. Outside the block it uses only `repo_root`, `collect_files`, `host_target_triple`, `upstream_controller_manifests`, `UPSTREAM_CONTROLLER_PACKAGE`, and `FORBIDDEN_GLOSSARY_SYNONYMS`. That last constant also serves `zero_forbidden_glossary_synonyms_in_production_identifiers`, so it belongs in the support module.
  - On the move, update `DOCS_CITE_GUARDRAIL_PATH` or derive it from `file!()`. The fix hints, the unused-entry violations, and the live test's line check all use it, while `non_item_name!` records lines of whichever file declares `NON_ITEM_NAMES`.
  - Wherever the needles `expr_2021` or `r#gen` (outside `cert::`) appear in test sources, the `concat!` workarounds stay needed while the Edition 2024 hygiene check scans every member source.
  - The `CODING_STANDARDS.md` Section 5 sentences that name `tests/repo_guardrails.rs` would follow the move.

### Proposed doc text (final)

It supersedes the closing comment's version: only the fourth sub-bullet changed, for macro citations and `non_item_name!`. A dry run found that every identifier-like span in it resolves in the current tree.

- `AGENTS.md`, item 1 of the Chief-of-Staff Schedules (line 20), keeping the name that `schedule_1_agents_md_schedule_list_matches_wiki_schedule_headings` compares: "1. **Schedule 1 (Wiki Lint & Link Check)**: Verify `.scratch/wiki/*.md` index coverage, explicit `On YYYY-MM-DD` dates, and git commit citations; relative Markdown links in every `*.md` outside `target/` and `.git/`; this list against the schedule headings of `.scratch/wiki/schedules.md`, by number and name; every Rust name that `docs/adr/*.md`, `AGENTS.md`, and `CODING_STANDARDS.md` cite in backticks, against the declarations of the workspace and of upstream `rs-matter-controller` and the named exemptions; and zero em/en dashes across the repository."
- `CODING_STANDARDS.md` Section 5, the `tests/repo_guardrails.rs` bullet (line 119): replace "and the match of the Chief-of-Staff Schedules list in `AGENTS.md` with the schedule headings of `.scratch/wiki/schedules.md`, by number and name, in `schedule_1_agents_md_schedule_list_matches_wiki_schedule_headings`)" with "the match of the Chief-of-Staff Schedules list in `AGENTS.md` with the schedule headings of `.scratch/wiki/schedules.md`, by number and name, in `schedule_1_agents_md_schedule_list_matches_wiki_schedule_headings`, and the resolution of every Rust name that `docs/adr/*.md`, `AGENTS.md`, and `CODING_STANDARDS.md` cite in backticks in `schedule_1_docs_cite_only_existing_rust_items`)".
- `CODING_STANDARDS.md` Section 5, a new bullet after the **Guardrail Design Rule** bullets, "**Citing Rust Items in the ADRs and Guides (Schedule 1)**:", with these sub-bullets:
  - "From 2026-11-11 on, `schedule_1_docs_cite_only_existing_rust_items` reads every inline code span outside fenced code blocks in `docs/adr/*.md`, `AGENTS.md`, and `CODING_STANDARDS.md` whose whole text, without one trailing call-argument group and a trailing `!`, is a snake_case or SCREAMING_CASE name with an underscore, a PascalCase name with two capitals, or a `::` path, and fails unless the citation resolves."
  - "A name resolves when a Rust source of a workspace member, or of the upstream `rs-matter-controller` package that `cargo metadata` resolves, declares it: an item, an enum variant, a struct or struct-variant field, a function parameter, a module, or a type that an inherent `impl` names. A path resolves segment by segment, through `pub use` re-exports and `type` aliases: `ServerErrorCode::InvalidArguments` resolves because `ServerErrorCode` has that variant, not because some enum has a variant of that name."
  - "The form "`X` in `P.rs`" also requires `P.rs` to declare `X`; a `use` re-export does not count."
  - "A name that no Rust source declares passes only through a named exemption: a whole string literal of the workspace's production code, cited bare, not as a call, a macro, or a `::` path (wire names, environment variables, and the Cluster Codec Registry's Matter names, a PascalCase name also in its lowerCamelCase form); an external crate path (`std::..`, `<crate>::..`) or a primitive type path; a synonym of `FORBIDDEN_GLOSSARY_SYNONYMS`; or an entry of `NON_ITEM_NAMES` in `crates/rs-matter-ws-client/tests/repo_guardrails.rs`, written with `non_item_name!`, its rule, and its origin. An entry that admits no citation fails at its line, so remove an entry together with its last citation."
  - "Mark a former name that a dated amendment cites on purpose with `<!-- historical: NAME -->` on the same line, NAME being the citation without call arguments or `r#`. A marked name that resolves again, or a marker that names no citation of its line, fails."
- Write the shape names snake_case, SCREAMING_CASE, PascalCase, and lowerCamelCase without backticks; in backticks the first two are citations that resolve to nothing.
- `.scratch/wiki/schedules.md` (its owner's): record the new check in the Scope of Schedule 1.
