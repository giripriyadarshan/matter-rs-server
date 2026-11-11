# Unify the Two Schema-Less JSON-to-TLV Conversions Behind One Codec Function

Status: closed
Type: task
Blocked by: none

Follow [Parallel Work in One Shared Working Tree](../../../docs/agents/parallel-work.md).

## What to build

Found on 2026-11-10 by the Standards review of Wave 5 (item 5, "Duplicated Code and Shotgun Surgery across `codec.rs` and `legacy.rs`"), which the Chief of Staff recorded on 2026-11-10 and left for this follow-up ticket: it is the one review finding that was not remediated before the Wave 5 commits. [Ticket 29](29-unmodeled-float-attributes-served-as-bit-patterns.md) shows the cost: its float change (`766651b`) had to patch both functions below, as its closing comment lists under "Files changed" (the `Number` arm of each). Line numbers below are at `36c6997`, with upstream `matter-rs@d7d3ae3`.

Two functions turn JSON that has no schema into upstream `TlvValue`:

- **Live path: `encode_json_unmodeled`** (`crates/rs-matter-ws-controller/src/codec.rs:1792-1854`, public, re-exported at `crates/rs-matter-ws-controller/src/lib.rs:51`). `ClusterCodecRegistry::encode_attribute_json_to_tlv` (line 815) calls it for an attribute that the registry does not model (line 824), `encode_command_json_to_tlv` (line 845) for the payload of a command without request fields (line 871), and `encode_json_struct_fields` (line 1713) for a struct tag that the registry does not list (line 1781). So it encodes what `write_attribute` and `device_command` send to devices.
- **Migration: `json_value_to_tlv_value`** (`crates/rs-matter-ws-controller/src/legacy.rs:2568-2613`, private). First-start migration of the Legacy Data Store calls it from `convert_tag_based_json_to_owned_tlv` (line 2439) for an attribute that the registry does not model or rejects (line 2507), and from `convert_list_per_element` (line 2514) for a list element that the registry rejects (line 2534).

Both convert `null`, booleans, and lists alike, and since ticket 29 both hand a JSON number first to `codec::json_number_to_tlv_value` (`crates/rs-matter-ws-controller/src/codec/float.rs:41-50`, called at `codec.rs:1810` and `legacy.rs:2573`). They disagree on the rest:

| JSON value without a schema | `encode_json_unmodeled` (live) | `json_value_to_tlv_value` (migration) |
|---|---|---|
| `"HEX:0a0b"` | bytes: it takes `hex:` or `HEX:` (`codec.rs:1829`) | the UTF-8 string `"HEX:0a0b"`: it takes only `hex:` (`legacy.rs:2589`) |
| `"hex:0g"` or `"hex:abc"` (not hex, odd length) | `CodecError::InvalidByteEncoding` from `decode_hex_bytes` (`codec.rs:1830`, function at lines 1906-1915), so the write fails | the UTF-8 string (`legacy.rs:2589-2594`) |
| a BigInt marker string (U+E000, a marker, `:`, then the integer; [research 02](../research/02-ble-proxy-legacy-migration-and-custom-clusters.md), "BigInt-Aware JSON Parsing") that holds a negative integer | `TlvValue::Signed` (`codec.rs:1819-1828` try `u64`, then `i64`) | the UTF-8 string (`legacy.rs:2583-2588` try only `u64`) |
| a number without a finite `f64` value, such as `1e400` | `CodecError::OutOfRange` for `unmodeled_number` (`codec.rs:1813-1816`) | the UTF-8 string of the number (`legacy.rs:2576-2580`) |
| an object key that is not a `u8` tag | tagged with the key's position in the map (`codec.rs:1844-1847`), then every field sorted by tag (line 1850) | skipped (`legacy.rs:2605-2608`); the other fields keep the map's order |

Also found while verifying at `36c6997`: the workspace builds `serde_json` without `preserve_order` (`Cargo.toml:22`), so a map iterates its keys in string order. The live path can therefore give two fields one tag: `{"1": 5, "a": 6}` becomes two fields with tag 1, because `"a"` sits at position 1. Migration keeps tag `10` before tag `2`.

User-visible impact:

- **One value, two results.** A migrated attribute that the registry does not model and that holds `"HEX:0a0b"` is cached and served as that text, while `write_attribute` of the same JSON to such an attribute sends two bytes. A migrated negative BigInt marker is served as a string, while a live write sends a signed integer.
- **Every change lands twice.** Ticket 29 had to patch both functions, and the copies had drifted apart before it. The next change to schema-less conversion risks drifting them further.

Candidate fixes; triage chooses, possibly combined, and records each decision with its evidence in Comments:

1. **One function in `codec` with explicit modes.** For example `codec::encode_json_schema_less(value, SchemaLessMode)`, where the mode names the only intended difference:
   - `SchemaLessMode::Strict` for live writes: it rejects what it cannot carry, so a client learns that its value was not sent as meant;
   - `SchemaLessMode::Migration` for the Legacy Data Store: it never rejects and keeps such a value as UTF-8, as the 2026-11-10 migration amendment of [ADR-0003](../../../docs/adr/0003-config-storage-legacy-python-migration-and-startup-artifact-ingestion.md) requires (line 43, "never rejects a value").

   Every other rule is decided once and shared by both modes. `legacy.rs` keeps no schema-less rule of its own, as it keeps no float rule since ticket 29. `encode_json_unmodeled` is public API (`lib.rs:51`), so it stays as the `Strict` wrapper unless triage approves its removal.
2. **Decide each disagreement on evidence.**
   - `HEX:`: [research 01](../research/01-matterjs-server-websocket-and-http-contract.md) records that matterjs-server accepts `"hex:<hex>"` on input (`Converters.ts:409-411`); triage checks the case it accepts and what python-matter-server and matterjs-server write into node files.
   - Negative BigInt markers: matterjs-server marks integers below `Number.MIN_SAFE_INTEGER` as well as above `Number.MAX_SAFE_INTEGER` (research 02).
   - Object keys that are not `u8` tags: skip them, or reject them in `Strict`, instead of a position tag that can repeat.
   - Field order: sorted by tag in both modes.
3. **A guardrail that keeps the conversion in `codec`**, if triage finds a cheap marker, as a pure checker with `bite_` tests like `float_bit_patterns_only_in_codec_float_module`. Ticket 29's closing comment ("Guardrail: not extended") shows where a token check stops working.

## File ownership

Set at triage on 2026-11-10, at `ac9937e`; the list is exhaustive:

- `crates/rs-matter-ws-controller/src/codec.rs` (no other Wave 6 ticket owns a region of it):
  - line 26, the `pub(crate) use float::{..}` re-export: drop `json_number_to_tlv_value`, whose only user outside `codec` is the deleted `json_value_to_tlv_value`;
  - lines 1789-1854, `encode_json_unmodeled` with its doc comment, replaced in place by `SchemaLessMode`, `encode_json_schema_less` with its private helpers, and `encode_json_unmodeled` as the public `Strict` wrapper;
  - line 1859 in `decode_wire_octet_string`, which calls the new private `hex:` or `HEX:` prefix helper instead of its own check (no behavior change), and that helper, added right after `decode_hex_bytes` (lines 1906-1915, unchanged).
  - Unchanged: the three live callers `encode_attribute_json_to_tlv` (line 824), `encode_command_json_to_tlv` (line 871), and `encode_json_struct_fields` (line 1781), which keep calling `encode_json_unmodeled`.
- `crates/rs-matter-ws-controller/src/legacy.rs` (ticket 28 owns `decode_chip_spec_tlv_cert` from line 1315, `decode_asn1_der_matter_cert` from line 1496, `LegacyDataInjector::inject_fabric_credentials` from line 1886, and a new field of `LegacyMigrationReport` (line 1810); ticket 42 owns `LegacyWriteTask` from line 2990, `write_tasks_to_disk` from line 3187, and a new `LegacyDataWriter` method next to `queue_addition` (line 3098); none of these is near the regions below):
  - lines 2430-2437, the doc comment of `convert_tag_based_json_to_owned_tlv`;
  - line 2507 in `convert_tag_based_json_to_owned_tlv` and line 2534 in `convert_list_per_element`, each becoming a call of `crate::codec::encode_json_schema_less` with `crate::codec::SchemaLessMode::Migration`, by full path as line 2573 calls `codec` today, so the import block (lines 3-45) stays untouched;
  - lines 2565-2613, `json_value_to_tlv_value` with its doc comment, deleted.
