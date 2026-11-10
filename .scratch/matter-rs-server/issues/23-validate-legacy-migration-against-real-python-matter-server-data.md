# Validate Legacy Data Store Migration Against Real python-matter-server and CHIP SDK Formats

Status: closed
Type: research
Blocked by: none

Follow [Parallel Work in One Shared Working Tree](../../../docs/agents/parallel-work.md).

## Question

Which `chip.json` and `<compressed_fabric_id>.json` formats do python-matter-server and the CHIP SDK it pins actually write, established from primary sources (source code at pinned commits, plus example files whose origin is known)? Does our Legacy Data Store migration (`ChipConfigData`, `LegacyDataLoader`, and `LegacyDataInjector` in `crates/rs-matter-ws-controller/src/legacy.rs`) accept each of them and serve every migrated value on `/ws` as python-matter-server served it?

1. **Versions:** which CHIP SDK versions (`home-assistant-chip-core` and `home-assistant-chip-clusters`) have python-matter-server releases pinned, and which of them changed the `chip.json` layout or encodings?
2. **`chip.json`:** for those versions:
   - the class that writes the file: the `sdk-config` and `repl-config` sections, the base64 alphabet and padding, and the JSON formatting;
   - the full key inventory;
   - the certificate format of `f/<idx>/r`, `f/<idx>/i`, and `f/<idx>/n` (Matter TLV) and of `ExampleCARootCert<N>` and `ExampleCAIntermediateCert<N>` (X.509 DER?);
   - the CA and ICA keypair serialization (raw 97 bytes; can SEC1 or PKCS#8 occur at all?), and whether real deployments use an ICAC;
   - `repl-config.caList`, multi-fabric and multi-CA layouts, and the vendor and fabric IDs that Home Assistant deployments use.
3. **Node file:** the full stored `MatterNodeData` shape and how each Matter type is written:
   - octet strings, 64-bit integers, floats, enums, bitmaps, nullable values, and lists of structs;
   - attribute errors (`legacy.rs:2361` skips objects with `TLVValue` or `Reason`);
   - `interview_version` values across releases;
   - timestamp formats (`parse_iso_timestamp`, `legacy.rs:2462`, keeps whole seconds);
   - `vendor_info`, and the `.json.backup` file.
4. **Acceptance at d909e52:** for each format, does migration succeed, and is every migrated value served unchanged?
5. **matterjs-server fixtures:** where do `packages/matter-server/test/converter/fixtures/chip.json` and `server.json` (`matter-js/matterjs-server@0bd06f2`) come from, and do they match what python-matter-server writes?

## Known on 2026-11-10

- **Node file encoding:** python-matter-server (`home-assistant-libs/python-matter-server@4c820ed`) names the node file `<compressed_fabric_id>.json` (`matter_server/server/storage.py` line 37) and copies it to `.json.backup` before each write (lines 157-160). It writes the file with `json_dumps` (line 165), whose `json_encoder_default` (`matter_server/common/helpers/json.py`, lines 14 and 31) writes `bytes` as padded standard base64. Its `pyproject.toml` pins `home-assistant-chip-clusters==2025.7.0` and `home-assistant-chip-core==2025.7.0` (lines 22 and 41).
- **CHIP SDK sources:** on connectedhomeip master (`project-chip/connectedhomeip@feceb93`), the Python controller's storage lives at `src/controller/python/matter/storage/__init__.py` (the package was renamed from `chip`), and the key names at `src/lib/support/DefaultStorageKeyAllocator.h`. The operational credential keys come from `src/controller/ExampleOperationalCredentialsIssuer.cpp`, and the fabric table from `src/credentials/FabricTable.cpp`. Paths at the pinned SDK version may differ.
- **Known gaps** found by [upgrade ticket 04](../../dependency-major-upgrades/issues/04-golden-storage-fixtures-and-end-to-end-compat-test.md): base64 octet strings in modeled attributes are double-encoded ([ticket 21](21-legacy-migration-bypasses-cluster-codec-registry.md)), and a `0/51/0` attribute, which every real node has, blocks startup ([ticket 20](20-migrated-general-diagnostics-attribute-blocks-server-start.md)).
- **Golden storage formats:** the golden storage set ([README](../../../fixtures/compat/golden-storage/README.md)) uses the upstream facade's certificate formats (`CertBuilder` TLV and the `convert_matter_tlv_to_x509_der` wrapper) instead of Matter specification TLV and X.509 DER. It also writes octet strings as `"hex:<hex>"`, has no `0/51/0`, and uses vendor `0xFFF1` with Fabric ID 1.
- **Probe of matterjs-server's `chip.json`** (local, not committed) at `matter-js/matterjs-server@0bd06f2`:
  - Contents: CA and ICA keys in raw 97-byte form; X.509 DER `ExampleCARootCert1` (410 bytes, notAfter 2030-12-30) and `ExampleCAIntermediateCert1`; Matter TLV `f/1/r`, `f/1/i`, and `f/1/n`; and `g/sri`, `g/s/*`, `f/1/s/*`, `g/icdfl`, `g/gfl`, `f/1/g`, and `repl-config` `{"caList": {"1": [{"fabricId": 2, "vendorId": 4939}]}}`.
  - At d909e52, `ChipConfigData` parses it and `select_fabric(4939, 2)` resolves it (Controller Node ID 112233, RCAC 1, ICAC 2).
  - A Matter Server started with `--vendorid 4939 --fabricid 2` migrates it to compressed Fabric ID `1834168461689331962`, which equals an independent Python `cryptography` HKDF over the X.509 RCAC's public key.
  - The fixture's `server.json` holds 3 small nodes and no `0/51/0`.

## Output

- A research note `.scratch/matter-rs-server/research/04-python-matter-server-legacy-data-formats.md` (new), in the style of [research 02](../research/02-ble-proxy-legacy-migration-and-custom-clusters.md). For every format it gives the primary source (repository, commit, path, and lines), a short example, and our loader's verdict: accepted and served unchanged, accepted with drift, or rejected. A reproducible probe backs each verdict.
- A realistic synthetic fixture plan:
  - which formats a synthetic set should add, for example Matter TLV and X.509 DER certificates generated with independent tools such as `chip-cert` or OpenSSL, node files with base64 octet strings, `0/51/0`, and the other encodings, Home Assistant's vendor and fabric IDs, and a multi-fabric `chip.json`;
  - whether to extend `fixtures/compat/golden-storage/` or add a new set under `fixtures/compat/`;
  - how each expected value is derived independently of the code under test;
  - which inputs must wait for tickets 20 and 21.
- New tickets for gaps that tickets 20 to 22 do not cover, or Comments on those tickets.

## File ownership

- `.scratch/matter-rs-server/research/04-python-matter-server-legacy-data-formats.md` (new)
- This ticket's `## Comments`
- No source, test, fixture, or manifest changes. Probes run on scratch copies under `target/` and are not committed (rules 1 and 5).

## Acceptance criteria

- [ ] Every format claim cites a primary source at a pinned commit (repository, commit, path, and lines) or an inspected example file of known origin, and says which.
- [ ] The note lists the CHIP SDK versions that python-matter-server releases pinned, from its `pyproject.toml` history, with the format changes between them, or states that there were none.
- [ ] Every loader verdict names the commit it was probed at and comes with a reproducible probe (commands or a test sketch on scratch copies).
- [ ] The fixture plan states, for each proposed input, how its expected value is derived independently and where the input lands. Any change under `fixtures/compat/` is planned as a commit of its own with no dependency change (guardrail 6, see [`fixtures/compat/README.md`](../../../fixtures/compat/README.md)).
- [ ] No real secret, real credential, or user data enters the repository: real examples are described rather than copied, and third-party fixtures are cited rather than vendored.

## Verification

```sh
cargo test -p rs-matter-ws-client --test repo_guardrails
```

## Notes

- Start from [research 02](../research/02-ble-proxy-legacy-migration-and-custom-clusters.md) section 2 (matterjs-server's migration at `0bd06f2`), [ADR-0003](../../../docs/adr/0003-config-storage-legacy-python-migration-and-startup-artifact-ingestion.md), and the Comments of upgrade ticket 04.
- Read CHIP SDK sources at the version python-matter-server pins, not at connectedhomeip master.
- Server Info semantics are [ticket 22](22-server-info-credential-readiness-flags-do-not-unseal.md)'s question, not this one's.

## Comments

On 2026-11-10, the research is done: [research 04](../research/04-python-matter-server-legacy-data-formats.md) answers Q1 to Q5 with primary sources at pinned commits and a probe behind every loader verdict. Files changed: that note (new) and this ticket (status line and this comment). No source, test, fixture, or manifest changed.

- **Method.** Formats come from `home-assistant-libs/python-matter-server@8dd49d5` (8.1.2, the last release pinning CHIP 2025.7.0; `4c820ed` has the same pins) and `project-chip/connectedhomeip@06523c2` (`v1.4.2.0`, the submodule of `home-assistant-libs/chip-wheels@17a0501`, tag `2025.7.0`).
  - The samples were written by the real code: `python-matter-server[server]==8.1.2` with the pinned `home-assistant-chip-core`/`-clusters` 2025.7.0 wheels and orjson 3.11.5, run in a `bwrap` sandbox without network.
  - Node data went through the SDK `TLVWriter` and `TLVReader` and python-matter-server's own `StorageController`.
  - The samples were migrated by `MatterServer` + `MatterWsClient` + `VirtualFabricNetwork` on scratch copies under `target/agent-23/`, at `7417a0d`, again at `ae39f8f` (tickets 20 to 22 committed; probed from a byte-identical working-tree snapshot), and at `2dd2e92` (HEAD when finished, same results as `ae39f8f`).
  - Samples, scripts, and probe outputs stay under `target/agent-23/` and are not committed; the note reproduces the scripts and commands.
- **Formats confirmed.**
  - `chip.json`: `sdk-config` values in padded standard base64 plus `repl-config.caList`, `indent=4`, no trailing newline. Raw 97-byte CA and ICA keys, X.509 DER `ExampleCA*` certificates (2021-01-01 to 2030-12-30, RCAC subject without Fabric ID), and an ICAC that always exists. Matter TLV `f/<idx>/r|i|n`, a new controller NOC on every start, no `f/<idx>/o`, and the default IPK. The Home Assistant add-on uses vendor 4939 and Fabric 2.
  - Node file: decimal `<compressed_fabric_id>.json` plus `.json.backup`, orjson with a 2-space indent, and naive UTC timestamps. Attributes hold raw TLV values: tag-number struct keys, base64 octet strings, u64 numbers, `float32` written with its double digits, `{"TLVValue": null, "Reason": ...}` error markers, and duplicate `vendor_info` keys.
  - The 34 CHIP versions pinned across releases did not change `chip.json`; the node-file history by major version is in note section 3.7.
- **Mismatches** (note section 5.3):
  - Confirmed with real-format data: ticket 20 (startup, High) and ticket 21 (octets, High). Both are fixed in `fc251c0` and `0e2759f`, except F3.
  - New, not covered by tickets 20 to 22:
    - F1 (Medium): unmodeled floats are served as integer bit patterns, which affects all ten Concentration Measurement clusters.
    - F2 (High, latent): the RCAC and ICAC are re-minted with SHA-256 key IDs, a Fabric ID in the subject, and new validity, and the spec TLV decoder reads extension tags 2 and 3 instead of 4 and 5. Devices that python-matter-server commissioned cannot chain our NOC.
    - F5 (Medium): `available: true` at startup.
    - F6 to F12 (Low), among them F10: an orphan `null` node aborts migration.
  - Confirmed realistic: F3 (`0/62/0` read unfiltered, Medium; filed as ticket 27) and F4 (epoch, Medium; filed as ticket 26).
- **Deviations.**
  - Verdicts are probed at `7417a0d` instead of `d909e52`; `git diff --stat d909e52 7417a0d -- crates/*/src` shows no change to the migration code.
  - New tickets, and comments on tickets 20 to 22, were not written, because this run was limited to the note and this comment. Note section 6 lists the proposals.
  - The first, unsandboxed start of the CHIP stack created an empty `/tmp/chip_kvs` and failed on `/data`. The file was deleted at once, and every later run redirected `/data` and `/tmp` into `target/agent-23/sbx/`.
- **Tests.** `cargo test -p rs-matter-ws-client --test repo_guardrails`: 13 passed (including `schedule_1_markdown_relative_links_resolve_across_repository` and `zero_em_or_en_dashes_across_repository`).
- **Open questions for the Chief of Staff.**
  - F2: keep the python-matter-server RCAC and ICAC verbatim, as matterjs-server does, and report the facade's SHA-256 key identifier upstream?
  - F4 is ticket 26's question; the note's `0/56/0` sample (raw Matter epoch `784111777000000`) is ready for it.
  - F5: does `available` mean operational or reachable?
  - Should the proposed `fixtures/compat/python-matter-server-8.1.2/` set (note section 7) land now that tickets 20 and 21 are committed, with an `expected/pending.json` ratchet for the open findings?
