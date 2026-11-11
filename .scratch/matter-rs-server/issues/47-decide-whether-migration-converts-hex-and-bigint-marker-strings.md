# Decide Whether First-Start Migration Converts `hex:` Strings and BigInt Marker Strings at All

Status: needs-triage
Type: task
Blocked by: none

Follow [Parallel Work in One Shared Working Tree](../../../docs/agents/parallel-work.md).

## What to build

Found on 2026-11-10 by agent A40 while triaging [ticket 40](40-unify-schema-less-json-to-tlv-conversions.md): its question 3 asked whether migration should keep two conventions that no reference server writes, the Chief of Staff asked for a follow-up ticket, and A40 drafted it in its closing comment ("Follow-Up Ticket Draft (Question 3)"). Filed on 2026-11-11 by the Chief of Staff's ticket writer TW1 from that draft, with every citation read again and two findings added (the struct route and `preprocess_bigint_json`, below). Line numbers are at `matter-rs-server@5c7d5a2`, with upstream pin `matter-rs@438b937`. The reference sources were read with `gh api` on 2026-11-11 at the commits of research [02](../research/02-ble-proxy-legacy-migration-and-custom-clusters.md) and [04](../research/04-python-matter-server-legacy-data-formats.md): matterjs-server at `matter-js/matterjs-server@0bd06f2` and python-matter-server 8.1.2 at `home-assistant-libs/python-matter-server@8dd49d5`.

**What migration does.** First-start migration of the Legacy Data Store converts a node file value that the Cluster Codec Registry does not model with `encode_json_schema_less` in `SchemaLessMode::Migration` (`crates/rs-matter-ws-controller/src/codec.rs:1813-1882`), called at `crates/rs-matter-ws-controller/src/legacy.rs:2868-2869`, and at lines 2896-2900 for a list element that the registry rejects. Two of its string rules give a string another type, as the 2026-11-11 schema-less amendment of [ADR-0003](../../../docs/adr/0003-config-storage-legacy-python-migration-and-startup-artifact-ingestion.md) records (line 140):

- a string that starts with `hex:` or `HEX:` and goes on with an even number of hex digits becomes those bytes (`codec.rs:1851-1857`, with `strip_hex_prefix` at lines 1971-1975), which `/ws` serves as base64;
- a BigInt marker string (U+E000, a marker, `:`, then an integer that fits `u64` or `i64`) becomes that integer (`codec.rs:1848-1850`, with `bigint_marker_to_tlv_value` at lines 1892-1902), which `/ws` serves as a number.

The same two rules reach migration by a second route: migration converts every modeled attribute with `ClusterCodecRegistry::encode_attribute_json_to_tlv` (`legacy.rs:2838-2840`), whose struct encoder `encode_json_struct_fields` converts a member under a tag that the schema does not list with `encode_json_unmodeled`, the `Strict` mode (`codec.rs:1781-1791`). There, a `hex:` string with an odd number of digits or a digit that is not hex makes the registry reject the whole attribute, which then takes the schema-less conversion, per element for a list, with a warning (`legacy.rs:2841-2863`).

Marker strings are also read where python-matter-server writes only JSON numbers. `parse_bigint_aware_u64` (`legacy.rs:2071-2085`) reads `node_id`, `last_node_id`, and `interview_version` (lines 1967, 2030, and 2013), the Fabric label (`extract_most_common_fabric_label`, from line 2090), BasicInformation and ICD values (`extract_persisted_basic_info` and `detect_lit_icd`, from lines 2550 and 2613), endpoint descriptors (`extract_endpoint_descriptors`, from line 2627), and the Descriptor lists (lines 2808-2836). On the live path, `encode_json_unmodeled` and the registry's integer parsers read them too (`json_value_as_u64`, `parse_json_u128`, and `parse_json_i128`, marker branches at `codec.rs:2116-2120`, `2159-2164`, and `2203-2208`), as [ADR-0002](../../../docs/adr/0002-websocket-session-multiplexing-adaptive-backpressure-and-cluster-codec-registry.md) records (lines 46 and 65).

**What the references write.** Neither writes such a string into a node file with that meaning:

