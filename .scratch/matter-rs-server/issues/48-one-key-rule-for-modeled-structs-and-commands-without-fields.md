# Apply One Key Rule to Modeled Structs and to the Payloads of Commands Without Request Fields, as matterjs-server Does

Status: needs-triage
Type: task
Blocked by: none

Follow [Parallel Work in One Shared Working Tree](../../../docs/agents/parallel-work.md).

## What to build

Found on 2026-11-11 in two comments of [ticket 40](40-unify-schema-less-json-to-tlv-conversions.md): the follow-up draft of its remediation comment ("Finding 3: Follow-Up Ticket Draft, Not Changed Here"), written for a finding of the Chief of Staff's review, and agent A40's first open question in its Phase B closing comment ("Open Questions", item 1). Filed on 2026-11-11 by the Chief of Staff's ticket writer TW1, merging both under the Chief of Staff's direction: one key rule, matching matterjs-server. Line numbers are at `matter-rs-server@5c7d5a2`, with upstream pin `matter-rs@438b937`. The references were read with `gh api` on 2026-11-11: matterjs-server at `matter-js/matterjs-server@0bd06f2`, which depends on matter.js `0.18.0` (`"@matter/main": "0.18.0"`, `packages/ws-controller/package.json:45`; tag `v0.18.0`, `matter-js/matter.js@7e1f5d7`), and python-matter-server 8.1.2 at `home-assistant-libs/python-matter-server@8dd49d5`.

**One rule for values without a schema.** Since ticket 40, a JSON object without a schema follows one key rule: a key names a context tag only when it is the tag's decimal text, `"0"` to `"255"` (`context_tag_of_key`, `crates/rs-matter-ws-controller/src/codec.rs:1904-1908`), as the Chief of Staff's answer to ticket 40's question 1 decided, and `SchemaLessMode::Strict` rejects any other key with `CodecError::InvalidStructKey` (lines 232-237 and 1870-1875), so `write_attribute`, `device_command`, and `batched_device_commands` answer `InvalidArguments` (`8`).

**Two other rules in the same Cluster Codec Registry:**

1. **Modeled structs.** `encode_json_struct_fields` (`codec.rs:1721-1795`) encodes a struct that the registry models: a `write_attribute` value (`encode_attribute_json_to_tlv`, lines 822-835, through `encode_json_with_type`, lines 1715-1717) and the request fields of a command with fields (`encode_command_json_to_tlv`, lines 886-895). It matches each listed field by its tag's decimal text, then by its Matter name, wire name, property name, or canonical key (lines 1736-1752), and then reads every other key with `u8::from_str` (lines 1781-1791):
   - `"01"` and `"+1"` name tag 1. Under an unlisted tag 1, the member is sent without a schema, and with `"1"` beside it the keys are read in byte order, so `{"1": 5, "01": 6}` sends `6`. Under a listed optional tag 1 that no other key gave, the member is sent without the field's type, so a base64 octet string goes out as a UTF-8 string. A listed tag 1 that the schema loop filled, from another key or with `null` for a missing nullable field, keeps that value, and `"01"` is dropped silently; a missing mandatory field fails with `CodecError::MissingRequiredField` although `"01"` carries it.
   - An unlisted tag such as `"5"` is sent as an extra member through `encode_json_unmodeled` (line 1789), one of the routes of the schema-less float marker that the float amendment of [ADR-0002](../../../docs/adr/0002-websocket-session-multiplexing-adaptive-backpressure-and-cluster-codec-registry.md) names (line 84).
   - `"256"`, `"-1"`, and a name such as `"a"` that matches no field are dropped silently.
2. **Commands without request fields.** `encode_command_json_to_tlv` (lines 873-883) sends no fields for an absent payload (which `cmd_device_command` reads as `{}`, `crates/rs-matter-ws-controller/src/handler.rs:5273-5276`), for `null`, and for `{}`, and converts any other payload whole with `encode_json_unmodeled` (line 879). So `{"0": 1}` is sent as a struct with member 0, `{"a": 1}` answers `InvalidArguments` (ticket 40), and a payload that is not an object, such as `5` or `[]`, becomes the command fields as a bare TLV integer or list, where Matter expects a structure.

**What matterjs-server does**, with matter.js `0.18.0`:

