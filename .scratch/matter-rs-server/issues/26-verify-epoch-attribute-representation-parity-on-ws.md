# Verify Epoch-Typed Attribute Values on `/ws` Against matterjs-server and python-matter-server

Status: closed
Type: research
Blocked by: none

Follow [Parallel Work in One Shared Working Tree](../../../docs/agents/parallel-work.md).

## Question

Found on 2026-11-10 while closing [ticket 21](21-legacy-migration-bypasses-cluster-codec-registry.md), whose Comments report that matterjs-server serves raw Matter epoch values on `/ws` while our Cluster Codec Registry applies `MATTER_EPOCH_OFFSET_S` and `MATTER_EPOCH_OFFSET_US` as [ADR-0002](../../../docs/adr/0002-websocket-session-multiplexing-adaptive-backpressure-and-cluster-codec-registry.md) requires. Line numbers below are at `ae39f8f`, which includes ticket 21's change (`0e2759f`).

For an attribute whose Matter type is `epoch-s` or `epoch-us`, do matterjs-server and python-matter-server put the raw value the device reports (Matter epoch: seconds or microseconds since 2000-01-01T00:00:00Z) or Unix time on the wire? Does our Matter Server match them, and which attributes does the answer affect?

1. **matterjs-server:** what does it send for an epoch-typed attribute in `start_listening`, `get_nodes`, `get_node`, `read_attribute`, `attribute_updated`, and `subscription_report`, established from its source (and the matter.js release it depends on) at a pinned commit or tag? Do `node_event` data and command responses that carry epoch fields follow the same rule, and what does it expect in `write_attribute` and `device_command` payloads?
2. **python-matter-server:** the same questions, from its source and the CHIP SDK version it pins.
3. **This server:** what does it serve for a live report and for a migrated value, and does that match both references?
4. **Scope:** which epoch-typed attributes, event fields, and command fields of the Matter 1.6 clusters and of the custom vendor clusters does the Cluster Codec Registry model as `EpochS` or `EpochUs`, which as plain integers, and which not at all?

## Known on 2026-11-10

- **Our server converts to Unix time:** ADR-0002 (line 35) and the [spec](../spec.md) (user story 10 at line 41, and line 175) say that decoding adds the offset and encoding subtracts it. The registry does so in `decode_tlv_with_type` (`crates/rs-matter-ws-controller/src/codec.rs:1445-1466`) and `encode_json_with_type` (lines 1711-1744), with the constants at lines 27 and 30.
- **Epoch-typed fields the registry models:**
  - TimeSynchronization (`0x0038`): `UTCTime` (`0x0000`), `TimeZone` (`0x0005`), `DSTOffset` (`0x0006`), and `LocalTime` (`0x0007`) (`codec.rs:3482-3515`, structs at lines 3467-3480), and the `SetUTCTime` command (line 3527);
  - GroupKeyManagement (`0x003F`): `EpochStartTime0` to `EpochStartTime2` of the `GroupKeySetStruct` its commands carry (lines 3853-3886);
  - ElectricalEnergyMeasurement (`0x0091`): the measurement and reset structs (epoch fields at lines 4237-4251) of attributes `0x0001` to `0x0005` (lines 4265-4292) and of its two events (from line 4293);
  - UnitTesting (`0xFFF1FC05`): `epochUs` (`0x0030`) and `epochS` (`0x0031`) (`crates/rs-matter-ws-controller/src/custom_clusters.rs:1243-1244`).
