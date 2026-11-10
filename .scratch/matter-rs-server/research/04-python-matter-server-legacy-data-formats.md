# Research: python-matter-server and CHIP SDK Legacy Data Store Formats, and How Our Migration Handles Them

Ticket: [23](../issues/23-validate-legacy-migration-against-real-python-matter-server-data.md). Written on 2026-11-10.

- **Probed at:** `matter-rs-server@7417a0d` (HEAD when this research started) with upstream `matter-rs@d7d3ae3`. Between `d909e52` and `7417a0d`, `git diff --stat d909e52 7417a0d -- crates/*/src` lists only `http_client.rs`, `lib.rs`, `loaders.rs`, and `thread_diag.rs`, so every migration verdict below also holds at `d909e52`.
- **Later commits:** the tickets 20, 24, 21, and 22 fixes landed while this research ran (`fc251c0`, `1dbc187`, `0e2759f`, `ae39f8f`), so every case was probed again:
  - at `ae39f8f`, from a working-tree snapshot that `diff -r` shows byte-identical to `git archive ae39f8f` for the manifests, `Cargo.lock`, and every `crates/*/src` file;
  - at `2dd2e92`, HEAD when this note was finished (adds tickets 16 and 25), extracted with `git archive`. `2dd2e92` gave the same result as `ae39f8f` for every case and for the certificate probe.
- **Method:**
  1. Formats come from primary sources at pinned commits (section 1), read from files downloaded at those SHAs.
  2. Samples were produced by the real code. `python-matter-server[server]==8.1.2` from PyPI (which pins `home-assistant-chip-core==2025.7.0`, `home-assistant-chip-clusters==2025.7.0`, `orjson==3.11.5`, and `atomicwrites==1.4.1`) ran in a `bwrap` sandbox without network. `chip.json` is written by python-matter-server's `MatterStack` and the SDK's `PersistentStorage`. Node files are written by python-matter-server's `StorageController`, `MatterNodeData`, `VendorInfo`, and `parse_attributes_from_read_result`, fed with values that went through the SDK's TLV writer and the same `TLVReader` call the SDK uses for read results. No device, real key, or user data was involved; every key is fresh and throwaway.
  3. Each sample was migrated on a scratch copy under `target/agent-23/` by an in-process `MatterServer` + `MatterWsClient` + `VirtualFabricNetwork`. What `/ws` served was compared with what python-matter-server stored, which is also what it served. Section 8 has the commands and scripts.
- **Sample files are not in the repository.** They contain throwaway keys and are described here, not copied (fixture rule 1).

Citation aliases (`<alias>:path#Lx-Ly`):

| Alias | Repository and commit | What it is |
|---|---|---|
| PMS | `home-assistant-libs/python-matter-server@8dd49d5e5b0767203602a5dd8eae6a00ad2dc730` | Tag `8.1.2`, the last release pinning CHIP `2025.7.0` |
| PMS-HEAD | `home-assistant-libs/python-matter-server@4c820ed12bac349dda372031e9757c67b9fd9048` | `git describe`: `8.1.2-90-g4c820ed`; same pins (`pyproject.toml#L22`, `#L41`); only lint bumps touch `matter_server/` after 8.1.2 |
| CW | `home-assistant-libs/chip-wheels@17a05013683022bc862a588ee41d549dca3327e1` | Tag `2025.7.0`, which builds the `2025.7.0` wheels |
| SDK | `project-chip/connectedhomeip@06523c22640ceb8b89f9a11ff2325a4481a178a3` | Tag `v1.4.2.0`, the `connectedhomeip` submodule of CW (`git ls-tree 2025.7.0 connectedhomeip`) |
| SDK-MASTER | `project-chip/connectedhomeip@feceb93` | Master, only for changes after `v1.4.2.0` |
| ADD | `home-assistant/addons@b9032d5a62b5363ade106a015dd1c5f723d36d0f` | Last commit of the Python-based Matter Server add-on |
| MJS | `matter-js/matterjs-server@0bd06f222a3d51415980022c5f207705de57b8aa` | As in [research 02](02-ble-proxy-legacy-migration-and-custom-clusters.md) |
| OURS | `matter-rs-server@7417a0d` | This repository; every `legacy.rs`, `handler.rs`, and `codec.rs` line number below is at this commit |
| FACADE | `matter-rs@d7d3ae3` | Upstream `crates/rs-matter-controller/src/rs_matter.rs` |

---

## 0. Summary

1. **Versions (Q1).** python-matter-server releases pinned 34 CHIP versions (27 in stable releases), from `2022.11.1` (1.0.0) to `2025.7.0` (8.1.0b1 to 8.1.2, and PMS-HEAD). Across all of them the `chip.json` writer, its base64 encoding, the fabric table keys, and the CA key and certificate formats are unchanged. The additions are `g/icdfl` (CHIP `2024.11.4` and later) and an unused `mAlwaysOmitIcac` switch (`2025.7.0`, default off). The node file changed per python-matter-server major version (section 3.7). The current shape dates from 5.0.0 (raw TLV values) and 5.5.0 (`interview_version` 6).
2. **`chip.json` (Q2), confirmed by running the real stack.**
   - Shape: `{"sdk-config": {key: standard padded base64}, "repl-config": {"caList": {"1": [{"fabricId", "vendorId"}]}}}`, written with `indent=4`, `ensure_ascii=True`, no trailing newline.
   - CA material: raw 97-byte P-256 keys; X.509 DER `ExampleCARootCert1` and `ExampleCAIntermediateCert1` (serial 1, 2021-01-01 to 2030-12-30). The RCAC subject is `matter-rcac-id=1` only. An ICAC always exists and signs every NOC.
   - Fabric table: Matter TLV `f/1/r`, `f/1/i`, and `f/1/n`. A new controller NOC (node 112233) on every start, no `f/1/o`, and the default IPK `"temporary ipk 01"`.
   - Identity: the Home Assistant add-on uses vendor 4939 (`0x134B`) and Fabric ID 2. The container and CLI defaults are `0xFFF1` and 1.
3. **Node file (Q3), confirmed by running python-matter-server's own writer.**
   - File: `<decimal compressed Fabric ID>.json` plus `.json.backup`, orjson with a 2-space indent and no trailing newline. Top-level keys: `vendor_info`, `nodes`, `last_node_id`.
   - Node fields: naive UTC timestamps, written with microseconds unless they are zero.
   - Attributes are raw TLV-decoded values:
     - struct keys are tag numbers as strings, including `"254"`;
     - octet strings are padded standard base64;
     - integers are JSON numbers up to 2^64 - 1;
     - `float32` is written with its double digits (`415.29998779296875`), and NaN becomes `null`;
     - failed reads are stored as `{"TLVValue": null, "Reason": "InteractionModelError: <Status> (0x..)"}`.
   - From the second start on, `vendor_info` holds every key twice.
