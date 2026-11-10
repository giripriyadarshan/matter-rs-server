# Add a Real-Format python-matter-server Compatibility Fixture Set

Status: ready-for-human
Type: task
Blocked by: none

Follow [Parallel Work in One Shared Working Tree](../../../docs/agents/parallel-work.md).

## What to build

Planned on 2026-11-10 by [ticket 23](23-validate-legacy-migration-against-real-python-matter-server-data.md) ([research 04](../research/04-python-matter-server-legacy-data-formats.md) sections 7 and 8); every format and command below was checked at af17b39.

The golden storage set ([README](../../../fixtures/compat/golden-storage/README.md)) pins the upstream facade's own formats:
- `CertBuilder` TLV certificates;
- `"hex:<hex>"` octet strings;
- PKCS#8 and SEC1 keys;
- no `0/51/0`.

No committed fixture holds what python-matter-server 8.1.2 and the CHIP SDK it pins actually write. Add a second set, `fixtures/compat/python-matter-server-8.1.2/`, produced by that real code in a sandbox, with expectations derived independently of this repository's code. It becomes the input for [ticket 28](28-migration-re-mints-rcac-icac-with-different-key-identifiers.md) (certificates), [ticket 29](29-unmodeled-float-attributes-served-as-bit-patterns.md) (floats), [ticket 30](30-migrated-nodes-reported-available-at-startup.md) (`available`), [ticket 31](31-legacy-migration-fidelity-gaps.md) (fidelity gaps), and [ticket 26](26-verify-epoch-attribute-representation-parity-on-ws.md) (epoch values).

Keep it separate from `golden-storage/`. That set's expectations guard the facade path, its generator is an ignored Rust test, and its provenance differs.

### Contents

