# Fail the Guardrails When the ADRs, AGENTS.md, or CODING_STANDARDS.md Cite a Rust Item That Does Not Exist

Status: needs-triage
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

Set at triage from the chosen design. Candidates, at `36c6997`:

- `crates/rs-matter-ws-client/tests/repo_guardrails.rs`: a new appended block (the pure checker, the live test, and the `bite_` tests), and the forbidden-synonym array of `zero_forbidden_glossary_synonyms_in_production_identifiers` (lines 779-849) if it becomes a shared constant
- The cited lines of `docs/adr/0001-*.md` (line 24), `docs/adr/0002-*.md` (line 19), and `CODING_STANDARDS.md` (lines 109 and 111), only to fix or mark the names that the live check reports, unless a docs pass lands first
- No manifest, nothing under `fixtures/`, and no other document (put proposed doc text for `CODING_STANDARDS.md` Section 5 and the `AGENTS.md` schedule entry in Comments)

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