4. **Acceptance (Q4).**
   - `ChipConfigData` accepts every `chip.json` variant tried (single and multi-fabric, session resumption keys, upstream master's 0-based CA index).
   - `LegacyDataLoader` accepts every node-file variant (duplicate keys, missing or truncated main file, name-based pre-5.0 values) except an orphan `null` node.
   - At `7417a0d` no realistic node file reaches `/ws`: every one holds `0/51/0`, so startup fails (ticket 20). With `0/51/0` removed, 209 of 232 attributes are served unchanged.
   - At `ae39f8f` and `2dd2e92`, 225 of 235 are served unchanged. The ten remaining mismatches are F1, F3, F4, F6, and F12. Node fields differ as F5, F7, and F8 describe, and the migrated certificates differ as F2 describes.
5. **matterjs-server fixtures (Q5).** One commit added both, `7fbac22` (2025-12-23, message "update", no pull request). MJS `chip.json` matches the real writer's key set and order but was reformatted to a 2-space indent. MJS `server.json` is synthetic: `.000000` timestamps that orjson never writes, a "Test Vendor" entry, five plain attributes, and no octet strings, structs, or error markers.

Mismatches found (details and evidence in section 5.3; severity scale in section 5.2):

| ID | Mismatch | Severity | Covered by |
|---|---|---|---|
| T20 | Every real node file holds `0/51/0`; startup fails at `7417a0d` | High | Ticket 20 (fixed in `fc251c0`) |
| T21 | Base64 octet strings in modeled attributes are double-encoded at `7417a0d` | High | Ticket 21 (fixed in `0e2759f`, except F3) |
| F1 | JSON floats in attributes the Cluster Codec Registry does not model are served as integer bit patterns (`415.29998779296875` becomes `1137682022`); all ten Concentration Measurement clusters are affected | Medium | New |
| F2 | Migration keeps the CA keys but re-mints the RCAC and ICAC: the subject gains a Fabric ID; validity, serial, and key identifiers change. The spec TLV decoder reads the wrong extension tags, and the facade's key identifier is SHA-256 based where the SDK uses SHA-1. Devices commissioned by python-matter-server cannot chain our controller NOC to their RCAC. | High (latent until CASE validates real chains) | New |
| F3 | `0/62/0` (NOCs) read unfiltered has entries of other Fabrics without `noc`; the registry rejects the whole value and the fallback double-encodes it | Medium | [Ticket 27](../issues/27-migration-codec-fallback-per-element.md) (confirmed realistic here) |
| F4 | Epoch-typed attributes are served as Unix time (`0/56/0` `784111777000000` becomes `1730796577000000`); python-matter-server and matterjs-server serve raw Matter epoch | Medium | [Ticket 26](../issues/26-verify-epoch-attribute-representation-parity-on-ws.md) |
| F5 | `available` is `true` for every migrated node at startup; python-matter-server serves `false` until a subscription succeeds | Medium (not migration specific) | New |
| F6 | Attribute error markers are dropped instead of served | Low | New |
| F7 | `date_commissioned` and `last_interview` lose sub-seconds and are always rendered `.000000` | Low | New |
| F8 | `attribute_subscriptions` is not migrated (served `[]`) | Low | New |
| F9 | Nodes with missing attributes are served synthesized BasicInformation (`"Unknown"`, the server's own vendor ID), Descriptor, and a placeholder Fabrics entry with an empty root key | Low | New |
| F10 | An orphan `"<id>": null` node (python-matter-server before 5.3.0) aborts migration and startup | Low | New |
| F11 | Re-interview rule is `interview_version < 6`; python-matter-server uses `!= 6` or empty attributes (5.4.x wrote 7) | Low | New |
| F12 | Modeled `float32` values are served in shortest `f32` form (`1.2345`) instead of python-matter-server's double digits (`1.2345000505447388`) | Low | New |
| F13 | Wrong `--vendorid` or `--fabricid` fails startup with `FabricNotFound`; python-matter-server would silently create a new Fabric | Info (document) | - |
| F14 | Cosmetic: struct keys served in string order (`"254"` before `"3"`); unmodeled `0.0` served as `0`; extra node fields `matter_version`, `endpoint_parents`; `is_bridge` recomputed | Info | - |
| F15 | The IPK is assumed to be the default without checking `f/<idx>/k/0` (correct for every python-matter-server file) | Info | - |
| F16 | CA set indices are parsed as decimal; the SDK writes them as unpadded lowercase hex (identical for index 1, the only one python-matter-server uses) | Info | - |

---

## 1. Versions (Q1)

### 1.1 python-matter-server pins

The `home-assistant-chip-core` and `home-assistant-chip-clusters` pins are always equal. They live in `pyproject.toml`: lines 33 and 28 from 1.0.0 to 2.1.1, then moving, and lines 41 and 22 from 8.1.1 on (PMS:`pyproject.toml#L22`, `#L41`). Tags 0.1.0 to 0.3.0 vendored the SDK and are left out. Across all other tags the pins cover 34 CHIP versions; 27 of them shipped in a stable release, and `2023.10.0b1`, `2024.4.1`, `2024.5.1`, `2024.6.0`, `2024.6.2`, `2024.6.3`, and `2024.6.4` appear only in betas.

| CHIP version | python-matter-server stable releases | Betas | connectedhomeip pin |
|---|---|---|---|
| 2022.11.1 | 1.0.0, 1.0.1, 1.0.2, 1.0.3, 1.0.4, 1.0.5, 1.0.6, 1.0.7 | - | `47448899e3` |
| 2022.12.0 | 1.0.8, 1.1.0 | - | `3c1d8cf8ce` |
| 2023.1.0 | 2.0.0, 2.0.1, 2.0.2, 2.1.0 | - | `4088a77f55` (`v1.0.0.2`) |
| 2023.2.1 | 2.1.1 | - | `4088a77f55` (`v1.0.0.2`) |
| 2023.2.2 | 3.0.0, 3.1.0, 3.2.0 | - | `4088a77f55` (`v1.0.0.2`) |
| 2023.4.0 | 3.3.0 | - | `4088a77f55` (`v1.0.0.2`) |
| 2023.4.1 | 3.3.1 | - | `4088a77f55` (`v1.0.0.2`) |
| 2023.5.1 | 3.4.0 | - | `8f66f4215b` (`v1.1.0.1`) |
| 2023.5.2 | 3.4.1 | - | `8f66f4215b` (`v1.1.0.1`) |
| 2023.5.3 | 3.4.2 | - | `8f66f4215b` (`v1.1.0.1`) |
| 2023.6.0 | 3.5.0, 3.5.1, 3.5.2, 3.6.0, 3.6.1, 3.6.2, 3.6.3, 3.6.4, 3.7.0 | - | `8f66f4215b` (`v1.1.0.1`) |
| 2023.10.0b1 | - | 4.0.0b0 | `5ccb774e7e` (`SVE_23_09/rc1`) |
| 2023.10.1 | 4.0.0 | - | `52e4a6435f` (`v1.2.0.0`) |
| 2023.10.2 | 4.0.1, 4.0.2, 5.0.0, 5.0.1, 5.0.2, 5.0.3 | - | `181b0cb14f` (`v1.2.0.1`) |
| 2023.12.0 | 5.1.0, 5.1.1, 5.1.2, 5.1.3, 5.1.4 | - | `181b0cb14f` (`v1.2.0.1`) |
| 2024.1.0 | 5.2.0, 5.2.1, 5.3.0, 5.3.1, 5.4.0, 5.4.1, 5.5.0, 5.5.1, 5.5.2, 5.5.3 | 5.0.0b0, 5.5.0b0, 5.5.3b0, 5.5.3b1 | `181b0cb14f` (`v1.2.0.1`) |
| 2024.2.0 | 5.6.0 | 5.6.0b0, 5.6.0b2, 5.6.0b3, 5.6.0b4, 5.7.0b0, 5.7.0b1 | `181b0cb14f` (`v1.2.0.1`) |
| 2024.2.1 | 5.7.0 | 5.7.0b2, 5.7.0b3, 5.7.0b4, 5.7.0b5, 5.7.0b6, 5.7.1b0 | `181b0cb14f` (`v1.2.0.1`) |
| 2024.2.2 | 5.7.1, 5.8.0, 5.8.1 | 5.7.2b0, 5.7.2b1, 5.8.1b0, 5.8.1b1, 5.8.1b2, 5.8.1b3, 5.9.0b0 | `181b0cb14f` (`v1.2.0.1`) |
| 2024.3.2 | 5.9.0, 5.10.0 | 5.10.0b0 | `181b0cb14f` (`v1.2.0.1`) |
| 2024.4.1 | - | 6.0.0b0, 6.0.0b1 | `5bb5c9e23d` (`v1.3.0.0`) |
| 2024.5.0 | 6.0.0, 6.0.1 | - | `648d7bf3d2` (`v1.3.0.0` + 26) |
| 2024.5.1 | - | 6.1.0b0, 6.1.0b1 | `648d7bf3d2` (`v1.3.0.0` + 26) |
| 2024.5.2 | 6.1.0, 6.1.1, 6.1.2 | 6.1.0b2 | `648d7bf3d2` (`v1.3.0.0` + 26) |
| 2024.6.0 | - | 6.2.0b0 | `648d7bf3d2` (`v1.3.0.0` + 26) |
| 2024.6.2 | - | 6.2.0b1 | `648d7bf3d2` (`v1.3.0.0` + 26) |
| 2024.6.3 | - | 6.2.0b2 | `648d7bf3d2` (`v1.3.0.0` + 26) |
| 2024.6.4 | - | 6.2.0b3, 6.2.0b4 | `648d7bf3d2` (`v1.3.0.0` + 26) |
| 2024.7.0 | 6.2.0, 6.2.1, 6.2.2, 6.3.0 | 6.2.0b5, 6.3.0b0, 6.4.0b0, 6.4.1b1 | `648d7bf3d2` (`v1.3.0.0` + 26) |
| 2024.7.1 | 6.4.0, 6.5.0, 6.5.1 | 6.4.1b2, 6.4.1b3, 6.4.1b4, 6.5.0b0, 6.5.0b1, 6.5.0b2 | `648d7bf3d2` (`v1.3.0.0` + 26) |
| 2024.9.0 | 6.5.2, 6.6.0, 6.6.1 | 6.5.2b0, 6.5.2b1, 6.7.0b2 | `648d7bf3d2` (`v1.3.0.0` + 26) |
| 2024.11.4 | 7.0.0, 7.0.1 | 7.0.0b0 | `dee7d7bf62` |
| 2025.4.0 | 8.0.0 | 7.1.0b0, 7.1.0b1, 8.1.0b0 | `fdf483b2b6` (`v1.4.0.0` + 44) |
| 2025.7.0 | 8.1.0, 8.1.1, 8.1.2 | 8.1.0b1, 8.1.2b0, 8.1.2b1 | `06523c2264` (`v1.4.2.0`) |

Sources: the release tag list and `pyproject.toml` at every tag of a full clone of python-matter-server. For each chip-wheels tag, the SDK pin is the `ref:` or `matter_sdk_ref` in `.github/workflows/build.yaml` up to `2024.3.2` (for example CW@`7963a38`:`.github/workflows/build.yaml#L62`), then the `connectedhomeip` gitlink (`git ls-tree <tag> connectedhomeip`). The chip version is the chip-wheels tag (CW:`.github/workflows/build.yaml#L42-L46`). CW applies its patches with `patch -p1` (CW:`.github/workflows/build.yaml#L51-L57`). None of the `2025.7.0` patches (custom platform tag, `/data` platform INI location, raw attribute callback, codegen fix) touches storage, credentials, or the fabric table, and no patch in any CW tag changes key names, JSON encoding, CA or NOC generation, or fabric table TLV.

### 1.2 Format changes between pinned versions

- **`chip.json`: none in the writer or the encoding.**
  - The format lines of the SDK writer are identical at every pinned SDK SHA: `open(path, 'w')`, `json.dump(..., ensure_ascii=True, indent=4)`, `truncate()`, `flush()`, `base64.b64encode` and `b64decode`. They are lines 174-184, 221, and 232 at `47448899`, and lines 173-182, 219, and 230 at SDK (SDK:`src/controller/python/chip/storage/__init__.py#L163-L238`).
  - The `caList` shape and its 1-based CA index are unchanged since `47448899` (`src/controller/python/chip/CertificateAuthority.py#L112-L147` there).
  - The fabric table, fail-safe, session resumption, group, and counter key formats in `DefaultStorageKeyAllocator.h` are unchanged; later SDKs only add keys.
  - The CA key prefixes, serial 1, start year 2021, and 10-year validity in `ExampleOperationalCredentialsIssuer.cpp` are unchanged.
- **`chip.json`: additions.**
  - `g/icdfl` is written from SDK `dee7d7b` (CHIP 2024.11.4, python-matter-server 7.0.0) on, by `sICDClientStorage.UpdateFabricList` in `pychip_OpCreds_AllocateController` (SDK:`src/controller/python/OpCredsBinding.cpp#L634`).
  - `mAlwaysOmitIcac` exists only in SDK (`src/controller/ExampleOperationalCredentialsIssuer.cpp#L316-L325`). Python leaves it `False` (SDK:`src/controller/python/chip/CertificateAuthority.py#L93-L94`), and python-matter-server never sets it.
- **After `v1.4.2.0` (no python-matter-server release pins this):**
  - SDK-MASTER commit `d7dbf9a1` (2025-08-25) makes the CA index 0-based: `_AllocateNextCaIndex` returns `max([ca.caIndex + 1 ...], default=0)` (SDK-MASTER:`src/controller/python/matter/CertificateAuthority.py#L271-L274`).
  - Its `PersistentStorageJSON` renames old `ExampleCA*1` and `caList` keys on load (SDK-MASTER:`src/controller/python/matter/storage/__init__.py#L248-L301`).
  - The package was renamed from `chip` to `matter` in `f5af7aa6`.
- **Node file: changes by python-matter-server major version**, see section 3.7.

---

## 2. `chip.json` (Q2)

### 2.1 Writer

- **Class and file.**
  - `PersistentStorage(path)` (SDK:`src/controller/python/chip/storage/__init__.py#L82-L96`) is what `ChipStack` builds from python-matter-server's `<storage_path>/chip.json` (PMS:`matter_server/server/stack.py#L98`, `#L120-L123`).
  - Python configuration goes under `repl-config` and SDK keys under `sdk-config` (`storage/__init__.py#L83-L88`).
- **Load** (`#L109-L147`).
  - Any exception, including a missing or corrupt file, logs "resetting configuration" and starts from `{}`.
  - Missing sections are added, `sdk-config` first.
  - A corrupt `chip.json` therefore makes python-matter-server create a new CA and Fabric. Ours fails with a `Codec` error instead.
- **Write** (`#L163-L182`).
  - Every `SetSdkKey` (`#L208-L222`), `DeleteSdkKey` (`#L232-L238`), and `SetReplKey` (`#L184-L197`) rewrites the whole file in place: `open(path, 'w')` once, then `seek(0)`, `json.dump(..., ensure_ascii=True, indent=4)`, `truncate()`, `flush()`.
  - There is no temporary file, rename, or fsync, no sorted keys (insertion order), and no trailing newline.
- **Encoding.**
  - `SetSdkKey` stores `base64.b64encode(value).decode("utf-8")`: standard alphabet, `=` padded (`#L219-L220`). `GetSdkKey` uses `base64.b64decode` (`#L230`).
  - `repl-config` values are plain JSON.
- **Observed.** Our generated file (two starts, vendor 4939, Fabric 2) is 3178 bytes, has a 4-space indent and no trailing newline, and holds the 16 `sdk-config` keys in this order: `g/lkgt`, `g/gcc`, `g/gdc`, `ExampleOpCredsCAKey1`, `ExampleOpCredsICAKey1`, `ExampleCARootCert1`, `ExampleCAIntermediateCert1`, `f/1/m`, `f/1/n`, `f/1/i`, `f/1/r`, `g/fidx`, `f/1/k/0`, `g/gfl`, `f/1/g`, `g/icdfl`.

### 2.2 Key inventory

Key formats are in SDK:`src/lib/support/DefaultStorageKeyAllocator.h#L96-L267`. `<idx>` is `%x` of the fabric index, lowercase hex without padding (`#L98-L108`). "Seen" means present in the files we generated with CHIP 2025.7.0 (sizes in bytes).

| Key | Value encoding (source) | Seen | Our loader at `7417a0d` |
|---|---|---|---|
| `g/fidx` | TLV struct {0: next free index u8 or null, 1: array of u8} (SDK:`src/credentials/FabricTable.cpp#L52-L53`) | 10 (`{0: 2, 1: [1]}`) | Decoded (`legacy.rs#L922`) |
| `f/<idx>/n`, `f/<idx>/i`, `f/<idx>/r` | Matter TLV certificates, converted from the DER the issuer makes (SDK:`src/controller/CHIPDeviceController.cpp#L195-L212`; SDK:`src/credentials/PersistentStorageOpCertStore.cpp#L43-L61`) | 244, 231, 231 | Decoded with drift, see F2 |
| `f/<idx>/m` | TLV struct {0: vendor ID u16, 1: label UTF-8} (SDK:`src/credentials/FabricTable.cpp#L48-L49`) | 9 (`{0: 4939, 1: ""}`) | Decoded |
| `f/<idx>/k/0` | TLV KeySet {1: policy, 2: key count, 3: array of {4: start time, 5: hash, 6: 16-byte key}, 7: next}; the key is the derived operational group key (SDK:`src/credentials/GroupDataProviderImpl.cpp#L626-L632`, `#L683-L720`) | 97 | Decoded; set 0 required |
| `f/<idx>/g`, `g/gfl` | TLV group fabric data and fabric list (SDK:`src/credentials/GroupDataProviderImpl.cpp#L64-L70`) | 23, 8 | `f/<idx>/g` kept as `other_keys`; `g/gfl` ignored |
| `g/lkgt` | TLV struct {0: u32 seconds since 2000} (SDK:`src/credentials/LastKnownGoodTime.cpp#L72-L86`) | 8 | Decoded |
| `g/gcc`, `g/gdc` | Raw 4-byte native-endian counters, not TLV (SDK:`src/transport/GroupPeerMessageCounter.cpp#L273-L315`) | 4, 4 | Ignored (`legacy.rs#L675-L680`) |
| `g/icdfl` | TLV array of u8 fabric indices (SDK:`src/app/icd/client/DefaultICDClientStorage.cpp#L57-L79`) | 4 (`[1]`) | Ignored |
| `g/sri` | TLV array of {1: fabric index, 2: peer node ID} (SDK:`src/protocols/secure_channel/SimpleSessionResumptionStorage.cpp#L51-L78`) | Only after CASE with devices | Decoded |
| `g/s/<resumption ID>` | Key holds standard padded base64 of the 16-byte ID, so it can contain `+`, `/`, `=` (`SimpleSessionResumptionStorage.cpp#L43-L49`; `DefaultStorageKeyAllocator.h#L124-L128`); value TLV {1, 2} (`#L136-L154`) | Only after CASE | Decoded |
| `f/<idx>/s/<16 uppercase hex>` | Node ID as two `%08X` halves (`DefaultStorageKeyAllocator.h#L118-L122`); TLV {3: 16-byte ID, 4: 32-byte shared secret, 5: 12-byte CATs} (`SimpleSessionResumptionStorage.cpp#L192-L218`, `.h#L77-L81`) | Only after CASE | Decoded |
| `ExampleOpCredsCAKey<N>`, `ExampleOpCredsICAKey<N>`, `ExampleCARootCert<N>`, `ExampleCAIntermediateCert<N>` | See 2.3; `<N>` is `%` `PRIx64` of the CA index (SDK:`src/lib/support/PersistentStorageMacros.h#L32-L43`) | 97, 97, 409-410, 411 | Decoded; index parsed as decimal (F16) |
| `f/<idx>/o` | Operational keypair (keystore only) | Never: the Python controller passes no operational keystore (SDK:`src/controller/python/ChipDeviceController-ScriptBinding.cpp#L275-L296`; `FabricTable.cpp#L190`) | - |
| `g/fs/c`, `g/fs/n` | Fail-safe commit marker (transient) and server-side network config | Not seen | Ignored |
| `f/<idx>/ac/*`, `g/userlbl/*`, `g/icd/cic`, `g/ts/*`, `f/<idx>/vvsc`, `f/<idx>/vvs`, and other server-side keys | Server features | Not seen | Would land in `other_keys` or `generic_keys` |

`g/lkgt` decodes to 2023-10-14T01:16:48 in our 2025.7.0 run and also in the MJS fixture. `LastKnownGoodTime::Init` seeds it from the firmware build time (SDK:`src/credentials/LastKnownGoodTime.cpp#L88-L97`; SDK:`src/include/platform/internal/GenericConfigurationManagerImpl.ipp#L305-L319`). It is therefore a property of the build, not an install date.

### 2.3 CA keys and certificates

- **Keys.** `ExampleOpCredsCAKey<N>` and `ExampleOpCredsICAKey<N>` (SDK:`src/controller/ExampleOperationalCredentialsIssuer.cpp#L33-L36`) hold `P256SerializedKeypair`.
  - Layout: 65-byte uncompressed public key, then the 32-byte private scalar (SDK:`src/crypto/CHIPCryptoPAL.h#L50-L52`, `#L91-L92`, `#L526-L529`).
  - `Serialize` is the only writer on this path, so SEC1 or PKCS#8 cannot occur in a python-matter-server file. Both of our generated keys are 97 bytes starting `0x04`.
  - Our loader also accepts SEC1 and PKCS#8 (`legacy.rs#L1156-L1205`); that is extra tolerance and does no harm.
- **Certificates.** `ExampleCARootCert<N>` and `ExampleCAIntermediateCert<N>` are X.509 DER from `NewRootX509Cert` and `NewICAX509Cert` (SDK:`src/controller/ExampleOperationalCredentialsIssuer.cpp#L51-L86`, `#L239-L308`; SDK:`src/credentials/GenerateChipX509Cert.cpp#L440-L528`). Python `cryptography` on our generated files shows:
  - `ExampleCARootCert1`: serial 1, subject = issuer = `1.3.6.1.4.1.37244.1.4=0000000000000001` (`matter-rcac-id` only, no Fabric ID), 2021-01-01T00:00:00Z to 2030-12-30T00:00:00Z, SKI = SHA-1 of the 65-byte public key.
  - `ExampleCAIntermediateCert1`: serial 1, subject `1.3.6.1.4.1.37244.1.3=0000000000000002` (`matter-icac-id` 2), issued by the RCAC, same validity, AKI = the RCAC SKI.
  - The validity start is fixed at 2021-01-01 (`ExampleOperationalCredentialsIssuer.cpp#L164-L169`) and the duration is 10 x 365 days (`ExampleOperationalCredentialsIssuer.h#L122-L123`). Every python-matter-server certificate therefore expires on 2030-12-30.
  - The SKI is `Hash_SHA1` over the public key (SDK:`src/credentials/GenerateChipX509Cert.cpp#L88`, `#L114`).
- **The ICAC is always used.** The issuer always generates and stores both an RCAC and an ICAC, and signs NOCs with the intermediate key unless `mAlwaysOmitIcac` is set (`ExampleOperationalCredentialsIssuer.cpp#L316-L325`). python-matter-server keeps `maximizeCertChains = False` (PMS:`matter_server/server/stack.py#L132-L135`). Every real deployment therefore has a two-tier chain, and devices hold an ICAC in `0/62/0` field 2.
- **Matter TLV in the fabric table.** `DeviceController::InitControllerNOCChain` converts the DER RCAC, ICAC, and NOC to Matter TLV before storing them as `f/<idx>/r|i|n` (SDK:`src/controller/CHIPDeviceController.cpp#L195-L212`). The extension tags are 1 basic constraints, 2 key usage, 3 extended key usage, 4 subject key ID, 5 authority key ID, and 6 future extension (SDK:`src/credentials/CHIPCert.h#L81-L86`).

### 2.4 Fabric table, controller NOC, and IPK

- **The controller key is ephemeral and the NOC is new on every start.**
  - `pychip_OpCreds_AllocateController` creates a fresh `P256Keypair` when no key is passed (SDK:`src/controller/python/OpCredsBinding.cpp#L553-L565`) and sets `hasExternallyOwnedOperationalKeypair = operationalKey != nullptr`, false for python-matter-server (`#L604`).
  - `InitControllerNOCChain` finds the existing identity and updates the pending fabric with the new NOC (SDK:`src/controller/CHIPDeviceController.cpp#L232`, `#L269`, `#L278`).
  - Observed: a second start of the same storage changed exactly `f/1/n`, `g/gcc`, and `g/gdc`.
- **Controller Node ID.** It defaults to 112233 (SDK:`src/controller/python/chip/FabricAdmin.py#L88-L93`). python-matter-server never passes one (PMS:`matter_server/server/sdk.py#L66-L68`).
- **IPK.**
  - `SetSingleIpkEpochKey` installs the default IPK `"temporary ipk 01"` (SDK:`src/controller/python/OpCredsBinding.cpp#L629-L632`).
  - In our file, the `f/1/k/0` key `c3c45c6c058374e8234eaeaeed341ac4` equals HKDF-SHA256 (IKM `temporary ipk 01`, salt = compressed Fabric ID big-endian, info `GroupKey v1.0`, 16 bytes), computed with Python `cryptography`.
  - So our loader's constant `CHIP_DEFAULT_IPK` (`legacy.rs#L46`, `#L629`) is right for python-matter-server data.
- **Compressed Fabric ID.** HKDF-SHA256 over the root public key without `0x04`, with the Fabric ID as salt and info `CompressedFabric` (SDK:`src/crypto/CHIPCryptoPAL.cpp#L792-L841`). For our three generated Fabrics, the SDK's own `GetCompressedFabricId()`, an independent Python `cryptography` HKDF over the X.509 RCAC key, and our loader all give the same values: `18078348201699824477` (4939/2), `15521862131453283990` (0xFFF1/1), and `4811598713671593389` (4939/2 in the multi-fabric file).

### 2.5 `repl-config`, multi-fabric layouts, and Home Assistant IDs

- **`caList` is the only `repl-config` key.**
  - Shape: `{"<CA index>": [{"fabricId": int, "vendorId": int}]}` (SDK:`src/controller/python/chip/CertificateAuthority.py#L123-L128`, `#L151-L158`).
  - The CA index is 1-based (`#L271-L277`).
  - python-matter-server uses the first CA and creates one only if none exists, then finds or creates the `FabricAdmin` for `(vendor_id, fabric_id)` (PMS:`matter_server/server/stack.py#L127-L150`).
- **Multi-fabric.** Running the same storage with `0xFFF1`/1 and then 4939/2 (observed) gives:
  - `caList` `{"1": [{"fabricId": 1, "vendorId": 65521}, {"fabricId": 2, "vendorId": 4939}]}`;
  - `f/1/*` and `f/2/*` sharing one RCAC, ICAC, and key set (the RCAC subject holds no Fabric ID);
  - `g/fidx` `{0: 3, 1: [1, 2]}`;
  - `g/icdfl` `[1, 2]`;
  - one node file per compressed Fabric ID.
- **Home Assistant.** The official add-on runs `--storage-path /data ... --fabricid 2 --vendorid 4939` (ADD:`matter_server/rootfs/etc/s6-overlay/s6-rc.d/matter-server/run#L163-L171`). `--vendorid 4939` dates from `home-assistant/addons@ad8da60` and `--fabricid 2` from `@5ff913b` (both 2023-01-25); earlier add-on versions used the defaults. The python-matter-server defaults are `0xFFF1` and 1 (PMS:`matter_server/server/__main__.py#L23-L24`). Its container runs `--storage-path /data` without IDs (PMS:`Dockerfile#L48-L52`), so standalone containers use `0xFFF1`/1.

---

## 3. Node file (Q3)

### 3.1 File, backup, and write

- **Path.** `<storage_path>/<compressed_fabric_id>.json`, with the ID as a decimal Python int (PMS:`matter_server/server/storage.py#L32-L38`). The backup is `with_suffix(".json.backup")` (`#L40-L43`).
- **Load** (`#L106-L126`). It tries the main file, then the backup. A missing file or a JSON error moves on to the next candidate; if both fail, it starts empty.
- **Save** (`#L131-L170`).
  - Saves are debounced by 120 s (`#L19`); `set(..., force=True)` and `remove` save immediately.
  - Each write unlinks the backup, `shutil.copy`s the main file over it, and writes the main file with `atomic_write(..., overwrite=True)` and `json_dumps`.
  - 6.6.1 and earlier renamed the main file to the backup and then wrote non-atomically (`python-matter-server@bf3cfee`:`matter_server/server/storage.py#L153-L160`), so a crash could leave a truncated main file next to a good backup.
- **Encoding.** `json_dumps` is `orjson.dumps(..., option=OPT_NON_STR_KEYS | OPT_INDENT_2, default=json_encoder_default)` (PMS:`matter_server/common/helpers/json.py#L39-L45`). `bytes` become `b64encode(obj).decode("utf-8")` (`#L14`, `#L31`), `float32` becomes `float`, `uint` becomes `int`, and sets and tuples become lists. There is no trailing newline.
- **Observed.** Our file is 18126 bytes with a 2-space indent and no trailing newline, and the backup holds the previous save.

### 3.2 Top-level keys and the `vendor_info` quirk

The only keys are `nodes`, `last_node_id`, and `vendor_info`.

- **`nodes`.** A dict keyed by `str(node_id)` (PMS:`matter_server/server/device_controller.py#L1647-L1659`). Test nodes are never stored (`#L1651-L1652`).
- **`last_node_id`.** An int.
- **`vendor_info`.** A dict of `{vendor_id, vendor_name, company_legal_name, company_preferred_name, vendor_landing_page_url, creator}` (PMS:`matter_server/server/vendor_info.py#L103-L112`).
  - `_load_vendors` reinserts stored entries under their string keys (`#L59-L66`), while the built-in entries (`#L45-L50`) and DCL entries (`#L83`) use int keys.
  - With `OPT_NON_STR_KEYS`, every later save writes each vendor key twice.
  - Observed: our second start wrote `"65521"`, `"4939"`, `"65521"`, `"4939"`.
  - orjson keeps the last duplicate on load. So does serde's `BTreeMap`, which our `LegacyServerFile.vendor_info` (`legacy.rs#L1684`) is.

### 3.3 `MatterNodeData` and node fields

- **Fields** (PMS:`matter_server/common/models.py#L76-L92`): `node_id`, `date_commissioned`, `last_interview`, `interview_version`, `available` (default `False`), `is_bridge`, `attributes` (dict keyed `"<endpoint>/<cluster>/<attribute>"` in decimal, `matter_server/common/helpers/util.py#L56-L64`), and `attribute_subscriptions` (a set of `(endpoint, cluster, attribute)` with `None` wildcards, written as lists, for example `[[1, 6, 0], [null, 6, null]]`).
- **Timestamps.** `datetime.utcnow()` (PMS:`matter_server/server/device_controller.py#L638-L640`), so naive UTC. orjson writes `YYYY-MM-DDTHH:MM:SS.ffffff` and drops the fraction when it is zero (observed `2026-11-10T04:51:33.415909` and `2024-01-15T10:30:00`).
- **Load.** `dataclass_from_dict(MatterNodeData, node_dict, strict=True)`; on `KeyError` or `ValueError`, a fallback node with `interview_version=0` and empty attributes (`#L202-L217`). Every node starts unavailable (`#L219`).
- **Re-interview.** When attributes are empty or `interview_version != DATA_MODEL_SCHEMA_VERSION` (`#L1428-L1434`).
- **`is_bridge`.** Set at interview from endpoint 1's DeviceTypeList containing 14 (`#L649-L650`).

### 3.4 Attribute values

- **The interview path.**
  - The interview reads every attribute with `fabric_filtered=False` (PMS:`matter_server/server/device_controller.py#L590-L594`) and stores `parse_attributes_from_read_result(read_response.tlvAttributes)` (`#L643`; `matter_server/server/helpers/attributes.py#L8-L25`), which copies the SDK's TLV cache unfiltered.
  - The SDK fills that cache in `handleAttributeData` (SDK:`src/controller/python/chip/clusters/Attribute.py#L684-L695`): on success `TLVReader(data).get().get("Any", {})`, otherwise `ValueDecodeFailure(None, InteractionModelError(status))`.
  - Subscription updates store `transaction.GetTLVAttribute(path)` and ignore `ValueDecodeFailure` (`device_controller.py#L1227-L1231`).
- **The TLV decoder** (SDK:`src/controller/python/chip/tlv/__init__.py#L575-L699`) decides the JSON form. Every example below was observed in our generated file.

| Matter type | Python value | JSON written | Example (path) |
|---|---|---|---|
| Unsigned int, any width (enums, bitmaps, IDs) | `uint` | Number | `0/53/4` `16045481867444538110`; `0/62/1` field 3 `17632088231467353623` |
| Signed int | `int` | Number | `1/1026/1` `-4000`; `0/53/7` field 6 `-70` |
| Boolean | `bool` | `true` or `false` | `1/6/0` |
| Null (nullable) | `None` | `null` | `0/49/7`, `0/60/1`, `3/1026/0` |
| Single (`float32`) | `float32` (`float` subclass) | Double digits of the `f32` | `1/1037/0` `415.29998779296875`; `1/1037/1` `0.0` |
| Double | `float` | Shortest double | `1/305462273/0` `0.1` |
| NaN or Infinity | `float` | `null` (orjson) | `1/305462273/3` |
| UTF-8 string | `str` (`bytes` if not valid UTF-8, then base64) | String, non-ASCII written raw | `0/40/5` (umlaut and emoji) |
| Octet string | `bytes` | Padded standard base64 | `0/53/5` `/d6tAL7vAAA=`; `0/62/1` field 1 |
| Struct | `dict` keyed by context tag | Object with keys `"0"`, `"1"`, ..., `"254"` in tag order | `0/40/19` `{"0": 3, "1": 65535}` |
| Array or list of structs | `list` | Array | `0/53/7`, `0/31/0` |
| Fabric-scoped list, entry of another Fabric | Struct without fabric-sensitive fields | `{"254": 2}` | `0/31/0`, `0/62/0` |

### 3.5 Attribute errors

- **How they are stored.**
  - Since 5.0.0, a failed read is stored, not skipped, and is written as `{"TLVValue": null, "Reason": "InteractionModelError: <Status> (0x<hex>)"}` (observed: `1/6/16387` `"InteractionModelError: UnsupportedAttribute (0x86)"`).
  - The message format is SDK:`src/controller/python/chip/interaction_model/__init__.py#L100-L104`, and `Exception` is written with `str()` by `json_encoder_default`.
  - python-matter-server 3.x and 4.x skipped these values (`python-matter-server@86af4c5`:`matter_server/server/device_controller.py#L872-L873`).
- **How they are served.** python-matter-server serves the marker as stored. Its client-side `parse_value` turns such dicts into `None` (PMS:`matter_server/common/helpers/util.py#L138-L143`).
- **Our loader** skips any object with a `TLVValue` or `Reason` key (`legacy.rs#L2361-L2367`); see F6.

### 3.6 `interview_version`

- `DATA_MODEL_SCHEMA_VERSION = 6` (PMS:`matter_server/server/const.py#L9-L12`), written at interview (`device_controller.py#L641`), from 5.5.0 to 8.1.2.
- Before 5.5.0 the value was the API `SCHEMA_VERSION`: 1 (1.x to 2.1.1), 2 (3.0.0 to 3.2.0), 3 (3.3.0 to 3.5.2), 4 (3.6.0 to 4.0.2), 5 (5.0.0 to 5.0.3), 6 (5.1.0 to 5.3.1), and 7 (5.4.0 and 5.4.1; `matter_server/common/const.py#L5` at tags `5.4.0` and `5.4.1`).

### 3.7 Node file history by major version

| python-matter-server | Write | Stored values |
|---|---|---|
| 1.0.0 to 2.1.1 | Rename to backup, then non-atomic write | `MatterNode` with `MatterAttribute` objects; bytes written with `str()` (`python-matter-server@b3a7d0d`:`matter_server/common/helpers/json.py#L29-L30`) |
| 3.0.0 to 3.1.0 | Same | `MatterNodeData` with cluster-object values (name-based struct keys); bytes still written with `str()` |
| 3.2.0 to 4.0.2 | Same | Same, bytes as base64 (from `51a4f21`); `is_bridge` and `attribute_subscriptions` from 3.6.0; errors skipped |
| 5.0.0 to 6.6.1 | Same | Raw TLV values (`01c6b2f`, "Support custom Clusters and Attributes (#430)"); error markers stored; orphan `null` nodes cleaned at start from 5.3.0 (`65a4d60`, 2024-01-29) |
| 7.0.0 to 8.1.2 | Backup copy plus atomic write (`8cdce62`, "Use atomic writes for the storage file (#1014)") | Same as 6.x |

---

## 4. matterjs-server fixtures (Q5)

- **Provenance.**
  - Both MJS `packages/matter-server/test/converter/fixtures/chip.json` and `server.json` were added in `matter-js/matterjs-server@7fbac228133ab0e3996d2da3355916ae8cba1dac` (2025-12-23, Ingo Fischer, message "update"). The GitHub API lists no pull request for it.
  - Path-filtered history from `0bd06f2` shows no later change.
  - MJS `packages/matter-server/test/converter/LegacyDataLoaderTest.ts#L23-L30` uses them and expects vendor `0x134b`, Fabric 2.
- **`chip.json` matches the real writer except for formatting.**
  - Same 16 base keys in the same order as our 2025.7.0 file, plus four session resumption pairs for nodes 4, 5, `0x17`, and `0x18`.
  - Same value sizes, the same `g/lkgt` value (section 2.2), and the same `caList` shape (`{"1": [{"fabricId": 2, "vendorId": 4939}]}`).
  - It has a 2-space indent and a trailing newline, so it was reformatted after the SDK wrote it.
  - Our loader parses it and resolves compressed Fabric ID `1834168461689331962`, as the ticket's earlier probe found.
- **`server.json` is synthetic.**
  - Its timestamps end in `.000000`, which orjson never writes (section 3.3); its single `vendor_info` entry is "Test Vendor" at example.com.
  - Its three nodes hold at most five plain BasicInformation attributes and no octet strings, structs, floats, `0/51/0`, or error markers.
  - Node 23 has `interview_version` 5 and `attributes: {}`; node 5 has `is_bridge: true` without any Descriptor data.
  - It exercises file structure, not value encodings.
- **License.** Cite these fixtures but do not vendor them: their provenance is unclear (a commit with message "update").

---

## 5. Loader acceptance and `/ws` fidelity (Q4)

### 5.1 Samples

All samples are under `target/agent-23/samples/` (not committed). "Real" means written by the python-matter-server 8.1.2 and CHIP 2025.7.0 code; "derived" means a documented edit of a real file (section 8.4).

| Sample | Origin | Content |
|---|---|---|
| `pms-ha` | Real (`chip.json` 2 starts; node file 2 starts) | Vendor 4939, Fabric 2; 3 nodes (Wi-Fi plug 5 with Eve energy attributes and an error marker; Thread sensor 6 with Concentration Measurement floats, `0/56/0`, ThreadNetworkDiagnostics, an unmodeled vendor cluster `0x1234FC01`; bridge 7 with three endpoints); `.json.backup`; duplicate `vendor_info` keys |
| `pms-multi` | Real | `caList` with `(65521, 1)` and `(4939, 2)`; `f/1/*`, `f/2/*`; node file for Fabric 2 |
| `edge-session-resumption` | Derived through the SDK's `PersistentStorage.SetSdkKey` | `g/sri`, `g/s/++++////ABEiM0RVZneImQ==`, `g/s/Pj4+Pz8/CgsMDQ4PEBESEw==`, `f/1/s/0000000000000005`, `f/1/s/0000000000000006` |
| `edge-zero-based-ca` | Derived (SDK-MASTER layout) | `ExampleOpCredsCAKey0` and the other `*0` keys, `caList` `{"0": [...]}` |
| `edge-null-node` | Derived | `"8": null` in `nodes` of main and backup (python-matter-server before 5.3.0) |
| `edge-main-truncated`, `edge-main-missing` | Derived | Main file cut in half, or removed; backup intact |
| `edge-name-based` | Derived | Extra node 9, `interview_version` 4, cluster-object values with name-based keys (`deviceType`, `caseSessionsPerFabric`, `rootPublicKey`) as python-matter-server 4.x stored them |
| `*-no51` | Derived | The same without `0/51/0`, to reach `/ws` at `7417a0d` |
| `mjs-fixture` | MJS fixtures | `server.json` renamed to `1834168461689331962.json` |

### 5.2 Verdicts

Verdicts: **accepted and served unchanged**, **accepted with drift**, or **rejected**.

Severity scale:
- **High:** migration or startup fails, devices become unreachable, or common device types are served wrong values.
- **Medium:** wrong or missing values for a subset of attributes or nodes until the device reports again.
- **Low:** representation-only or legacy-only differences.
- **Info:** document only.

Every verdict was probed at `7417a0d`, `ae39f8f`, and `2dd2e92` unless the row says otherwise; the last column holds the identical `ae39f8f` and `2dd2e92` results. At `7417a0d` the full samples do not start (ticket 20), so rows about served values were probed there with the `*-no51` variants (`pms-ha-no51`, `edge-name-based-no51`).

| Format | Primary source | Probe | `7417a0d` | `ae39f8f`, `2dd2e92` |
|---|---|---|---|---|
| `chip.json` writer output (sections, base64, `indent=4`, no newline, insertion order) | SDK:`storage/__init__.py#L163-L222` | all | Accepted | Accepted |
| Raw 97-byte CA and ICA keys | SDK:`CHIPCryptoPAL.h#L526-L529` | `pms-ha` | Accepted | Accepted |
| X.509 DER `ExampleCARootCert1`, `ExampleCAIntermediateCert1` | SDK:`ExampleOperationalCredentialsIssuer.cpp#L239-L308` | `pms-ha` | Accepted (RCAC ID 1, ICAC ID 2) | Same |
| Matter TLV `f/1/r`, `f/1/i`, `f/1/n` | SDK:`CHIPDeviceController.cpp#L195-L212`; `CHIPCert.h#L81-L86` | `pms-ha`, certificate probe | Accepted with drift (F2) | Same |
| `f/1/m`, `g/fidx`, `g/lkgt`, `f/1/k/0`, `f/1/g` | SDK:`FabricTable.cpp#L48-L53`; `GroupDataProviderImpl.cpp` | `pms-ha` | Accepted | Accepted |
| Raw counters `g/gcc`, `g/gdc`; `g/gfl`; `g/icdfl` | SDK:`GroupPeerMessageCounter.cpp#L273-L315` | `pms-ha` | Accepted (ignored) | Same |
| Session resumption keys (`+`, `/`, `=` in keys) | SDK:`SimpleSessionResumptionStorage.cpp#L43-L215` | `edge-session-resumption` | Accepted (2 entries decoded) | Same |
| `repl-config.caList`, HA IDs 4939/2 | SDK:`CertificateAuthority.py#L123-L158`; ADD `run#L163-L171` | `pms-ha` | Accepted with `--vendorid 4939 --fabricid 2` | Same |
| Same storage started with the defaults | PMS:`stack.py#L139-L150` | `pms-ha-defaults` | Rejected: `LegacyMigration(FabricNotFound { vendor_id: 65521, fabric_id: 1 })` (F13) | Same |
| Multi-fabric `chip.json` | Observed | `pms-multi` | Accepted: Fabric index 2 for 4939/2, index 1 for 0xFFF1/1 | Same |
| Master layout (CA index 0) | SDK-MASTER:`CertificateAuthority.py#L271-L274` | `edge-zero-based-ca` | Accepted | Accepted |
| Rotated controller NOC, no `f/1/o` | SDK:`OpCredsBinding.cpp#L553-L604` | `pms-ha` | Accepted (NOC rotated again on migration) | Same |
| Default IPK | SDK:`OpCredsBinding.cpp#L629-L632` | HKDF check | Accepted (constant, F15) | Same |
| Node file name, `.json.backup` | PMS:`storage.py#L32-L43` | `pms-ha` | Accepted | Accepted |
| Truncated or missing main file | PMS:`storage.py#L106-L126` | `edge-main-*` | Accepted from backup (`loaded_from_backup_file: true`); startup then fails on `0/51/0` | Accepted from backup, served |
| Duplicate `vendor_info` keys | PMS:`vendor_info.py#L59-L112` | `pms-ha` | Accepted (last wins) | Same |
| Orphan `null` node | PMS:`device_controller.py#L192-L223` | `edge-null-node` | Rejected: `invalid type: null, expected struct LegacyNodeData`; startup fails (F10) | Same |
| `0/51/0` NetworkInterfaces | PMS interview reads every attribute | `pms-ha` | Rejected: startup fails with `Controller(Storage(Codec("expected value at line 1 column 1")))` (ticket 20) | Served unchanged |
| Octet strings (base64) | PMS:`json.py#L14`, `#L31` | `pms-ha` | Drift: double-encoded (ticket 21) | Served unchanged except `0/62/0` (F3) |
| Unsigned and signed integers, u64 above 2^63, enums, bitmaps | SDK:`tlv/__init__.py#L598-L641` | `pms-ha` | Served unchanged | Served unchanged |
| `null` | Same | `pms-ha` | Served unchanged | Served unchanged |
| Tag-keyed structs, lists of structs, other-Fabric entries | Same; PMS:`device_controller.py#L594` | `pms-ha` | Served unchanged except key order (F14) | Same |
| Non-ASCII strings | Same | `pms-ha` | Served unchanged | Served unchanged |
| `float32`, modeled (Eve `0x130AFC01`) | SDK:`tlv/__init__.py#L642-L653`; PMS:`json.py` | `pms-ha` | Drift: shortest `f32` form (F12) | Same |
| `float32` or double, unmodeled (`1/1037/*`, `1/305462273/0`) | Same | `pms-ha` | Drift: integer bit pattern (F1) | Same |
| NaN | orjson | `pms-ha` | Served unchanged (`null`) | Same |
| Epoch-typed (`0/56/0`) | Raw TLV | `pms-ha` | Drift: Unix time (F4) | Same |
| Error markers | SDK:`Attribute.py#L684-L695` | `pms-ha` | Drift: dropped (F6) | Same |
| Name-based pre-5.0 values | `python-matter-server@86af4c5`:`device_controller.py#L851-L889` | `edge-name-based` | Drift: structs served as `{}` | Drift: modeled ones converted to tag-based keys (better than python-matter-server, which serves them as stored); unmodeled ones still `{}` |
| `interview_version` 4, 5, 6 | PMS:`const.py#L9-L12` | `edge-name-based`, `mjs-fixture` | Served as stored; `< 6` queued for re-interview (F11) | Same |
| Node fields | PMS:`models.py#L76-L92` | `pms-ha` | Drift (F5, F7, F8; F14 for extra fields) | Same |
| MJS fixtures | MJS | `mjs-fixture` | Accepted; served with synthesized extras (F9); `is_bridge` `true` served `false` (F14) | Same |

Totals, compared value by value with the stored file (section 8.5):
- `7417a0d`, `pms-ha-no51`: 209 of 232 attributes served unchanged (67/75, 72/82, 70/75).
- `ae39f8f` and `2dd2e92`, `pms-ha` with `0/51/0`: 225 of 235 (72/76, 78/83, 75/76).

### 5.3 Findings

**F1. JSON floats in attributes the registry does not model are served as integer bit patterns.** Medium; new.
- **Cause.**
  - `json_value_to_tlv_value` turns a JSON number that is neither `u64` nor `i64` into `TlvValue::Unsigned((f as f32).to_bits())` (`legacy.rs#L2419-L2422`). The facade's `TlvValue` has no float variant (FACADE:`rs_matter.rs#L385-L394`).
  - For an attribute the registry does not model, `decode_tlv_unmodeled` serves `Unsigned` as that number (`codec.rs#L1557-L1561`).
- **Observed at all three commits.**
  - `1/1037/0` (CO2 MeasuredValue) `415.29998779296875` is served as `1137682022`.
  - `1/1037/2` `5000.0` is served as `1167867904`.
  - The vendor double `1/305462273/0` `0.1` is served as `1036831949`, after being truncated to `f32` first.
  - `0.0` is served as `0`.
- **Scope.**
  - `MeasuredValue` is `Nullable[float32]` in all ten Concentration Measurement clusters (1036, 1037, 1043, 1045, 1066 to 1071; checked in `home-assistant-chip-clusters` 2025.7.0). The registry models none of them (`codec.rs` has 36 `new_standard` clusters).
  - The same applies to `float32` or `double` vendor attributes outside the 18 modeled vendor clusters.
  - Ticket 21's registry path does not help, because unmodeled attributes keep the schema-less conversion.
- **Impact.** Air-quality sensors show absurd values until they report again, and Home Assistant records them in long-term statistics.

**F2. Migrated Fabric certificates are re-minted, so their identifiers no longer match what devices hold.** High, latent; new.
- **What python-matter-server devices hold.** The device's trusted root (`0/62/4`) is the SDK RCAC: subject `matter-rcac-id=1`, 2021-01-01 to 2030-12-30, SKI = SHA-1 of the key. The device's NOC chains through the SDK ICAC (section 2.3).
- **What migration does instead.**
  - `inject_fabric_credentials` builds a new RCAC with `Cac::from_secret_key(rcac_id, Some(fabric_id), ...)` and `CertValidity::default_operational()` (`legacy.rs#L1852-L1864`).
  - It also signs a new ICAC (`#L1886-L1902`), then a rotated controller NOC.
- **Observed** (certificate probe, section 8.3; decoded with the facade's `DecodedMatterCert`):
  - Migrated RCAC: subject `{rcac_id: 1, fabric_id: 2}`, `not_before` 700000000 and `not_after` 1331152000 (2022-03-07 to 2042-03-07), serial `0000000000000001`, SKID `d9aadcc8...`.
  - Migrated ICAC: subject `{icac_id: 2, fabric_id: 2}`, AKID `d9aadcc8...`.
  - SDK RCAC SKI: `d8a68293...`. The public keys are unchanged.
- **Why the key identifiers differ.**
  - FACADE `compute_key_identifier` is SHA-256 truncated to 20 bytes (FACADE:`rs_matter.rs#L337-L342`); the SDK uses SHA-1 (section 2.3).
  - Our spec-TLV decoder reads extension tag 2 as the subject key ID and 3 as the authority key ID (`legacy.rs#L1398-L1430`). The spec tags are 4 and 5 (SDK:`src/credentials/CHIPCert.h#L81-L86`). The real identifiers are never read, and every non-root certificate gets AKID = its own SKID (`#L1475-L1476`).
- **Why devices reject the chain.** CHIP chain validation looks up the issuer by subject DN and SKID equal to the AKID (SDK:`src/credentials/CHIPCert.cpp#L406`, `#L437-L445`). A device commissioned by python-matter-server therefore cannot chain our ICAC (AKID `d9aadcc8...`) to its RCAC (SKID `d8a68293...`), and CASE to every migrated device would fail.
- **More drift.**
  - Newly commissioned devices get an RCAC whose subject DN differs from the old devices' RCAC, which can break device-to-device CASE between old and new devices.
  - matterjs-server instead keeps the existing RCAC and ICAC and signs only a new NOC under them ([research 02](02-ble-proxy-legacy-migration-and-custom-clusters.md) section 2.1 item 5).
- **Why it is latent.** The `VirtualFabricNetwork` facade does not validate chains like a device. The upstream SHA-256 identifier is outside this repository (report it upstream; upstream is read-only here).

**F3. Unfiltered `0/62/0` is still double-encoded after ticket 21.** Medium; [ticket 27](../issues/27-migration-codec-fallback-per-element.md).
- python-matter-server interviews with `fabric_filtered=False` (PMS:`device_controller.py#L594`). Every device shared with another ecosystem therefore stores NOC entries such as `{"254": 2}` without the fabric-sensitive `noc`.
- The registry rejects the whole value, and the fallback stores the base64 as UTF-8.
- Observed at `ae39f8f` and `2dd2e92`: `0/62/0` is served base64-of-base64 for all three nodes, while `0/31/0` and `0/62/1` with the same layout are served correctly.

**F4. Epoch-typed attributes are served as Unix time.** Medium; [ticket 26](../issues/26-verify-epoch-attribute-representation-parity-on-ws.md).
- python-matter-server stores and serves raw Matter epoch values (`tlvAttributes`). Ticket 21's comment found that matterjs-server's `convertMatterToWebSocket` does the same.
- Observed at all three commits: `0/56/0` `784111777000000` is served as `1730796577000000`.
- This is a wire decision for [ADR-0002](../../../docs/adr/0002-websocket-session-multiplexing-adaptive-backpressure-and-cluster-codec-registry.md), not a loader bug, and it affects live values too.

**F5. Every migrated node is served `available: true` at startup.** Medium; new; not specific to migration.
- `build_commissioned_node_data` sets `available` when the node is not disconnected or its lifecycle state is `Operational` (`handler.rs#L3114-L3118`). Every migrated node is `Operational`.
- python-matter-server marks every node unavailable at startup until its subscription works (PMS:`device_controller.py#L219`).
- Observed: stored `false`, served `true`, with no device present. Verify whether this is intended.

**F6. Error markers are dropped.** Low; new.
- `is_skipped_legacy_attribute_marker` (`legacy.rs#L2361-L2367`) drops them.
- python-matter-server serves `{"TLVValue": null, "Reason": ...}` as stored, so a client sees "present, null" where we serve "absent".
- Observed: `1/6/16387` is missing.

**F7. Timestamps lose sub-seconds.**
- `parse_iso_timestamp` keeps whole seconds (`legacy.rs#L2462-L2510`). `get_date_as_string` always renders `.mmm000` (`codec.rs#L1182-L1195`).
- Observed: `2026-11-10T04:51:33.415909` is served as `2026-11-10T04:51:33.000000`, and `2024-01-15T10:30:00` as `2024-01-15T10:30:00.000000`.
- Low: `datetime.fromisoformat` reads both.

**F8. `attribute_subscriptions` is not migrated.** Low.
- `LegacyNodeData` parses it (`legacy.rs#L1649`), but nothing stores it, and the handler always serves `[]` (`handler.rs#L3135`).
- Observed: `[[1, 6, 0], [null, 6, null]]` is served as `[]`.

**F9. Nodes with missing attributes are served synthesized values.** Low.
- `build_commissioned_node_data` first fills BasicInformation from `PersistedBasicInfo` (`handler.rs#L2925-L2963`), whose migration defaults are vendor name `"Unknown"`, the server's `--vendorid`, product ID 1, and software version `"1.0"` (`legacy.rs#L2129-L2190`).
- It also fills Descriptor lists, defaults such as `<ep>/6/0` `false` (`handler.rs#L2965-L3017`), and a Fabrics entry with an empty root key `"1": ""` (`#L3019-L3034`). Only then does it overlay the stored attributes.
- Observed with `mjs-fixture` node 23, stored with `attributes: {}`: it was served 16 attributes, including `0/40/1` `"Unknown"` and `0/40/2` `4939`.
- Real python-matter-server files can hold such nodes after a failed strict load or interview. python-matter-server serves `{}` and re-interviews them.

**F10. An orphan `null` node aborts migration.** Low; legacy only.
- `nodes` is `BTreeMap<String, LegacyNodeData>` (`legacy.rs#L1688`), so `"8": null` fails both files: `invalid type: null, expected struct LegacyNodeData`.
- The Matter Server does not start.
- python-matter-server skips these entries and removes them (PMS:`device_controller.py#L192-L223`). Only files last written by a version before 5.3.0 can hold one.

**F11. The re-interview rule differs.** Low.
- We queue `interview_version < 6` (`legacy.rs#L1808-L1827`; `handler.rs#L1900`).
- python-matter-server re-interviews when the value is `!= 6` or attributes are empty (PMS:`device_controller.py#L1428-L1434`).
- A node last interviewed by 5.4.0 or 5.4.1 (value 7) or a version 6 node with no attributes is not re-interviewed by us.

**F12. Modeled `float32` values use the shortest `f32` form.** Low.
- `f32_to_json_number` prints `f32::to_string` (`codec.rs#L2134-L2145`).
- Observed: Eve `1/319486977/319422475` `1.2345000505447388` is served as `1.2345`, and `319422472` `229.6999969482422` as `229.7`.
- The `f32` value is identical. Live values get the same form, so ours is at least consistent.

**F13. A vendor or Fabric ID mismatch fails startup.** Info.
- Started with the defaults on Home Assistant storage, we fail with `FabricNotFound`.
- python-matter-server would create a second Fabric in the same CA (PMS:`stack.py#L139-L150`) and lose every device silently, so failing is safer.
- Deployment notes should say that add-on data needs `--vendorid 4939 --fabricid 2`.

**F14. Cosmetic differences.** Info.
- Struct keys are served in string order (`"254"` before `"3"`), which is the same JSON value.
- `0.0` in unmodeled attributes is served as `0`.
- `matter_version` and `endpoint_parents` are served in addition (schema 14).
- `is_bridge` is recomputed from any DeviceTypeList with 14 or 19, where python-matter-server checks endpoint 1 for 14. They agree on real data; the MJS fixture's inconsistent node 5 differs.

**F15. The IPK is assumed.** Info. `get_fabric_config` requires key set 0 but returns the constant `CHIP_DEFAULT_IPK` (`legacy.rs#L520-L526`, `#L629`). That is correct for every python-matter-server file (section 2.4). Checking the stored operational key against HKDF of the constant would turn a hypothetical non-default IPK into a clear error.

**F16. The CA set index is parsed as decimal** (`legacy.rs#L366`, `#L387`, `#L421`, `#L444`). The SDK writes `%` `PRIx64` (section 2.2). Indices 1 to 9 agree, and python-matter-server only uses 1. Info.

**Tickets 20 and 21 confirmed with real-format data.** At `7417a0d`, all realistic samples fail startup on `0/51/0` and every modeled octet string is double-encoded (`0/49/1`, `0/49/6`, `0/53/5`, `0/62/0`, `0/62/1` field 1, `0/62/4`). At `ae39f8f` (tickets 20 and 21 committed as `fc251c0` and `0e2759f`) both are fixed except F3.

---

## 6. Proposed follow-up tickets

This ticket may only write this note and its own Comments, so these are proposals for the Chief of Staff.

1. **F1**: carry `float32` and `double` through migration for attributes the registry does not model. Options: keep the original JSON of unmodeled attributes in a form the cache cannot mistake for TLV (`build_commissioned_node_data` already falls back to `serde_json::from_slice` of the record bytes when TLV decoding fails, but some JSON bytes decode as TLV); model the Concentration Measurement clusters in the registry; or ask upstream for a float `TlvValue`. Owner: `legacy.rs` and `codec.rs`. Test with `1/1037/0` and a vendor double.
2. **F2**: keep the python-matter-server RCAC and ICAC verbatim (as Matter TLV converted from the stored DER, with SDK key identifiers, subject DN, serial, and validity), and sign only the rotated NOC under them, as matterjs-server does. Fix `decode_chip_spec_tlv_cert` to read extension tags 4 and 5. Report the facade's SHA-256 key identifier upstream. Its acceptance test should check that the migrated ICAC's AKID and issuer DN match the SDK RCAC's SKI and subject.
3. **F3 and F4** are filed as tickets 27 and 26. Add this note's samples to them: unfiltered `0/62/0` with an other-Fabric entry `{"254": 2}`, and `0/56/0` stored as raw Matter epoch.
4. **F5 to F9 and F11**: decide and document the node-level fidelity of migrated nodes (`available` at startup, timestamp precision, `attribute_subscriptions`, error markers, synthesized defaults, the re-interview rule).
5. **F10**: skip `null` node entries with a warning instead of failing migration.
6. **F13**: add the add-on vendor and Fabric IDs to the deployment notes and to the `FabricNotFound` message.

---

## 7. Realistic synthetic fixture plan

### 7.1 Where

Add a new set, `fixtures/compat/python-matter-server-8.1.2/`, instead of extending `golden-storage/`:
- The golden set pins the upstream facade's own formats (`CertBuilder` TLV, `"hex:"` octets, PKCS#8 and SEC1 keys; see its [README](../../../fixtures/compat/golden-storage/README.md)).
- Its expectations are a regression guard for that path.
- The new set has a different generator (Python, pinned PyPI wheels) and different provenance.
- Land it as a commit of its own with no `Cargo.lock` or dependency change (guardrail 6, [`fixtures/compat/README.md`](../../../fixtures/compat/README.md) rules 2 to 4).
- Tickets 20 and 21 are committed (`fc251c0`, `0e2759f`), so the set can land now.

### 7.2 Contents

| Path in the set | Content | How it is produced |
|---|---|---|
| `storage-ha/chip.json` | 4939/2, started twice (rotated NOC, counters), plus the five session resumption keys of `edge-session-resumption` | python-matter-server `MatterStack` + `NewController` (`gen_chip.py`), then `PersistentStorage.SetSdkKey` |
| `storage-ha/<cfid>.json` and `.json.backup` | Nodes 5, 6, 7 of section 5.1 (Wi-Fi, Thread, bridge), started twice (duplicate `vendor_info` keys), fixed timestamps (one with zero microseconds) | `gen_nodes.py` through `StorageController`, `MatterNodeData`, `VendorInfo`, and the SDK `TLVWriter` and `TLVReader` |
| `storage-multi-fabric/chip.json`, `<cfid2>.json` | `(65521, 1)` then `(4939, 2)` in one CA; node file for Fabric 2 | `gen_chip.py` twice, `gen_nodes.py` |
| `expected/server-info.json` | `fabric_id`, `compressed_fabric_id`, `controller_node_id` per storage | See 7.3 |
| `expected/fabric-certificates.json` | RCAC and ICAC public keys, SKI and AKI (SHA-1), subject DNs, validity, IPK operational key | See 7.3 |
| `expected/nodes.json` | Every node field and attribute as python-matter-server serves it | See 7.3 |
| `expected/pending.json` | Paths and fields not yet asserted, each with its ticket (F1, F3 to F9, F11, F12) | From this note |
| `generator/` | `requirements.txt` (`python-matter-server[server]==8.1.2`), `sbx.sh`, `gen_chip.py`, `gen_nodes.py`, and `add_session_keys.py` (step 1 of `make_variants.py`) | Section 8; listed in `SHA256SUMS` |
| `SHA256SUMS`, `README.md` | Digests; provenance (wheel versions, sandbox, commands, date, commit) | `sha256sum` |

- **Generated at test time in scratch** (simple edits whose code should stay visible in the test): truncated or missing main file, an orphan `null` node, a name-based 4.x node, and the CA-index-0 layout.
- **Not committed:** the MJS fixtures, which are cited instead.

### 7.3 How expected values are derived independently

- **Compressed Fabric ID.** The SDK's own `GetCompressedFabricId()` during generation, cross-checked with Python `cryptography` HKDF over the X.509 RCAC key (both done here; section 2.4).
- **Server Info.** Fabric and vendor IDs from `caList` and `f/<idx>/m`, decoded with the SDK `TLVReader`. The Controller Node ID from the NOC (112233).
- **Certificates and IPK.** Python `cryptography` over the DER certificates: SKI = SHA-1 of the key, AKI chain, subject and issuer DNs, validity. The IPK operational key is HKDF of `"temporary ipk 01"`.
- **Attributes.** `expected/nodes.json` is the node file's own content, round-tripped with orjson. python-matter-server serves exactly what it stored, so this needs no Rust code. Choices that deviate on purpose (ADR-0002 epoch, timestamp format, `matter_version`) are recorded per path in `expected/pending.json` with the deciding ticket or ADR, and never recomputed by our code.

### 7.4 Tests that should use it

- **New end-to-end test** `crates/matter-rs-server/tests/compat_python_matter_server_storage_e2e.rs` through `MatterServer` + `MatterWsClient` + `VirtualFabricNetwork`.
  - Migrate `storage-ha` with `--vendorid 4939 --fabricid 2` and assert Server Info, then `start_listening` and `read_attribute` against `expected/nodes.json` for every path not in `pending.json`. Fail when a pending path starts to match, so the list only shrinks.
  - Migrate `storage-multi-fabric` once per Fabric.
  - Run the scratch variants for backup fallback and the `null` node, the latter after F10 is decided.
  - Check that `fixtures/` stays byte-identical.
- **New module-level test file** in `crates/rs-matter-ws-controller/tests/`, so it does not collide with tickets editing `config_legacy_and_loaders.rs`.
  - `ChipConfigData` key inventory and session resumption decoding, Fabric selection, and CA index handling.
  - After F2's ticket: the migrated RCAC and ICAC keep the SDK SKI and AKI and subject DN.
- **`compat_golden_storage_e2e`** stays as it is.

### 7.5 Inputs that must wait

- `0/51/0` and modeled base64 octet strings no longer wait: tickets 20 and 21 landed in `fc251c0` and `0e2759f` (verified at `2dd2e92`).
- `0/62/0` with other-Fabric entries (F3), unmodeled floats (F1), `0/56/0` (F4), error markers (F6), and node fields (F5, F7, F8) stay in the files but in `pending.json` until their tickets close.
- Certificate assertions wait for F2.

### 7.6 No real secrets

- Every key and certificate comes from a fresh run in a sandbox without network.
- The DCL vendor fetch is skipped, so only python-matter-server's built-in vendors 65521 and 4939 appear.
- SSIDs, labels, serials, and other-Fabric IDs are synthetic, and no strings contain U+2013 or U+2014.
- The CHIP stack writes `/data/chip_*.ini` and `/tmp/chip_kvs`, so the generator must run with those paths redirected (bubblewrap or a container), never on the host's `/data` or `/tmp`.

---

## 8. Reproducing the probes

Scratch root `A=/home/gp/Projects/matter-rs-server/target/agent-23` (never committed).

### 8.1 Tree copies and wheels

```sh
cd /home/gp/Projects/matter-rs-server
mkdir -p target/agent-23/tree-7417a0d && git archive 7417a0d | tar -x -C target/agent-23/tree-7417a0d
ln -sfn /home/gp/Projects/matter-rs target/agent-23/matter-rs   # resolves ../matter-rs from the copy
python3 -m venv target/agent-23/venv
target/agent-23/venv/bin/pip install "python-matter-server[server]==8.1.2"   # chip 2025.7.0, orjson 3.11.5
mkdir -p target/agent-23/sbx/data target/agent-23/sbx/tmp
```

Use a separate `CARGO_TARGET_DIR` per tree copy (`target/agent-23/cargo`, `cargo-wt`, `cargo-head`). Cargo treats copies of the same workspace as the same packages and reports a copied tree "Fresh" against another copy's artifacts.

### 8.2 Samples

```sh
cd $A
gen/sbx.sh venv/bin/python gen/gen_chip.py samples/pms-ha 4939 2      # run twice: second start rotates f/1/n
gen/sbx.sh venv/bin/python gen/gen_nodes.py samples/pms-ha <cfid> 2    # <cfid> printed by gen_chip.py
gen/sbx.sh venv/bin/python gen/gen_chip.py samples/pms-multi 0xFFF1 1
gen/sbx.sh venv/bin/python gen/gen_chip.py samples/pms-multi 4939 2
gen/sbx.sh venv/bin/python gen/gen_nodes.py samples/pms-multi <cfid2> 2
gen/sbx.sh venv/bin/python gen/make_variants.py
venv/bin/python gen/strip51.py samples/pms-ha samples/pms-ha-no51 <cfid>
```

### 8.3 Migration probe

Add `crates/matter-rs-server/tests/probe23_legacy_formats.rs` to the scratch copy only. For each case in `gen/cases.json` (name, storage directory, vendor ID, Fabric ID, paths to read), it:
- copies the storage into `$A/run/<name>/storage`;
- records `ChipConfigData::load`, `get_fabric_config` and `select_fabric`, and `LegacyDataLoader::load_server_file_by_compressed_fabric_id`;
- starts `MatterServerBuilder::new(CliOptions::parse_from(["matter-server", "--storage-path", <dir>, "--port", "0", "--listen-address", "127.0.0.1", "--vendorid", <v>, "--fabricid", <f>]))` with `.with_virtual_network(...)`;
- writes the `legacy_migration_report()` and the raw `send_command` results of `ServerInfo`, `StartListening`, and `ReadAttribute` (or the start error) to `$A/out-<state>/<name>.json`.

A second test feeds `ChipConfigData::select_fabric(4939, 2)` to `LegacyDataInjector::inject_fabric_credentials(&MemoryControllerStore::new(), &PlaintextSeal::new_for_testing(), &cfg)` and decodes `meta.rcac_tlv` and `meta.icac_tlv` with `DecodedMatterCert::decode_tlv` (F2).

```sh
cd $A/tree-7417a0d
PROBE23_CASES=$A/gen/cases.json PROBE23_RUN_DIR=$A/run PROBE23_OUT_DIR=$A/out-7417a0d \
  CARGO_TARGET_DIR=$A/cargo cargo test -p matter-rs-server --test probe23_legacy_formats --locked --offline -- --nocapture
PROBE23_CERT_STORAGE=$A/samples/pms-ha PROBE23_CERT_OUT=$A/out-7417a0d/certs.json \
  CARGO_TARGET_DIR=$A/cargo cargo test -p matter-rs-server --test probe23_legacy_formats --locked --offline probe23_migrated_fabric_certificates
```

For `ae39f8f` and `2dd2e92`, extract `git archive <commit> Cargo.toml Cargo.lock crates/*/Cargo.toml crates/*/src` into `$A/tree-<commit>`, add the same test file, and run with a separate `CARGO_TARGET_DIR` per tree (`$A/cargo-wt`, `$A/cargo-head`).

### 8.4 Sample generators (as run)

The scripts are reproduced in section 8.6.

### 8.5 Comparison

```sh
venv/bin/python gen/compare.py samples/pms-ha-no51/<cfid>.json out-7417a0d/pms-ha-no51.json
venv/bin/python gen/compare.py samples/pms-ha/<cfid>.json out-wt/pms-ha.json
venv/bin/python gen/compare.py samples/mjs-fixture/1834168461689331962.json out-7417a0d/mjs-fixture.json
```

### 8.6 Scripts

`sbx.sh`:

```sh
#!/bin/sh
# Run a command with /data and /tmp redirected to scratch dirs under target/agent-23/sbx (CHIP SDK writes /data/*.ini and /tmp/chip_kvs).
A=/home/gp/Projects/matter-rs-server/target/agent-23
exec bwrap --ro-bind /usr /usr --symlink usr/lib /lib --symlink usr/lib64 /lib64 --symlink usr/bin /bin --symlink usr/bin /sbin \
  --ro-bind /etc /etc --proc /proc --dev /dev \
  --bind "$A" "$A" --bind "$A/sbx/data" /data --bind "$A/sbx/tmp" /tmp \
  --unshare-net --unshare-pid --die-with-parent --chdir "$A" "$@"
```

`gen_chip.py`:

```python
"""Start the python-matter-server 8.1.2 MatterStack once (as matter_server/server/stack.py and sdk.py do) to write chip.json."""
import json
import logging
import os
import sys
import types

from matter_server.server.stack import MatterStack

storage_path, vendor_id, fabric_id = sys.argv[1], int(sys.argv[2], 0), int(sys.argv[3], 0)
os.makedirs(storage_path, exist_ok=True)
paa_dir = os.path.join(storage_path, "credentials")
os.makedirs(paa_dir, exist_ok=True)
logging.basicConfig(level=logging.WARNING)

server = types.SimpleNamespace(storage_path=storage_path, vendor_id=vendor_id, fabric_id=fabric_id)
stack = MatterStack(server, bluetooth_adapter_id=None, enable_server_interactions=True)
ctrl = stack.fabric_admin.NewController(paaTrustStorePath=str(paa_dir))
info = {
    "compressed_fabric_id": ctrl.GetCompressedFabricId(),
    "controller_node_id": ctrl.nodeId,
    "fabric_id": ctrl.fabricId,
    "ca_index": stack.fabric_admin.caIndex,
}
print(json.dumps(info), flush=True)
sys.stdout.flush()
os._exit(0)
```

`gen_nodes.py`:

```python
"""Write a <compressed_fabric_id>.json node file with python-matter-server 8.1.2's own code paths.

Attribute values go through the CHIP SDK 2025.7.0 TLV writer and the same TLVReader call the SDK's
read transaction uses for `tlvAttributes` (chip/clusters/Attribute.py handleAttributeData), then
python-matter-server's parse_attributes_from_read_result, MatterNodeData, StorageController and
VendorInfo. Every key, certificate, and identifier is synthetic.
"""
import asyncio
import base64
import json
import math
import sys
import types
from datetime import datetime

from chip.clusters.Attribute import ValueDecodeFailure
from chip.interaction_model import InteractionModelError, Status
from chip.tlv import TLVReader, TLVWriter, float32, uint

from matter_server.common.models import MatterNodeData
from matter_server.server.const import DATA_MODEL_SCHEMA_VERSION
from matter_server.server.helpers.attributes import parse_attributes_from_read_result
from matter_server.server.storage import StorageController
from matter_server.server.vendor_info import VendorInfo

storage_path = sys.argv[1]
cfid = int(sys.argv[2])
starts = int(sys.argv[3]) if len(sys.argv) > 3 else 2

chip_json = json.load(open(f"{storage_path}/chip.json"))["sdk-config"]
RCAC_TLV = base64.b64decode(chip_json["f/1/r"])
ICAC_TLV = base64.b64decode(chip_json["f/1/i"])
NOC_TLV = base64.b64decode(chip_json["f/1/n"])  # stand-in for a device NOC (same issuer and format)
ROOT_PUB = base64.b64decode(chip_json["ExampleOpCredsCAKey1"])[:65]
OTHER_ROOT_PUB = bytes.fromhex(
    "04" + "11" * 32 + "22" * 32
)  # synthetic second-admin root key bytes (format only)


def sdk_tlv_cache_value(value):
    """Encode like a device would, decode like handleAttributeData does."""
    writer = TLVWriter()
    writer.put(None, value)
    return TLVReader(bytes(writer.encoding)).get().get("Any", {})


def err(status):
    return ValueDecodeFailure(None, InteractionModelError(status))


def ep_attrs(spec):
    out = {}
    for path, value in spec.items():
        ep, cl, at = path
        out.setdefault(ep, {}).setdefault(cl, {})[at] = (
            value if isinstance(value, ValueDecodeFailure) else sdk_tlv_cache_value(value)
        )
    return out


def global_attrs(ep, cl, attr_ids, fmap=0, rev=1):
    return {
        (ep, cl, 65532): uint(fmap),
        (ep, cl, 65533): uint(rev),
        (ep, cl, 65528): [],
        (ep, cl, 65529): [],
        (ep, cl, 65531): [uint(a) for a in list(attr_ids) + [65528, 65529, 65531, 65532, 65533]],
    }


def root_endpoint(node_id, network, label=""):
    a = {
        (0, 29, 0): [{0: uint(22), 1: uint(3)}],
        (0, 29, 1): [uint(c) for c in (29, 31, 40, 48, 49, 51, 60, 62, 63)],
        (0, 29, 2): [],
        (0, 29, 3): [uint(1)],
        (0, 31, 0): [
            {1: uint(5), 2: uint(2), 3: [uint(112233)], 4: None, 254: uint(1)},
            {254: uint(2)},  # other fabric: fabric-sensitive fields omitted (fabric_filtered=False)
        ],
        (0, 31, 2): uint(4),
        (0, 31, 3): uint(3),
        (0, 31, 4): uint(4),
        (0, 40, 0): uint(17),
        (0, 40, 1): "Example Vendor",
        (0, 40, 2): uint(0xFFF1),
        (0, 40, 3): "Example Plug",
        (0, 40, 4): uint(0x8001),
        (0, 40, 5): label,
        (0, 40, 6): "DE",
        (0, 40, 7): uint(1),
        (0, 40, 8): "1.0",
        (0, 40, 9): uint(10010),
        (0, 40, 10): "1.0.1",
        (0, 40, 15): f"SN-{node_id:04d}",
        (0, 40, 18): f"UID-{node_id:08X}",
        (0, 40, 19): {0: uint(3), 1: uint(65535)},
        (0, 40, 21): uint(0x01040000),
        (0, 40, 22): uint(1),
        (0, 48, 0): uint(0),
        (0, 48, 1): {0: uint(60), 1: uint(900)},
        (0, 48, 2): uint(2),
        (0, 48, 3): uint(2),
        (0, 48, 4): True,
        (0, 60, 0): uint(0),
        (0, 60, 1): None,
        (0, 60, 2): None,
        (0, 62, 0): [{1: NOC_TLV, 2: ICAC_TLV, 254: uint(1)}, {254: uint(2)}],
        (0, 62, 1): [
            {1: ROOT_PUB, 2: uint(4939), 3: uint(2), 4: uint(node_id), 5: "Home", 254: uint(1)},
            {1: OTHER_ROOT_PUB, 2: uint(4937), 3: uint(0xF4B1C2D3E4F50617), 4: uint(0x9C3A5E7F01234567), 5: "", 254: uint(2)},
        ],
        (0, 62, 2): uint(5),
        (0, 62, 3): uint(2),
        (0, 62, 4): [RCAC_TLV, RCAC_TLV[::-1]],
        (0, 62, 5): uint(1),
        (0, 63, 0): [],
        (0, 63, 1): [],
        (0, 63, 2): uint(3),
        (0, 63, 3): uint(3),
    }
    if network == "wifi":
        a.update({
            (0, 49, 0): uint(1),
            (0, 49, 1): [{0: b"ExampleWiFi", 1: True}],
            (0, 49, 2): uint(10),
            (0, 49, 3): uint(20),
            (0, 49, 4): True,
            (0, 49, 5): uint(0),
            (0, 49, 6): b"ExampleWiFi",
            (0, 49, 7): None,
            (0, 49, 65532): uint(1),
            (0, 51, 0): [{0: "wlan0", 1: True, 2: None, 3: None, 4: bytes.fromhex("02c0ffee0005"),
                          5: [bytes.fromhex("c0a8010a")],
                          6: [bytes.fromhex("fe8000000000000000c0fffffeee0005"), bytes.fromhex("fd12345678900001021122fffe334455")],
                          7: uint(1)}],
            (0, 51, 1): uint(7),
            (0, 51, 2): uint(86400),
            (0, 51, 3): uint(1234),
            (0, 51, 4): uint(1),
            (0, 51, 8): False,
        })
    else:
        a.update({
            (0, 49, 0): uint(1),
            (0, 49, 1): [{0: bytes.fromhex("dead00beef00cafe"), 1: True}],
            (0, 49, 4): True,
            (0, 49, 5): uint(0),
            (0, 49, 6): bytes.fromhex("dead00beef00cafe"),
            (0, 49, 7): None,
            (0, 49, 65532): uint(2),
            (0, 51, 0): [{0: "", 1: True, 2: None, 3: None, 4: bytes.fromhex("8e2f1a0b3c4d5e6f"),
                          5: [], 6: [bytes.fromhex("fdde ad00 beef 0000 0000 00ff fe00 1c00".replace(" ", ""))],
                          7: uint(4)}],
            (0, 51, 1): uint(3),
            (0, 51, 2): uint(3600),
            (0, 51, 4): uint(0),
            (0, 51, 8): False,
            (0, 53, 0): uint(15),
            (0, 53, 1): uint(2),
            (0, 53, 2): "ExampleThread",
            (0, 53, 3): uint(0x1234),
            (0, 53, 4): uint(0xDEAD00BEEF00CAFE),
            (0, 53, 5): bytes.fromhex("fddead00beef0000"),
            (0, 53, 6): uint(0),
            (0, 53, 7): [{0: uint(0xF2A1B3C4D5E6F708), 1: uint(12), 2: uint(0x5C00), 3: uint(1234), 4: uint(56),
                          5: uint(255), 6: -70, 7: -68, 8: uint(0), 9: uint(0), 10: True, 11: True, 12: True, 13: False}],
            (0, 53, 8): [],
            (0, 53, 65532): uint(15),
            (0, 56, 0): uint(784111777000000),
            (0, 56, 1): uint(4),
        })
    return a


def nodes_spec():
    plug = root_endpoint(5, "wifi", label="Küche 💡")
    plug.update({
        (1, 3, 0): uint(0),
        (1, 3, 1): uint(2),
        (1, 6, 0): True,
        (1, 6, 16384): True,
        (1, 6, 16385): uint(0),
        (1, 6, 16386): uint(0),
        (1, 6, 16387): err(Status.UnsupportedAttribute),
        (1, 29, 0): [{0: uint(266), 1: uint(3)}],
        (1, 29, 1): [uint(3), uint(6), uint(29), uint(0x130AFC01)],
        (1, 29, 2): [],
        (1, 29, 3): [],
        (1, 0x130AFC01, 0x130A000A): float32(23.5),
        (1, 0x130AFC01, 0x130A000B): float32(1.2345),
        (1, 0x130AFC01, 0x130A0008): float32(229.7),
    })
    plug.update(global_attrs(1, 6, (0, 16384, 16385, 16386, 16387), fmap=1, rev=6))
    sensor = root_endpoint(6, "thread")
    sensor.update({
        (1, 29, 0): [{0: uint(770), 1: uint(2)}, {0: uint(0x2C), 1: uint(1)}],
        (1, 29, 1): [uint(3), uint(29), uint(1026), uint(1037)],
        (1, 29, 2): [],
        (1, 29, 3): [],
        (1, 1026, 0): 2150,
        (1, 1026, 1): -4000,
        (1, 1026, 2): 12500,
        (1, 1037, 0): float32(415.3),
        (1, 1037, 1): float32(0.0),
        (1, 1037, 2): float32(5000.0),
        (1, 1037, 8): uint(0),
        (1, 1037, 9): uint(0),
        (1, 1037, 65532): uint(1),
        (1, 0x1234FC01, 0): 0.1,  # unmodeled vendor attribute holding a double
        (1, 0x1234FC01, 1): bytes.fromhex("00ff10"),
        (1, 0x1234FC01, 2): {0: "x", 1: uint(5), 2: bytes.fromhex("fb")},
        (1, 0x1234FC01, 3): float32(float("nan")),
    })
    bridge = root_endpoint(7, "wifi")
    bridge.update({
        (0, 29, 3): [uint(1), uint(2), uint(3)],
        (1, 29, 0): [{0: uint(14), 1: uint(1)}],
        (1, 29, 1): [uint(29)],
        (1, 29, 2): [],
        (1, 29, 3): [uint(2), uint(3)],
        (2, 29, 0): [{0: uint(19), 1: uint(1)}, {0: uint(256), 1: uint(3)}],
        (2, 29, 1): [uint(6), uint(29), uint(57)],
        (2, 29, 2): [],
        (2, 29, 3): [],
        (2, 57, 5): "Living Room Lamp",
        (2, 57, 17): True,
        (2, 57, 18): "bridged-2",
        (2, 6, 0): False,
        (3, 29, 0): [{0: uint(19), 1: uint(1)}, {0: uint(770), 1: uint(2)}],
        (3, 29, 1): [uint(29), uint(57), uint(1026)],
        (3, 29, 2): [],
        (3, 29, 3): [],
        (3, 57, 5): "Hall Sensor",
        (3, 57, 17): False,
        (3, 1026, 0): None,
    })
    return {5: plug, 6: sensor, 7: bridge}


async def one_start(start_no):
    loop = asyncio.get_running_loop()
    server = types.SimpleNamespace(
        storage_path=storage_path,
        loop=loop,
        device_controller=types.SimpleNamespace(compressed_fabric_id=cfid),
    )
    storage = StorageController(server)
    server.storage = storage
    await storage.start()
    vendor_info = VendorInfo(server)
    vendor_info._load_vendors()  # DCL fetch skipped (no network); built-ins use int keys
    vendor_info._save_vendors()
    if start_no == 1:
        for node_id, spec in nodes_spec().items():
            attrs = parse_attributes_from_read_result(ep_attrs(spec))
            now = datetime.utcnow()
            node = MatterNodeData(
                node_id=node_id,
                date_commissioned=datetime(2024, 1, 15, 10, 30, 0) if node_id == 7 else now,
                last_interview=now,
                interview_version=DATA_MODEL_SCHEMA_VERSION,
                available=False,
                attributes=attrs,
            )
            if node_id == 5:
                node.attribute_subscriptions = {(1, 6, 0), (None, 6, None)}
            if attr_data := node.attributes.get("1/29/0"):
                node.is_bridge = any(x[0] == 14 for x in attr_data)
            storage.set("nodes", value=node, subkey=str(node_id), force=True)
        storage.set("last_node_id", 7, force=True)
    # let the immediate saves that set(force=True) scheduled finish, then stop like the server does
    await asyncio.sleep(0)
    await asyncio.gather(*[t for t in asyncio.all_tasks() if t is not asyncio.current_task()])
    await storage.stop()
    if storage._timer_handle is not None:
        storage._timer_handle.cancel()


async def main():
    for start_no in range(1, starts + 1):
        await one_start(start_no)


asyncio.run(main())
print("ok")
```

`make_variants.py`:

```python
"""Derive edge-case storage variants from the generated python-matter-server 8.1.2 samples.

chip.json edits go through the CHIP SDK 2025.7.0 PersistentStorage writer (SetSdkKey,
DeleteSdkKey, SetReplKey) so formatting and encoding stay the SDK's own. Node file edits are
textual so python-matter-server's formatting (and its duplicate vendor_info keys) survive.
"""
import base64
import os
import shutil

import chip.native

chip.native.Init(999)
from chip.storage import PersistentStorage  # noqa: E402
from chip.tlv import TLVWriter, uint  # noqa: E402

S = "samples"
CFID = "18078348201699824477"


def tlv(value):
    writer = TLVWriter()
    writer.put(None, value)
    return bytes(writer.encoding)


def clone(src, dst):
    shutil.rmtree(dst, ignore_errors=True)
    shutil.copytree(src, dst)


def edit_text(path, old, new):
    text = open(path, encoding="utf-8").read()
    assert old in text, (path, old)
    open(path, "w", encoding="utf-8").write(text.replace(old, new, 1))


# 1. Session resumption keys as SimpleSessionResumptionStorage writes them (synthetic secrets).
clone(f"{S}/pms-ha", f"{S}/edge-session-resumption")
ps = PersistentStorage(f"{S}/edge-session-resumption/chip.json")
entries = {
    5: bytes.fromhex("fbefbeffffff00112233445566778899"),
    6: bytes.fromhex("3e3e3e3f3f3f0a0b0c0d0e0f10111213"),
}
ps.SetSdkKey("g/sri", tlv([{1: uint(1), 2: uint(n)} for n in entries]))
for node_id, rid in entries.items():
    ps.SetSdkKey(f"f/1/s/{node_id >> 32:08X}{node_id & 0xFFFFFFFF:08X}",
                 tlv({3: rid, 4: bytes(range(32)), 5: bytes(12)}))
    ps.SetSdkKey(f"g/s/{base64.b64encode(rid).decode()}", tlv({1: uint(1), 2: uint(node_id)}))
ps.Shutdown() if hasattr(ps, "Shutdown") else None

# 2. Upstream master layout (connectedhomeip d7dbf9a, after v1.4.2.0): CA index 0, caList "0".
clone(f"{S}/pms-ha", f"{S}/edge-zero-based-ca")
ps = PersistentStorage(f"{S}/edge-zero-based-ca/chip.json")
for prefix in ("ExampleOpCredsCAKey", "ExampleOpCredsICAKey", "ExampleCARootCert", "ExampleCAIntermediateCert"):
    value = ps.GetSdkKey(f"{prefix}1")
    ps.DeleteSdkKey(f"{prefix}1")
    ps.SetSdkKey(f"{prefix}0", value)
ca_list = ps.GetReplKey("caList")
ps.SetReplKey("caList", {"0": ca_list["1"]})

# 3. Orphan `null` node (python-matter-server before the cleanup in DeviceController.start).
clone(f"{S}/pms-ha", f"{S}/edge-null-node")
for name in (f"{CFID}.json", f"{CFID}.json.backup"):
    edit_text(f"{S}/edge-null-node/{name}", '"nodes": {\n', '"nodes": {\n    "8": null,\n')

# 4. Main file truncated (non-atomic write in python-matter-server <= 6.6.1), valid backup.
clone(f"{S}/pms-ha", f"{S}/edge-main-truncated")
path = f"{S}/edge-main-truncated/{CFID}.json"
data = open(path, "rb").read()
open(path, "wb").write(data[: len(data) // 2])

# 5. Main file missing, backup present.
clone(f"{S}/pms-ha", f"{S}/edge-main-missing")
os.remove(f"{S}/edge-main-missing/{CFID}.json")

# 6. Node interviewed by python-matter-server <= 4.x (cluster-object values, name-based struct keys).
clone(f"{S}/pms-ha", f"{S}/edge-name-based")
node9 = """    "9": {
      "node_id": 9,
      "date_commissioned": "2023-06-01T08:00:00.123456",
      "last_interview": "2023-06-01T08:00:00.123456",
      "interview_version": 4,
      "available": false,
      "is_bridge": false,
      "attributes": {
        "0/29/0": [{"deviceType": 22, "revision": 1}],
        "0/40/1": "Example Vendor",
        "0/40/19": {"caseSessionsPerFabric": 3, "subscriptionsPerFabric": 3},
        "0/62/1": [{"rootPublicKey": "BBERERERERERERERERERERERERERERERERERERERERERIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIg==", "vendorId": 4939, "fabricId": 2, "nodeId": 9, "label": "Home", "fabricIndex": 1}]
      },
      "attribute_subscriptions": []
    },
"""
edit_text(f"{S}/edge-name-based/{CFID}.json", '"nodes": {\n', '"nodes": {\n' + node9)
print("ok")
```

`strip51.py`:

```python
"""Variant without General Diagnostics 0/51/0 (ticket 20 blocks startup at 7417a0d), re-dumped with python-matter-server's json_dumps."""
import shutil, sys
import orjson
from matter_server.common.helpers.json import json_dumps
src, dst, cfid = sys.argv[1], sys.argv[2], sys.argv[3]
shutil.rmtree(dst, ignore_errors=True)
shutil.copytree(src, dst)
for suffix in (".json", ".json.backup"):
    path = f"{dst}/{cfid}{suffix}"
    data = orjson.loads(open(path, "rb").read())
    for node in data["nodes"].values():
        if node:
            node["attributes"].pop("0/51/0", None)
    open(path, "w", encoding="utf-8").write(json_dumps(data))
print("ok")
```

`compare.py`:

```python
"""Compare what /ws served after migration with what python-matter-server stored (and served)."""
import json
import sys

import orjson  # python-matter-server's own JSON library (keeps the last duplicate key, like PMS)

node_file, probe_out = sys.argv[1], sys.argv[2]
stored = orjson.loads(open(node_file, "rb").read())["nodes"]
out = json.load(open(probe_out))
served = {str(n["node_id"]): n for n in out["start_listening"]}
for node_id, node in stored.items():
    if node is None:
        continue
    s = served.get(node_id)
    if s is None:
        print(f"node {node_id}: NOT SERVED")
        continue
    for field in ("date_commissioned", "last_interview", "interview_version", "available", "is_bridge", "attribute_subscriptions"):
        if node.get(field) != s.get(field):
            print(f"node {node_id} field {field}: stored {json.dumps(node.get(field))} served {json.dumps(s.get(field))}")
    extra_fields = sorted(set(s) - set(node))
    if extra_fields:
        print(f"node {node_id} extra fields served: {extra_fields}")
    same = 0
    for path, value in node["attributes"].items():
        if path not in s["attributes"]:
            print(f"node {node_id} {path}: MISSING (stored {json.dumps(value, ensure_ascii=False)[:120]})")
        elif s["attributes"][path] == value and json.dumps(s["attributes"][path]) != json.dumps(value):
            kind = "struct keys served in another order" if isinstance(value, (dict, list)) else f"number written as {json.dumps(s['attributes'][path])}"
            print(f"node {node_id} {path}: equal value, {kind}")
            same += 1
        elif s["attributes"][path] != value:
            print(f"node {node_id} {path}: stored {json.dumps(value, ensure_ascii=False)[:150]} served {json.dumps(s['attributes'][path], ensure_ascii=False)[:150]}")
        else:
            same += 1
    for path in sorted(set(s["attributes"]) - set(node["attributes"])):
        print(f"node {node_id} {path}: EXTRA served {json.dumps(s['attributes'][path])[:120]}")
    print(f"node {node_id}: {same} of {len(node['attributes'])} stored attributes served unchanged")
```

Core of `probe23_legacy_formats.rs` (scratch copy only; helpers that copy directories and summarize `ChipConfigData` omitted):

```rust
let options = CliOptions::parse_from([
    "matter-server", "--storage-path", storage.to_str().unwrap(), "--port", "0",
    "--listen-address", "127.0.0.1", "--vendorid", &vendor_id.to_string(),
    "--fabricid", &fabric_id.to_string(),
])
.unwrap();
let vnet = Arc::new(VirtualFabricNetwork::new());
match MatterServerBuilder::new(options)
    .with_virtual_network(Arc::clone(&vnet))
    .with_legacy_debounce_delay(Duration::from_millis(40))
    .start()
    .await
{
    Err(e) => out.insert("start_error".into(), json!(format!("{e:?}"))),
    Ok(server) => {
        out.insert("migration_report".into(), json!(format!("{:?}", server.legacy_migration_report())));
        let client = MatterWsClient::connect(&server.ws_url().unwrap()).await.unwrap();
        out.insert("server_info".into(), client.send_command(ApiCommand::ServerInfo, None).await.unwrap());
        out.insert("start_listening".into(), client.send_command(ApiCommand::StartListening, None).await.unwrap());
        for (node_id, paths) in read_spec {
            let args = json!({"node_id": node_id.parse::<u64>().unwrap(), "attribute_path": paths});
            reads.insert(node_id.clone(), client.send_command(ApiCommand::ReadAttribute, Some(args)).await.unwrap());
        }
        server.stop().await.unwrap();
    }
}

// Certificate probe (F2)
let cfg = ChipConfigData::load(storage.join("chip.json")).unwrap();
let (_, fabric) = cfg.select_fabric(4939, 2).unwrap();
let (_authority, meta, _noc) = LegacyDataInjector::inject_fabric_credentials(
    &MemoryControllerStore::new(), &PlaintextSeal::new_for_testing(), &fabric).await.unwrap();
let rcac = DecodedMatterCert::decode_tlv(&meta.rcac_tlv).unwrap();   // subject, validity, SKID, AKID
```

`gen/cases.json` lists, per case, `name`, `storage_dir`, `vendor_id`, `fabric_id`, and an optional `read` map of node ID to attribute paths (section 5.1 names the cases).

---

## 9. Not verified

- **Real installations.** No python-matter-server storage from a real installation was inspected; formats come from source and from running the pinned code without devices. Interview results of real devices (attribute sets, error statuses) are modeled, not captured.
- **Old node files.** Node-file shapes of python-matter-server 1.x and 2.x were only skimmed (section 3.7). The name-based sample imitates 4.x storage from its source (`python-matter-server@86af4c5`:`matter_server/server/device_controller.py#L851-L889`, `matter_server/common/helpers/json.py#L32-L33`), not from a run of 4.x.
- **Python and orjson versions.** The samples ran on Python 3.14 with the pinned wheels (orjson 3.11.5). python-matter-server's container uses an older Python, but the formats come from orjson and the SDK, not from the interpreter.
- **`g/lkgt` value.** Why the 2025.7.0 wheel seeds `g/lkgt` with 2023-10-14 was not traced beyond `GetFirmwareBuildChipEpochTime`.
- **F2 on real devices.** F2 is derived from the SDK's chain rules and the decoded certificates; no real device or CHIP SDK chain validation was run against the migrated chain.
- **The `ae39f8f` run** used a working-tree snapshot, not `git archive`; it is byte-identical to `ae39f8f` in every compiled file (section 8.3).
