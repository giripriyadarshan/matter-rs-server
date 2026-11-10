# Serve Migrated Float Attributes That the Cluster Codec Registry Does Not Model as Numbers, Not Bit Patterns

Status: needs-triage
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

Set at triage from the chosen fix. Candidates:

- `crates/rs-matter-ws-controller/src/legacy.rs`: only `json_value_to_tlv_value` and `convert_tag_based_json_to_owned_tlv`
- `crates/rs-matter-ws-controller/src/codec.rs`: only new standard cluster schemas or the unmodeled decode path
- `crates/matter-rs-server/tests/legacy_float_migration_e2e.rs` (new)

## Acceptance criteria

- [ ] **Floats served as stored.** A new end-to-end test migrates a node file that holds `1/1037/0` `415.29998779296875`, `1/1037/1` `0.0`, a `single` value in an unmodeled vendor cluster, and a `double` `0.1` in an unmodeled vendor cluster. It uses `MatterServer` + `MatterWsClient` + `VirtualFabricNetwork` on a scratch copy and never edits the committed set. It asserts that `start_listening` and `read_attribute` serve numbers equal to the stored values; a comment derives each literal with Python.
- [ ] **No fraction served as an integer.** No migrated JSON number with a fractional part is served as an integer.
- [ ] **Unchanged results.** Integers above 2^53, negative integers, `null`, and a NaN stored as `null` keep today's results.
- [ ] **Test first.** The test is written first and fails before the fix (paste the failure into Comments).
- [ ] **No regression.** `compat_golden_storage_e2e`, `legacy_octet_string_migration_e2e`, `codec_and_custom_clusters`, and `compat_wire_formats` pass, and nothing under `fixtures/` changes. No file in `/home/gp/Projects/matter-rs` changes.

## Verification

```sh
cargo test -p matter-rs-server --test legacy_float_migration_e2e --test compat_golden_storage_e2e --test legacy_octet_string_migration_e2e
cargo test -p rs-matter-ws-controller --test codec_and_custom_clusters --test compat_wire_formats --test config_legacy_and_loaders
(cd fixtures/compat/golden-storage && sha256sum -c SHA256SUMS)
cargo clippy -p rs-matter-ws-controller -p matter-rs-server --all-targets -- -D warnings
```

## Notes

- **Severity.** Medium: the wrong values affect a subset of clusters and last until the device reports again.
- **Fixture.** [Ticket 32](32-real-format-python-matter-server-fixture-set.md)'s real-format set holds these inputs and lists them as pending until this ticket closes.
- **Same family, different finding.** The shortest-`f32` form of modeled floats is [ticket 31](31-legacy-migration-fidelity-gaps.md) item G.

## Comments