- `crates/matter-rs-server/tests/schema_less_conversion_e2e.rs` (new), using `crates/matter-rs-server/tests/support/mod.rs` read-only and copying `fixtures/compat/golden-storage/` only through it.
- This ticket.
- Not touched: `crates/rs-matter-ws-controller/src/lib.rs` (the re-export at line 51 stays, because `encode_json_unmodeled` stays public and the new items are `pub(crate)`); `crates/rs-matter-ws-controller/src/codec/float.rs`; `crates/rs-matter-ws-client/tests/repo_guardrails.rs` (no guardrail, Decision 3; ticket 36's block belongs to ticket 44, the tail to ticket 45, and the Schedule 1 region to ticket 46); every manifest; nothing under `fixtures/` or `docs/`; `CODING_STANDARDS.md`; the wiki. Proposed doc text goes into the closing comment.

## Acceptance criteria

- [ ] **One conversion.** `codec` holds the only conversion of JSON without a schema into `TlvValue`. Migration and the live path call it, each with its named mode, and `legacy.rs` keeps no per-type rule of its own.
- [ ] **Only named differences.** Every difference that stays between migration and the live path is a property of the mode, decided at triage with its reason in Comments. The `HEX:` prefix, BigInt markers, object keys, and field order follow one rule in both modes.
- [ ] **Observable through the seam.** A new end-to-end test migrates a scratch copy of `fixtures/compat/golden-storage/storage/` whose node file holds, in the unmodeled vendor cluster `0xFFF1FC00`, every value of the table above, and asserts what `start_listening` and `read_attribute` serve. It also sends the same values with `write_attribute` to an unmodeled attribute of a migrated node on the `VirtualFabricNetwork`, and asserts the triaged result: the value read back, or `InvalidArguments`. It uses `MatterServer` + `MatterWsClient` + `VirtualFabricNetwork`, never edits the committed set, and takes every expected literal from an independent source (Python), per `CODING_STANDARDS.md` Section 5.
- [ ] **Test first.** The test is written first and fails before the fix (paste the failure into Comments).
- [ ] **No regression.** `legacy_float_migration_e2e`, `legacy_octet_string_migration_e2e`, `legacy_migration_fidelity_e2e`, `compat_golden_storage_e2e`, `codec_and_custom_clusters`, `compat_wire_formats`, `config_legacy_and_loaders`, `ws_session_and_controller_handler`, and `float_bit_patterns_only_in_codec_float_module` pass. Nothing under `fixtures/` changes, and no file in `/home/gp/Projects/matter-rs` changes.

## Verification

```sh
scripts/run-with-pinned-upstream.sh --upstream d7d3ae3 --name a40 \
    'test -p matter-rs-server --test schema_less_conversion_e2e --test legacy_float_migration_e2e --test legacy_octet_string_migration_e2e --test legacy_migration_fidelity_e2e --test compat_golden_storage_e2e --no-fail-fast' \
    'test -p rs-matter-ws-controller --test codec_and_custom_clusters --test compat_wire_formats --test config_legacy_and_loaders --test ws_session_and_controller_handler --no-fail-fast' \
    'clippy -p rs-matter-ws-controller -p matter-rs-server --all-targets -- -D warnings'
CARGO_TARGET_DIR=target/agent-40 cargo test -p rs-matter-ws-client --test repo_guardrails float_bit_pattern
(cd fixtures/compat/golden-storage && sha256sum -c SHA256SUMS)
rustfmt --edition 2024 --check crates/rs-matter-ws-controller/src/codec.rs crates/rs-matter-ws-controller/src/legacy.rs crates/matter-rs-server/tests/schema_less_conversion_e2e.rs
```

Use the upstream commit that the brief names if it is not `d7d3ae3` (parallel-work rule 11).

## Notes

- **Severity.** Low: each disagreement needs an unusual value, but every change to schema-less conversion must be made twice, and the two copies have already drifted.
- **Out of scope.** The typed paths stay as they are: the registry's schema conversion (`encode_json_with_type`), `decode_wire_octet_string` (`codec.rs:1857`, which takes `hex:` or `HEX:` like the live path), and the Descriptor lists of `convert_tag_based_json_to_owned_tlv`, which go through `parse_bigint_aware_u64` (`legacy.rs:1730-1744`, `u64` markers only, enough for `u16` and `u32` lists).
- **ADR text.** ADR-0003's migration amendment (line 43) lists the migration rules ("keeps strings as UTF-8, turns `"hex:<hex>"` into bytes and BigInt markers into integers, ... and never rejects a value"), and [ADR-0002](../../../docs/adr/0002-websocket-session-multiplexing-adaptive-backpressure-and-cluster-codec-registry.md) line 40 the `"hex:<hex>"` input rule. A changed rule needs proposed doc text in Comments for the docs pass.
- **Related.** The float rule is already shared through `codec::float` (ticket 29).

## Comments

On 2026-11-10, agent A40 triaged this ticket (Wave 6, Phase A) at `matter-rs-server@ac9937e`. Upstream at triage: `## main`, clean, HEAD `3e41606`, which is the brief's pin `438b937` plus three docs-only commits (`5bd53f8`, `29bf006`, `3e41606`) that change nothing under `crates/rs-matter-controller/` or in any manifest. No test ran in Phase A; the only cargo command was `cargo tree --locked --offline -i serde_json -e features -p rs-matter-ws-controller`. The Status line is left to the Chief of Staff.

**Line check at `ac9937e`.** Every line the body cites at `36c6997` holds: `encode_json_unmodeled` at `codec.rs:1789-1854`, its callers at lines 824, 871, and 1781, and its float call at line 1810; `decode_wire_octet_string` at line 1857 and `decode_hex_bytes` at lines 1906-1915; the re-export at `lib.rs:51`; `json_value_to_tlv_value` at `legacy.rs:2565-2613`, its callers at lines 2507 and 2534, and its float call at line 2573; `parse_bigint_aware_u64` at `legacy.rs:1730-1744`; and `Cargo.toml:22`. The upstream items this ticket relies on did not change from `d7d3ae3` to `3e41606`: `TlvValue`, `encode_tlv`, and `decode_tlv` (`crates/rs-matter-controller/src/rs_matter.rs:385-394` and `411-478`, file unchanged), `OwnedTlv::from_tlv_value` and `decode_tlv_value` (`subscription.rs:69-85`), and `CommissionedNode::cached_attr_raw` and `write_attr_raw` (`clusters.rs:243` and `330`, one line lower than at `d7d3ae3` because of a new import).

**Findings re-verified** by reading both functions at `ac9937e`: all five rows of the table and the repeated-tag finding hold.

- `serde_json` 1.0.154 builds with `arbitrary_precision` and `raw_value` (`Cargo.toml:22`), and `cargo tree -e features` lists only those plus `default` and `std` after feature unification, no `preserve_order`. So `serde_json::Map` is a `BTreeMap` that yields keys in byte order: `"10"` before `"2"`, `"01"` before `"1"`, and `"1"` before `"a"`.
- With `arbitrary_precision`, `Number::as_u64` and `as_i64` parse the number's stored text, and `Display` writes that text unchanged (`serde_json-1.0.154/src/number.rs:151-159` and `360-363`). The second parse of `num.to_string()` in each function (`codec.rs:1803-1809`, `legacy.rs:2576-2579`) therefore never succeeds where the first failed. `as_f64` returns `None` for a value that is not finite (`number.rs:169-170`), so `1e400` is the only kind of number that the two functions treat differently.
- `{"1": 5, "a": 6}` written live becomes two members with tag 1 (`codec.rs:1844-1850`), and `decode_tlv_unmodeled` keeps the last member of a repeated tag (`codec.rs:1536-1539`), so the attribute reads back as `{"1": 6}`. Upstream `encode_tlv` writes struct members as given and checks no tag for repeats (`rs_matter.rs:461-467`), and `write_attr_raw` only checks that the TLV decodes (`clusters.rs:339-341`).
- **Also found:** a key that `u8::from_str` accepts but that is not the decimal text of its tag, such as `"01"` or `"+1"`, repeats a tag in both functions today: `{"1": 5, "01": 6}` becomes two members with tag 1, live and in migration.

### Decisions

1. **One function in `codec` with two named modes (candidate 1).**
   - `pub(crate) fn encode_json_schema_less(value: &serde_json::Value, mode: SchemaLessMode) -> Result<TlvValue, CodecError>` and `pub(crate) enum SchemaLessMode { Strict, Migration }` replace `encode_json_unmodeled` in place (`codec.rs:1789-1854`).
   - The mode decides only what happens to a value that `TlvValue` cannot carry as sent:

     | JSON value | `Strict` | `Migration` |
     |---|---|---|
     | a number without a finite `f64` value, such as `1e400` | `CodecError::OutOfRange`, as today | the number's text as UTF-8, as today |
     | a `hex:` or `HEX:` string whose rest is not an even number of hex digits | `CodecError::InvalidByteEncoding`, as today | the string as UTF-8, as today |
     | an object key that is not a context tag (decision 2) | a `CodecError` naming the key (new) | the key skipped silently, as today |

   - Why these three and no others: `Strict` serves `write_attribute`, `device_command`, and `batched_device_commands`, where a `CodecError` answers `InvalidArguments` (`8`) and sends nothing (`CodecError::server_error_code`, `codec.rs:252-270`), so a client learns that its value was not sent as meant. `Migration` never rejects a value (ADR-0003 line 43): it returns `Ok` for every input, and its two callers keep their `Option` shape with `.ok()?`, as `json_value_to_tlv_value(..)?` does today.
   - Every other rule is decided once and shared: `null` and booleans as they are; a number through `float::json_number_to_tlv_value` (ticket 29); a BigInt marker string as `Unsigned`, else `Signed`; a `hex:` or `HEX:` string as the bytes that `decode_hex_bytes` decodes; any other string as UTF-8; an array as a list of anonymous members; an object as a struct of its context-tag keys in ascending tag order. A marker whose digits fit neither `u64` nor `i64` stays UTF-8 in both modes, as both functions keep it today. The redundant second number parse goes (Findings).
   - `encode_json_unmodeled` stays as the public `Strict` wrapper (`lib.rs:51` unchanged), and its three callers (`codec.rs:824`, `871`, and `1781`) keep calling it, so ADR-0002's two citations of it (lines 77 and 81) stay true. The new items are `pub(crate)`, because only `legacy.rs` needs `Migration`; the public API does not grow.
   - Migration calls the function at `legacy.rs:2507` and `2534`, and `json_value_to_tlv_value` is deleted, so `legacy.rs` keeps no schema-less rule of its own, as it keeps no float rule since ticket 29.
2. **Each disagreement decided on evidence (candidate 2).** Sources read with `gh api` on 2026-11-10: matterjs-server at `matter-js/matterjs-server@0bd06f2`, and python-matter-server 8.1.2 at `home-assistant-libs/python-matter-server@8dd49d5` (the `8.1.2` tag).
   - **`HEX:`: both prefixes, `hex:` and `HEX:`, in both modes.**
     - matterjs-server turns only a lowercase `hex:` into bytes, and only in a field its model types `bytes` (`packages/ws-controller/src/server/Converters.ts:599-600`, a case-sensitive `startsWith`). It has no schema-less write: `handleWriteAttribute` answers `InvalidArguments` for an attribute that its `ClusterMap` does not model (`packages/ws-controller/src/controller/ControllerCommandHandler.ts:1645-1649`). Its migration keeps an unmodeled string as a string, `hex:` included, and skips an unmodeled object (`packages/ws-controller/src/controller/LegacyDataInjector.ts:133-140` and `331-351`).
     - python-matter-server has no `hex:` rule: it reads `bytes` from base64 only (`matter_server/common/helpers/util.py:233-240`), writes them into the node file as padded base64 (`matter_server/common/helpers/json.py:30-31`, which `matter_server/server/storage.py:164-165` uses), and `write_attribute` looks the attribute up in the SDK's `ALL_ATTRIBUTES` (`matter_server/server/device_controller.py:814-817`), so it has no schema-less write either.
     - So neither reference writes `hex:` or `HEX:` into a node file. The prefix is this server's input convention (ADR-0002 line 40), the golden set's lowercase `"hex:<hex>"` values come from its generator, and this server's typed decoder takes both cases (`decode_wire_octet_string`, `codec.rs:1859`), as `compat_wire_formats.rs:279-281` pins (`"HEX:DEADBEEF"`). Migration already takes both for a modeled octet string, through the registry. One prefix rule across the codec therefore means both cases, and the check moves into one private helper that the schema-less conversion and `decode_wire_octet_string` call.
     - Effect: migration now caches an unmodeled `"HEX:0a0b"` as two bytes, served as `"Cgs="`; the live path does not change.
   - **Negative BigInt markers: `u64`, else `i64`, in both modes.**
     - matterjs-server marks an integer token of 15 or more digits below `Number.MIN_SAFE_INTEGER` as well as above `Number.MAX_SAFE_INTEGER`, keeping its minus sign (`packages/ws-client/src/json-utils.ts:93-138`), and writes marked negative digits back as a bare number (`json-utils.ts:44`, the pattern `-?\d+`). This server's typed signed parser already reads a negative marker (`parse_json_i128`, `codec.rs:2141-2148`).
     - No file or message ever holds a marker, though: matterjs-server builds a fresh random marker on every call "so text a device or client sends cannot match it" (`json-utils.ts:13-20`) and turns every marker back into a `bigint` inside the same `JSON.parse` (`json-utils.ts:152-156`), as its earlier `__BIGINT__` form did (`72f7887`). Reading marker strings is this server's own convention (ADR-0002's epoch amendment, ADR-0003 line 43); this ticket keeps it and unifies only the sign (question 3).
     - Effect: migration now caches a negative marker as `TlvValue::Signed`, served as a number; the live path does not change.
   - **Object keys: a key is a context tag only when it is the decimal text of a `u8`, `"0"` to `"255"`, without sign or leading zero. `Strict` rejects any other key, and `Migration` skips it.**
     - python-matter-server writes a struct as an object keyed by the decimal text of each context tag, in tag order ([research 04](../research/04-python-matter-server-legacy-data-formats.md) section 3.4, the Struct row: `0/40/19` `{"0": 3, "1": 65535}`; orjson's `OPT_NON_STR_KEYS` writes an `int` key as `str(key)`, `json.py:43`). `decode_tlv_unmodeled` serves the same text (`tag.to_string()`, `codec.rs:1538`), and upstream `TlvValue::Struct` holds only `u8` context tags (`rs_matter.rs:392`).
     - With this rule, two keys of one object can never name one tag, in either mode, without a separate check for repeats. `"01"`, `"+1"`, `"256"`, `"a"`, and `""` are not tags.
     - `Strict` rejects such a key because no tag can carry it; today it gets the key's position, which can repeat a real tag (Findings). `Migration` skips it, as today; no reference writes such a key into a node file.
     - Effect: `write_attribute`, `device_command`, and `batched_device_commands` answer `InvalidArguments` for such a key anywhere in a value without a schema, including the payload of a command that the registry models without request fields, such as OnOff `on` (question 2); today they send it under its position. The existing suites send `{}` or no payload to such commands (`ws_session_and_controller_handler.rs:955-976` and `e2e_matter_server.rs:776`, at `ac9937e`).
   - **Field order: ascending tag in both modes.**
     - The live path (`codec.rs:1850`) and the registry's typed path (`codec.rs:1785`) already sort. Migration's order today is not the stored order but the byte order of the map's keys (Findings), while python-matter-server stores members in tag order (research 04 section 3.4). Sorting restores the stored order, as ticket 21 did for modeled structs (ADR-0003 line 49, "struct fields in tag order").
     - Effect: only the cached TLV of a migrated unmodeled struct with a tag of 10 or more changes; the served JSON does not.
3. **No guardrail (candidate 3 rejected): no cheap, robust marker exists.** At `ac9937e`:
   - "a function outside `codec` that takes `&serde_json::Value` and returns `TlvValue`" also matches `encode_list_element_with_registry` (`legacy.rs:2544-2563`), which only calls the registry;
   - the BigInt marker character also appears in `parse_bigint_aware_u64` (`legacy.rs:1736`, the Descriptor lists, out of scope) and in `preprocess_bigint_json` (`legacy.rs:2976-2983`);
   - `hex::decode` also appears in `config.rs:176`, `ble_proxy.rs:958`, `handler.rs:1730` and `3557`, `thread_diag.rs:903`, `1605`, and `2622`, and `crates/matter-rs-server/src/server.rs:118`;
   - `handler.rs` and `services.rs` also match `serde_json::Value::Object` and build `TlvValue::Struct`, for typed command payloads and for decoding TLV to JSON.
   - As in ticket 29's closing comment ("Guardrail: not extended"), the new end-to-end tests pin the behavior instead, and the doc comments name `encode_json_schema_less` as the only conversion of JSON without a schema.

### Rejected Alternatives

- **Lowercase `hex:` only, in both modes** (matterjs-server's case): the live path would send a client's `"HEX:0a0b"` to an unmodeled attribute as text with a success result, while the same value reaches a modeled octet string as bytes (`compat_wire_formats.rs:281`).
- **Migration keeping every unmodeled string as UTF-8, `hex:` included**, as both references do: `compat_golden_storage_e2e` serves the golden set's `"hex:<hex>"` values in node 5 (`1/4294048768/0`, `2`, and `3`) as bytes, and ADR-0003 line 43 says so (question 3).
- **Skipping non-tag keys in `Strict` too:** the write would succeed while the device never receives the member, the very failure that `Strict` reports.
- **Keys through `u8::from_str` with a check for repeats** (`Strict` rejects a repeat, `Migration` keeps the first): it accepts `"01"` and `"+1"`, which nothing writes, and the kept member would depend on key order.
- **Modes as types** (`Strict` and `Migration` as marker types, with `std::convert::Infallible` as `Migration`'s error, so that the compiler proves migration never rejects): more machinery than three decision points need, while the codec's existing modes are plain enums (`SerializationMode`). The new tests pin that migration keeps each such value.
- **Removing `encode_json_unmodeled`:** a public API change without a gain, and ADR-0002 cites it twice.
- **Leaving `decode_wire_octet_string` its own prefix check:** the prefix rule would stay in two places of `codec.rs` (lines 1829 and 1859), the duplication this ticket removes; the helper changes no behavior of the typed path.

### Test Plan

All three tests go into the new suite `crates/matter-rs-server/tests/schema_less_conversion_e2e.rs`, through `MatterServer` + `MatterWsClient` + `VirtualFabricNetwork`, with scratch copies of `fixtures/compat/golden-storage/storage/` and every other helper taken from `crates/matter-rs-server/tests/support/mod.rs` (no `ApiCommand::ReadAttribute` of their own, which ticket 36's guardrail forbids). They are written and run first, and each fails before the change. The values sit in the unmodeled vendor cluster `0xFFF1FC00` (`4294048768`) on endpoint 1 of node 5, at attribute IDs 20 to 28, after the golden set's 0 to 3.

1. **`legacy_data_store_migration_converts_unmodeled_values_with_the_shared_schema_less_rules`** puts these values into the scratch node file and checks what `start_listening` and `read_attribute` serve (`served_value_mismatches`):
   - `/20` `"HEX:0a0b"`: served `"Cgs="` (changed);
   - `/21` `"hex:0g"` and `/22` `"hex:abc"`: served as stored;
   - `/23` a marker of `-9007199254740993`: served as that number (changed);
   - `/24` a marker of `18446744073709551615`: served as that number;
   - `/25` `1e400`: served `"1e400"`;
   - `/26` `{"1": 5, "a": 6}`: served `{"1": 5}`;
   - `/27` `{"2": 1, "10": 2}`: served as stored, and cached (read with `cached_attr_raw`, as `legacy_float_migration_e2e` does) as `15 27 02 01 00 00 00 00 00 00 00 27 0a 02 00 00 00 00 00 00 00 18` (changed: tag 10 comes first today);
   - `/28` `{"1": 5, "01": 6}`: served `{"1": 5}`, and cached as `15 27 01 05 00 00 00 00 00 00 00 18` (changed: two members with tag 1 today);
   - and `fixtures/` byte-identical afterwards (`snapshot_tree`).
2. **`write_attribute_sends_unmodeled_values_with_the_shared_schema_less_rules_and_rejects_the_rest`** writes the same nine values to the same paths of node 5 on an unedited scratch copy:
   - `"HEX:0a0b"`, both markers, and `{"2": 1, "10": 2}`: accepted and read back as in test 1, with `/27` cached in tag order;
   - `"hex:0g"`, `"hex:abc"`, and `1e400`: `InvalidArguments`, and nothing cached;
   - `{"1": 5, "a": 6}` and `{"1": 5, "01": 6}`: `InvalidArguments`, and nothing cached (changed: today accepted, and read back as `{"1": 6}`).
3. **`device_command_rejects_a_payload_key_that_is_not_a_context_tag`**, only if question 2 is approved: OnOff `on` to node 5, endpoint 1, with payload `{"a": 1}` answers `InvalidArguments` (changed: today accepted and sent with a member under tag 0).

Every expected literal is checked with Python 3 in a comment next to it: `base64.b64encode(bytes.fromhex("0a0b")) == b"Cgs="`; `-(2**53) - 1 == -9007199254740993`, below `-(2**53 - 1)` (`Number.MIN_SAFE_INTEGER`), with 16 digits; `2**64 - 1 == 18446744073709551615`; `float("1e400") == float("inf")`; and the cached TLV as `(bytes([0x15, 0x27, 0x02]) + struct.pack("<Q", 1) + bytes([0x27, 0x0a]) + struct.pack("<Q", 2) + bytes([0x18])).hex(" ")` and `(bytes([0x15, 0x27, 0x01]) + struct.pack("<Q", 5) + bytes([0x18])).hex(" ")`.

Phase B runs only targeted commands, each with `CARGO_TARGET_DIR=target/agent-40` as the Verification section names it, and records the upstream branch and HEAD next to each result: the new suite before the change (its failures pasted here) and after; `legacy_float_migration_e2e`, `legacy_octet_string_migration_e2e`, `legacy_migration_fidelity_e2e`, and `compat_golden_storage_e2e`; `codec_and_custom_clusters`, `compat_wire_formats`, `config_legacy_and_loaders`, and `ws_session_and_controller_handler`; in `repo_guardrails`, `float_bit_pattern`, `matter_rs_server_suites_reuse_the_shared_test_support_helpers`, `zero_em_or_en_dashes_across_repository`, `zero_forbidden_glossary_synonyms_in_production_identifiers`, and `zero_panic_macros_unwrap_expect_or_unsafe_in_production_sources`; `cargo clippy -p rs-matter-ws-controller -p matter-rs-server --all-targets -- -D warnings`; `rustfmt --edition 2024 --check` on `codec.rs`, `legacy.rs`, and the new suite; and `sha256sum -c SHA256SUMS` in `fixtures/compat/golden-storage/`.

### Where the Proposed Doc Text Will Go

The closing comment will hold the text, for a later docs pass:

- [ADR-0003](../../../docs/adr/0003-config-storage-legacy-python-migration-and-startup-artifact-ingestion.md): a dated paragraph after line 38, the schema-less rules of line 43, and the Rationale sentence of line 45 that explains why unmodeled attributes kept their own conversion (position tags and the rejection of malformed `hex:`), whose reasons no longer hold.
- [ADR-0002](../../../docs/adr/0002-websocket-session-multiplexing-adaptive-backpressure-and-cluster-codec-registry.md), Architectural Guardrail 4: line 40 (`hex:` or `HEX:`) and line 43 (how JSON without a schema is encoded, and when `write_attribute`, `device_command`, and `batched_device_commands` answer `InvalidArguments`).
- `CODING_STANDARDS.md` Section 3: a bullet after the float bullet (lines 69-71) naming `encode_json_schema_less` as the only conversion of JSON without a schema, with no guardrail.
- `fixtures/compat/golden-storage/README.md`, Consumers: an entry for the new suite, because nothing under `fixtures/` changes in this ticket.

### Questions for the Chief of Staff

1. The key rule goes one step past the table: `"01"` and `"+1"` are not tags in either mode, which removes the repeated tag that both functions give `{"1": 5, "01": 6}` today. Approve, or keep `u8::from_str` keys with a check for repeats?
2. `Strict` also answers `InvalidArguments` for a non-tag key in `device_command` and `batched_device_commands` payloads, including a command modeled without request fields (OnOff `on`), which today sends it under its position. Approve, with test 3?
3. Not for this ticket: no file or message holds a BigInt marker string outside matterjs-server's parser, and neither reference turns an unmodeled `"hex:"` string into bytes at migration. Both are this server's documented conventions (ADR-0002, ADR-0003), and this ticket keeps them. Should either get a follow-up ticket?

On 2026-11-10, the Chief of Staff approved A40's triage (one `pub(crate)` `encode_json_schema_less` with `SchemaLessMode::Strict` and `SchemaLessMode::Migration`, the mode deciding only non-finite numbers, malformed `hex:`, and keys that are not tags; `encode_json_unmodeled` kept as the public `Strict` wrapper; `json_value_to_tlv_value` deleted; no guardrail) with three answers. Only the canonical decimal texts `"0"` to `"255"` are tags, so `"01"` and `"+1"` are not tags in either mode, which also keeps two keys from naming one tag. `device_command` rejects payload keys that are not tags too, unless matterjs-server at `matter-js/matterjs-server@0bd06f2` accepts and ignores such keys for the same commands, in which case it matches matterjs-server; the closing comment cites the evidence either way. A follow-up ticket on whether migration should convert `"hex:"` strings and BigInt markers at all, given what python-matter-server and matterjs-server write into node files, is wanted: put its draft in the closing comment and the Chief of Staff files it.

On 2026-11-10, agent A40 finished Phase B as approved. Status: `closed`.

**Upstream for every result below:** `## main`, clean, HEAD `3e41606`. Before each run, `git -C /home/gp/Projects/matter-rs diff --name-only 438b937 HEAD -- crates/rs-matter-controller ':(glob)**/Cargo.toml' ':(glob)**/Cargo.lock'` printed nothing, so the build inputs equal the pin `438b937` (the Chief of Staff's note of 2026-11-10); `MATTER_RS_UPSTREAM_COMMIT` was not set. Every cargo command ran with `CARGO_TARGET_DIR=target/agent-40` on the shared working tree at `matter-rs-server@ac9937e`, which also held other agents' uncommitted edits (among them `handler.rs`, `legacy.rs` outside my regions, `crates/rs-matter-ws-client/src/lib.rs`, `repo_guardrails.rs`, and the `rs-matter-ws-controller` suites).

### Files Changed

- `crates/rs-matter-ws-controller/src/codec.rs` (line numbers after the change):
  - line 26: the re-export keeps only `tlv_float_element_to_tlv_value`;
  - lines 1789-1905, in place of `encode_json_unmodeled`: `SchemaLessMode` (`Strict` and `Migration`), `encode_json_schema_less`, `encode_json_unmodeled` as the public `Strict` wrapper (its callers at lines 824, 871, and 1781 are unchanged), and the private helpers `bigint_marker_to_tlv_value` and `context_tag_of_key`;
  - line 1910: `decode_wire_octet_string` calls the new private `strip_hex_prefix` (lines 1967-1972, after `decode_hex_bytes`) instead of its own prefix check, with no change of behavior.
- `crates/rs-matter-ws-controller/src/legacy.rs` (another agent's edits above moved my regions 9 lines down from their `ac9937e` numbers): the doc comment of `convert_tag_based_json_to_owned_tlv` (lines 2444-2447); the schema-less fallback of `convert_tag_based_json_to_owned_tlv` (lines 2516-2517) and of `convert_list_per_element` (lines 2544-2548), each now `crate::codec::encode_json_schema_less(.., crate::codec::SchemaLessMode::Migration).ok()?`; and `json_value_to_tlv_value` with its doc comment, deleted. No import changed.
- `crates/matter-rs-server/tests/schema_less_conversion_e2e.rs` (new): the three tests of the triage plan, with every helper from `crates/matter-rs-server/tests/support/mod.rs`.
- This ticket. Nothing else: no manifest, nothing under `fixtures/` or `docs/`, and no change to `crates/rs-matter-ws-controller/src/lib.rs`.

### Test First

The new suite ran before any production change, on the unchanged `codec.rs` and `legacy.rs`:

```text
running 3 tests
test device_command_rejects_a_payload_key_that_is_not_a_context_tag ... FAILED
test legacy_data_store_migration_converts_unmodeled_values_with_the_shared_schema_less_rules ... FAILED
test write_attribute_sends_unmodeled_values_with_the_shared_schema_less_rules_and_rejects_the_rest ... FAILED

---- device_command_rejects_a_payload_key_that_is_not_a_context_tag stdout ----
panicked at crates/matter-rs-server/tests/schema_less_conversion_e2e.rs:342:26:
device_command OnOff On with payload {"a": 1} must be rejected: Null

---- legacy_data_store_migration_converts_unmodeled_values_with_the_shared_schema_less_rules stdout ----
migration does not follow the shared schema-less rules:
start_listening node 5 `1/4294048768/20`: served Some(String("HEX:0a0b")), expected "Cgs="
start_listening node 5 `1/4294048768/23`: served Some(String("\u{e000}9f3a1c2b:-9007199254740993")), expected -9007199254740993
start_listening node 5 `1/4294048768/25`: served Some(String("1e+400")), expected "1e400"
read_attribute node 5 `1/4294048768/20`: served Some(String("HEX:0a0b")), expected "Cgs="
read_attribute node 5 `1/4294048768/23`: served Some(String("\u{e000}9f3a1c2b:-9007199254740993")), expected -9007199254740993
read_attribute node 5 `1/4294048768/25`: served Some(String("1e+400")), expected "1e400"
cached TLV of node 5 `1/4294048768/27`: Some([15, 27, 0a, 02, 00, 00, 00, 00, 00, 00, 00, 27, 02, 01, 00, 00, 00, 00, 00, 00, 00, 18]), expected Some([15, 27, 02, 01, 00, 00, 00, 00, 00, 00, 00, 27, 0a, 02, 00, 00, 00, 00, 00, 00, 00, 18])
cached TLV of node 5 `1/4294048768/28`: Some([15, 27, 01, 06, 00, 00, 00, 00, 00, 00, 00, 27, 01, 05, 00, 00, 00, 00, 00, 00, 00, 18]), expected Some([15, 27, 01, 05, 00, 00, 00, 00, 00, 00, 00, 18])

---- write_attribute_sends_unmodeled_values_with_the_shared_schema_less_rules_and_rejects_the_rest stdout ----
write_attribute does not follow the shared schema-less rules:
write_attribute `1/4294048768/26` of {"1":5,"a":6}: accepted, expected InvalidArguments
write_attribute `1/4294048768/28` of {"01":6,"1":5}: accepted, expected InvalidArguments

test result: FAILED. 0 passed; 3 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.57s
```

Every line but the two `/25` lines shows a rule that this ticket changes; the `/28` cache line also shows migration's repeated tag 1 (`"01"` first in text order). The `/25` lines were a mistake of the test: `serde_json`'s `arbitrary_precision` scanner stores `1e400` with the exponent's sign, as `1e+400` (`scan_exponent`, `serde_json-1.0.154/src/de.rs:1027-1043`), and migration keeps that text as UTF-8, before and after this ticket. The test now expects `"1e+400"` and says why in a comment, which also moved the panic line above by two lines.

### Results After the Change

- `cargo test -p matter-rs-server --test schema_less_conversion_e2e`: 3 passed.
- `cargo test -p matter-rs-server --test schema_less_conversion_e2e --test legacy_float_migration_e2e --test legacy_octet_string_migration_e2e --test legacy_migration_fidelity_e2e --test compat_golden_storage_e2e --no-fail-fast`: 3, 4, 2, 9, and 2 passed, with the fixture generator ignored.
- Because the change reaches every migration, also `cargo test -p matter-rs-server --test compat_python_matter_server_storage_e2e --test migrated_node_attributes_e2e --test epoch_wire_parity_e2e --no-fail-fast`: 5 (ticket 32's suite, in flight), 2, and 3 passed.
- `cargo test -p rs-matter-ws-controller --lib --test codec_and_custom_clusters --test compat_wire_formats --test config_legacy_and_loaders --test ws_session_and_controller_handler --no-fail-fast`: 2, 12, 9 (1 ignored), 7, and 10 passed.
- `cargo test -p rs-matter-ws-client --test repo_guardrails --no-fail-fast`: 41 passed and 3 failed.
  - Passed, among others: `float_bit_patterns_only_in_codec_float_module` and its two `bite_` tests, `matter_rs_server_suites_reuse_the_shared_test_support_helpers`, `zero_em_or_en_dashes_across_repository`, `zero_forbidden_glossary_synonyms_in_production_identifiers`, and `zero_panic_macros_unwrap_expect_or_unsafe_in_production_sources`.
  - The three failures name only other agents' in-flight files: `schedule_1_markdown_relative_links_resolve_across_repository` a link on line 22 of ticket 46's file; `workspace_toolchain_edition_and_msrv_invariants` lines 3372 and 5251 of `repo_guardrails.rs`, in the block being appended; and the new `schedule_1_docs_cite_only_existing_rust_items` citations on `docs/adr/0001-*.md` line 24, `docs/adr/0002-*.md` line 19, and `CODING_STANDARDS.md` lines 39, 109, and 111, all older than this ticket. None names an item of this ticket; `encode_json_unmodeled`, which ADR-0002 cites, stays.
- `cargo clippy -p rs-matter-ws-controller -p matter-rs-server --all-targets -- -D warnings`: clean.
- `rustfmt --edition 2024 --check` on `codec.rs` (with `codec/float.rs`), `legacy.rs`, and the new suite: clean, so no shared file was reformatted.
- `sha256sum -c SHA256SUMS` in `fixtures/compat/golden-storage/`: 10 files OK.

### Evidence for Question 2: matterjs-server Rejects Such a Payload, So This Server Matches It

matterjs-server at `matter-js/matterjs-server@0bd06f2` does not accept and ignore a payload key of a command without request fields; it answers `InvalidArguments`:

- `#commandRequestOf` converts a non-empty payload object with `convertCommandDataToMatter` (`packages/ws-controller/src/controller/ControllerCommandHandler.ts:1852-1858`), which keeps a key that names no field as it is (`packages/ws-controller/src/server/Converters.ts:215-218`).
- matter.js `0.18.0` (`"@matter/main": "0.18.0"`, `packages/ws-controller/package.json:45`; tag `v0.18.0`, `matter-js/matter.js@7e1f5d7`) gives a command without fields the request schema `TlvNoArguments` (`packages/types/src/tlv/TlvOfModel.ts:258-261`). It is a `VoidSchema`, whose `validate` throws `ValidationDatatypeMismatchError` for anything but `undefined` (`packages/types/src/tlv/TlvVoid.ts:28-30`), and whose encoder refuses a value too (`packages/types/src/tlv/TlvNoArguments.ts:19-21`). `Invoke.Command` validates the fields before encoding them (`packages/protocol/src/action/request/Invoke.ts:249-251`), as `skipValidation` defaults to `false` (lines 107 and 221).
- matterjs-server's `invokeRequestOf` answers a `ValidationError` with `ServerError(InvalidArguments, "Invalid command fields: ...")` (`ControllerCommandHandler.ts:272-282`, importing `ValidationError` from `@matter/main/types` at lines 89-91), and `ValidationDatatypeMismatchError` extends `ValidationError` (`packages/types/src/common/ValidationError.ts:16` and `35`).
- So `device_command` OnOff `On` with payload `{"a": 1}` answers `InvalidArguments` (`8`) there and, since this ticket, here. `device_command_rejects_a_payload_key_that_is_not_a_context_tag` pins it for `device_command` and for `batched_device_commands`, which encodes every command before it invokes any.

### Deviations

- The `/25` expectation of the migration test, corrected from `"1e400"` to `"1e+400"` after the test-first run (above).
- The device command test also covers `batched_device_commands`, and it first sends `On` with `{}` and expects success, so the rejection of `{"a": 1}` cannot come from an unreachable migrated node.
- None in the production code: it follows the approved triage.

### Open Questions

1. matterjs-server answers `InvalidArguments` for any non-empty payload of a command without request fields, `{"0": 1}` included (evidence above), while this server still sends a key that is a tag as a struct member (`encode_command_json_to_tlv`, `codec.rs:871`). Align in a follow-up, or keep?
2. For the wiki ingest: `json_value_to_tlv_value` no longer exists; dated wiki records cite it (`.scratch/wiki/pit-of-success-standards.md` lines 132-133, `.scratch/wiki/architecture-baseline.md` lines 112 and 127, and `.scratch/wiki/audit-2026-11-09.md` line 136).

### Proposed Doc Text

For a later docs pass. Links are written relative to this ticket, so that the Schedule 1 link check passes here; the docs pass rewrites them relative to the target file.

**[ADR-0003](../../../docs/adr/0003-config-storage-legacy-python-migration-and-startup-artifact-ingestion.md).** After the ticket 29 paragraph (line 38), add:

> Later on 2026-11-10, [ticket 40](40-unify-schema-less-json-to-tlv-conversions.md) made the schema-less conversion of migration and that of `write_attribute`, `device_command`, and `batched_device_commands` one function, `encode_json_schema_less` in `crates/rs-matter-ws-controller/src/codec.rs`, with two modes: `SchemaLessMode::Migration` for migration, and `SchemaLessMode::Strict` for the live path, through `encode_json_unmodeled`. Every rule is shared except what to do with a value that upstream `TlvValue` cannot carry as sent. Migration therefore also turns a `"HEX:<hex>"` string into bytes and a BigInt marker of a negative integer into a signed integer, takes only the decimal text of a context tag as a struct key, and caches struct members in ascending tag order.

Replace the third bullet of the Decision (line 43) with:

> - Attributes the registry does not model keep the schema-less conversion, `encode_json_schema_less` in its `Migration` mode ([ticket 40](40-unify-schema-less-json-to-tlv-conversions.md)), whose rules are the live path's: it keeps strings as UTF-8; turns a `"hex:<hex>"` or `"HEX:<hex>"` string into bytes, and a BigInt marker into an unsigned integer, else a signed one; carries a number that is neither `u64` nor `i64` but has a finite `f64` value as the schema-less float marker of [ADR-0002](../../../docs/adr/0002-websocket-session-multiplexing-adaptive-backpressure-and-cluster-codec-registry.md) (never as an `f32` bit pattern, [ticket 29](29-unmodeled-float-attributes-served-as-bit-patterns.md)); takes an object key as a context tag only when it is the tag's decimal text, `"0"` to `"255"`; and caches struct members in ascending tag order. Where the live path rejects a value, migration keeps a number without a finite `f64` value and a `hex:` string whose rest is not an even number of hex digits as UTF-8 text, and skips an object key that is not a context tag, so it never rejects a value.

In the Rationale (line 45), replace the sentence "Unmodeled attributes keep the schema-less conversion because it keeps earlier results and never rejects: ... would lose data." with:

> Unmodeled attributes keep the schema-less conversion because it never rejects a value, and dropping base64-looking unmodeled values, as matterjs-server's migration does, would lose data. Since ticket 40 it is the live path's conversion in another mode, so a value without a schema is cached as `write_attribute` would send it; the mode decides only the three values that the live path rejects, because a client can correct a rejected write, while migration has no one to tell.

After the Enforcement paragraph on `legacy_float_migration_e2e.rs` (line 48), add:

> `crates/matter-rs-server/tests/schema_less_conversion_e2e.rs` (ticket 40) migrates, into the unmodeled vendor cluster of a scratch copy of `fixtures/compat/golden-storage/storage/`, a `"HEX:<hex>"` string, two malformed `hex:` strings, BigInt markers of `-9007199254740993` and `18446744073709551615`, `1e400`, and structs with a key that is not a tag, a key that is not a tag's decimal text, and the tags 2 and 10. It pins what `start_listening` and `read_attribute` serve and the cached TLV of the last two structs, writes the same values with `write_attribute` and pins each value read back or `InvalidArguments` with nothing cached, and pins `InvalidArguments` for a `device_command` or `batched_device_commands` payload key that is not a tag.

After the ticket 29 paragraph of the Consequences (line 51), add:

> After ticket 40, migration caches an unmodeled `"HEX:<hex>"` string as bytes, a BigInt marker of a negative integer as a signed integer, and unmodeled struct members in tag order, and skips a struct key such as `"01"` that it used to read as a tag. python-matter-server writes none of these ([research 04](../research/04-python-matter-server-legacy-data-formats.md) section 3.4), and a store migrated earlier keeps its cached values until a device reports them again.

**[ADR-0002](../../../docs/adr/0002-websocket-session-multiplexing-adaptive-backpressure-and-cluster-codec-registry.md), Architectural Guardrail 4.** Replace the octet string bullet (line 40) with:

> - Octet strings encode to base64 strings on output and accept either base64 strings or `"hex:<hex>"` (prefix `hex:` or `HEX:`) on input.

Append to the bullet on unmodeled clusters and attributes (line 43):

> On input, a value without a schema (the value of an unmodeled attribute, the payload of a command that the registry models without request fields, and a struct member under a tag that the schema does not list) goes through `encode_json_unmodeled`, the `Strict` mode of `encode_json_schema_less` ([ticket 40](40-unify-schema-less-json-to-tlv-conversions.md)): a `"hex:<hex>"` or `"HEX:<hex>"` string becomes bytes, a BigInt marker an unsigned or signed integer, an object a struct of its keys that are the decimal text of a context tag (`"0"` to `"255"`) in ascending tag order, and a number follows the float amendment. A number without a finite `f64` value, a `hex:` string whose rest is not an even number of hex digits, and any other object key are rejected with a `CodecError`, so `write_attribute`, `device_command`, and `batched_device_commands` answer `InvalidArguments` (`8`) and send nothing. matterjs-server (`matter-js/matterjs-server@0bd06f2`, matter.js `0.18.0`) also answers `InvalidArguments` for a non-empty payload of a command without request fields.

**[CODING_STANDARDS.md](../../../CODING_STANDARDS.md) Section 3.** After the bullet on floats in upstream `TlvValue` (lines 69-71), add:

> - **JSON Without a Schema in Upstream `TlvValue` (`ADR-0002`, `ADR-0003`)**:
>   - Only `encode_json_schema_less` in `crates/rs-matter-ws-controller/src/codec.rs` converts JSON that no schema describes into `TlvValue`. First-start migration calls it with `SchemaLessMode::Migration`, and the live path calls it through `encode_json_unmodeled`, its `SchemaLessMode::Strict` mode. The mode decides only what happens to a value that `TlvValue` cannot carry as sent; no other module keeps a rule of its own for such JSON.
>   - No guardrail enforces it, because no token marks such a conversion without also matching registry callers and typed conversions ([ticket 40](40-unify-schema-less-json-to-tlv-conversions.md)); `crates/matter-rs-server/tests/schema_less_conversion_e2e.rs` pins the rules.

**[fixtures/compat/golden-storage/README.md](../../../fixtures/compat/golden-storage/README.md), Consumers.** Between the entries for `node_availability_e2e.rs` and `second_instance_store_lock_e2e.rs`, add:

> - `crates/matter-rs-server/tests/schema_less_conversion_e2e.rs` ([ticket 40](40-unify-schema-less-json-to-tlv-conversions.md)): each test copies `storage/` and `seal-master.key.bin` and migrates the copy:
>   - `legacy_data_store_migration_converts_unmodeled_values_with_the_shared_schema_less_rules`: adds values without a schema to the unmodeled vendor cluster of node `5` in the scratch node file.
>   - `write_attribute_sends_unmodeled_values_with_the_shared_schema_less_rules_and_rejects_the_rest`: writes the same values to node `5` after migrating the unedited copy.
>   - `device_command_rejects_a_payload_key_that_is_not_a_context_tag`: sends OnOff `On` to node `5` after migrating the unedited copy.

and add `schema_less_conversion_e2e.rs` to the tests that the next paragraph says also check that the directory stays byte-identical.

### Follow-Up Ticket Draft (Question 3)

For the Chief of Staff to file:

> # Decide Whether First-Start Migration Converts `hex:` Strings and BigInt Marker Strings at All
>
> Status: needs-triage
> Type: task
> Blocked by: none
>
> Follow [Parallel Work in One Shared Working Tree](../../../docs/agents/parallel-work.md).
>
> ## What to build
>
> Found on 2026-11-10 by agent A40 while triaging [ticket 40](40-unify-schema-less-json-to-tlv-conversions.md). First-start migration converts a value that the Cluster Codec Registry does not model with `encode_json_schema_less` in `SchemaLessMode::Migration`, which turns a string that starts with `hex:` or `HEX:` into bytes and a BigInt marker string (U+E000, a marker, `:`, then an integer) into an integer, as ADR-0003 says. Neither reference server writes such a string into a node file with that meaning:
>
> - python-matter-server 8.1.2 (`home-assistant-libs/python-matter-server@8dd49d5`) writes `bytes` as padded base64 (`matter_server/common/helpers/json.py:30-31`) and every other string as the device reported it, and has no marker ([research 04](../research/04-python-matter-server-legacy-data-formats.md) section 3.4). In its node files, a string that starts with `hex:`, `HEX:`, or U+E000 is a device's UTF-8 string.
> - matterjs-server (`matter-js/matterjs-server@0bd06f2`) builds a fresh random marker on every `parseBigIntAwareJson` call, "so text a device or client sends cannot match it", and turns every marker back into a `bigint` inside the same `JSON.parse` (`packages/ws-client/src/json-utils.ts:13-20` and `152-156`), so no marker reaches a file or a client. Its migration keeps an unmodeled string as it is, `hex:` included (`packages/ws-controller/src/controller/LegacyDataInjector.ts:133-140` and `331-351`).
> - The real-format set of ticket 32 (`fixtures/compat/python-matter-server-8.1.2/`, in flight on 2026-11-10) held 176 strings and 108 objects in its node attributes, and none of the strings started with `hex:`, `HEX:`, or U+E000.
>
> So both conversions can only change a device's string: migration serves a device's `"hex:0a0b"` as `"Cgs="`, and a device's string that starts with U+E000 and ends in `:<digits>` as a number. The `hex:` rule serves this server's own golden set, whose generator wrote octet strings as `"hex:<hex>"` because migration once cached python-matter-server's base64 as UTF-8 ([golden storage README](../../../fixtures/compat/golden-storage/README.md), "Inputs Left Out at `d909e52`"). Since [ticket 21](21-legacy-migration-bypasses-cluster-codec-registry.md), modeled octet strings go through the registry, so only the unmodeled `1/4294048768/0`, `2`, and `3` of node 5 still rely on the schema-less rule (`compat_golden_storage_e2e`). Marker strings are also read outside migration: by the registry's integer parsers (`json_value_as_u64`, `parse_json_u128`, and `parse_json_i128` in `crates/rs-matter-ws-controller/src/codec.rs`), by `encode_json_unmodeled` on the live path, and by `parse_bigint_aware_u64` for the Descriptor lists (`crates/rs-matter-ws-controller/src/legacy.rs`), while matterjs-server makes sure that text from a client cannot match its marker.
>
> Candidate decisions; triage chooses:
>
> 1. **Keep both rules**, and record in ADR-0003 that they serve this server's golden set and its own conventions, not python-matter-server's format.
> 2. **Migration keeps every unmodeled string as UTF-8:** the `hex:` and marker rules become properties of `SchemaLessMode` that only `Strict` applies (an ADR-0003 amendment), and the golden set's three unmodeled `"hex:<hex>"` values change to base64 in a fixture-only commit, never together with a `Cargo.lock` change (`CODING_STANDARDS.md` Section 7), or their expected values change.
> 3. **Drop marker strings everywhere:** in migration, on the live path, and in the Descriptor lists, keeping `hex:` as a live input convention only.
>
> ## Acceptance criteria
>
> - [ ] The decision and its evidence are recorded in ADR-0003, and in ADR-0002 if the live path changes.
> - [ ] Tests through `MatterServer` + `MatterWsClient` + `VirtualFabricNetwork` pin the chosen behavior with literals checked against an independent source (`CODING_STANDARDS.md` Section 5), and `compat_golden_storage_e2e` passes, or the golden set changes in its own commit.
>
> ## File ownership
>
> Set at triage.

On 2026-11-11, agent A40 remediated the three findings of the Chief of Staff's review. The status stays `closed`.

**Upstream for every result below:** `## main`, with uncommitted changes only under `.scratch/`, HEAD `e65bd8d`. That is `3e41606` plus eleven commits, five of which (`8b03366`, `e8d9dd7`, `baf2322`, `9f23d27`, and `6408f20`) change `crates/rs-matter-controller/`: `git -C /home/gp/Projects/matter-rs diff --name-only 438b937 HEAD -- crates/rs-matter-controller ':(glob)**/Cargo.toml' ':(glob)**/Cargo.lock'` lists 10 files. Upstream stayed there from 01:28 to 01:39, re-checked before each run, so by the Chief of Staff's rule of 2026-11-10 and parallel-work rule 10 these results are unverified against the pin `438b937`; the brief leaves pinned runs to the Chief of Staff's gate. The Phase B results above were taken at `3e41606`, whose build inputs equal `438b937`. Every run used `CARGO_TARGET_DIR=target/agent-40` on the shared working tree at `matter-rs-server@ac9937e` with other agents' uncommitted edits.

### Finding 1: A Dedicated Error Variant for a Key That Is Not a Context Tag

- `CodecError::InvalidStructKey { key }` (`codec.rs:230-237`, after `InvalidByteEncoding`) names the key: "struct key `<key>` is not a context tag: a value without a schema takes only the decimal text of a tag, from `0` to `255`". `server_error_code` maps it to `InvalidArguments` (line 273), and `encode_json_schema_less` returns it in `Strict` mode (line 1873) instead of `CodecError::OutOfRange`, which keeps only its numeric uses, among them the `unmodeled_number` rejection of a number without a finite `f64` value. The doc comment of `SchemaLessMode::Strict` names the three variants it can return (lines 1803-1807).
- Nothing outside `codec.rs` matches `CodecError` exhaustively: `impl From<CodecError> for ServerCommandError` in `handler.rs` goes through `server_error_code`, so `/ws` answers `InvalidArguments` with the variant's text as `details`.
- Tests: in `schema_less_conversion_e2e.rs`, `Live::RejectedKey` makes the `write_attribute` cases `{"1": 5, "a": 6}` and `{"1": 5, "01": 6}`, and the `device_command` and `batched_device_commands` test, check that the `details` name the key in backticks as "not a context tag" and do not call it "out of range". The text of the former `OutOfRange` rejection ("value out of range for `unmodeled_struct_key`: ...") fails that check.
- The `CodecError` enum (lines 176-254) and `server_error_code` (lines 256-279) are regions beyond the triaged ownership, taken as the review asked; no other Wave 6 ticket owns a region of `codec.rs`.

### Finding 2: An Independent Source for the `/25` Expectation

The expectation `"1e+400"` is now checked with Python, `format(decimal.Decimal("1e400"), "e") == "1e+400"`, cited next to it in the test; the comment that cited `serde_json`'s scanner, the parser under test, is gone. The value does not change.

### Finding 3: Follow-Up Ticket Draft, Not Changed Here

`encode_json_struct_fields` keeps reading unlisted keys with `u8::from_str`. For the Chief of Staff to file:

> # Decide the Key Rule for Keys That a Modeled Struct's Schema Does Not List
>
> Status: needs-triage
> Type: task
> Blocked by: none
>
> Follow [Parallel Work in One Shared Working Tree](../../../docs/agents/parallel-work.md).
>
> ## What to build
>
> Found on 2026-11-11 by the Chief of Staff's review of [ticket 40](40-unify-schema-less-json-to-tlv-conversions.md). Line numbers are at `matter-rs-server@ac9937e`. `encode_json_struct_fields` (`crates/rs-matter-ws-controller/src/codec.rs:1713-1787`), the Cluster Codec Registry's encoder of a struct that it models, used for `write_attribute` values and for `device_command` and `batched_device_commands` request fields, first matches each field of the schema by its tag's decimal text, its Matter name, its wire name, its property name, or a canonical key (lines 1728-1771). It then keeps every other key that `u8::from_str` accepts as an extra member, converted without a schema, unless a member with that tag exists already, and drops every other key silently (lines 1773-1783):
>
> - `"01"` and `"+1"` name tag 1, or are dropped silently when tag 1 is already there;
> - `"256"` and a name such as `"a"` that matches no field are dropped silently;
> - a tag that the schema does not list, such as `"5"`, is sent to the device, which ADR-0002's float amendment counts as one of the three routes of the schema-less float marker.
>
> Since ticket 40, a value without a schema follows one key rule in both modes: only the decimal text of a context tag, `"0"` to `"255"`, names a tag, and `Strict` rejects any other key with `CodecError::InvalidStructKey`. One JSON object therefore meets two key rules, depending on whether the registry models the attribute or the command.
>
> The references, read on 2026-11-10 and 2026-11-11:
>
> - matterjs-server (`matter-js/matterjs-server@0bd06f2`) reads a key of digits as a tag through `parseInt`, so `"01"` names tag 1, and any other key as a wire field name (`convertWebSocketTagBasedToMatter`, `packages/ws-controller/src/server/Converters.ts:160-162`). It keeps a key that names no member (lines 169-172), and matter.js `0.18.0` encodes and validates a structure only from its schema's fields (`packages/types/src/tlv/TlvObject.ts:149-153` and `250-253`), so `"+1"`, `"a"`, and an unlisted tag are dropped silently. `convertCommandDataToMatter` matches command fields by camelized name only and keeps other keys the same way (`Converters.ts:198-219`).
> - python-matter-server 8.1.2 (`home-assistant-libs/python-matter-server@8dd49d5`) maps every key that `str.isnumeric()` accepts through `GetFieldByTag(int(key))` (`matter_server/common/helpers/util.py:97-102` and `134-137`), so `"01"` names tag 1, and `dataclass_from_dict` takes only the dataclass's fields unless `strict` is set (`util.py:269-300`), so other keys and unlisted tags are dropped silently.
>
> Candidate decisions; triage chooses:
>
> 1. **One key rule:** unlisted keys go through ticket 40's `context_tag_of_key`, and `Strict` rejects a key that names neither a field nor a tag with `CodecError::InvalidStructKey`. This departs from both references, which drop such keys silently, and can reject keys that clients send today.
> 2. **Reference parity:** a key of digits names a tag, `"01"` included, and every key that names no field, unlisted tags included, is dropped silently. This stops sending unlisted tags, which ADR-0002's float amendment describes, and drops `"+1"` instead of reading it as tag 1.
> 3. **Narrow fix:** keep today's behavior, but take only the decimal text of a tag as an unlisted tag, so `"01"` and `"+1"` no longer name tag 1.
>
> ## Acceptance criteria
>
> - [ ] The decision and its evidence are recorded in ADR-0002, in Architectural Guardrail 4 and, if unlisted tags change, in the consequences of the float amendment.
> - [ ] Tests through `MatterServer` + `MatterWsClient` + `VirtualFabricNetwork` write a modeled struct attribute and send a `device_command` with modeled request fields that hold `"01"`, `"+1"`, `"256"`, `"a"`, and an unlisted tag, and pin each result with literals checked against an independent source (`CODING_STANDARDS.md` Section 5).
>
> ## File ownership
>
> Set at triage; at least `encode_json_struct_fields` in `crates/rs-matter-ws-controller/src/codec.rs`.

### Files Changed by the Remediation

- `crates/rs-matter-ws-controller/src/codec.rs`: the new variant (lines 230-237), its arm in `server_error_code` (line 273), the doc comment of `SchemaLessMode::Strict` (lines 1803-1807), and the key rejection in `encode_json_schema_less` (line 1873).
- `crates/matter-rs-server/tests/schema_less_conversion_e2e.rs`: the `WsClientError` import, `Live::RejectedKey`, the helpers `rejection_details`, `names_non_tag_key`, and `expected_rejection`, the `/25` comment, and the key checks of the `write_attribute` and device command tests.
- This ticket. `legacy.rs` did not change.

### Results

- `cargo test -p matter-rs-server --test schema_less_conversion_e2e --test legacy_float_migration_e2e --test legacy_octet_string_migration_e2e --test legacy_migration_fidelity_e2e --test compat_golden_storage_e2e --no-fail-fast`: 3, 4, 2, 9, and 2 passed, with the fixture generator ignored; after the last test edit, `schema_less_conversion_e2e` again 3 passed.
- `cargo test -p rs-matter-ws-controller --lib --test codec_and_custom_clusters --test compat_wire_formats --test config_legacy_and_loaders --test ws_session_and_controller_handler --no-fail-fast`: 2, 12, 9 (1 ignored), 7, and 10 passed. The first attempt, at 01:29, did not compile, because another agent was mid-edit in `handler.rs` (`NodeDataWarning` and `node_data_warnings`); it built at the first retry a minute later (parallel-work rule 3).
- `cargo test -p rs-matter-ws-client --test repo_guardrails --no-fail-fast`: 53 passed, 1 ignored, 0 failed, among them `float_bit_patterns_only_in_codec_float_module`, `matter_rs_server_suites_reuse_the_shared_test_support_helpers`, `schedule_1_markdown_relative_links_resolve_across_repository`, `zero_em_or_en_dashes_across_repository`, `zero_forbidden_glossary_synonyms_in_production_identifiers`, and `zero_panic_macros_unwrap_expect_or_unsafe_in_production_sources`.
- `cargo clippy -p rs-matter-ws-controller -p matter-rs-server --all-targets -- -D warnings`: clean, and `cargo clippy -p matter-rs-server --all-targets -- -D warnings` clean again after the last test edit.
- `rustfmt --edition 2024 --check` on `codec.rs`, `legacy.rs`, and the suite: clean.

### Final Proposed Doc Text

This replaces the Proposed Doc Text of the closing comment above; the docs pass applies only this version. Links are written relative to this ticket, so that the Schedule 1 link check passes here; the docs pass rewrites them relative to the target file.

**[ADR-0003](../../../docs/adr/0003-config-storage-legacy-python-migration-and-startup-artifact-ingestion.md).** After the ticket 29 paragraph (line 38), add:

> Later on 2026-11-10, [ticket 40](40-unify-schema-less-json-to-tlv-conversions.md) made the schema-less conversion of migration and that of `write_attribute`, `device_command`, and `batched_device_commands` one function, `encode_json_schema_less` in `crates/rs-matter-ws-controller/src/codec.rs`, with two modes: `SchemaLessMode::Migration` for migration, and `SchemaLessMode::Strict` for the live path, through `encode_json_unmodeled`. Every rule is shared except what to do with a value that upstream `TlvValue` cannot carry as sent. Migration therefore also turns a `"HEX:<hex>"` string into bytes and a BigInt marker of a negative integer into a signed integer, takes only the decimal text of a context tag as a struct key, and caches struct members in ascending tag order.

Replace the third bullet of the Decision (line 43) with:

> - Attributes the registry does not model keep the schema-less conversion, `encode_json_schema_less` in its `Migration` mode ([ticket 40](40-unify-schema-less-json-to-tlv-conversions.md)), whose rules are the live path's: it keeps strings as UTF-8; turns a `"hex:<hex>"` or `"HEX:<hex>"` string into bytes, and a BigInt marker into an unsigned integer, else a signed one; carries a number that is neither `u64` nor `i64` but has a finite `f64` value as the schema-less float marker of [ADR-0002](../../../docs/adr/0002-websocket-session-multiplexing-adaptive-backpressure-and-cluster-codec-registry.md) (never as an `f32` bit pattern, [ticket 29](29-unmodeled-float-attributes-served-as-bit-patterns.md)); takes an object key as a context tag only when it is the tag's decimal text, `"0"` to `"255"`; and caches struct members in ascending tag order. Where the live path rejects a value, migration keeps a number without a finite `f64` value and a `hex:` string whose rest is not an even number of hex digits as UTF-8 text, and skips an object key that is not a context tag, so it never rejects a value.

In the Rationale (line 45), replace the sentence "Unmodeled attributes keep the schema-less conversion because it keeps earlier results and never rejects: ... would lose data." with:

> Unmodeled attributes keep the schema-less conversion because it never rejects a value, and dropping base64-looking unmodeled values, as matterjs-server's migration does, would lose data. Since ticket 40 it is the live path's conversion in another mode, so a value without a schema is cached as `write_attribute` would send it; the mode decides only the three values that the live path rejects, because a client can correct a rejected write, while migration has no one to tell.

After the Enforcement paragraph on `legacy_float_migration_e2e.rs` (line 48), add:

> `crates/matter-rs-server/tests/schema_less_conversion_e2e.rs` (ticket 40) migrates, into the unmodeled vendor cluster of a scratch copy of `fixtures/compat/golden-storage/storage/`, a `"HEX:<hex>"` string, two malformed `hex:` strings, BigInt markers of `-9007199254740993` and `18446744073709551615`, `1e400`, and structs with a key that is not a tag, a key that is not a tag's decimal text, and the tags 2 and 10. It pins what `start_listening` and `read_attribute` serve and the cached TLV of the last two structs. It writes the same values with `write_attribute` and pins each value read back, or `InvalidArguments` with nothing cached and, for a key that is not a tag, `details` that name the key; and it pins the same for a `device_command` or `batched_device_commands` payload key that is not a tag.

After the ticket 29 paragraph of the Consequences (line 51), add:

> After ticket 40, migration caches an unmodeled `"HEX:<hex>"` string as bytes, a BigInt marker of a negative integer as a signed integer, and unmodeled struct members in tag order, and skips a struct key such as `"01"` that it used to read as a tag. python-matter-server writes none of these ([research 04](../research/04-python-matter-server-legacy-data-formats.md) section 3.4), and a store migrated earlier keeps its cached values until a device reports them again.

**[ADR-0002](../../../docs/adr/0002-websocket-session-multiplexing-adaptive-backpressure-and-cluster-codec-registry.md), Architectural Guardrail 4.** Replace the octet string bullet (line 40) with:

> - Octet strings encode to base64 strings on output and accept either base64 strings or `"hex:<hex>"` (prefix `hex:` or `HEX:`) on input.

Append to the bullet on unmodeled clusters and attributes (line 43):

> On input, a value without a schema (the value of an unmodeled attribute, the payload of a command that the registry models without request fields, and a struct member under a tag that the schema does not list) goes through `encode_json_unmodeled`, the `Strict` mode of `encode_json_schema_less` ([ticket 40](40-unify-schema-less-json-to-tlv-conversions.md)): a `"hex:<hex>"` or `"HEX:<hex>"` string becomes bytes, a BigInt marker an unsigned or signed integer, an object a struct of its keys that are the decimal text of a context tag (`"0"` to `"255"`) in ascending tag order, and a number follows the float amendment. It rejects a number without a finite `f64` value with `CodecError::OutOfRange`, a `hex:` string whose rest is not an even number of hex digits with `CodecError::InvalidByteEncoding`, and any other object key with `CodecError::InvalidStructKey`, which names the key, so `write_attribute`, `device_command`, and `batched_device_commands` answer `InvalidArguments` (`8`) and send nothing. matterjs-server (`matter-js/matterjs-server@0bd06f2`, matter.js `0.18.0`) also answers `InvalidArguments` for a non-empty payload of a command without request fields.

**[CODING_STANDARDS.md](../../../CODING_STANDARDS.md) Section 3.** After the bullet on floats in upstream `TlvValue` (lines 69-71), add:

> - **JSON Without a Schema in Upstream `TlvValue` (`ADR-0002`, `ADR-0003`)**:
>   - Only `encode_json_schema_less` in `crates/rs-matter-ws-controller/src/codec.rs` converts JSON that no schema describes into `TlvValue`. First-start migration calls it with `SchemaLessMode::Migration`, and the live path calls it through `encode_json_unmodeled`, its `SchemaLessMode::Strict` mode, which rejects with `CodecError::OutOfRange`, `CodecError::InvalidByteEncoding`, or `CodecError::InvalidStructKey`. The mode decides only what happens to a value that `TlvValue` cannot carry as sent; no other module keeps a rule of its own for such JSON.
>   - No guardrail enforces it, because no token marks such a conversion without also matching registry callers and typed conversions ([ticket 40](40-unify-schema-less-json-to-tlv-conversions.md)); `crates/matter-rs-server/tests/schema_less_conversion_e2e.rs` pins the rules.

**[fixtures/compat/golden-storage/README.md](../../../fixtures/compat/golden-storage/README.md), Consumers.** Between the entries for `node_availability_e2e.rs` and `second_instance_store_lock_e2e.rs`, add:

> - `crates/matter-rs-server/tests/schema_less_conversion_e2e.rs` ([ticket 40](40-unify-schema-less-json-to-tlv-conversions.md)): each test copies `storage/` and `seal-master.key.bin` and migrates the copy:
>   - `legacy_data_store_migration_converts_unmodeled_values_with_the_shared_schema_less_rules`: adds values without a schema to the unmodeled vendor cluster of node `5` in the scratch node file.
>   - `write_attribute_sends_unmodeled_values_with_the_shared_schema_less_rules_and_rejects_the_rest`: writes the same values to node `5` after migrating the unedited copy.
>   - `device_command_rejects_a_payload_key_that_is_not_a_context_tag`: sends OnOff `On` to node `5` after migrating the unedited copy.

and add `schema_less_conversion_e2e.rs` to the tests that the next paragraph says also check that the directory stays byte-identical.
