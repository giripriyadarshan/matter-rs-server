# Unify the Two Schema-Less JSON-to-TLV Conversions Behind One Codec Function

Status: needs-triage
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

Set at triage from the chosen fix. Candidates, at `36c6997`:

- `crates/rs-matter-ws-controller/src/codec.rs`: `encode_json_unmodeled` with its doc comment (lines 1789-1854), and the new function with its mode type
- `crates/rs-matter-ws-controller/src/legacy.rs`: `json_value_to_tlv_value` with its doc comment (lines 2565-2613), or only its two calls (lines 2507 and 2534)
- `crates/rs-matter-ws-controller/src/lib.rs`: the re-export at line 51, only if triage approves an API change
- `crates/matter-rs-server/tests/schema_less_conversion_e2e.rs` (new), using `crates/matter-rs-server/tests/support/mod.rs` read-only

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