- python-matter-server 8.1.2 writes `bytes` as padded base64 (`matter_server/common/helpers/json.py:30-31`), integers as JSON numbers through orjson (`json.py:39-45`), and every other string as the device reported it; it has no marker and no `hex:` rule (research 04 section 3.4). In its node files, a string that starts with `hex:`, `HEX:`, or U+E000 is a device's string, which it serves unchanged.
- matterjs-server builds a fresh random marker on every `parseBigIntAwareJson` call, "so text a device or client sends cannot match it" (`packages/ws-client/src/json-utils.ts:13-20`), and turns every marked string back into a `bigint` inside the same `JSON.parse` (lines 151-157); `toBigIntAwareJson` writes every `bigint` as bare digits (lines 28-45). Its loader reads node files with `parseBigIntAwareJson` (`loadLegacyData`, `packages/matter-server/src/converter/LegacyDataLoader.ts:289`), and its `LegacyDataWriter` reads them the same way (lines 592 and 608), writes them with `toBigIntAwareJson` (`saveLegacyServerFile`, line 406), and adds a node with `"attributes": {}` (lines 646-655), so no marker reaches a file. Its migration keeps an unmodeled string as it is, `hex:` included, and skips one that looks like base64 (`isPrimitiveType` with `BASE64_REGEX`, `packages/ws-controller/src/controller/LegacyDataInjector.ts:30` and `133-140`, used at lines 332-351).
- This server's `LegacyDataWriter` adds a node with empty attributes (`legacy.rs:3600`) and writes the file with `serde_json::to_vec_pretty` (line 3634), so it writes neither form either.

**What the fixture sets hold** (a Python walk over every value under `nodes.*.attributes`, on 2026-11-11):

- The real-format set of [ticket 32](32-real-format-python-matter-server-fixture-set.md) ([README](../../../fixtures/compat/python-matter-server-8.1.2/README.md)) holds 176 strings in its three node files (76 each in `storage-ha/6372073242223801810.json` and its `.backup`, and 24 in `storage-multi-fabric/16557282128988409140.json`), and none starts with `hex:`, `HEX:`, or U+E000.
- The [golden set](../../../fixtures/compat/golden-storage/README.md) holds eight `hex:` strings, written by its own generator (`generate_golden_storage_fixture_set`, `crates/matter-rs-server/tests/compat_golden_storage_e2e.rs:409`) because migration once cached python-matter-server's base64 as UTF-8 (README, "Inputs Left Out at `d909e52`", lines 39-44). Five sit in modeled octet strings, which the registry decodes since [ticket 21](21-legacy-migration-bypasses-cluster-codec-registry.md), and where base64 can never start with `hex:`, since `:` is not a base64 character. Three sit in the unmodeled vendor cluster `0xFFF1FC00` of node 5, `1/4294048768/0`, `/2`, and `/3` (`fixtures/compat/golden-storage/storage/4558762474457838398.json:79`, `81`, and `82`), and only the schema-less `hex:` rule serves them as `"R29sZGVu"`, `""`, and `"+/+/"` (`expected/nodes.json:76`, `78`, and `79`, which `compat_golden_storage_e2e` pins). Python `base64.b64encode` gives the same three texts for their bytes, so a node file that holds them as python-matter-server writes them serves the same JSON, as `1/4294048768/1` (`"R29sZGVu"`, line 80) already does.

**Also found: one stored string can stop the Matter Server from starting.** `parse_server_file` (`legacy.rs:3126-3135`) runs the file text through `preprocess_bigint_json` (lines 3313-3320) before `serde_json` parses it. Its comment says that it strips `\uE000<hex>:` markers, but it only replaces the six characters `\uE000` or `\ue000` with U+E000, which that JSON escape decodes to anyway. Where those six characters follow an escaped backslash, as in a stored string that holds a backslash and then `uE000` (in the file, `\\uE000`), the replacement takes the second backslash and leaves a backslash before U+E000, which is no JSON escape (RFC 8259 section 7), so the parse fails. Applying the same two replacements to the file text `{"a": "\\uE000x:5"}` in Python makes `json.loads` fail with `Invalid \escape`. `load_server_file_by_compressed_fabric_id` then reads the `.backup`, if there is one (`legacy.rs:3076-3097`), which python-matter-server writes as a copy of the previous main file (research 04 section 3.1), and when that fails too or is missing, `MatterServer` startup fails with `LegacyMigrationError::Codec` (`crates/matter-rs-server/src/server.rs:752-754`). For every file that parses today, `serde_json` reads the same values without the function.

