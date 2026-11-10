# Validate Legacy Data Store Migration Against Real python-matter-server and CHIP SDK Formats

Status: ready-for-agent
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