| Path in the set | Content |
|---|---|
| `storage-ha/chip.json` | Vendor 4939, Fabric 2 (the Home Assistant add-on's IDs), started twice so the controller NOC and the group counters were rotated by the SDK. Plus session resumption keys added through the SDK's own `PersistentStorage.SetSdkKey`: `g/sri`, two `g/s/<base64>` keys containing `+`, `/`, and `=`, and two `f/1/s/<16 hex>` keys. |
| `storage-ha/<compressed_fabric_id>.json` and `.json.backup` | Written by python-matter-server's `StorageController` over two starts, so `vendor_info` holds duplicate keys and the backup holds the first save. Three nodes, covering every row of research 04 section 3.4 (see below). |
| `storage-multi-fabric/chip.json`, `<compressed_fabric_id>.json` | `(65521, 1)`, then `(4939, 2)`, in one CA (`caList` with two entries, `f/1/*` and `f/2/*`); a node file for Fabric 2 only |
| `expected/server-info.json` | `fabric_id`, `compressed_fabric_id`, and `controller_node_id` for each storage and Fabric |
| `expected/fabric-certificates.json` | For the RCAC, ICAC, and controller NOC in both the DER and TLV form: public key, subject and authority key identifiers, subject and issuer DN, serial, not-before, not-after; the IPK operational key of `f/<idx>/k/0` |
| `expected/nodes.json` | Every node field and attribute as python-matter-server serves it |
| `expected/pending.json` | Each node field, attribute path, or certificate field that this repository does not serve or keep as python-matter-server did, with the open ticket that owns it |
| `generator/` | `requirements.txt`, `sbx.sh`, `gen_chip.py`, `gen_nodes.py`, `add_session_keys.py`, and `derive_expected.py` |
| `SHA256SUMS`, `README.md` | Digests and provenance |

The three nodes in `storage-ha` must cover, at least:
- **Integers:** unsigned values above 2^63 (`0/53/4`, `0/53/7` field 0, `0/62/1` fields 3 and 4 of the other Fabric) and negative values (`1/1026/1`, `0/53/7` fields 6 and 7).
- **Nulls:** `null` values (`0/49/7`, `0/60/1`, a bridged `1026/0`).
- **Floats:**
  - modeled `float32` values (Eve `0x130AFC01` attributes `0x130A0008`, `0x130A000A`, `0x130A000B`);
  - unmodeled `float32` values (`1/1037/0`, `1/1037/1` `0.0`, `1/1037/2`);
  - a `double` and a NaN, both in a vendor cluster that the registry does not model (not `0xFFF1FC20`, which is the modeled SampleMEI cluster).
- **Strings and octets:**
  - a non-ASCII UTF-8 string;
  - octet strings whose base64 needs zero, one, and two `=` and contains `+` and `/` (`0/49/1`, `0/49/6`, `0/51/0`, `0/53/5`, `0/62/0`, `0/62/1` field 1, `0/62/4`).
- **Structs and lists:**
  - structs with tag `254`;
  - fabric-scoped lists read unfiltered, with an entry of another Fabric: `0/31/0` and `0/62/0` as `{"254": 2}`, and `0/62/1`.
- **Special attributes:** `0/51/0`; `0/56/0` as raw Matter epoch; an error marker (`{"TLVValue": null, "Reason": ...}`); Descriptor lists on every endpoint, so no synthesized Descriptor path appears.
- **Node fields:** a bridge with three endpoints and `is_bridge: true`; `attribute_subscriptions` with a wildcard (`[[1, 6, 0], [null, 6, null]]`); one timestamp with microseconds and one without a fraction.

### How it is generated (sandboxed; checked on 2026-11-10)

- **Wheels.** Install `python-matter-server[server]==8.1.2` into a venv under `target/`. It pins `home-assistant-chip-core==2025.7.0`, `home-assistant-chip-clusters==2025.7.0`, `orjson==3.11.5`, and `atomicwrites==1.4.1`. The core wheel is `cp37-abi3-manylinux_2_31` for `x86_64` and `aarch64`, and python-matter-server needs Python 3.12 or later.
- **Sandbox.** Run every generator step in a sandbox: `bwrap` as in research 04 section 8.6 (`sbx.sh`), or a container. The SDK writes `/data/chip_factory.ini`, `/data/chip_config.ini`, and `/data/chip_counters.ini` (chip-wheels patch `0002`) and `/tmp/chip_kvs`. The sandbox maps `/data` and `/tmp` to scratch directories under `target/` and has no network (`--unshare-net`). Never run the stack on the host's `/data` or `/tmp`.
- **`gen_chip.py`.** Starts python-matter-server's own `MatterStack` and calls `fabric_admin.NewController()`, as `matter_server/server/stack.py` and `sdk.py` do. It records `GetCompressedFabricId()` and the controller Node ID. Run it twice for `storage-ha` (4939/2). For `storage-multi-fabric`, run it with 0xFFF1/1 and then 4939/2.
- **`add_session_keys.py`.** Adds the session resumption keys with the SDK `TLVWriter` and `PersistentStorage.SetSdkKey`, in the formats of SDK `SimpleSessionResumptionStorage.cpp` (research 04 section 2.2), with synthetic secrets.
- **`gen_nodes.py`.**
  - Encodes each attribute with the SDK `TLVWriter` and decodes it with `TLVReader(data).get().get("Any", {})`, the call the SDK uses for read results. An error marker is `ValueDecodeFailure(None, InteractionModelError(status))`.
  - Builds `attributes` with python-matter-server's `parse_attributes_from_read_result`, wraps each node in `MatterNodeData` with fixed timestamps (never `utcnow()`), and saves through `StorageController` over two starts.
  - Runs `VendorInfo._load_vendors()` and `_save_vendors()` without the DCL fetch, so only the built-in vendors 65521 and 4939 appear.
- **Output and review.** The generator writes only under `target/compat-fixture-generator/python-matter-server-8.1.2/`. A person reviews the output and copies it into the set ([`fixtures/compat/README.md`](../../../fixtures/compat/README.md) rule 6).
- **Starting point.** Research 04 section 8.6 has working versions of `sbx.sh`, `gen_chip.py`, `gen_nodes.py`, and `make_variants.py`, whose step 1 is `add_session_keys.py`. They ran on 2026-11-10 with the pinned wheels.

### How expected values are derived independently

Nothing under `expected/` may be computed by this repository's Rust code ([`fixtures/compat/README.md`](../../../fixtures/compat/README.md) rule 7). `derive_expected.py` computes:

- **Compressed Fabric ID:** the value the SDK's `GetCompressedFabricId()` returned during generation, cross-checked with a Python `cryptography` HKDF-SHA256 over the X.509 RCAC public key without `0x04`, with salt the Fabric ID (8 bytes, big-endian), info `CompressedFabric`, and length 8.
- **Fabric ID, vendor ID, and controller Node ID:** from `repl-config.caList` and from `f/<idx>/m` and `f/<idx>/n`, decoded with the SDK `TLVReader`.
- **Certificates:** Python `cryptography` over `ExampleCARootCert1` and `ExampleCAIntermediateCert1` (SKI and AKI, DNs, serials, validity). The TLV forms are decoded with the SDK `TLVReader` using the Matter certificate tags (SDK `src/credentials/CHIPCert.h:81-86`). The IPK operational key is HKDF-SHA256 of `"temporary ipk 01"` with the compressed Fabric ID as salt and info `GroupKey v1.0`.
- **`nodes.json`:** the node file's own values as python-matter-server serves them at startup: the stored attributes, timestamps, `interview_version`, and `is_bridge`, plus `available: false` (`home-assistant-libs/python-matter-server@8dd49d5`, `matter_server/server/device_controller.py:219`). It is read with orjson, which keeps the last duplicate key as python-matter-server does.
- **`pending.json`:** from research 04 section 5.3 and the open tickets.

At af17b39 the pending entries are:
- the error marker, the timestamps' sub-seconds, `attribute_subscriptions`, and the modeled-float form (ticket 31 items A, B, C, G);
- `1/1037/*` and the vendor `double` (ticket 29);
- `available` (ticket 30);
- `0/56/0` (ticket 26);
- the certificate fields that migration re-mints (ticket 28).

### Rules this set must follow (guardrail 6)

[`fixtures/compat/README.md`](../../../fixtures/compat/README.md) and `dependency_compat_fixtures_pinned_and_never_changed_with_lockfile` (`crates/rs-matter-ws-client/tests/dependency_guardrails.rs`) apply. Rule numbers refer to that README.

1. **Synthetic only (rule 1).** Fresh throwaway keys, no device, no DCL data, and synthetic strings. No string contains U+2013 or U+2014; the zero-dash guardrail scans the set.
2. **Its own commit (rule 2).** The set lands in a commit that changes neither `Cargo.lock` nor any dependency version, and is never regenerated in such a commit. A later regeneration is a fixture-only commit with new digests and provenance.
3. **Pinned by digest (rule 3).** `SHA256SUMS` lists every file in the set, the `generator/` scripts included, except `SHA256SUMS` and `README.md`. Nothing new appears at the `fixtures/compat/` root.
4. **Provenance (rule 4).** The README records the generator commands, the wheel and Python versions, the sandbox, the commit, the date, and how each expected value was derived. Its relative links must resolve (Markdown link guardrail).
5. **Expiry (rule 5, an exception).** Every python-matter-server certificate expires on 2030-12-30: the start is fixed at 2021-01-01, and the period is a `uint32` of seconds, so the SDK cannot write the Matter "no expiration" value (research 04 section 2.3). Document this set's exception to rule 5 in `fixtures/compat/README.md`. No test may compare a certificate's validity with the current time.
6. **Read-only for tests (rule 6).** Tests copy the set to scratch directories under `target/` and check that `fixtures/` stays byte-identical.
7. **Committed expectations (rule 7).** Expectations are committed bytes and are never recomputed by the code under test.

## File ownership

- `fixtures/compat/python-matter-server-8.1.2/` (new set)
- `fixtures/compat/README.md`: only the new row in the Sets table and the rule 5 exception
- `crates/matter-rs-server/tests/compat_python_matter_server_storage_e2e.rs` (new)
- `crates/rs-matter-ws-controller/tests/compat_python_matter_server_chip_config.rs` (new)

## Acceptance criteria

- [ ] **Generated, not hand-written.** The set holds the files of the Contents table, produced by the sandboxed generator; the README shows the commands and versions. After a run, the host has no `/tmp/chip_kvs` and no `/data/chip_*.ini` from it.
- [ ] **Coverage.** `storage-ha` covers every listed case, and `storage-multi-fabric` holds both Fabrics.
- [ ] **Independent expectations.** Every value under `expected/` is derived as described above, and the README says how for each file.
- [ ] **End-to-end test.** `compat_python_matter_server_storage_e2e` uses `MatterServer` + `MatterWsClient` + `VirtualFabricNetwork` on scratch copies:
  - it migrates `storage-ha` with `--vendorid 4939 --fabricid 2`;
  - it asserts Server Info against `expected/server-info.json`;
  - it asserts every node field and attribute not listed in `pending.json`, through both `start_listening` and `read_attribute`;
  - it fails when a pending entry starts to match, so the list can only shrink;
  - it migrates `storage-multi-fabric` once per Fabric;
  - it derives the main-file-truncated and main-file-missing variants at test time and asserts the backup fallback. The orphan-`null`-node variant stays pending under ticket 31 item E.
- [ ] **Loader test.** `compat_python_matter_server_chip_config` asserts the `ChipConfigData` key inventory, the two session resumption entries, Fabric selection for both multi-fabric Fabrics, and the compressed Fabric IDs.
- [ ] **Guardrail 6.** `sha256sum -c` passes in the new set, `dependency_compat_fixtures_pinned_and_never_changed_with_lockfile` and `repo_guardrails` pass, and the fixture commit does not touch `Cargo.lock`.
- [ ] **No regression.** `compat_golden_storage_e2e`, `legacy_octet_string_migration_e2e`, `compat_persisted_formats`, and `compat_wire_formats` pass unchanged, and `golden-storage/` stays byte-identical.

## Verification

```sh
(cd fixtures/compat/python-matter-server-8.1.2 && sha256sum -c SHA256SUMS)
(cd fixtures/compat/golden-storage && sha256sum -c SHA256SUMS)
cargo test -p matter-rs-server --test compat_python_matter_server_storage_e2e --test compat_golden_storage_e2e --test legacy_octet_string_migration_e2e
cargo test -p rs-matter-ws-controller --test compat_python_matter_server_chip_config --test compat_persisted_formats --test compat_wire_formats
cargo test -p rs-matter-ws-client --test dependency_guardrails dependency_compat_fixtures_pinned_and_never_changed_with_lockfile
cargo test -p rs-matter-ws-client --test repo_guardrails
```

## Notes

- **Do not vendor the matterjs-server fixtures** (`matter-js/matterjs-server@0bd06f2`, `packages/matter-server/test/converter/fixtures/`). Their provenance is unclear (research 04 section 4), so cite them instead.
- **`g/lkgt` is an SDK build constant** (research 04 section 2.2). Do not read it as a generation date.
- **Byte-for-byte regeneration is impossible.** Keys and certificates are random, so a regeneration changes every digest. Regenerate only on purpose, in a fixture-only commit.
- **Ticket 28 blocks on this set.** It is blocked by this ticket because its acceptance tests need these SDK-written certificates and their independently derived key identifiers.

## Comments

On 2026-11-10, the Chief of Staff set this ticket to `ready-for-human`: it asks for an exception to the rule that compatibility fixtures never expire, which [ADR-0005](../../../docs/adr/0005-dependency-policy-upstream-lockstep-tls-and-compat-fixtures.md) records as policy, so the user decides. The Chief of Staff recommends accepting the exception for this one set under three constraints: no test may read the wall clock to judge these certificates (inject a fixed clock, or assert only validity-independent properties); the set's `README.md` records the 2030-12-30 expiry and that regeneration may only happen in a commit without dependency changes, as guardrail 6 already enforces; and Schedule 3 checks the remaining validity once a year and flags anything under one year. Ticket 28 stays blocked on this ticket.