User-visible impact:

- **A device's string changes type at migration.** A device's string in an unmodeled attribute, or under a tag that a modeled struct does not list, that reads `hex:` or `HEX:` and an even number of hex digits is served after migration as base64 (`"hex:0a0b"` as `"Cgs="`), and one that starts with U+E000 and ends in `:<integer>` as a number, where python-matter-server served the string. The cached value stays wrong until the device reports the attribute again.
- **A malformed `hex:` string under an unlisted tag** costs its attribute, or its list element, the registry's typed conversion.
- **A stored backslash before `uE000`** can stop the Matter Server from starting (above).

Candidate decisions; triage chooses, possibly combined:

1. **Keep both rules**, and record in ADR-0003 that they serve this server's golden set and its own conventions, not python-matter-server's format.
2. **Migration keeps every string without an octet string schema as UTF-8.** The `hex:` and marker rules become properties of `SchemaLessMode` that only `Strict` applies (an ADR-0003 amendment), and the struct route follows: the registry's struct encoder then needs to know that migration calls it, which [ticket 48](48-one-key-rule-for-modeled-structs-and-commands-without-fields.md) also needs for unlisted tags. The golden set's three unmodeled values change to their base64 forms in a fixture-only commit with a new `SHA256SUMS`, never together with a `Cargo.lock` change ([CODING_STANDARDS.md](../../../CODING_STANDARDS.md) Section 7), which keeps `expected/nodes.json` as it is; or they stay, and their expected values change.
3. **Drop marker strings everywhere:** in migration (`encode_json_schema_less` and `parse_bigint_aware_u64`), on the live path (`bigint_marker_to_tlv_value` and the three integer parsers), and in ADR-0002 (lines 46 and 65), keeping `hex:` as a live input convention only (ADR-0002 line 42). Combinable with 2.

In every candidate, `preprocess_bigint_json` goes, or stops touching escaped backslashes, pinned by a test through the seam that fails today.

## File ownership

Set at triage from the chosen decision. Candidates, at `matter-rs-server@5c7d5a2`:

- `crates/rs-matter-ws-controller/src/codec.rs`: `SchemaLessMode` and `encode_json_schema_less` with their doc comments (lines 1797-1882) and `bigint_marker_to_tlv_value` (lines 1892-1902); with candidate 3, the marker branches of `json_value_as_u64`, `parse_json_u128`, and `parse_json_i128` (lines 2116-2120, 2159-2164, and 2203-2208); for the struct route, the extra-key loop of `encode_json_struct_fields` (lines 1781-1791), which ticket 48 lists too, so triage orders or splits the two.
- `crates/rs-matter-ws-controller/src/legacy.rs`: `parse_bigint_aware_u64` (lines 2071-2085), the two `SchemaLessMode::Migration` calls (lines 2868-2869 and 2896-2900) with the doc comment of `convert_tag_based_json_to_owned_tlv` (lines 2791-2799), `parse_server_file` (lines 3126-3135), and `preprocess_bigint_json` (lines 3313-3320).
- `crates/matter-rs-server/tests/schema_less_conversion_e2e.rs` (ticket 40's suite): `bigint_marker` (lines 85-89) and the `HEX:` and marker cases of `cases()` (lines 98-133), whose expectations candidates 2 and 3 change; new tests there or in a new suite, using `crates/matter-rs-server/tests/support/mod.rs` read-only.
- Candidate 2's fixture route only, in its own fixture-only commit: `fixtures/compat/golden-storage/storage/4558762474457838398.json` (lines 79, 81, and 82), its `SHA256SUMS`, its README (lines 12 and 39-44), and the generator's copy of these values (`compat_golden_storage_e2e.rs:604-607`).
- Proposed doc text in Comments, for the docs pass: ADR-0003 (step 4's "BigInt-aware JSON parsing", line 23, and the 2026-11-11 schema-less amendment, lines 136-143), and ADR-0002 (lines 46 and 65) with candidate 3.

## Acceptance criteria

- [ ] **Decided on evidence.** The decision and its evidence are in Comments, with proposed doc text for ADR-0003, and for ADR-0002 if the live path changes.
- [ ] **Every route.** Unmodeled attributes, list elements that the registry rejects, unlisted tags of modeled structs during migration, and the node file values that `parse_bigint_aware_u64` reads each follow the decision, or Comments name the route as out of scope with its reason.
- [ ] **No start failure.** A node file string that holds a backslash before `uE000` migrates and is served as stored.
- [ ] **Observable through the seam.** Tests through `MatterServer` + `MatterWsClient` + `VirtualFabricNetwork` migrate a scratch copy of `fixtures/compat/golden-storage/storage/` whose node file holds, as device strings: `"hex:0a0b"`, `"HEX:0a0b"`, and a marker-shaped string in an unmodeled attribute; the same three and a malformed `"hex:0g"` under a tag that a modeled struct attribute does not list; and a string that holds a backslash before `uE000`. They pin what `start_listening` and `read_attribute` serve, with every expected literal checked against an independent source (Python), per `CODING_STANDARDS.md` Section 5, and never edit the committed sets.
- [ ] **Test first.** The tests are written first and fail before the change (paste the failures into Comments).
- [ ] **No regression.** `schema_less_conversion_e2e` (each changed expectation named in Comments), `compat_golden_storage_e2e`, `compat_python_matter_server_storage_e2e`, `legacy_octet_string_migration_e2e`, `legacy_float_migration_e2e`, `legacy_migration_fidelity_e2e`, `migrated_node_attributes_e2e`, `epoch_wire_parity_e2e`, `codec_and_custom_clusters`, `compat_wire_formats`, and `config_legacy_and_loaders` pass. Nothing under `fixtures/` changes, except candidate 2's fixture route in its own commit, and no file in `/home/gp/Projects/matter-rs` changes.

## Verification

```sh
scripts/run-with-pinned-upstream.sh --upstream 438b937 --name a47 \
    'test -p matter-rs-server --test schema_less_conversion_e2e --test compat_golden_storage_e2e --test compat_python_matter_server_storage_e2e --test legacy_octet_string_migration_e2e --test legacy_float_migration_e2e --test legacy_migration_fidelity_e2e --test migrated_node_attributes_e2e --test epoch_wire_parity_e2e --no-fail-fast' \
    'test -p rs-matter-ws-controller --test codec_and_custom_clusters --test compat_wire_formats --test config_legacy_and_loaders --no-fail-fast' \
    'clippy -p rs-matter-ws-controller -p matter-rs-server --all-targets -- -D warnings'
(cd fixtures/compat/golden-storage && sha256sum -c SHA256SUMS)
(cd fixtures/compat/python-matter-server-8.1.2 && sha256sum -c SHA256SUMS)
rustfmt --edition 2024 --check crates/rs-matter-ws-controller/src/codec.rs crates/rs-matter-ws-controller/src/legacy.rs crates/matter-rs-server/tests/schema_less_conversion_e2e.rs
```

Add `--test` for a new suite. Use the upstream commit that the brief names if it is not `438b937` (parallel-work rule 11). `rustfmt --check` reads all of the shared `codec.rs` and `legacy.rs`; only the changed lines must be clean (parallel-work rule 2).

## Notes

- **Severity.** Low: every case needs a device string of a rare form. The worst outcome, a Matter Server that does not start, needs a stored string that holds a backslash before `uE000`.
- **Out of scope.** Octet strings that the registry models keep `hex:` and `HEX:` on input (`decode_wire_octet_string`, `codec.rs:1910-1958`, and ADR-0002 line 42): a base64 string never starts with `hex:`, so the typed path cannot misread python-matter-server's data.
- **Related.** [Ticket 48](48-one-key-rule-for-modeled-structs-and-commands-without-fields.md) changes the same struct encoder for live writes and invokes. Its triage and this one should agree on how the encoder tells migration from a live write.
- **Stores migrated earlier** keep their cached values until a device reports the attribute again, as after ticket 40 (ADR-0003 line 143).

## Comments