- **Struct values of `write_attribute`.** `convertWebSocketTagBasedToMatter` reads a key of digits (`/^\d+$/`) as a tag with `parseInt`, so `"01"` names tag 1, and any other key as a wire field name (`packages/ws-controller/src/server/Converters.ts:160-162`). It keeps a key that names no member as it is (lines 169-172).
- **Command request fields.** `convertCommandDataToMatter` matches a key only by its camelized property name, so `"0"` names no field there, and keeps other keys the same way (`Converters.ts:198-219`).
- **Encoding.** matter.js encodes and validates a struct only from its schema's fields (`packages/types/src/tlv/TlvObject.ts:150-154` and `250-259`). A kept key that names no member is dropped silently, and a mandatory field that only such a key carries fails validation with `ValidationMandatoryFieldMissingError` (line 258, a `ValidationError`, `packages/types/src/common/ValidationError.ts:45`), which matterjs-server answers on invoke with `InvalidArguments`, "Invalid command fields: ..." (`invokeRequestOf`, `packages/ws-controller/src/controller/ControllerCommandHandler.ts:273-282`).
- **Commands without request fields.** `#commandRequestOf` turns an empty object into no fields, converts any other object with `convertCommandDataToMatter`, and passes every other value on as it is (`ControllerCommandHandler.ts:1852-1858`; matter.js `isObject` is false for `null` and arrays, `packages/general/src/util/Type.ts:138-145`). matter.js gives such a command the request schema `TlvNoArguments` (`packages/types/src/tlv/TlvOfModel.ts:258-261`), a `VoidSchema` whose `validate` throws for anything but `undefined` (`packages/types/src/tlv/TlvVoid.ts:28-30`), and `Invoke` validates before it encodes (`packages/protocol/src/action/request/Invoke.ts:249-251`). So `{"0": 1}`, `{"a": 1}`, `5`, `[]`, and, by reading the code, `null` answer `InvalidArguments`; ticket 40's closing comment ("Evidence for Question 2") traced the same chain for `{"a": 1}`.

python-matter-server, for comparison, maps a key that `str.isnumeric()` accepts through `GetFieldByTag(int(key))` (`matter_server/common/helpers/util.py:97-102` and `134-137`) and builds a command with `dataclass_from_dict(command_cls, payload, allow_sdk_types=True)` (`matter_server/server/device_controller.py:704`), which reads only the dataclass's fields, by name (`util.py:269-302`). It ignores every other key, so it sends OnOff `On` with `{"0": 1}` without fields.

**Callers that cache instead of send.** The same struct encoder builds cached values: first-start migration converts every modeled attribute of a node file with `encode_attribute_json_to_tlv` (`crates/rs-matter-ws-controller/src/legacy.rs:2838-2840`, and per list element at line 2917), and `remove_matter_fabric` rewrites the cached `0/62/1` with it (`handler.rs:4910-4941`). The registry serves a modeled struct's unlisted tag under its decimal text (`codec.rs:1494-1496`), so a member that a device reported and python-matter-server stored is served today. Dropping unlisted tags in these callers would lose it, which the 2026-11-11 schema-less amendment of [ADR-0003](../../../docs/adr/0003-config-storage-legacy-python-migration-and-startup-artifact-ingestion.md) rules out for migration (lines 140-141: migration "never rejects a value", and dropping values "would lose data").

**The direction (Chief of Staff, 2026-11-11):** one key rule for modeled structs and for the payloads of commands without request fields, matching matterjs-server. For what the Matter Server sends, matterjs-server's results are:

- a modeled struct sends only the fields that its schema lists; no other key, an unlisted tag included, reaches the device;
- a command without request fields takes an absent payload or `{}`, and answers `InvalidArguments` for anything else, `{"0": 1}` included.

Migration and cache rewrites send nothing; that they keep unlisted tags follows from ADR-0003 (above), and triage confirms it.

Decisions for triage, each with its evidence in Comments:

1. **Which keys name a tag:** `context_tag_of_key`, the codec's rule since ticket 40 (`"01"` names nothing), or matterjs-server's digits (`"01"` names tag 1). `"+1"` names nothing in either.
2. **A key that names nothing in a modeled struct:** dropped, as matterjs-server drops it, with a log line so that the drop is not silent (the never-silent rules of [Pit-of-Success Coding Standards](../../wiki/pit-of-success-standards.md) Section 9), or rejected with `CodecError::InvalidStructKey`, as `Strict` rejects it in a value without a schema. Rejection departs from both references and can fail writes that clients send today; dropping gives one key two outcomes, by whether the registry models the value.
3. **Tag keys in command request fields:** matterjs-server matches command fields by name only, so Identify `Identify` with `{"0": 5}` fails there with a missing mandatory field, while this server matches the tag (lines 1742-1744). Keep it, and document it in ADR-0002, or match by name only.
4. **Two keys for one field,** such as `{"1": 5, "01": 6}` or a tag and a name: today the tag key wins for a listed field (lines 1742-1752) and the other key goes silently, and for an unlisted tag the first key in byte order wins (above); in matterjs-server, the key that comes later in JavaScript's key order wins (`Converters.ts:160-168`). Reject, or keep a documented precedence.
5. **`null` for a command without request fields:** answer `InvalidArguments` as matterjs-server does, or keep it as no payload.
6. **How the encoder tells sending from caching:** a mode for `encode_json_struct_fields`, as `SchemaLessMode` is for values without a schema, or separate entry points for live writes and invokes.

## File ownership

Set at triage from the chosen rule. Candidates, at `matter-rs-server@5c7d5a2`:

- `crates/rs-matter-ws-controller/src/codec.rs`: `encode_json_struct_fields` (lines 1721-1795); the branch of `encode_command_json_to_tlv` for commands without request fields (lines 873-883); `encode_attribute_json_to_tlv` (lines 822-835), if a mode reaches it; `context_tag_of_key` (lines 1904-1908), if it becomes shared; and `CodecError` (lines 176-254) with `server_error_code` (lines 256-279), for a new variant. [Ticket 47](47-decide-whether-migration-converts-hex-and-bigint-marker-strings.md) lists the extra-key loop (lines 1781-1791) too, so triage orders or splits the two.
- `crates/rs-matter-ws-controller/src/legacy.rs` (lines 2838-2840 and 2917) and `crates/rs-matter-ws-controller/src/handler.rs` (lines 4927-4929), only if these callers have to name a mode.
- `crates/matter-rs-server/tests/schema_less_conversion_e2e.rs`: `device_command_rejects_a_payload_key_that_is_not_a_context_tag` (lines 340-390), whose comment (lines 347-348) and details check (lines 385-388) may change when every non-empty payload is rejected.
- A new suite, or new tests in an existing one, using `crates/matter-rs-server/tests/support/mod.rs` read-only.
- Proposed doc text in Comments, for the docs pass: ADR-0002 Architectural Guardrail 4 (lines 37-38, and the ticket 40 amendment at line 46) and the float amendment's Consequences (line 84), whose second and third routes of the schema-less float marker change.

## Acceptance criteria

- [ ] **One key rule.** One function decides which keys of a JSON object name a member, for values without a schema, modeled structs, and command payloads. Each outcome (sent, dropped with a log line, or rejected) is decided at triage with its evidence in Comments.
- [ ] **matterjs-server's results.** A live write or invoke sends only the fields that a modeled struct lists, and a command without request fields answers `InvalidArguments` for every payload but an absent one and `{}`, `{"0": 1}` included. Comments name each remaining difference from matterjs-server with its reason.
- [ ] **Caches keep device data.** Migration and the `remove_matter_fabric` cache rewrite keep a modeled struct's unlisted tags, and a migration test pins one served after migration.
- [ ] **Observable through the seam.** Tests through `MatterServer` + `MatterWsClient` + `VirtualFabricNetwork` send a `write_attribute` of a modeled struct attribute, and a `device_command` and a `batched_device_commands` entry with modeled request fields, each holding `"01"`, `"+1"`, `"256"`, `"a"`, and an unlisted tag; and OnOff `On` with `{"0": 1}`, `{"a": 1}`, `5`, `[]`, `null`, `{}`, and no payload. They pin each result, the value read back or `InvalidArguments` with nothing sent, with literals checked against an independent source (`CODING_STANDARDS.md` Section 5).
- [ ] **Test first.** The tests are written first and fail before the change (paste the failures into Comments).
- [ ] **No regression.** `schema_less_conversion_e2e` (each changed expectation named in Comments), `e2e_matter_server`, `compat_golden_storage_e2e`, `legacy_octet_string_migration_e2e`, `legacy_float_migration_e2e`, `legacy_migration_fidelity_e2e`, `compat_python_matter_server_storage_e2e`, `codec_and_custom_clusters`, `compat_wire_formats`, and `ws_session_and_controller_handler` pass, and nothing under `fixtures/` changes.

## Verification

```sh
scripts/run-with-pinned-upstream.sh --upstream 438b937 --name a48 \
    'test -p matter-rs-server --test schema_less_conversion_e2e --test e2e_matter_server --test compat_golden_storage_e2e --test legacy_octet_string_migration_e2e --test legacy_float_migration_e2e --test legacy_migration_fidelity_e2e --test compat_python_matter_server_storage_e2e --no-fail-fast' \
    'test -p rs-matter-ws-controller --test codec_and_custom_clusters --test compat_wire_formats --test ws_session_and_controller_handler --no-fail-fast' \
    'clippy -p rs-matter-ws-controller -p matter-rs-server --all-targets -- -D warnings'
(cd fixtures/compat/golden-storage && sha256sum -c SHA256SUMS)
rustfmt --edition 2024 --check crates/rs-matter-ws-controller/src/codec.rs crates/matter-rs-server/tests/schema_less_conversion_e2e.rs
```

Add `--test` for a new suite. Use the upstream commit that the brief names if it is not `438b937` (parallel-work rule 11). `rustfmt --check` reads all of the shared `codec.rs`; only the changed lines must be clean (parallel-work rule 2).

## Notes

- **Severity.** Low: python-matter-server 8.1.2's client sends a command's fields by name, and `{}` for a command without fields (`dataclass_to_dict`, `matter_server/client/client.py:466` and `matter_server/common/helpers/util.py:79-89`), so each difference needs a key or payload that this client does not send. Still, one JSON object reaches a device differently through two servers that offer the same API, and one codec holds two key rules.
- **Out of scope.** The name matching of listed fields (`canonical_key`, ADR-0002 line 38) and the single-field scalar shorthand (`codec.rs:888-891`) stay: both accept more than matterjs-server, and both send only schema fields.
- **Related.** [Ticket 47](47-decide-whether-migration-converts-hex-and-bigint-marker-strings.md) decides whether migration converts `hex:` and BigInt marker strings, including under unlisted tags. Both tickets need the encoder to tell migration from a live write, so their triages should agree on how.

## Comments