- **Pinned today:** `legacy_data_store_migration_serves_base64_octet_strings_without_double_encoding` (`crates/matter-rs-server/tests/legacy_octet_string_migration_e2e.rs`, constants at lines 84 and 90, expectation at line 336) migrates a raw Matter epoch `0/56/0` of `784111777000000` and expects `/ws` to serve `1730796577000000`, as for a live report of that raw value. Migration keeps epoch-typed attributes off the registry for this reason (`contains_epoch_type`, `legacy.rs:2433`, comment at lines 2413-2414, and the 2026-11-10 amendment of [ADR-0003](../../../docs/adr/0003-config-storage-legacy-python-migration-and-startup-artifact-ingestion.md)).
- **`TimeSyncManager`** builds `SetUTCTime`, `SetTimeZone`, and `SetDSTOffset` payloads with Unix-based and Matter-based values side by side (`crates/rs-matter-ws-controller/src/services.rs:1792-1808` and 1914-1970). A fix must keep them correct.
- **matterjs-server (ticket 21's report, partly checked on 2026-11-10):** at `matter-js/matterjs-server@0bd06f2`, `convertMatterToWebSocket` (`packages/ws-controller/src/server/Converters.ts`, line 430) subtracts `MATTER_EPOCH_OFFSET_S` and `MATTER_EPOCH_OFFSET_US` for `epoch-s` and `epoch-us` (lines 466-471). The inbound converters add them: `convertWebSocketGenericToMatter` (line 86, epoch handling at lines 118-123) and `convertWebsocketDataToMatter` (line 547, lines 588-593 and 633-638). So the wire carries raw Matter epoch if matter.js decodes epoch types to Unix time. Not yet checked: matter.js's `TlvEpochS` and `TlvEpochUs`, and which message paths call `convertMatterToWebSocket`.
- **Conflicting note:** [research 01](../research/01-matterjs-server-websocket-and-http-contract.md) (lines 226-228, same commit) says matterjs-server converts epoch values to Unix time on the wire by adding the offset, citing `Converters.ts:116-121, 330-336`. Those lines do not match the file at `0bd06f2`, and the additions in it are on the inbound path. ADR-0002 and the spec agree with research 01.
- **python-matter-server (ticket 21's report, partly checked):** at `home-assistant-libs/python-matter-server@4c820ed`, `matter_server/server/device_controller.py` builds node attributes from the SDK's TLV values: `parse_attributes_from_read_result(read_response.tlvAttributes)` in `_interview_node` (line 643; the helper comes from `matter_server/server/helpers/attributes.py`, imported at line 44), `GetTLVAttribute` for subscription updates (line 1227), and `GetTLVAttributes` after subscribing (line 1375). Not yet checked: whether anything between those values and the JSON on `/ws` converts epoch types. Its CHIP SDK pins are in [ticket 23](23-validate-legacy-migration-against-real-python-matter-server-data.md) (Known on 2026-11-10).

## User-visible impact if parity is broken

- A client reading `UTCTime`, `LocalTime`, `TimeZone`, `DSTOffset`, or the ElectricalEnergyMeasurement timestamps gets values `946684800` seconds (about 30 years) apart from what the reference servers serve, with no error, and after migrating from the Python Matter Server the same attribute jumps by that amount.
- A client that sends an epoch field in `write_attribute` or `device_command` (for example `SetUTCTime`) in the reference servers' representation sets a time 30 years off.
- Ticket 21 kept epoch-typed attributes on the schema-less migration path only because of the current direction; the answer decides whether that exception stays.

## Output

- A research note `.scratch/matter-rs-server/research/05-epoch-typed-attribute-wire-representation.md` (new; `04` belongs to ticket 23), in the style of [research 02](../research/02-ble-proxy-legacy-migration-and-custom-clusters.md), with:
  - for each reference server and each message type and direction in questions 1 and 2, the primary source (repository, commit or tag, path, and lines);
  - our server's behavior with a reproducible probe;
  - the table of question 4, with the registry's type for each field and whether its served value changes under the fix proposal;
  - a verdict: parity holds, or which messages and fields break it.
- If parity is broken, a fix proposal naming the files to change (registry decode and encode, `contains_epoch_type` in migration, `TimeSyncManager` if affected), the ADR-0002 amendment it needs, the tests whose expectations change (the `0/56/0` pin above), and the risk for clients that already rely on Unix time; plus a new ticket in this tracker that implements it.
- If research 01's epoch bullet is wrong, Comments that ask the Chief of Staff to correct it.

## File ownership

- `.scratch/matter-rs-server/research/05-epoch-typed-attribute-wire-representation.md` (new)
- This ticket's `## Comments`, and any new ticket the fix proposal needs
- No source, test, fixture, manifest, ADR, spec, or research 01 changes. Probes run on scratch copies under `target/` with a private target dir and are not committed (rules 1 and 5).

## Acceptance criteria

- [ ] Every claim about matterjs-server, matter.js, python-matter-server, or the CHIP SDK cites a primary source at a pinned commit or tag (repository, commit or tag, path, and lines).
- [ ] The note answers questions 1 to 3 for attribute values in `start_listening`, `get_nodes`, `get_node`, `read_attribute`, `attribute_updated`, and `subscription_report`, and says whether `node_event` data, command responses, `write_attribute`, and `device_command` follow the same rule.
- [ ] Our server's behavior is shown with a reproducible probe for a live report (for example through `AttributeCache::apply_attribute_report` or a virtual device) and for a migrated value, at a named commit.
- [ ] The note contains the table of question 4 for every epoch-typed field of the Matter 1.6 clusters and the custom vendor clusters.
- [ ] The note settles the conflict between research 01 (lines 226-228) and ticket 21's report.
- [ ] If parity is broken, the note contains the fix proposal from Output, and a new ticket implements it.

## Verification

```sh
cargo test -p rs-matter-ws-client --test repo_guardrails
```

## Notes

- `MATTER_EPOCH_OFFSET_S` is `946684800`, the Unix time of 2000-01-01T00:00:00Z; `MATTER_EPOCH_OFFSET_US` is the same instant in microseconds.
- Read CHIP SDK sources at the version python-matter-server pins, not at connectedhomeip master, and matter.js at the version matterjs-server `0bd06f2` locks.
- [Ticket 27](27-migration-codec-fallback-per-element.md) changes the migration fallback and leaves epoch handling alone; ticket 23 surveys the Legacy Data Store's other encodings.

## Comments

On 2026-11-10, the research is done: [research 05](../research/05-epoch-typed-attribute-wire-representation.md). Files changed: that note (new) and these Comments, plus this ticket's status line. No source, test, fixture, manifest, ADR, spec, or research 01 change; no git command other than `git archive` (read-only) into `target/agent-26/`.

- **Answer:** matterjs-server (`0bd06f2`, matter.js `0.18.0`) and python-matter-server (`4c820ed`, CHIP SDK `v1.4.2.0`) both put the raw Matter epoch value on `/ws` in every path (node data, `read_attribute`, `attribute_updated`, `subscription_report`, `node_event` data, command results) and expect raw Matter epoch in `write_attribute` and `device_command`. python-matter-server converts nothing; matter.js decodes to Unix time and matterjs-server's `Converters.ts` subtracts the offset outbound and adds it inbound. Both were reproduced with the servers' own code (note sections 2.6 and 3.5).
- **Parity is broken** for the 13 elements the Cluster Codec Registry types `EpochS` or `EpochUs` (TimeSynchronization `UTCTime`, `LocalTime`, `TimeZone`, `DSTOffset`, and `SetUTCTime`; GroupKeyManagement `GroupKeySetStruct` start times; ElectricalEnergyMeasurement measurement and reset timestamps), live and migrated alike; the other 64 of Matter 1.6.1's 77 epoch-typed elements match only because they are unmodeled. A reference-style `SetUTCTime` gets a success result while the device receives a negative signed TLV integer. Probes: `MatterServer` + `MatterWsClient` + `VirtualFabricNetwork` and the registry, at `542e426` and again at `0cd4a54` with identical output (note section 4).
- **Also found:** the registry models UnitTesting `epochUs`/`epochS` at `0x0030`/`0x0031`, which the SDK defines as booleans; the SDK's epoch attributes are `0x0020`/`0x0021` (note section 5.2).
- **Research 01 is wrong:** please correct lines 226-228 of [research 01](../research/01-matterjs-server-websocket-and-http-contract.md); matterjs-server serves raw Matter epoch, and the cited `Converters.ts:116-121, 330-336` are the inbound branch and unrelated struct helpers (note section 7). ADR-0002 line 35 and spec.md lines 13, 41, 175, and 286 inherited the error.
- **Fix proposal** (note section 8): registry passes epoch values through as raw and rejects negative or out-of-range input; UnitTesting IDs corrected; `contains_epoch_type` removed from migration; TimeSyncManager's TLV unchanged (comments only); ADR-0002 amended and ADR-0003's epoch exception dropped; the `0/56/0` pin in `legacy_octet_string_migration_e2e.rs` and `epoch_s_and_epoch_us_offset_conversions` change, plus a new end-to-end test.
- **Deviation:** the dispatch limited my writes to the note and these Comments, so the implementing ticket is drafted in note section 8.9 instead of filed. Please file it (next free number 33 at `0cd4a54`); keep it out of the wave of [ticket 29](29-unmodeled-float-attributes-served-as-bit-patterns.md), which may touch the same functions.
- **Not verified:** no real device ran (the device's rejection of a signed TLV is inferred from SDK `TLVReader::Get(uint64_t &)`); the specification text is quoted through matter.js's model and the SDK's XML; a few history and test-coverage claims about matterjs-server come from a delegated reading and are marked as such in the note.
- **Verification:** `cargo test -p rs-matter-ws-client --test repo_guardrails` (with `CARGO_TARGET_DIR=target/agent-26/cargo`): 13 passed, including `zero_em_or_en_dashes_across_repository` and `schedule_1_markdown_relative_links_resolve_across_repository`. Probe runs: `epoch_probe_e2e` 4 passed and `epoch_probe_registry` 1 passed in scratch trees at `542e426` and `0cd4a54`; ticket 21's `legacy_octet_string_migration_e2e` passed at `542e426`.
