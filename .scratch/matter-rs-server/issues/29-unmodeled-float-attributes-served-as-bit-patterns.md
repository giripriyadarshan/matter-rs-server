# Serve Migrated Float Attributes That the Cluster Codec Registry Does Not Model as Numbers, Not Bit Patterns

Status: closed
Type: task
Blocked by: none

Follow [Parallel Work in One Shared Working Tree](../../../docs/agents/parallel-work.md).

## What to build

Found on 2026-11-10 at 7417a0d by [ticket 23](23-validate-legacy-migration-against-real-python-matter-server-data.md) ([research 04](../research/04-python-matter-server-legacy-data-formats.md), finding F1); re-checked at af17b39 with upstream `matter-rs@d7d3ae3`.

python-matter-server stores every attribute value as raw TLV decoded to JSON. A single-precision float is written with the digits of its double widening (`415.29998779296875`), and a double with its shortest form (`0.1`) ([research 04](../research/04-python-matter-server-legacy-data-formats.md) section 3.4).

For an attribute the Cluster Codec Registry does not model, migration stores that number as the bit pattern of an `f32` inside an unsigned integer, and `/ws` then serves the integer:

- **Registry path.** `convert_tag_based_json_to_owned_tlv` (`crates/rs-matter-ws-controller/src/legacy.rs:2384`) uses the registry only when `registry.attribute(cluster_id, attr_id)` models the attribute (line 2424). Otherwise it falls through to the schema-less `json_value_to_tlv_value` (line 2456, function at line 2529).
- **Schema-less conversion.** For a JSON number that is neither `u64` nor `i64`, that function returns `TlvValue::Unsigned(u64::from((f as f32).to_bits()))` (lines 2540-2543). A double is therefore also cut to single precision first.
- **Upstream cannot carry a float.** Upstream `TlvValue` has no float variant (`crates/rs-matter-controller/src/rs_matter.rs:385-394`). The registry stores modeled `Float32` values as the same bit pattern (`crates/rs-matter-ws-controller/src/codec.rs:1677-1687`) and decodes them back through the schema (line 1393), so modeled attributes are served correctly.
- **Serving.** For an attribute the registry does not model, `decode_tlv_unmodeled` serves `Unsigned` as a JSON number (`codec.rs:1557-1561`). `build_commissioned_node_data` overlays that value (`crates/rs-matter-ws-controller/src/handler.rs:3069-3088`).

Scope:

- **Concentration Measurement clusters.** `MeasuredValue`, `MinMeasuredValue`, `MaxMeasuredValue`, `PeakMeasuredValue`, `AverageMeasuredValue`, and `Uncertainty` are `single` in all ten clusters: CarbonMonoxide 1036, CarbonDioxide 1037, NitrogenDioxide 1043, Ozone 1045, PM2.5 1066, Formaldehyde 1067, PM1 1068, PM10 1069, TVOC 1070, and Radon 1071. They are checked in `home-assistant-chip-clusters` 2025.7.0, whose `MeasuredValue` type is `Nullable[float32]`. The registry models none of these clusters.
- **Vendor attributes.** Any `single` or `double` vendor attribute outside the modeled custom vendor clusters is affected the same way.
- **Live values.** [Ticket 19](19-custom-cluster-poller-compact-tlv-decoding.md) has the same root, a `TlvValue` without floats and schema-blind decoding of the bit pattern, on the live paths: the Custom Cluster Poller and the AttributeCache bridge. Its Notes show `tlv_bytes_to_tag_json` returning `1110048768` for `42.5`. Coordinate the two tickets so one float convention covers migrated and live values.

User-visible impact:

- **Air-quality sensors show absurd readings.** After migration, Home Assistant shows values such as 1137682022 ppm of CO2 until the device reports the attribute again, and it records them in long-term statistics. Sleepy sensors keep the wrong value longest.
- **Vendor values change type and precision.** Vendor doubles lose precision and are served as integers.

Reproduce at af17b39 (checked on 2026-11-10):

1. Copy `fixtures/compat/golden-storage/storage/` into a scratch directory under `target/`, and copy `fixtures/compat/golden-storage/seal-master.key.bin` there as `seal-master.key`.
2. In the scratch `4558762474457838398.json`, add to node `6`'s `attributes` `"1/1037/0": 415.29998779296875` and `"1/1037/2": 5000.0`. Add to node `5`'s `attributes` `"1/4294048768/9": 0.1`; the vendor cluster `0xFFF1FC00` is unmodeled, see the golden set's [README](../../../fixtures/compat/golden-storage/README.md).
3. Start `MatterServerBuilder` with `--storage-path <scratch> --port 0 --listen-address 127.0.0.1` and a `VirtualFabricNetwork`, then call `start_listening` and `read_attribute` for those paths.
4. Both serve `1137682022`, `1167867904`, and `1036831949`, which is `struct.unpack("<I", struct.pack("<f", v))[0]` in Python for each stored value.

Candidate fixes; triage chooses, possibly combined, and coordinates with ticket 19:

1. **Model the ten Concentration Measurement clusters** in the registry. This fixes the common case without a new convention. Migrated values then take the registry's `Float32` path and are served in the shortest `f32` form ([ticket 31](31-legacy-migration-fidelity-gaps.md) item G).
2. **Keep migrated floats of unmodeled attributes out of the bit-pattern path.** For example, store `f64` bits with a type marker that the unmodeled decoder recognizes. Or keep the stored JSON in a form the cache cannot mistake for TLV: `build_commissioned_node_data` already falls back to `serde_json::from_slice` of the record bytes when TLV decoding fails (`handler.rs:3083`), but some JSON bytes decode as TLV.
3. **Ask upstream for a float `TlvValue`** (ticket 19's option 3). This repository never changes upstream.

## File ownership

Set at triage on 2026-11-10 from the chosen fix (see Comments). Every line number is at `matter-rs-server@794b968`, with upstream `matter-rs@d7d3ae3` unchanged. The list is exhaustive:

- `crates/rs-matter-ws-controller/src/codec/float.rs` (new, the private module `codec::float`): the only code that converts a float to or from upstream `TlvValue`. It takes over the five float helpers listed under `codec.rs` and adds the schema-less number conversion (the only constructor of the schema-less float marker), the marker reader, the typed `Float32`/`Float64` encoder, and the one float serializer.
- `crates/rs-matter-ws-controller/src/codec.rs`:
  - module header: the new `float` submodule declaration (one line, plus one `pub(crate) use` line if needed) after the `use crate::custom_clusters::{...}` block (lines 15-21);
  - `decode_tlv_with_type` (lines 1344-1539): only a marker check right after the `Null` check (lines 1350-1352), the `Float32` arm (1396-1416), and the `Float64` arm (1417-1434);
  - `decode_tlv_unmodeled` (lines 1541-1567, with its doc comment);
  - `encode_json_with_type` (lines 1569-1738): only the `Float32` arm (1664-1674) and the `Float64` arm (1675-1684);
  - `encode_json_unmodeled` (lines 1816-1880): only its doc comment (1816-1817) and the `Number` arm (1822-1843);
  - `is_normal_f32_bits` (2073-2076), `is_normal_f64_bits` (2078-2081), `decode_f32_from_u64` (2083-2093), `decode_f64_from_u64` (2095-2103), and `f32_to_json_number` (2105-2116): moved into `codec/float.rs`;
  - `standard_cluster_schemas` (lines 2307-2352): its doc comment and the registration of the ten Concentration Measurement clusters;
  - new: one `concentration_measurement_cluster_schema` function and its table of the ten cluster IDs and names, appended after `occupancy_sensing_cluster_schema` (lines 4652-4662, the end of the file).
- `crates/rs-matter-ws-controller/src/legacy.rs`:
  - `convert_tag_based_json_to_owned_tlv` (lines 2384-2454): only its doc comment (2376-2383);
  - `json_value_to_tlv_value` (lines 2512-2564): its doc comment (2510-2511) and the `Number` arm (2516-2532), which calls the codec's schema-less number conversion by path, so the `crate::codec` import (line 43) stays untouched;
  - released from the wave plan, no change needed: `convert_list_per_element` (2456-2485) and `encode_list_element_with_registry` (2487-2508), which reach floats only through `json_value_to_tlv_value` and the registry.
- `crates/matter-rs-server/tests/legacy_float_migration_e2e.rs` (new): the three tests under Acceptance criteria, using the shared `crates/matter-rs-server/tests/support/mod.rs` of ticket 36 read-only.
- `crates/rs-matter-ws-client/tests/repo_guardrails.rs` (ticket 35's file in this wave, append only): one appended block with the pure checker `float_bit_pattern_violations`, the live test `float_bit_patterns_only_in_codec_float_module`, and two `bite_` tests, after ticket 35's appends land, in an order the Chief of Staff sets. If the Chief of Staff prefers no shared file, the block goes into a new `crates/rs-matter-ws-controller/tests/float_convention_guardrail.rs` instead.
- Existing test functions changed: none. Checked at `794b968`: every float literal that an existing test sends through the registry is exact in `f32` (`230.5`, `1.25`, `288.125`, `1024.75`, and `42.5` as `Float32`, `3.5` and `6.25` in the UnitTesting struct), so its served text is the same in both forms of item G; `services_thread_testnodes_and_camera` passes its `230.1` and `0.18` through a test reader, not the registry; no test uses a Concentration Measurement cluster or pins a registry cluster count beyond `>= 30`; and `fixtures/compat/golden-storage/` holds no float.
- Docs: none edited here; the wording for `docs/adr/0002-*.md`, `docs/adr/0003-*.md`, `spec.md`, and `CODING_STANDARDS.md` is under Proposed Doc Text in Comments.

## Acceptance criteria

All tests below live in `crates/matter-rs-server/tests/legacy_float_migration_e2e.rs` and use `MatterServer` + `MatterWsClient` + `VirtualFabricNetwork` on a scratch copy of `fixtures/compat/golden-storage/storage/`, never editing the committed set. Every expected literal is copied from Python 3 (`struct` and `repr`), and a comment gives each expression. Number comparisons are textual: the workspace enables `serde_json`'s `arbitrary_precision`, so `0.0` and `0` differ.

- [x] **Floats served as stored.** `legacy_data_store_migration_serves_float_attributes_as_stored` migrates a node file written the way python-matter-server writes it. Node `6` holds CarbonDioxide `1/1037/0` `415.29998779296875`, `1/1037/1` `0.0`, `1/1037/2` `5000.0`, `1/1037/3` `null`, and `1/1037/8` `0`. Node `5` holds, in the unmodeled vendor cluster `0xFFF1FC00`, a `double` `0.1`, a `single` `229.6999969482422`, a struct `{"0": 1.5, "1": [0.25, 7]}`, and a list `[0.5, 2]`. `start_listening` and `read_attribute` serve every value with exactly the stored digits.
- [x] **No fraction served as an integer.** No migrated JSON number with a fraction or an exponent is served as an integer, at any depth.
- [x] **Unchanged results.** In the same test, an integer above 2^53 (`9007199254740993`), a negative integer (`-40`), and `null` (a NaN as orjson writes it) in the vendor cluster, and the golden set's `0/53/4`, `1/1026/1`, and `0/49/7`, keep today's results.
- [x] **Persisted format pinned.** The same test reads the cached TLV through `cached_attr_raw`: `1/1037/0` is `07 66 a6 cf 43 00 00 00 00` (the registry's `Float32` bit pattern), and the vendor `0.1` is the schema-less float marker `17 27 0b 9a 99 99 99 99 99 b9 3f 18`.
- [x] **One float form on `/ws` (ticket 31 item G).** `modeled_float32_values_are_served_with_python_matter_server_digits_when_migrated_and_live` serves the migrated Eve `1/319486977/319422475` `1.2345000505447388` as stored through `start_listening` and `read_attribute`. It then applies AttributeCache reports of `TlvValue::Unsigned(1130738483)` (`229.7` as an `f32`) to Eve `1/319486977/319422472` and of `TlvValue::Unsigned(1137682022)` to `1/1037/0`, and `attribute_updated` and `read_attribute` serve `229.6999969482422` and `415.29998779296875`.
- [x] **Unmodeled writes.** `fractional_number_written_to_an_unmodeled_attribute_reads_back_as_written`: after `write_attribute` of `0.1` to `1/4294048768/16` of migrated node `5`, `read_attribute` serves `0.1` (today `1036831949`).
- [x] **Guardrail.** `float_bit_patterns_only_in_codec_float_module` passes on the live tree; its `bite_` tests reject `.to_bits()` in a synthetic `legacy.rs` (the message names the file, the line, and `codec/float.rs`) and accept the same text in `codec/float.rs` and in a comment line.
- [x] **Test first.** The three end-to-end tests are written first and fail before the fix (paste the failures into Comments).
- [x] **No regression.** `compat_golden_storage_e2e`, `legacy_octet_string_migration_e2e`, `epoch_wire_parity_e2e`, `codec_and_custom_clusters`, `compat_wire_formats`, `config_legacy_and_loaders`, `services_thread_testnodes_and_camera`, and `ws_session_and_controller_handler` pass, and nothing under `fixtures/` changes. No file in `/home/gp/Projects/matter-rs` changes.

## Verification

```sh
cargo test -p matter-rs-server --test legacy_float_migration_e2e --test compat_golden_storage_e2e --test legacy_octet_string_migration_e2e --test epoch_wire_parity_e2e
cargo test -p rs-matter-ws-controller --test codec_and_custom_clusters --test compat_wire_formats --test config_legacy_and_loaders --test services_thread_testnodes_and_camera --test ws_session_and_controller_handler
cargo test -p rs-matter-ws-client --test repo_guardrails float_bit_pattern
(cd fixtures/compat/golden-storage && sha256sum -c SHA256SUMS)
cargo clippy -p rs-matter-ws-controller -p matter-rs-server --all-targets -- -D warnings
rustfmt --edition 2024 --check crates/rs-matter-ws-controller/src/codec.rs crates/rs-matter-ws-controller/src/codec/float.rs crates/rs-matter-ws-controller/src/legacy.rs crates/matter-rs-server/tests/legacy_float_migration_e2e.rs
```

## Notes

- **Severity.** Medium: the wrong values affect a subset of clusters and last until the device reports again.
- **Fixture.** [Ticket 32](32-real-format-python-matter-server-fixture-set.md)'s real-format set holds these inputs and lists them as pending until this ticket closes.
- **Same family, different finding.** The shortest-`f32` form of modeled floats is [ticket 31](31-legacy-migration-fidelity-gaps.md) item G.

## Comments

On 2026-11-10, agent A29 triaged this ticket (Wave 5, Phase A) at `matter-rs-server@794b968` with upstream `matter-rs@d7d3ae3` (unchanged), absorbing item G of [ticket 31](31-legacy-migration-fidelity-gaps.md) and choosing one float convention with [ticket 19](19-custom-cluster-poller-compact-tlv-decoding.md) in mind. Status: `ready-for-agent`; Phase B starts on the Chief of Staff's "proceed".

**Line check at `794b968`.** The body's `af17b39` lines moved. `convert_tag_based_json_to_owned_tlv` is still at `legacy.rs:2384`; its registry check is at line 2422, the schema-less fallback call at line 2452, `json_value_to_tlv_value` at line 2512, and its float arm at lines 2523-2526. In `codec.rs`, the registry's `Float32` and `Float64` encoding is at lines 1664-1684, the schema decode at line 1396, and `decode_tlv_unmodeled` at lines 1544-1567 (its `Unsigned` arm at line 1548). The overlay in `handler.rs` is at lines 3069-3087, with the `serde_json::from_slice` fallback still at line 3083. Upstream `TlvValue` is still at `rs_matter.rs:385-394`.

**Also found.** `encode_json_unmodeled` (`codec.rs:1818-1880`, float arm at line 1837) makes the same mistake on the live path. A fractional number that `write_attribute` sends to an unmodeled attribute, or that a struct carries in a tag the registry does not list, goes out as the `f32` bit pattern: an integer that a device accepts if the attribute is an integer.

### Decisions

1. **Candidates 1 and 2 combined; candidate 3 recorded under Upstream Items.**
   - **Model the ten Concentration Measurement clusters** (candidate 1) in `standard_cluster_schemas`: CarbonMonoxide `0x040C`, CarbonDioxide `0x040D`, NitrogenDioxide `0x0413`, Ozone `0x0415`, PM2.5 `0x042A`, Formaldehyde `0x042B`, PM1 `0x042C`, PM10 `0x042D`, TotalVolatileOrganicCompounds `0x042E`, and Radon `0x042F`. Each gets the eleven attributes that CHIP SDK `v1.4.2.0` defines for all ten in `src/app/zap-templates/zcl/data-model/chip/concentration-measurement-cluster.xml` (fetched on 2026-11-10), all read-only:
     - `0x0000` `MeasuredValue`, `0x0001` `MinMeasuredValue`, `0x0002` `MaxMeasuredValue`, `0x0003` `PeakMeasuredValue`, and `0x0005` `AverageMeasuredValue`: nullable `single` (`Float32`);
     - `0x0004` `PeakMeasuredValueWindow` and `0x0006` `AverageMeasuredValueWindow`: `elapsed-s` (`UInt32`);
     - `0x0007` `Uncertainty`: `single`;
     - `0x0008` `MeasurementUnit`, `0x0009` `MeasurementMedium`, and `0x000A` `LevelValue`: `enum8` (`UInt8`).
   - Why: air-quality sensors are the common case, and the registry's typed path needs no new convention. It also corrects stores migrated before this ticket, because their cached `f32` bit pattern is exactly the registry's `Float32` encoding: `1137682022` is served as `415.29998779296875` without migrating again.
   - **Carry every float that has no schema as a self-describing marker** (candidate 2): `TlvValue::List(vec![(Some(0x0B), TlvValue::Unsigned(f64_bits))])`, upstream bytes `17 27 0B <the f64 bits, little-endian> 18`. Tag `0x0B` is the Matter TLV element type of a double. The marker holds the `f64` that the JSON number parses to, so a `double` keeps full precision and a `single` (stored as its double digits) round-trips exactly.
   - Why a list member with a context tag: Matter attribute data never holds one. A data model list is a TLV array of anonymous members, which upstream writes as a list with `None` tags, so no device value can look like the marker, while upstream `encode_tlv` and `decode_tlv`, AttributeCache hydration, and the Controller store carry it unchanged.
   - The schema-less conversion of migration (`json_value_to_tlv_value`) and of the live path (`encode_json_unmodeled`) produces the marker for a JSON number that is neither `u64` nor `i64` and parses to a finite `f64`. Integers keep `Unsigned` and `Signed`, and `null` stays `Null`. `decode_tlv_with_type` checks for the marker right after its `Null` check, so the marker is served as its number under any schema and a later modeling change cannot misread it; `decode_tlv_unmodeled` checks for it first, at every depth.
2. **One constrained conversion per direction, in one module, plus a guardrail.**
   - A new private module `crates/rs-matter-ws-controller/src/codec/float.rs` is the only code that converts a float to or from `TlvValue`. It holds:
     - the schema-less number conversion, the only constructor of the marker;
     - the marker reader;
     - the typed encoder for `Float32` and `Float64`: the registry's unsigned bit pattern of the declared width, unchanged, so the bytes sent to devices do not change;
     - the typed decoders: today's `decode_f32_from_u64` and `decode_f64_from_u64` with their normal-exponent checks;
     - the one float serializer (decision 3).
   - `legacy.rs` keeps no float logic.
   - **Guardrail:** a pure checker over source text rejects `.to_bits()`, `f32::from_bits`, and `f64::from_bits` in any `.rs` file under a workspace member's `src/` except `codec/float.rs`, ignoring comment lines, with a live test and two `bite_` tests, as `CODING_STANDARDS.md` Section 5 requires. At `794b968` it flags `legacy.rs:2524` and `codec.rs:1405`, `1426`, `1673`, `1683`, `1837`, `2090`, and `2100`.
3. **Item G: serve the double digits of every `single`.**
   - The one float serializer prints the shortest decimal of the `f64` value, widening a `single` to `f64` first; `f32_to_json_number` stops printing `f32::to_string`. `415.3` as an `f32` is served as `415.29998779296875`, Eve `1.2345` as `1.2345000505447388`, and `229.7` as `229.6999969482422`, for migrated and live values, in tag-based and name-based mode. A non-finite value stays `null`.
   - Why: python-matter-server 8.1.2 stores and serves exactly these digits ([research 04](../research/04-python-matter-server-legacy-data-formats.md) section 3.4 and F12), no ADR says otherwise, and the marker serves an unmodeled `single` with the same digits, so a modeled and an unmodeled `single` of one value now look alike.
   - matterjs-server's `packages/ws-controller/src/server/Converters.ts` (`matter-js/matterjs-server@810e1fb`, read with `gh api` on 2026-11-10) applies no float rounding, so it serializes the JavaScript `number` (an `f64`) it receives. Our poller's reader already widens a device `0x0A` float to `f64` (`services.rs:328-334`).
   - Every float literal that an existing test sends through the registry is exact in `f32`, so no existing test changes (see File ownership).
4. **Item G's test** is `modeled_float32_values_are_served_with_python_matter_server_digits_when_migrated_and_live` in `crates/matter-rs-server/tests/legacy_float_migration_e2e.rs` (see Acceptance criteria); ticket 31's agent records the move.

### Rejected Alternatives

- **Candidate 1 alone:** vendor `single` and `double` attributes outside the 18 modeled custom vendor clusters stay bit patterns, and doubles stay cut to `f32`.
- **Caching the JSON text and relying on the overlay's `serde_json::from_slice` fallback** (`handler.rs:3083`): JSON text can be valid Matter TLV, because its first byte is read as a TLV control byte. Digits (`0x30` to `0x39`) and `-` (`0x2D`) are context-tagged elements, `"` (`0x22`) is a context-tagged integer, and tab, LF, and CR are anonymous elements (`0x0A` is a float), so whether a value decodes depends on upstream's decoder subset. `read_attribute` and the AttributeCache bridge also decode through the registry without that fallback.
- **Caching real TLV float elements** (`0x0A` or `0x0B`): upstream `decode_tlv` rejects them, so the overlay, `read_attribute`, and the bridge would drop the value, and a float inside a struct or list would need a TLV writer outside upstream. That is ticket 19's full reader (its option 2).
- **A struct-shaped marker** such as `{"11": <bits>}`: a one-field vendor struct holding an unsigned integer is valid data.
- **A UTF-8 marker** in the style of the BigInt marker strings: a UTF-8 attribute may hold U+E000.
- **Reading integers as float bits in `decode_tlv_unmodeled`:** `1137682022` is also a valid integer.
- **Moving the registry's typed `Float32` and `Float64` encoding to the marker:** it changes what `write_attribute` and `device_command` send to devices without making it acceptable to them (a device rejects both until upstream can write a TLV float), and stores already hold the typed bit pattern.
- **Rejecting fractional numbers in `encode_json_unmodeled`:** migration and the live path would treat one JSON number differently, and a value written to a `VirtualFabricNetwork` node could not be read back.
- **Item G, keeping the shortest `f32` form and recording it in ADR-0002:** a deviation from python-matter-server's stored and served digits that no client relies on, and a modeled and an unmodeled `single` of one value would be served differently.

### Coordination With Ticket 19

Live values already decode through the same registry functions: the AttributeCache bridge (`handler.rs:2199`), `read_attribute` (`handler.rs:4715`), and the overlay (`handler.rs:3076`). Decisions 1 to 3 therefore cover them unchanged. When ticket 19 adds its TLV reader, it should turn a device `0x0A` or `0x0B` element into the schema-less float marker through `codec::float`, the only constructor; the registry then serves it correctly with or without a schema. Ticket 19's option 1 (the poller decodes through the registry) removes `tlv_value_to_tag_json`'s own integer output. Ticket 19's file is not edited here; the Chief of Staff may copy this note there.

### Upstream Items

- **No float in `TlvValue`.** Upstream `TlvValue` has no float variant, and `encode_tlv` and `decode_tlv` cover only the canonical subset (`matter-rs@d7d3ae3`, `crates/rs-matter-controller/src/rs_matter.rs:385-408`). This is already on the wiki's Upstream Coordination page through ticket 19 (its option 3). Until upstream can carry a float:
  - a `Float32` or `Float64` value in `write_attribute` or `device_command` reaches a device as an unsigned integer (modeled) or as the marker (unmodeled), and a CHIP SDK device rejects both, because `TLVReader::Get(float &)` expects element type `0x0A` or `0x0B`;
  - a device-encoded float fails `decode_tlv` (ticket 19).
- **Fallback value for absent attributes.** `resolve_live_attr_tlv`'s fallback `OwnedTlv::from_u64(0)` (`src/clusters.rs:537`, ticket 31 Notes) now also answers a wildcard `read_attribute` of a Concentration Measurement cluster for each modeled attribute the node lacks, served as `0.0`, as for every other modeled cluster.

### Needs From Other Agents

- **A35** (`crates/rs-matter-ws-client/tests/repo_guardrails.rs`, append only): one appended guardrail block after A35's own appends land, in an order the Chief of Staff sets. If the Chief of Staff prefers no shared file, the block goes into a new `crates/rs-matter-ws-controller/tests/float_convention_guardrail.rs`.
- **A36** (`crates/matter-rs-server/tests/support/mod.rs`): used read-only by the new test file.
- Beyond this agent's row of the wave plan: the marker check in `decode_tlv_with_type`, the `Number` arm of `encode_json_unmodeled`, and the new `codec/float.rs`; no other agent's row lists them.

### Proposed Doc Text

For the docs pass after the wave; nothing below is applied by this ticket. Link targets inside the quoted text are written relative to this ticket, so the repository link check passes here; rebase them to the target file when applying (from `docs/adr/`, `29-...md` becomes `../../.scratch/matter-rs-server/issues/29-...md`, and `../../../docs/adr/0002-...md` becomes `0002-...md`).

**[ADR-0002](../../../docs/adr/0002-websocket-session-multiplexing-adaptive-backpressure-and-cluster-codec-registry.md), Architectural Guardrail 4, scalar and special type rules.** After the octet string bullet (line 37), add:

> - `single` and `double` values are served as the shortest decimal of their `f64` value, a `single` widened to `f64` first, so a `single` of `415.3` is served as `415.29998779296875`, as python-matter-server serves it; a non-finite value is served as `null`. The 2026-11-10 float amendment at the end of this ADR defines how a float travels in upstream `TlvValue`.

Replace the unmodeled bullet (line 39) with:

> - Unmodeled or unknown clusters/attributes encode octet strings as base64, map lists recursively, preserve TLV structs as tag-keyed JSON objects, and serve a float carried without a schema (the schema-less float marker) as a JSON number.

In the clarification (line 41), replace "It models a named subset of 40 standard clusters" with "It models a named subset of 50 standard clusters (the ten Concentration Measurement clusters joined on 2026-11-10 with [ticket 29](29-unmodeled-float-attributes-served-as-bit-patterns.md))".

Append a new amendment at the end of ADR-0002:

> ## Amendment (2026-11-10): Floats Travel With python-matter-server's Digits
>
> On 2026-11-10 we decided how `/ws` serves `single` and `double` values and how a float travels in upstream `TlvValue`, which has no float variant ([ticket 29](29-unmodeled-float-attributes-served-as-bit-patterns.md), which absorbed item G of [ticket 31](31-legacy-migration-fidelity-gaps.md), on the evidence of [research 04](../research/04-python-matter-server-legacy-data-formats.md) section 3.4 and findings F1 and F12), refining Architectural Guardrail 4's scalar and special type rules. Until then, the registry served a modeled `single` in its shortest `f32` form (`415.3`), and a `single` or `double` that first-start migration cached for an attribute the registry does not model reached `/ws` as the integer bit pattern of an `f32` (`1137682022`). The wire `schema_version` stays 14, and everything else in this ADR stands.
>
> - **Decision**:
>   - Every float on `/ws` is the shortest decimal of its `f64` value, and a `single` is widened to `f64` first, in tag-based and name-based mode, for migrated and live values. A non-finite value is served as `null`.
>   - The registry models the ten Concentration Measurement clusters (CarbonMonoxide `0x040C`, CarbonDioxide `0x040D`, NitrogenDioxide `0x0413`, Ozone `0x0415`, PM2.5 `0x042A`, Formaldehyde `0x042B`, PM1 `0x042C`, PM10 `0x042D`, TotalVolatileOrganicCompounds `0x042E`, and Radon `0x042F`) as CHIP SDK `v1.4.2.0` defines them: `MeasuredValue`, `MinMeasuredValue`, `MaxMeasuredValue`, `PeakMeasuredValue`, and `AverageMeasuredValue` as nullable `single`, the two windows as `elapsed-s`, `Uncertainty` as `single`, and `MeasurementUnit`, `MeasurementMedium`, and `LevelValue` as `enum8`.
>   - A float in a field the registry types `Float32` or `Float64` travels in `TlvValue` as the unsigned bit pattern of that width, as before, and only that schema reads it back. A float without a schema (a JSON number that is neither `u64` nor `i64`, met by the schema-less conversion of migration or by `encode_json_unmodeled`) travels as the schema-less float marker: a TLV list holding one unsigned integer with context tag `0x0B`, the IEEE 754 bits of the `f64`. The registry serves the marker as that number under any schema, so a float without a schema is never served as an integer. Matter attribute data never holds a list member with a context tag, so the marker cannot collide with a device value.
>   - Only `crates/rs-matter-ws-controller/src/codec/float.rs` converts floats to or from `TlvValue`, which the guardrail `float_bit_patterns_only_in_codec_float_module` enforces.
> - **Rationale**: python-matter-server stores and serves the CHIP SDK's TLV decode, in which a `single` becomes the Python `float` of its `f64` widening, and orjson writes the shortest digits of that `f64`; matterjs-server's `Converters.ts` (`matter-js/matterjs-server@810e1fb`) applies no float rounding either. The shortest `f32` form was a deviation that no client relies on, and it would have served a modeled and an unmodeled `single` of one value with different digits. Modeling the Concentration Measurement clusters fixes air-quality sensors, the common case, without a new convention, and also corrects stores migrated before this amendment, because their cached bit patterns are the registry's `Float32` encoding. Rejected: keeping the shortest `f32` form; caching the JSON text behind the overlay's `serde_json::from_slice` fallback (JSON text can be valid Matter TLV); caching real TLV float elements (upstream `decode_tlv` rejects them, so every reader would need a new TLV reader and writer, the scope of ticket 19); a struct-shaped or UTF-8 marker (both are valid device data); reading integers as float bits (valid integers would change); and moving the typed encoding to the marker (it changes what devices receive without making it acceptable to them).
> - **Enforcement**: `crates/matter-rs-server/tests/legacy_float_migration_e2e.rs` migrates a node file written the way python-matter-server writes it, on a scratch copy of `fixtures/compat/golden-storage/storage/`, through `MatterServer` + `MatterWsClient` + `VirtualFabricNetwork`. It pins through `start_listening` and `read_attribute` the CarbonDioxide floats, an unmodeled vendor `single` and `double`, and fractions inside an unmodeled struct and list, each served with the stored digits; integers above 2^53, negative integers, and `null` served as before; the cached TLV of a modeled `single` (`07 66 a6 cf 43 00 00 00 00`) and of the marker for `0.1` (`17 27 0b 9a 99 99 99 99 99 b9 3f 18`); the migrated Eve `1.2345000505447388` and live AttributeCache reports served with python-matter-server's digits in `attribute_updated` and `read_attribute`; and a fractional `write_attribute` to an unmodeled attribute read back as written. Every expected value is a literal checked with Python `struct`. The guardrail `float_bit_patterns_only_in_codec_float_module` in `crates/rs-matter-ws-client/tests/repo_guardrails.rs` rejects `.to_bits()`, `f32::from_bits`, and `f64::from_bits` in production sources outside `codec/float.rs`, with `bite_` tests.
> - **Consequences**: A modeled `single` without an exact short decimal, such as an Eve energy reading, gains digits on `/ws` (`229.7` becomes `229.6999969482422`), which the release notes must say; the value is unchanged. Unmodeled vendor floats migrated before this amendment stay cached as `f32` bit patterns and are served as integers until the device reports the attribute again, because nothing tells them from integers (a `double` was also cut to `f32`). A fractional `write_attribute` to an unmodeled attribute now sends the marker instead of an integer bit pattern; a device rejects it, as it rejects the bit pattern of a modeled float, until upstream `TlvValue` can carry a float. A wildcard `read_attribute` of a Concentration Measurement cluster lists every modeled attribute, as for every other modeled cluster. The marker is a persisted format in `controller.redb`, so a future change of it needs a migration.

**[ADR-0003](../../../docs/adr/0003-config-storage-legacy-python-migration-and-startup-artifact-ingestion.md), 2026-11-10 migration amendment.** Replace the third Decision bullet (line 41) with:

> - Attributes the registry does not model keep the schema-less conversion, which keeps strings as UTF-8, turns `"hex:<hex>"` into bytes and BigInt markers into integers, carries a number that is neither `u64` nor `i64` as the schema-less float marker of [ADR-0002](../../../docs/adr/0002-websocket-session-multiplexing-adaptive-backpressure-and-cluster-codec-registry.md) (never as an `f32` bit pattern, [ticket 29](29-unmodeled-float-attributes-served-as-bit-patterns.md)), and never rejects a value.

Append to its Consequences (line 45):

> Before ticket 29, the schema-less conversion cached a float as the bit pattern of an `f32`, so an unmodeled vendor float migrated earlier is served as an integer until the device reports the attribute again, while a Concentration Measurement value migrated earlier is served correctly, because the registry now reads its bit pattern as `Float32`.

**[spec.md](../spec.md), Cluster Codec Registry scalar and special type rules.** Replace line 181 with:

> - Unmodeled / unknown clusters or attributes convert octet strings to base64, map lists recursively, preserve TLV structs as tag-keyed JSON objects, and serve a float carried without a schema as a JSON number.
> - `single` and `double` values are served as the shortest decimal of their `f64` value, a `single` widened to `f64` first (`415.29998779296875` for a `single` of `415.3`), as python-matter-server serves them; see the 2026-11-10 float amendment of ADR-0002 and ticket 29.

After the erratum at line 184, add:

> - **Erratum (2026-11-10, ticket 29):** the ten Concentration Measurement clusters (`0x040C`, `0x040D`, `0x0413`, `0x0415`, and `0x042A` to `0x042F`) joined the catalog, so `standard_cluster_schemas()` models 50 standard clusters.

**[CODING_STANDARDS.md](../../../CODING_STANDARDS.md).** In Section 3, after the "Strict Crate Layering" bullet, add:

> - **Floats in Upstream `TlvValue` (`ADR-0002`)**: only `crates/rs-matter-ws-controller/src/codec/float.rs` converts a float to or from `TlvValue`: the registry's typed `Float32` and `Float64` bit patterns, and the schema-less float marker for every float without a schema. Never build a `TlvValue` from `f32::to_bits` or `f64::to_bits` anywhere else.

In Section 5 (ticket 35's this wave), add "zero float bit-pattern conversions (`.to_bits()`, `f32::from_bits`, `f64::from_bits`) outside `codec/float.rs`" to the list of what `tests/repo_guardrails.rs` enforces.

On 2026-11-10, agent A29 finished Phase B as triaged, with the Chief of Staff's approval of the extra `codec.rs` regions, the new `codec/float.rs`, and the guardrail block at the tail of `repo_guardrails.rs`. Status: `closed`.

**Files changed.**

- `crates/rs-matter-ws-controller/src/codec/float.rs` (new, private module `codec::float`): the only float bit conversions in production code.
  - `json_number_to_tlv_value`, `pub(crate)`, is the only constructor of the schema-less float marker: `u64` stays `Unsigned`, `i64` stays `Signed`, and any other finite number becomes the marker.
  - `schema_less_float` reads the marker.
  - `typed_float_to_tlv_value` and `typed_float_from_tlv_value` handle the registry's `Float32` and `Float64` bit patterns, with unchanged bytes and unchanged decode rules.
  - `float_to_json` is the one serializer: the shortest `f64` digits, a `single` widened first, `null` when not finite.
  - The five old helpers moved here.
- `crates/rs-matter-ws-controller/src/codec.rs`:
  - the `float` module declaration;
  - the marker check after the `Null` check in `decode_tlv_with_type`, and its `Float32` and `Float64` arms;
  - `decode_tlv_unmodeled`;
  - the `Float32` and `Float64` arms of `encode_json_with_type`;
  - the doc comment and `Number` arm of `encode_json_unmodeled`;
  - `standard_cluster_schemas` plus the new `CONCENTRATION_MEASUREMENT_CLUSTERS` table and `concentration_measurement_cluster_schema`, so 50 standard clusters are now modeled.
- `crates/rs-matter-ws-controller/src/legacy.rs`: only the doc comment of `convert_tag_based_json_to_owned_tlv`, plus the doc comment and `Number` arm of `json_value_to_tlv_value`, which now calls `crate::codec::json_number_to_tlv_value`. Hand-formatted; `rustfmt --check` passes.
- `crates/matter-rs-server/tests/legacy_float_migration_e2e.rs` (new): the three tests of the Acceptance criteria, using `tests/support/mod.rs`. Every literal is derived with Python `struct` in a comment.
- `crates/rs-matter-ws-client/tests/repo_guardrails.rs`, appended at the tail:
  - the pure checker `float_bit_pattern_violations`;
  - the live test `float_bit_patterns_only_in_codec_float_module`;
  - `bite_float_bit_pattern_guardrail_names_file_line_token_and_codec_float_module`;
  - `bite_float_bit_pattern_guardrail_accepts_codec_float_module_and_comment_lines`.
- No existing test function, no file under `fixtures/` (`sha256sum -c` passes, no diff against `794b968`), and nothing in `/home/gp/Projects/matter-rs` changed. No committed fixture pins a value this change alters.

**Observable effect of the `encode_json_unmodeled` change** (minimal: its float branch now calls `json_number_to_tlv_value`):

- A JSON number with a fraction or an exponent that has no schema now goes out as the schema-less float marker (`17 27 0b <f64 bits> 18`) instead of the bits of an `f32` in an unsigned integer. Such a number reaches this branch when it is the `value` of `write_attribute` to an unmodeled attribute, sits under a struct tag the registry does not list, or is the payload of a command without request fields.
- On the `VirtualFabricNetwork`, the value now reads back as written: `0.1` instead of `1036831949`.
- A real device rejects the marker, as it already rejects a modeled float's bit pattern, until upstream `TlvValue` can carry a float. Before this change, a device would have accepted the bit pattern as a wrong integer for an integer attribute.
- Integers, strings, and every other JSON type encode as before.

**Test first** (before any production change), in an isolated copy: `git archive 794b968` with the new test file, the guardrail block, and `tests/support/mod.rs` added, next to `git archive` of `matter-rs@d7d3ae3` (pinned), with a private target dir. All three end-to-end tests failed, and the live guardrail failed:

```text
test fractional_number_written_to_an_unmodeled_attribute_reads_back_as_written ... FAILED
  left: Some(Number(1036831949))
 right: Some(Number(0.1))
test modeled_float32_values_are_served_with_python_matter_server_digits_when_migrated_and_live ... FAILED
start_listening node 5 `1/319486977/319422475`: served Some(Number(1.2345)), expected 1.2345000505447388
read_attribute node 5 `1/319486977/319422475`: served Some(Number(1.2345)), expected 1.2345000505447388
attribute_updated node 5 `1/319486977/319422472`: served Some(Number(229.7)), expected 229.6999969482422
read_attribute node 5 `1/319486977/319422472`: served Some(Number(229.7)), expected 229.6999969482422
attribute_updated node 6 `1/1037/0`: served Some(Number(1137682022)), expected 415.29998779296875
read_attribute node 6 `1/1037/0`: served Some(Number(1137682022)), expected 415.29998779296875
test legacy_data_store_migration_serves_float_attributes_as_stored ... FAILED
start_listening node 6 `1/1037/0`: served Some(Number(1137682022)), expected 415.29998779296875
start_listening node 6 `1/1037/1`: served Some(Number(0)), expected 0.0
start_listening node 6 `1/1037/2`: served Some(Number(1167867904)), expected 5000.0
start_listening node 5 `1/4294048768/9`: served Some(Number(1036831949)), expected 0.1
start_listening node 5 `1/4294048768/10`: served Some(Number(1130738483)), expected 229.6999969482422
start_listening node 5 `1/4294048768/11`: served Some(Object {"0": Number(1069547520), "1": Array [Number(1048576000), Number(7)]}), expected {"0":1.5,"1":[0.25,7]}
start_listening node 5 `1/4294048768/12`: served Some(Array [Number(1056964608), Number(2)]), expected [0.5,2]
(the same seven paths failed in read_attribute)
cached TLV of node 5 `1/4294048768/9`: Some([07, cd, cc, cc, 3d, 00, 00, 00, 00]), expected [17, 27, 0b, 9a, 99, 99, 99, 99, 99, b9, 3f, 18]
test result: FAILED. 0 passed; 3 failed
test float_bit_patterns_only_in_codec_float_module ... FAILED
crates/rs-matter-ws-controller/src/codec.rs:1405: `f32::from_bits` converts a float to or from its bits outside `crates/rs-matter-ws-controller/src/codec/float.rs`; ...
(also codec.rs:1426, 1673, 1683, 1837, 2090, 2100 and legacy.rs:2524, the eight sites triage predicted)
test bite_float_bit_pattern_guardrail_names_file_line_token_and_codec_float_module ... ok
test bite_float_bit_pattern_guardrail_accepts_codec_float_module_and_comment_lines ... ok
```

**Pinned results**, against `matter-rs@d7d3ae3` (pinned). I ran the Chief of Staff's recipe at 18:35 to 18:39: an `rsync` copy of the live tree at `target/pin/matter-rs-server-a29`, including other agents' in-flight edits, built with `CARGO_TARGET_DIR=target/pin/target`; the copy was removed afterwards.

- `cargo clippy --locked --offline -p rs-matter-ws-controller -p matter-rs-server -p rs-matter-ws-client --all-targets -- -D warnings`: no warnings.
- `matter-rs-server`, all passed:
  - `legacy_float_migration_e2e`: 3 passed;
  - `compat_golden_storage_e2e`: 2 passed, 1 ignored (the generator);
  - `legacy_octet_string_migration_e2e`: 2 passed;
  - `epoch_wire_parity_e2e`: 3 passed;
  - `compat_wire_e2e`: 5 passed;
  - `e2e_matter_server`: 12 passed;
  - `compat_golden_storage_credential_readiness_e2e`: 4 passed.
- `rs-matter-ws-controller`, all passed:
  - `--lib`: 2 passed;
  - `codec_and_custom_clusters`: 12 passed;
  - `compat_wire_formats`: 9 passed, 1 ignored;
  - `config_legacy_and_loaders`: 7 passed;
  - `services_thread_testnodes_and_camera`: 16 passed;
  - `ws_session_and_controller_handler`: 10 passed;
  - `compat_persisted_formats`: 7 passed.
- `rs-matter-ws-client` `repo_guardrails`: 20 passed and 1 failed.
  - Passed: the three float guardrail tests, `zero_em_or_en_dashes_across_repository`, `zero_panic_macros_unwrap_expect_or_unsafe_in_production_sources`, and `zero_forbidden_glossary_synonyms_in_production_identifiers`.
  - Failed: `schedule_1_markdown_relative_links_resolve_across_repository`, only on `.scratch/matter-rs-server/issues/30-migrated-nodes-reported-available-at-startup.md:171`. That is ticket 30's file: an ADR-relative link in its proposed doc text, which I did not edit. Ticket 29 has no violation.
- `rustfmt --edition 2024 --check` passes on `codec.rs`, `codec/float.rs`, `legacy.rs`, the new test file, and `repo_guardrails.rs`.
- No test was run in the live tree.

**Deviations.**

- **Test-first copy.** The test-first run used my own archive copy (under `target/agent-29/`), not the pin recipe, because upstream's working tree was mid-wave and the recipe came later. It ran pinned to `matter-rs@d7d3ae3` through `git archive` and changed nothing upstream. I moved that copy to `/home/gp/Projects/matter-rs-server-a29/`, the sibling path that rule 5 allows, because the deep path exceeded the Unix socket path limit (`SUN_LEN`) in two `e2e_matter_server` tests. Both the copy and its target dir are removed.
- **Rebuild inside the pinned copy.** I touched the copied `crates/**/*.rs` before building, to force a rebuild there. Cargo names workspace artifacts independently of the workspace path and does not rebuild when `CARGO_MANIFEST_DIR` changes, so an rsync'd copy can reuse test binaries that another copy compiled. Those binaries keep the other copy's path baked into `env!("CARGO_MANIFEST_DIR")`: tests that read the repository (guardrails, `tests/support`) would then read the other copy, or fail with `NotFound` once it is deleted. I observed this when I moved my sandbox. This hazard applies to every run that shares `target/pin/target`.

**Open items for the Chief of Staff.**

- The docs pass should apply Proposed Doc Text above: ADR-0002, ADR-0003, `spec.md`, and `CODING_STANDARDS.md` Sections 3 and 5.
- The ticket 19 coordination note above may be copied there.
- Ticket 30's link-check failure belongs to its owner.

On 2026-11-10, agent A29 remediated the Spec review finding (low): `decode_matter_tlv_any` in `legacy.rs`, the `chip.json` TLV reader, still turned Matter TLV float elements `0x0A` and `0x0B` into `TlvValue::Unsigned` holding their bits, built with `u32::from_le_bytes` and `u64::from_le_bytes`. That is float logic outside `codec/float.rs`, which `CODING_STANDARDS.md` Section 3 forbids, and the token-based guardrail could not see it. Status stays `closed`.

**Files changed.**

- `crates/rs-matter-ws-controller/src/codec/float.rs`:
  - new `tlv_float_element_to_tlv_value` (`pub(crate)`, line 57), the one named function for a TLV float element's little-endian value. Four bytes are a single, widened to `f64`; eight bytes are a double; it returns the schema-less float marker, and `None` for any other length;
  - `json_number_to_tlv_value` now shares the private `schema_less_float_to_tlv_value` with it;
  - the module doc names both paths.
- `crates/rs-matter-ws-controller/src/codec.rs`: the `pub(crate) use` line (line 26) also re-exports the new function.
- `crates/rs-matter-ws-controller/src/legacy.rs`, hand-formatted, with `rustfmt --check` passing:
  - the doc comment of `decode_matter_tlv_any` (line 692);
  - the `0x0A` and `0x0B` arms of `decode_any_tlv_element`, which now call `crate::codec::tlv_float_element_to_tlv_value` (lines 824 and 832) and keep their `EOF reading f32` and `EOF reading f64` errors.
- `crates/matter-rs-server/tests/legacy_float_migration_e2e.rs`: two imports and the new test `chip_json_tlv_reader_carries_float_elements_as_the_schema_less_float_marker`.
  - It decodes an anonymous single `42.5`, a double `0.1`, and a struct holding a single `415.3` next to an unsigned `7`.
  - It asserts the markers, with the `f64` bits derived by Python `struct` in comments, and that the registry serves `42.5`, `0.1`, and `{"1": 415.29998779296875, "2": 7}`.

**Behavior: changed to the marker, and why.**

- Section 3 allows the bit pattern only for fields the registry types `Float32` or `Float64`. This reader has no schema, so its floats must be the schema-less marker; an `Unsigned` bit pattern is the very ambiguity this ticket removes. It is also the convention that the ticket 19 note above asks a full TLV reader to follow, and this is the repository's only one.
- No `chip.json` value as the CHIP SDK writes it holds a float element. `g/fidx`, `g/lkgt`, `g/sri`, the session resumption entries, `f/<idx>/m`, `f/<idx>/k/<n>`, and the certificates hold integers, booleans, strings, octets, structs, and arrays. Real files therefore parse exactly as before; `config_legacy_and_loaders` and `compat_golden_storage_e2e` pass unchanged.
- Only a hypothetical float changes:
  - a parser that expects an integer no longer reads the float's bits as one; it skips the value, as it skips any other unexpected type;
  - a bare float as the whole `g/sri` value would read as an empty index instead of failing;
  - a non-finite float is kept, and `/ws` would serve it as `null`.

**Test first**, pinned:

```text
test chip_json_tlv_reader_carries_float_elements_as_the_schema_less_float_marker ... FAILED
assertion `left == right` failed: decode_matter_tlv_any([0a, 00, 00, 2a, 42])
  left: Unsigned(1110048768)
 right: List([(Some(11), Unsigned(4631178160564600832))])
```

**Guardrail: not extended, because it is not cheap.**

- The finding's code built floats with integer constructors (`u32::from_le_bytes`), which a token scan cannot tell from integer decoding.
- Adding `f32::from_le_bytes` and `f64::from_le_bytes` as tokens would flag `services.rs:330` and `:340`. That is `tlv_bytes_to_tag_json`, ticket 19's reader from device bytes to JSON, which builds no `TlvValue` and is outside both Section 3 and this ticket.
- The new test pins the behavior instead.

**Pinned results**, against upstream `matter-rs@d7d3ae3` (`d7d3ae303dba889a0a9ab6aba93170f3f9fb2ff1`, a pinned clone, clean and detached).

- Command: `scripts/run-with-pinned-upstream.sh --upstream d7d3ae3 --name a29-fix ...`, run on a copy of the working tree on `matter-rs-server@794b968` (43 changed paths, including other agents' in-flight edits). The copy and its target dir were deleted afterwards.
- The test-first run, before the fix, failed as shown above.
- After the fix:
  - `cargo clippy --locked --offline -p rs-matter-ws-controller -p matter-rs-server -p rs-matter-ws-client --all-targets -- -D warnings`: clean;
  - `config_legacy_and_loaders`: 7 passed;
  - `codec_and_custom_clusters`: 12 passed;
  - `legacy_float_migration_e2e`: 4 passed;
  - `compat_golden_storage_e2e`: 2 passed, 1 ignored (the generator);
  - `repo_guardrails`: 25 passed, including `float_bit_patterns_only_in_codec_float_module` and `schedule_1_markdown_relative_links_resolve_across_repository`.
- No test ran against the live upstream checkout.
