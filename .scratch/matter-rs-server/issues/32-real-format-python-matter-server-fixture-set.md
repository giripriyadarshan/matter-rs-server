# Add a Real-Format python-matter-server Compatibility Fixture Set

Status: closed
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

On 2026-11-10, the Chief of Staff, running in autopilot mode with the user absent, accepted the exception to ADR-0005 rule 5 for this one set on the three constraints of the comment above, and set this ticket to `ready-for-agent` for Wave 6 (base `matter-rs-server@ac9937e`, upstream pinned at `matter-rs@438b937`). The decision is provisional until the user confirms it: the fixture set lands in a commit of its own that one revert removes, and the docs pass records the exception as a dated amendment of ADR-0005 that calls it provisional. Ticket 28 stays blocked on this ticket until that commit lands.

On 2026-11-11, agent A32 (Wave 6, Phase B) implemented this ticket at base `matter-rs-server@ac9937e`, in the shared working tree, with upstream pinned by the brief at `matter-rs@438b937`. Status: `closed`.

**Files changed** (all within File ownership):
- `fixtures/compat/python-matter-server-8.1.2/` (new): `storage-ha/` (`chip.json`, `6372073242223801810.json`, `6372073242223801810.json.backup`), `storage-multi-fabric/` (`chip.json`, `16557282128988409140.json`), `expected/` (`server-info.json`, `fabric-certificates.json`, `chip-config.json`, `nodes.json`), `generator/` (`requirements.txt`, `sbx.sh`, `gen_chip.py`, `add_session_keys.py`, `gen_nodes.py`, `derive_expected.py`), `SHA256SUMS` (15 files), and `README.md` (files, provenance, derivations, pending design, expiry, regeneration, consumers).
- `fixtures/compat/README.md`: only the new Sets row and the rule 5 exception.
- `crates/matter-rs-server/tests/compat_python_matter_server_storage_e2e.rs` (new, 5 tests).
- `crates/rs-matter-ws-controller/tests/compat_python_matter_server_chip_config.rs` (new, 3 tests; it includes ticket 44's `crates/rs-matter-ws-controller/tests/support/mod.rs`, read-only).
- This file. No manifest, no `Cargo.lock`, no other fixture set.

**Generation (2026-11-10, sandboxed).** The environment of ticket 23 was gone, so the generator built its own: a CPython 3.14.10 venv under `target/compat-fixture-generator/python-matter-server-8.1.2/` from `generator/requirements.txt` (`python-matter-server[server]==8.1.2` and its full `pip freeze`; the README records the SHA-256 of the five key wheels). Every step ran through `generator/sbx.sh`: bubblewrap 0.13.1 with `--unshare-all` (only `lo`; "Network is unreachable"; no DNS), `--clearenv`, read-only `/usr`, `/etc`, and `generator/`, and `/data` and `/tmp` mapped to scratch directories under the output directory from the first start on. The SDK wrote `/data/chip_{config,counters,factory}.ini` and `/tmp/chip_kvs` only there; afterwards the host had no `/data` and no `/tmp/chip_*`. The `matter_server` modules the scripts call are byte-identical to `home-assistant-libs/python-matter-server@8dd49d5` and the SDK Python modules to `project-chip/connectedhomeip@06523c2` (`v1.4.2.0`), except `chip/clusters/Attribute.py`, which carries the chip-wheels raw attribute callback patch and an unchanged `handleAttributeData`. The second start of `storage-ha` changed exactly `f/1/n`, `g/gcc`, and `g/gdc`. `derive_expected.py` passed every cross-check: the SDK's `GetCompressedFabricId()` equals HKDF-SHA256 in two implementations; the SDK converts `f/<idx>/r|i` back to the stored DER byte for byte; DER and TLV forms agree on every field; each SKI is the SHA-1 of its key; every signature verifies with its issuer's key; the IPK operational key equals HKDF of `"temporary ipk 01"`; the stored node file covers this ticket's whole coverage list; and the backup serves the main file's nodes. OpenSSL 4.1.0 agreed on the serial, validity, SKI, and AKI of every DER certificate. The committed `derive_expected.py` reproduced all four `expected/` files byte for byte.

**What the tests found** (shared tree at base `ac9937e` with the Wave 6 edits of A40 to A45 in progress):
- All 236 attributes of `storage-ha` and all 76 of `storage-multi-fabric` Fabric 2 are served exactly as python-matter-server serves them, through `start_listening` and `read_attribute` alike: `0/51/0`, base64 octet strings, `0/62/0` with another Fabric's `{"254": 2}`, integers above 2^63, negatives, nulls, modeled and unmodeled float32 (`0.0` included), the vendor double and NaN, `0/56/0` as raw Matter epoch, and the error marker as `null`. No Attribute Path is served that the node file did not hold.
- Server Info (`fabric_id`, `compressed_fabric_id`, `controller_node_id`) matches for `storage-ha` and for both Fabrics of `storage-multi-fabric`; Fabric 1 has no node file and serves no node. The truncated and missing main file variants fall back to the backup, and an orphan `"8": null` entry is skipped (ticket 31 item E is closed, so this variant is asserted, not pending).
- The migrated RCAC and ICAC that a newly commissioned device receives keep the python-matter-server public keys and issuer DNs.
- `PENDING` (26 entries, in the e2e test): `available` of every node (4 entries; ticket 30's rule plus upstream `MatterControllerBuilder::build()` establishing a migrated node's subscription without contacting a device, so it starts `Connected` on the Virtual Fabric Network, where python-matter-server serves `false` until its own subscription is set up), `date_commissioned` and `last_interview` (8; ticket 31 item B, ADR-0002's truncated milliseconds), `attribute_subscriptions` (2; ticket 31 item C serves `[]`), and of the migrated RCAC and ICAC the `subject` (2; ticket 28 decision 3), `serial`, `not_before_matter_epoch_s`, and `not_after_matter_epoch_s` (6; ticket 28 decision 4), and `subject_key_identifier` and `authority_key_identifier` (4; ticket 28, blocked upstream). A temporary probe that added two matching entries to `PENDING` failed the HA test with "now matches ...; remove its PENDING entry", so the ratchet works; the probe was removed.

**Design for ticket 28 (the Chief of Staff's note of 2026-11-10).** The known divergences live in test code, not in the digest-pinned set: `PENDING` in `crates/matter-rs-server/tests/compat_python_matter_server_storage_e2e.rs`, a const table of `(storage, node field | Attribute Path | migrated certificate field, owning ticket)`. A pending value must still differ from the committed expectation in every channel it is compared in, and every other value must match. When ticket 28 lands decision 3, the RCAC and ICAC `subject` entries start to match and the HA test fails until ticket 28 deletes those two `certificate_field(..., "subject", CERTIFICATE_SUBJECT)` rows (and the then unused `CERTIFICATE_SUBJECT` const): a test-code edit only, so ticket 28 needs that region of this file in its File ownership, and no file under `fixtures/` changes. The serial, validity, and key identifier entries stay (decision 4 and the upstream items). `expected/fabric-certificates.json` holds exactly the fields that ticket 28's refreshed triage lists, per storage and Fabric index, for the RCAC, ICAC, and controller NOC in DER and TLV form: `source` (the `chip.json` key; for the NOC's DER form, the SDK's `convert_chip_cert_to_x509_cert(f/<idx>/n)`), `public_key`, `subject_key_identifier`, `authority_key_identifier`, `subject` and `issuer` as `[name, 16 hex digits]` pairs, `serial` (hex of the INTEGER content bytes, equal to TLV tag 1), and validity both as RFC 3339 UTC and as Matter epoch seconds, plus basic constraints, key usage, and extended key usage.

**Deviations, and why.**
- **No `expected/pending.json`.** The Contents table lists it, but a pinned file would force a fixture-only commit for every closed gap, and ticket 28 could not shrink the list in its own change; the Chief of Staff's note asked for test code. The set's README points to `PENDING`.
- **`expected/chip-config.json` added.** The loader test needs the key inventory, the decoded `g/fidx`, `g/lkgt`, `f/<idx>/m`, group key set 0, and the session resumption index, states, and links as committed bytes derived independently (SDK `TLVReader`), not as literals duplicated in Rust.
- **`nodes.json` is what python-matter-server's own startup path serves, which differs from the node file in three places, not one.** The ticket names only `available: false`. Running python-matter-server's `dataclass_from_dict(MatterNodeData, ..., strict=True)` showed two more: an error marker is served as `null` (`matter_server/common/helpers/util.py:138-142`), and each wildcard subscription loses its `null` elements (`util.py:149-154`), so `[[1, 6, 0], [null, 6, null]]` is served as `[[6], [1, 6, 0]]`. "As python-matter-server serves them at startup" decided it; the README documents both.
- **`storage-multi-fabric` commits no backup** (the Contents table lists only the main file); `storage-ha` covers backups.
- **Generator details beyond research 04's scripts:** fixed timestamps; nodes 5 and 7 stored `available: true` (as python-matter-server stores an online node), so startup availability is exercised; an unmodeled vendor float32 (`1/305462273/4`), since ticket 29 modeled cluster 1037; a MAC and a Thread extended address whose base64 holds `+` and `/` deterministically; the other Fabric's root in `0/62/1` and `0/62/4` is a real throwaway Matter RCAC (`cryptography`, converted by the SDK; vendor `0xFFF2`, no expiration) instead of reversed bytes. As in research 04, the own Fabric's `0/62/0` NOC is the controller NOC standing in for the node's own.
- **Unverified results not cited.** At about 00:10 on 2026-11-11, upstream moved from `3e41606` to `6408f20`, which changes `crates/rs-matter-controller/src/` (six commits after `3e41606`). Every result below was taken before that, at `3e41606`, whose build inputs equal `438b937`. Informational only, at `6408f20`: both new suites still pass and Clippy is clean on both new targets.

**Findings for the Chief of Staff (Info, outside this ticket's files).**
- research 04 section 3.5 and ticket 31 item A say python-matter-server serves an error marker as stored; that holds only until it restarts. After a restart it serves `null`, which is what migration serves since ticket 31.
- python-matter-server 8.1.2 corrupts wildcard `attribute_subscriptions` on every load (`util.py:149-154`). It only matters for a rollback to python-matter-server, which re-reads the node file.
- `ChipGroupKeySet.group_key_set_id` (`crates/rs-matter-ws-controller/src/legacy.rs`, `decode_group_key_set`) holds TLV tag 7, which the SDK writes as `TagNext()`, the next key set of the Fabric's list (`0xFFFF`, `src/credentials/GroupDataProviderImpl.cpp:632-635` at `v1.4.2.0`); the key set ID is the `k/<id>` suffix of the storage key. Nothing in this ticket depends on it.
- Regenerating with the pinned SDK cannot move the 2030-12-30 date: the example issuer fixes the start at 2021-01-01. The yearly check below therefore asks for a decision, not a regeneration.

**Tests run** (each preceded by `git -C /home/gp/Projects/matter-rs --no-optional-locks status --short --branch` and `git -C /home/gp/Projects/matter-rs rev-parse --short HEAD`, which printed `## main` and `3e41606`, docs only after `438b937`; `MATTER_RS_UPSTREAM_COMMIT` was not set):
- `(cd fixtures/compat/python-matter-server-8.1.2 && sha256sum -c SHA256SUMS)`: 15 OK; `golden-storage` and `ota`: OK.
- `cargo test -p matter-rs-server --test compat_python_matter_server_storage_e2e --test compat_golden_storage_e2e --test legacy_octet_string_migration_e2e`: 5 passed; 2 passed, 1 ignored; 2 passed. The new suite passed three runs in a row.
- `cargo test -p rs-matter-ws-controller --test compat_python_matter_server_chip_config --test compat_persisted_formats --test compat_wire_formats`: 3 passed; 7 passed; 9 passed, 1 ignored.
- `cargo test -p rs-matter-ws-client --test dependency_guardrails`: 30 passed, `dependency_compat_fixtures_pinned_and_never_changed_with_lockfile` included, which loads every set directory under `fixtures/compat/` and so covers the new one.
- `cargo test -p rs-matter-ws-client --test repo_guardrails`: 44 passed (zero dashes, Markdown links, both support-helper guardrails, docs citations). After this comment was written, the Markdown link check flagged two links inside the Proposed doc text below, which resolve only from their target files; they are now plain paths, and a rerun passed 44 of 44 (this suite compiles no upstream code; upstream printed `## main` and `6408f20`).
- `cargo clippy -p matter-rs-server -p rs-matter-ws-controller --all-targets -- -D warnings`: clean at `3e41606`. Three later runs failed only in files other agents were editing (`crates/rs-matter-ws-controller/src/node_updates.rs`, `src/handler.rs`, then `tests/ws_session_and_controller_handler.rs`).
- `rustfmt --edition 2024 --check` on the two new suites: clean. `git status` shows no change to any `Cargo.toml` or `Cargo.lock`.

**Commit plan.** Per rule 2 of `fixtures/compat/README.md` and the Chief of Staff's comment above, the set and the two `fixtures/compat/README.md` edits belong in a commit of their own with no dependency change, which one revert removes together with the two suites that read it. `compat_python_matter_server_chip_config` needs ticket 44's `crates/rs-matter-ws-controller/tests/support/mod.rs` in the same or an earlier commit. The generator environment stays under `target/compat-fixture-generator/python-matter-server-8.1.2/` (venv, wheels, run snapshots, `sdk-runs.jsonl`) for review and for ticket 28; delete it when no longer needed.

**Proposed doc text** (for the docs pass; I edited none of these files):
- **ADR-0005**, a dated amendment at the end:
  > ## Amendment (2026-11-10, provisional): One Compatibility Fixture Set Whose Certificates Expire
  >
  > On 2026-11-10 the Chief of Staff accepted, provisionally and pending the user's confirmation, an exception to decision 5's rule that fixture certificates never expire, for one set: `fixtures/compat/python-matter-server-8.1.2/` (ticket 32, linked as `../../.scratch/matter-rs-server/issues/32-real-format-python-matter-server-fixture-set.md` from the ADR). Everything else in this ADR stands.
  >
  > - **Decision**: The set holds the Legacy Data Stores that python-matter-server 8.1.2 and the CHIP SDK it pins (`home-assistant-chip-core` 2025.7.0, CHIP SDK `v1.4.2.0`) wrote in a sandbox without network, with the SDK's own certificates, valid from 2021-01-01 to 2030-12-30. It is the only set exempt from the never-expire rule, on three constraints: no test reads the wall clock to judge these certificates (tests compare validity fields as numbers with the committed expectations); the set is regenerated only in a commit of its own that changes neither `Cargo.lock` nor any dependency version; and Schedule 3 checks the remaining validity once a year and flags less than one year. Its generator is the Python scripts in the set's `generator/`, and its expectations come from python-matter-server's own code, the SDK's TLV reader, and Python `cryptography`. The values this repository does not yet serve or keep as python-matter-server did are listed in the consuming test (`PENDING` in `crates/matter-rs-server/tests/compat_python_matter_server_storage_e2e.rs`), never in the set, so closing such a gap edits no digest-pinned file.
  > - **Rationale**: The golden storage set pins only the facade's own formats. Real python-matter-server data can only come from the real code, and the SDK's example issuer fixes the start at 2021-01-01 and a 10-year period of `uint32` seconds, so it cannot write the Matter "no well-defined expiration" value; re-signing its certificates with that value would turn them into something python-matter-server never wrote, which is what ticket 28 needs to compare against.
  > - **Consequences**: The certificates expire on 2030-12-30, and regenerating with the pinned SDK writes the same dates. No consuming test depends on the date, and migration re-mints the RCAC and ICAC with the validity that `rs-matter-controller` mints. If the user rejects the exception, one revert of the set's commit, with its two consuming suites, removes it.
  > - **Enforcement**: `dependency_compat_fixtures_pinned_and_never_changed_with_lockfile` covers the set like every other; `compat_python_matter_server_storage_e2e` and `compat_python_matter_server_chip_config` consume it.

  Decision 5 can then name the three sets, "(the `golden-storage/`, `ota/`, and `python-matter-server-8.1.2/` sets)", and end its validity sentence with ", except the CHIP SDK certificates of `python-matter-server-8.1.2/` (see the 2026-11-10 amendment below)".
- **`.scratch/wiki/schedules.md`, section 3, a new Cadence bullet:** "- **Yearly certificate validity**: On 2026-11-11, added by Ticket 32 (linked as `../matter-rs-server/issues/32-real-format-python-matter-server-fixture-set.md` from the wiki page) for the provisional exception to the never-expire fixture rule (ADR-0005 amendment of 2026-11-10): at the first Schedule 3 run of each calendar year, read the `not_after` values of `fixtures/compat/python-matter-server-8.1.2/expected/fabric-certificates.json` (all 2030-12-30T00:00:00Z when the set was added), record the remaining validity, and flag the set to the Chief of Staff when less than one year remains. Regenerating with the pinned CHIP SDK writes the same dates, so the flag asks for a decision: confirm that no test or migration path judges these certificates by the wall clock, or retire or replace the set in a fixture-only commit."
- **`AGENTS.md`, Schedule 3 item:** append "; and once a year the remaining validity of the `fixtures/compat/python-matter-server-8.1.2/` certificates (2030-12-30), flagged under one year".
- **`fixtures/compat/README.md`** (outside my two regions): in rule 4, "the generator (the ignored test or the generator scripts that produced the files)"; in Verification, add `(cd fixtures/compat/python-matter-server-8.1.2 && sha256sum -c SHA256SUMS)`.
- **`CODING_STANDARDS.md` Section 7**, Known-Answer Fixtures bullet: "(`golden-storage/`, `ota/`, and `python-matter-server-8.1.2/`)", and "their certificates use the Matter 'no well-defined expiration' validity, except the CHIP SDK certificates of `python-matter-server-8.1.2/`, which expire on 2030-12-30 under the provisional exception of ADR-0005; no test judges them by the wall clock."
- **research 04, section 3.5**, a dated note: "On 2026-11-11, ticket 32 found that python-matter-server serves the marker as stored only until it restarts: its startup load turns it into `null` (`matter_server/common/helpers/util.py:138-142`)."

**Open questions.**
1. The user's confirmation of the provisional rule 5 exception.
2. Ticket 28's File ownership should name the `PENDING` rows of `compat_python_matter_server_storage_e2e.rs` that its decision 3 makes match (see the design above).
3. Keep or retire the `available` entries? They follow from upstream establishing migrated subscriptions without a device; if upstream later contacts devices first, they start to match and must go.

On 2026-11-11, the Chief of Staff approved, after the Wave 6 Spec review asked for a ruling, the set's one departure from the Contents table: `expected/pending.json` is not in the set, because on 2026-11-10 the Chief of Staff asked A32 to keep the known differences in test code so that [ticket 28](28-migration-re-mints-rcac-icac-with-different-key-identifiers.md) changes no digest-pinned file. The `PENDING` table of `crates/matter-rs-server/tests/compat_python_matter_server_storage_e2e.rs` replaces it, and since a test fails when an entry starts to match, the table can only shrink.
